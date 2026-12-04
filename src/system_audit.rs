//! Audit delle sorgenti APT e riepilogo diagnostico rapido.
//!
//! Il modulo ha due parti distinte ma complementari:
//!
//! * l'ispezione di `/etc/apt/sources.list` e `/etc/apt/sources.list.d/`
//!   alla ricerca di righe sospette (in particolare i riferimenti ai supporti
//!   live `file:/run/live/`) con disattivazione/rimozione dopo conferma;
//! * un riepilogo testuale (kernel, spazio disco, stato APT) salvabile su un
//!   file di log.
//!
//! Parsing, filtri, generazione degli script e formattazione del riepilogo
//! sono funzioni pure o lavorano su root iniettabili: i test usano file
//! sintetici e non leggono mai `/etc`, non avviano processi privilegiati e non
//! scrivono nella home reale. Le funzioni `*_system`/`collect_snapshot` sono
//! gli unici entry point che usano i percorsi di sistema.

use crate::i18n::{t, tf};
use crate::{ui, util, App, Job, Msg, ProgressReporter};
use eframe::egui;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Cartella dei backup creati prima di ogni modifica alle sorgenti APT.
const BACKUP_DIR: &str = "/etc/apt/debutility-backups";
/// Limite di righe per ogni sezione del riepilogo diagnostico.
const MAX_SNIPPET_LINES: usize = 20;

/// Motivo per cui una riga APT viene segnalata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindingKind {
    /// Riferimento al supporto live (`file:/run/live/...`).
    LiveMedia,
    /// Sorgente locale da file/CD montato (`file:/...`), non live.
    LocalFile,
    /// Voce `cdrom:` residua dell'installazione.
    Cdrom,
}

impl FindingKind {
    /// Etichetta mostrata nella lista delle segnalazioni.
    pub fn label(self) -> &'static str {
        match self {
            Self::LiveMedia => t("Supporto live"),
            Self::LocalFile => t("Sorgente file locale"),
            Self::Cdrom => t("Sorgente CD-ROM"),
        }
    }

    /// Marcatore usato per verificare che la riga non sia cambiata prima di
    /// modificarla. È una sottostringa letterale, mai un'espressione regolare.
    fn marker(self) -> &'static str {
        match self {
            Self::LiveMedia => "/run/live/",
            Self::LocalFile => "file:/",
            Self::Cdrom => "cdrom:",
        }
    }
}

/// Riga sospetta di un file sorgente APT, con il suo numero originale.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AptFinding {
    pub path: PathBuf,
    /// Numero di riga 1-based, come mostrato dagli editor di testo.
    pub line: usize,
    /// Testo ripulito dagli spazi, con il `#` iniziale ancora presente.
    pub text: String,
    pub kind: FindingKind,
    /// `false` se la riga era già commentata.
    pub enabled: bool,
    pub selected: bool,
}

/// Classifica una singola riga di `sources.list` / `*.list` / `*.sources`.
///
/// La funzione è pura: riceve solo testo, riconosce sia le voci attive sia
/// quelle commentate e non interpreta mai percorsi o comandi. I commenti
/// descrittivi generici non diventano segnalazioni, a meno che non contengano
/// esplicitamente un riferimento a un supporto live.
pub fn classify_apt_line(text: &str) -> Option<FindingKind> {
    let trimmed = text.trim();
    let content = trimmed.trim_start_matches('#').trim();
    if content.is_empty() {
        return None;
    }
    let lower = content.to_ascii_lowercase();

    // `file:///run/live/...` e `FILE:/RUN/LIVE/...` devono essere rilevati
    // allo stesso modo della forma canonica `file:/run/live/...`.
    if lower.contains("/run/live") || lower.contains("file:/run/live") {
        return Some(FindingKind::LiveMedia);
    }

    // Per `file:` e `cdrom:` serve una riga che assomigli a una sorgente APT:
    // altrimenti un commento qualunque verrebbe segnalato come sospetto.
    let source_like = lower.starts_with("deb ")
        || lower.starts_with("deb-src ")
        || lower.starts_with("uris:")
        || lower.starts_with("file:/")
        || lower.starts_with('/');
    if !source_like {
        return None;
    }
    if lower.contains("cdrom:") {
        return Some(FindingKind::Cdrom);
    }
    if lower.contains("file:/") {
        return Some(FindingKind::LocalFile);
    }
    None
}

/// Estrae tutte le righe sospette da un file già letto in memoria.
pub fn scan_text(text: &str, path: &Path) -> Vec<AptFinding> {
    text.lines()
        .enumerate()
        .filter_map(|(idx, raw)| {
            let text = raw.trim();
            classify_apt_line(text).map(|kind| AptFinding {
                path: path.to_path_buf(),
                line: idx + 1,
                text: text.to_string(),
                kind,
                enabled: !text.starts_with('#'),
                selected: false,
            })
        })
        .collect()
}

/// Percorsi di scan: quelli reali sono [`ScanRoots::system`], i test possono
/// passare due cartelle temporanee con la stessa struttura.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanRoots {
    pub sources_list: PathBuf,
    pub sources_list_d: PathBuf,
}

impl ScanRoots {
    pub fn system() -> Self {
        Self {
            sources_list: PathBuf::from("/etc/apt/sources.list"),
            sources_list_d: PathBuf::from("/etc/apt/sources.list.d"),
        }
    }
}

/// Risultato di una scansione: segnalazioni ordinate ed errori di lettura.
#[derive(Clone, Debug, Default)]
pub struct ScanResult {
    pub findings: Vec<AptFinding>,
    pub errors: Vec<String>,
}

/// Valida un file sorgente prima di leggerlo o di generare uno script.
///
/// Vengono accettati solo `/etc/apt/sources.list` (o l'equivalente passato
/// nelle root) e i file regolari `.list`/`.sources` direttamente nella cartella
/// `sources.list.d`. I symlink sono sempre rifiutati: `canonicalize` da solo
/// li seguirebbe, quindi il controllo su `symlink_metadata` viene prima.
pub fn valid_source_path(path: &Path, roots: &ScanRoots) -> Option<PathBuf> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    let canon = fs::canonicalize(path).ok()?;
    if !fs::metadata(&canon).map(|m| m.is_file()).unwrap_or(false) {
        return None;
    }
    if fs::canonicalize(&roots.sources_list).ok().as_deref() == Some(canon.as_path()) {
        return Some(canon);
    }
    let dir = fs::canonicalize(&roots.sources_list_d).ok()?;
    let ext = canon.extension().and_then(|e| e.to_str());
    if canon.parent() == Some(dir.as_path()) && matches!(ext, Some("list") | Some("sources")) {
        Some(canon)
    } else {
        None
    }
}

/// Elenco dei file da esaminare e errori incontrati durante la scoperta.
fn source_files(roots: &ScanRoots) -> (Vec<PathBuf>, Vec<String>) {
    let mut files = Vec::new();
    let mut errors = Vec::new();

    match fs::symlink_metadata(&roots.sources_list) {
        Ok(m) if m.file_type().is_symlink() => errors.push(format!(
            "{}: symlink ignorato",
            roots.sources_list.display()
        )),
        Ok(m) if m.is_file() => files.push(roots.sources_list.clone()),
        Ok(_) => {}
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            errors.push(format!("{}: {e}", roots.sources_list.display()));
        }
        Err(_) => {}
    }

    match fs::read_dir(&roots.sources_list_d) {
        Ok(entries) => {
            let mut extra: Vec<PathBuf> = Vec::new();
            for entry in entries.flatten() {
                let path = entry.path();
                let ext = path.extension().and_then(|e| e.to_str());
                if !matches!(ext, Some("list") | Some("sources")) {
                    continue;
                }
                match fs::symlink_metadata(&path) {
                    Ok(m) if m.file_type().is_symlink() => {
                        errors.push(format!("{}: symlink ignorato", path.display()));
                    }
                    Ok(m) if m.is_file() => extra.push(path),
                    Ok(_) => {}
                    Err(e) => errors.push(format!("{}: {e}", path.display())),
                }
            }
            extra.sort();
            files.extend(extra);
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            errors.push(format!("{}: {e}", roots.sources_list_d.display()));
        }
        Err(_) => {}
    }

    (files, errors)
}

/// Scansione delle sorgenti APT. Non modifica nulla e non richiede privilegi.
pub fn scan(roots: &ScanRoots) -> ScanResult {
    let (files, mut errors) = source_files(roots);
    let mut findings = Vec::new();
    for path in files {
        let Some(safe) = valid_source_path(&path, roots) else {
            errors.push(format!("{}: percorso non consentito", path.display()));
            continue;
        };
        match fs::read_to_string(&safe) {
            Ok(text) => findings.extend(scan_text(&text, &safe)),
            Err(e) => errors.push(format!("{}: {e}", safe.display())),
        }
    }
    findings.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    ScanResult { findings, errors }
}

/// Testo di conferma: `findings` deve contenere solo le righe selezionate.
pub fn confirmation_text(findings: &[AptFinding], disable: bool) -> String {
    let n = findings.len();
    if disable {
        tf(
            "Disabilitare {} righe APT sospette? Verrà creato un backup, le righe saranno commentate e gli elenchi APT aggiornati.",
            &[&n],
        )
    } else {
        tf(
            "Rimuovere {} righe APT sospette? Verrà creato un backup, le righe saranno eliminate e gli elenchi APT aggiornati.",
            &[&n],
        )
    }
}

/// Genera lo script privilegiato per disattivare o rimuovere le righe date.
///
/// La generazione è pura a parte la validazione dei percorsi: prima di scrivere
/// lo script ricontrolla che ogni file sia ancora regolare, non sia un symlink,
/// sia nella posizione ammessa e che la riga indicata contenga ancora il
/// marcatore atteso. Lo script a sua volta ripete i controlli, crea un backup,
/// verifica il contenuto di ogni riga, applica le modifiche con `awk` su numeri
/// di riga (mai su testo interpolato) e ripristina il backup se `apt-get update`
/// fallisce.
pub fn remediation_script(
    findings: &[AptFinding],
    disable: bool,
    roots: &ScanRoots,
) -> Result<String, String> {
    if findings.is_empty() {
        return Err(t("Nessuna riga selezionata: nessuna modifica è stata applicata.").to_string());
    }

    let mut by_file: BTreeMap<PathBuf, Vec<&AptFinding>> = BTreeMap::new();
    let mut invalid: Vec<String> = Vec::new();
    for finding in findings {
        let safe = valid_source_path(&finding.path, roots);
        if finding.line == 0
            || classify_apt_line(&finding.text).is_none()
            || safe.is_none()
        {
            invalid.push(format!("{}:{}", finding.path.display(), finding.line));
            continue;
        }
        by_file.entry(safe.expect("percorso già verificato")).or_default().push(finding);
    }
    if !invalid.is_empty() {
        return Err(tf(
            "Sorgenti non valide o modificate: {}",
            &[&invalid.join(", ")],
        ));
    }

    let mut script = String::from("set -eu\n");
    script.push_str("STAMP=$(date +%Y%m%d-%H%M%S)\n");
    script.push_str(&format!("BACKUP={BACKUP_DIR}/$STAMP\n"));
    script.push_str("mkdir -p \"$BACKUP\" && chmod 700 \"$BACKUP\"\n");

    for (i, path) in by_file.keys().enumerate() {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let backup_name = format!("{:02}-{}", i + 1, name);
        script.push_str(&format!("F{i}={}\n", util::shq(&path.to_string_lossy())));
        script.push_str(&format!("B{i}={}\n", util::shq(&backup_name)));
        script.push_str(&format!(
            "[ -f \"$F{i}\" ] && [ ! -L \"$F{i}\" ] || {{ echo \"ERROR file non valido: $F{i}\" >&2; exit 1; }}\n"
        ));
        script.push_str(&format!(
            "case \"$F{i}\" in /etc/apt/sources.list|/etc/apt/sources.list.d/*.list|/etc/apt/sources.list.d/*.sources) ;; *) echo \"ERROR percorso non consentito: $F{i}\" >&2; exit 1;; esac\n"
        ));
        script.push_str(&format!(
            "cp -p -- \"$F{i}\" \"$BACKUP/$B{i}\" || exit 1\n[ -f \"$BACKUP/$B{i}\" ] || {{ echo \"ERROR backup mancante: $BACKUP/$B{i}\" >&2; exit 1; }}\n"
        ));
    }

    // Se una qualsiasi modifica o `apt-get update` fallisce, tutti i file
    // vengono ripristinati dal backup prima di uscire.
    script.push_str("rollback() {\n");
    for i in 0..by_file.len() {
        script.push_str(&format!("  cp -p -- \"$BACKUP/$B{i}\" \"$F{i}\" || true\n"));
    }
    script.push_str("}\n");
    script.push_str("ROLLBACK=1\n");
    script.push_str(
        "trap 'if [ \"$ROLLBACK\" = 1 ]; then rollback; echo \"ERROR modifiche annullate: file ripristinati dal backup\" >&2; fi' EXIT\n",
    );

    for (i, (path, refs)) in by_file.iter().enumerate() {
        let mut by_line: BTreeMap<usize, FindingKind> = BTreeMap::new();
        for finding in refs {
            by_line.entry(finding.line).or_insert(finding.kind);
        }
        // Le righe vengono verificate e modificate dal fondo verso l'alto:
        // così i numeri originali restano validi anche dopo una rimozione.
        let lines: Vec<usize> = by_line.keys().copied().rev().collect();
        for line in &lines {
            let marker = by_line[line].marker();
            script.push_str(&format!("LINE=$(sed -n '{line}p' \"$F{i}\")\n"));
            script.push_str(&format!(
                "printf '%s\\n' \"$LINE\" | grep -iFq -- {} || {{ echo \"ERROR riga {line} cambiata in $F{i}\" >&2; exit 1; }}\n",
                util::shq(marker)
            ));
        }

        let condition = lines.iter().map(|n| format!("NR=={n}")).collect::<Vec<_>>().join(" || ");
        let action = if disable {
            "if ($0 ~ /^[[:space:]]*#/) print; else print \"# \" $0; next"
        } else {
            "next"
        };
        script.push_str(&format!("T{i}={}\n", util::shq(&format!(
            "/etc/apt/.debutility-audit-{i}.tmp"
        ))));
        script.push_str(&format!(
            "if ! awk '{condition} {{ {action} }} {{ print }}' \"$F{i}\" > \"$T{i}\"; then echo \"ERROR modifica: $F{i}\" >&2; exit 1; fi\n"
        ));
        script.push_str(&format!(
            "if ! cat \"$T{i}\" > \"$F{i}\"; then echo \"ERROR scrittura: $F{i}\" >&2; exit 1; fi\nrm -f -- \"$T{i}\"\n"
        ));
        script.push_str(&format!(
            "echo \"{}: {}\"\n",
            if disable { "disabilitate" } else { "rimosse" },
            path.display()
        ));
    }

    script.push_str(
        "if ! apt-get update; then echo 'ERROR apt-get update failed' >&2; exit 1; fi\n",
    );
    script.push_str("ROLLBACK=0\necho 'done'\n");
    Ok(script)
}

/// Dati grezzi di un riepilogo diagnostico. I campi vuoti vengono sostituiti
/// da un messaggio esplicito durante la formattazione.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiagnosticSnapshot {
    pub timestamp: String,
    pub kernel: String,
    pub disk: String,
    pub apt: String,
}

/// Pulisce l'output di un comando: righe vuote diventano `fallback` e output
/// molto lunghi vengono troncati, così il log resta leggibile.
pub fn clean_output(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    let lines: Vec<&str> = trimmed.lines().collect();
    if lines.len() <= MAX_SNIPPET_LINES {
        return trimmed.to_string();
    }
    let mut out = lines[..MAX_SNIPPET_LINES].join("\n");
    out.push_str("\n… [troncato]");
    out
}

/// Formatta il riepilogo in testo plain: è la forma salvata nel file di log.
pub fn format_summary(snapshot: &DiagnosticSnapshot) -> String {
    format!(
        "DebUtility — riepilogo diagnostico rapido\n\
         Generato: {}\n\n\
         [Kernel]\n{}\n\n\
         [Spazio disco (/)]\n{}\n\n\
         [Stato APT]\n{}\n",
        clean_output(&snapshot.timestamp, "data non disponibile"),
        clean_output(&snapshot.kernel, "informazioni kernel non disponibili"),
        clean_output(&snapshot.disk, "informazioni sul disco non disponibili"),
        clean_output(&snapshot.apt, "stato APT non disponibile"),
    )
}

/// Esegue uno dei comandi di diagnosi. Comandi e argomenti sono costanti: non
/// c'è interpolazione di input dell'utente.
fn command_output(program: &str, args: &[&str]) -> String {
    match Command::new(program).args(args).output() {
        Ok(out) if out.status.success() => {
            let mut text = String::from_utf8_lossy(&out.stdout).to_string();
            if text.trim().is_empty() {
                text = String::from_utf8_lossy(&out.stderr).to_string();
            }
            text
        }
        _ => String::new(),
    }
}

/// Raccoglie il riepilogo dal sistema. Nessun comando viene eseguito come
/// root: `dpkg --audit` e `apt-get -s` funzionano da utente normale.
pub fn collect_snapshot() -> DiagnosticSnapshot {
    let dpkg = command_output("dpkg", &["--audit"]);
    let deps = command_output("apt-get", &["-s", "-f", "install"]);
    let hold = command_output("apt-mark", &["showhold"]);
    let apt = format!(
        "Integrità pacchetti: {}\nDipendenze (simulazione): {}\nPacchetti in hold: {}",
        clean_output(&dpkg, "nessun problema segnalato"),
        clean_output(&deps, "verifica non disponibile"),
        clean_output(&hold, "nessun pacchetto in hold"),
    );
    DiagnosticSnapshot {
        timestamp: util::timestamp(),
        kernel: command_output("uname", &["-a"]),
        disk: command_output("df", &["-h", "/"]),
        apt,
    }
}

/// Salva il riepilogo con scrittura atomica e permessi `0600`.
pub fn save_summary(path: &Path, snapshot: &DiagnosticSnapshot) -> Result<(), String> {
    util::write_atomic(path, &format_summary(snapshot))
}

impl App {
    /// Seleziona le righe segnalate e apre la conferma prima di avviare il job.
    fn apt_live_action(&mut self, disable: bool) {
        let selected: Vec<AptFinding> = self
            .apt_live_findings
            .iter()
            .filter(|f| f.selected)
            .cloned()
            .collect();
        if selected.is_empty() {
            self.apt_live_msg = Some((
                t("Seleziona almeno una riga sospetta prima di procedere.").to_string(),
                true,
            ));
            return;
        }
        let text = confirmation_text(&selected, disable);
        match remediation_script(&selected, disable, &ScanRoots::system()) {
            Ok(script) => {
                let job: Job = Box::new(move |ch| {
                    let change = crate::cmd_job("apt_live_audit", script, true);
                    change(ch);
                    // Il job di modifica non conosce il formato di `AptFinding`:
                    // rilegge le sorgenti per aggiornare la lista nella UI.
                    ch.send(Msg::AptLiveScan(scan(&ScanRoots::system())));
                });
                self.apt_live_msg = None;
                self.confirm = Some((text, job));
            }
            Err(e) => self.apt_live_msg = Some((e, true)),
        }
    }

    /// Sezione «Audit sorgenti live» della pagina Repository e driver.
    pub(crate) fn ui_apt_live_audit(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui::title(ui, t("Audit sorgenti live APT"));
        ui::hint(
            ui,
            t("Individua nelle sorgenti APT i riferimenti a supporti live (file:/run/live/), alle sorgenti file locali e alle voci cdrom residue dell'installazione. La disattivazione commenta le righe, la rimozione le elimina: in entrambi i casi serve conferma e viene creato un backup."),
        );

        ui.add_space(3.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.action_enabled(),
                    egui::Button::new(t("🔍 Scansiona righe sospette")),
                )
                .clicked()
            {
                self.apt_live_msg = None;
                self.bg(ctx, |ch| {
                    ch.send(Msg::Log("▶ Scansione righe APT sospette...".into()));
                    let result = scan(&ScanRoots::system());
                    let found = result.findings.len();
                    ch.send(Msg::AptLiveScan(result));
                    ch.send(Msg::Log(format!(
                        "✔ Scansione completata: {found} righe sospette trovate."
                    )));
                });
            }
            if self.busy {
                ui.spinner();
            }
        });

        if let Some((message, is_error)) = &self.apt_live_msg {
            ui.add_space(3.0);
            ui.colored_label(
                ui::semantic_text(if *is_error { ui::WARN } else { ui::GOOD }),
                message,
            );
        }

        ui.add_space(4.0);
        ui::card(ui, |ui| {
            ui.label(
                egui::RichText::new(t("Righe da esaminare:"))
                    .strong()
                    .size(13.5),
            );
            egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                if self.apt_live_findings.is_empty() {
                    ui.label(
                        egui::RichText::new(t("Nessuna riga sospetta rilevata."))
                            .size(12.5)
                            .color(ui::text_dim()),
                    );
                    return;
                }
                for finding in self.apt_live_findings.iter_mut() {
                    let state = if finding.enabled { "" } else { " (già commentata)" };
                    let label = format!(
                        "{} — {}:{} — {}{}",
                        finding.kind.label(),
                        finding.path.display(),
                        finding.line,
                        finding.text,
                        state
                    );
                    ui.checkbox(&mut finding.selected, egui::RichText::new(label).size(12.0));
                }
            });

            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        self.action_enabled(),
                        egui::Button::new(t("⛔ Disabilita righe selezionate")),
                    )
                    .clicked()
                {
                    self.apt_live_action(true);
                }
                if ui
                    .add_enabled(
                        self.action_enabled(),
                        egui::Button::new(t("🗑 Rimuovi righe selezionate")),
                    )
                    .clicked()
                {
                    self.apt_live_action(false);
                }
            });
        });
    }

    /// Sezione «Riepilogo rapido» della pagina Report diagnostica.
    pub(crate) fn ui_quick_diagnostic(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui::title(ui, t("Riepilogo diagnostico rapido"));
        ui::hint(
            ui,
            t("Raccogli subito kernel, spazio disco sul root e stato APT (integrità pacchetti, dipendenze e hold) e salva il risultato in un file di log di testo."),
        );

        ui::card(ui, |ui| {
            ui.label(
                egui::RichText::new(t("File di log di destinazione:"))
                    .strong()
                    .size(13.5),
            );
            ui.add_space(2.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.diag_log_path)
                    .desired_width(ui::fit_width(ui, 420.0, 160.0)),
            );
            ui.add_space(4.0);

            if ui::primary_button(ui, t("Genera e salva il riepilogo"), self.action_enabled()).clicked()
            {
                let path = util::expand_path(&self.diag_log_path);
                self.spawn(ctx, move |ch| {
                    let prog = ProgressReporter::start(
                        &ch,
                        "diag_log",
                        t("Raccolta dei dati diagnostici in corso..."),
                    );
                    ch.send(Msg::Out("diag_log", String::new()));
                    let snapshot = collect_snapshot();
                    let summary = format_summary(&snapshot);
                    let saved = save_summary(Path::new(&path), &snapshot);
                    ch.send(Msg::Out("diag_log", summary));
                    match saved {
                        Ok(()) => {
                            ch.send(Msg::Log(format!("✔ Riepilogo salvato in: {path}")));
                            prog.finish(t("Riepilogo salvato"));
                        }
                        Err(e) => {
                            ch.send(Msg::Log(format!("✘ {e}")));
                            prog.finish(t("Salvataggio del riepilogo non riuscito"));
                        }
                    }
                });
            }
            ui.add_space(4.0);
            self.show_out(ui, "diag_log", 220.0);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::os::unix::fs::PermissionsExt;

    fn roots(tmp: &TempDir) -> ScanRoots {
        ScanRoots {
            sources_list: tmp.join("sources.list"),
            sources_list_d: tmp.join("sources.list.d"),
        }
    }

    fn fixture(tmp: &TempDir) -> ScanRoots {
        let r = roots(tmp);
        fs::create_dir_all(&r.sources_list_d).expect("cartella sources.list.d di test");
        fs::write(
            &r.sources_list,
            "# deb http://archive.example/debian bookworm main\n\
             deb http://archive.example/debian bookworm main\n\
             deb [trusted=yes] file:/run/live/medium bookworm main\n\
             # FILE:/RUN/LIVE/MEDIUM bookworm main\n\
             deblinedi prova file:/run/live/medium\n",
        )
        .expect("sources.list di test");
        fs::write(
            r.sources_list_d.join("live.sources"),
            "Types: deb\nURIs: file:///run/live/medium/dists\nSuites: bookworm\n",
        )
        .expect("file .sources di test");
        fs::write(
            r.sources_list_d.join("old.list"),
            "deb cdrom:[Debian GNU/Linux 12]/ bookworm main\ndeb file:/media/usb/repo stable main\n",
        )
        .expect("file .list di test");
        r
    }

    #[test]
    fn classifica_righe_live_file_e_cdrom() {
        assert_eq!(
            classify_apt_line("deb [trusted=yes] file:/run/live/medium bookworm main"),
            Some(FindingKind::LiveMedia)
        );
        assert_eq!(
            classify_apt_line("URIs: FILE:///RUN/LIVE/MEDIUM"),
            Some(FindingKind::LiveMedia)
        );
        assert_eq!(
            classify_apt_line("# deb file:/run/live/medium bookworm main"),
            Some(FindingKind::LiveMedia)
        );
        assert_eq!(
            classify_apt_line("deb file:/media/usb/repo stable main"),
            Some(FindingKind::LocalFile)
        );
        assert_eq!(
            classify_apt_line("deb cdrom:[Debian GNU/Linux 12]/ bookworm main"),
            Some(FindingKind::Cdrom)
        );
        assert_eq!(classify_apt_line("deb http://archive.example/debian bookworm main"), None);
        assert_eq!(classify_apt_line("# normale commento su file:/media"), None);
        assert_eq!(classify_apt_line("   "), None);
    }

    #[test]
    fn scan_text_conserva_numeri_e_stato_delle_righe() {
        let text = "deb http://archive.example stable main\n\
                    \n\
                      # deb file:/run/live/medium stable main  \n\
                    URIs: file:/run/live/medium\n";
        let found = scan_text(text, Path::new("/etc/apt/sources.list"));
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].line, 3);
        assert!(!found[0].enabled, "riga commentata");
        assert_eq!(found[0].text, "# deb file:/run/live/medium stable main");
        assert_eq!(found[0].kind, FindingKind::LiveMedia);
        assert_eq!(found[1].line, 4);
        assert!(found[1].enabled);
        assert!(!found[0].selected);
    }

    #[test]
    fn scansione_legge_solo_file_regolari_amnessi() {
        let tmp = TempDir::new("system-audit-scan");
        let r = fixture(&tmp);
        let result = scan(&r);
        assert!(result.errors.is_empty(), "errori inattesi: {:?}", result.errors);
        // 3 righe in sources.list (una è un commento con riferimento live),
        // una nel file deb822 e due nel vecchio file `.list`.
        assert_eq!(result.findings.len(), 6);

        assert_eq!(result.findings[0].path, r.sources_list);
        assert_eq!(result.findings[0].line, 3);
        assert_eq!(result.findings[0].kind, FindingKind::LiveMedia);
        assert!(!result.findings[1].enabled, "riga live commentata");
        assert_eq!(result.findings[1].kind, FindingKind::LiveMedia);
        assert_eq!(result.findings[2].line, 5, "testo con marcatore live");
        assert_eq!(result.findings[3].path, r.sources_list_d.join("live.sources"));
        assert_eq!(result.findings[3].line, 2);
        assert_eq!(result.findings[4].kind, FindingKind::Cdrom);
        assert_eq!(result.findings[5].kind, FindingKind::LocalFile);

        // Symlink, estensioni non APT e cartelle annidate non devono entrare
        // nella scansione: il controllo è fatto prima di leggere il contenuto.
        let link = r.sources_list_d.join("link.list");
        std::os::unix::fs::symlink(r.sources_list_d.join("old.list"), &link).expect("symlink di test");
        fs::write(r.sources_list_d.join("README.txt"), "deb file:/run/live/medium x y\n")
            .expect("file non APT di test");
        fs::create_dir_all(r.sources_list_d.join("nested")).expect("sottocartella di test");
        fs::write(
            r.sources_list_d.join("nested").join("deep.list"),
            "deb file:/run/live/medium x y\n",
        )
        .expect("file annidato di test");
        let result = scan(&r);
        assert_eq!(result.findings.len(), 6);
        assert!(result.errors.iter().any(|e| e.contains("symlink ignorato")));
        assert!(result.findings.iter().all(|f| f.path.parent() == Some(r.sources_list_d.as_path())
            || f.path == r.sources_list));
    }

    #[test]
    fn validazione_respinge_symlink_e_destinazioni_non_ammesse() {
        let tmp = TempDir::new("system-audit-paths");
        let r = fixture(&tmp);
        assert_eq!(
            valid_source_path(&r.sources_list, &r),
            Some(fs::canonicalize(&r.sources_list).expect("canonicalize"))
        );
        let good = r.sources_list_d.join("old.list");
        assert!(valid_source_path(&good, &r).is_some());

        let link = r.sources_list_d.join("alias.list");
        std::os::unix::fs::symlink(&good, &link).expect("symlink di test");
        assert_eq!(valid_source_path(&link, &r), None, "i symlink vanno rifiutati");

        let outside = tmp.join("outside.list");
        fs::write(&outside, "deb file:/run/live/medium x y\n").expect("file fuori root");
        assert_eq!(valid_source_path(&outside, &r), None);
        let nested = r.sources_list_d.join("nested");
        fs::create_dir_all(&nested).expect("sottocartella");
        let deep = nested.join("deep.list");
        fs::write(&deep, "deb file:/run/live/medium x y\n").expect("file annidato");
        assert_eq!(valid_source_path(&deep, &r), None);
    }

    #[test]
    fn script_di_disattivazione_e_rimozione_e_proto_e_verificabile() {
        let tmp = TempDir::new("system-audit-script");
        let r = fixture(&tmp);
        let result = scan(&r);
        let mut selected: Vec<AptFinding> = result
            .findings
            .into_iter()
            .filter(|f| f.path == r.sources_list_d.join("live.sources"))
            .collect();
        for f in &mut selected {
            f.selected = true;
        }
        assert_eq!(selected.len(), 1);
        let raw_line = selected[0].text.clone();

        let disable = remediation_script(&selected, true, &r).expect("script di disattivazione");
        assert!(disable.starts_with("set -eu\n"), "script con errexit");
        assert!(
            !disable.contains(&["set -o ", "pipefail"].concat()),
            "pipefail non è POSIX e dash interrompe lo script prima del backup"
        );
        assert!(disable.contains("/etc/apt/debutility-backups/$STAMP"));
        assert!(disable.contains("[ ! -L \"$F"));
        assert!(disable.contains("cp -p -- \"$F0\" \"$BACKUP/$B0\""));
        assert!(
            disable.find("cp -p -- \"$F0\"").unwrap() < disable.find("NR==").unwrap(),
            "il backup deve essere creato prima della modifica"
        );
        assert!(disable.contains("trap 'if [ \"$ROLLBACK\" = 1 ]"));
        assert!(disable.contains("rollback() {"));
        assert!(disable.contains("grep -iFq -- '/run/live/'"));
        assert!(disable.contains("LINE=$(sed -n '2p' \"$F0\")"));
        assert!(disable.contains("NR==2"));
        assert!(disable.contains("print \"# \" $0"));
        assert!(disable.contains("apt-get update"));
        assert!(disable.contains("ROLLBACK=0"));
        assert!(!disable.contains(&raw_line), "la riga non va interpolata nello script");

        let remove = remediation_script(&selected, false, &r).expect("script di rimozione");
        assert!(remove.contains("NR==2 { next }"));
        assert!(!remove.contains("print \"# \" $0"));
        assert!(remove.contains(&format!("F0={}", util::shq(
            &r.sources_list_d.join("live.sources").to_string_lossy()
        ))));
    }

    #[test]
    fn script_rifiuta_selezioni_vuote_o_non_valide() {
        let tmp = TempDir::new("system-audit-invalid");
        let r = fixture(&tmp);
        assert!(remediation_script(&[], false, &r).is_err());

        let mut finding = scan(&r).findings.remove(0);
        finding.selected = true;
        finding.text = "deb http://archive.example/debian bookworm main".to_string();
        assert!(remediation_script(&[finding.clone()], false, &r).is_err(), "testo non sospetto");

        let outside = tmp.join("outside.list");
        fs::write(&outside, "deb file:/run/live/medium x y\n").expect("file fuori root");
        finding.path = outside;
        finding.text = "deb file:/run/live/medium x y".to_string();
        assert!(remediation_script(&[finding], false, &r).is_err(), "percorso non ammesso");
    }

    #[test]
    fn messaggio_di_conferma_riporta_il_numero_di_righe() {
        let tmp = TempDir::new("system-audit-confirm");
        let r = fixture(&tmp);
        let findings: Vec<AptFinding> = scan(&r).findings.into_iter().take(2).collect();
        let disable = confirmation_text(&findings, true);
        let remove = confirmation_text(&findings, false);
        assert!(disable.contains('2'), "{disable}");
        assert!(remove.contains('2'), "{remove}");
        assert_ne!(disable, remove);
    }

    #[test]
    fn riepilogo_diagnostico_usa_sezioni_e_fallback() {
        let snapshot = DiagnosticSnapshot {
            timestamp: "2026-11-29 12:00:00 +0100".into(),
            kernel: "Linux host 6.1.0 #1 SMP".into(),
            disk: "Filesystem Size Used Avail\n/dev/sda1 100G 80G 20G".into(),
            apt: String::new(),
        };
        let summary = format_summary(&snapshot);
        assert!(summary.starts_with("DebUtility — riepilogo diagnostico rapido\n"));
        assert!(summary.contains("Generato: 2026-11-29 12:00:00 +0100"));
        assert!(summary.contains("[Kernel]\nLinux host 6.1.0 #1 SMP"));
        assert!(summary.contains("[Spazio disco (/)]\nFilesystem Size Used Avail"));
        assert!(
            summary.contains("[Stato APT]\nstato APT non disponibile"),
            "campo vuoto deve avere un fallback esplicito"
        );
        assert!(summary.ends_with('\n'));
    }

    #[test]
    fn output_diagnostico_tronca_le_righe_in_eccesso() {
        let long = (1..=30).map(|n| format!("riga {n}")).collect::<Vec<_>>().join("\n");
        let cleaned = clean_output(&long, "vuoto");
        assert!(cleaned.contains("riga 1"));
        assert!(cleaned.contains("riga 20"));
        assert!(!cleaned.contains("riga 21"));
        assert!(cleaned.ends_with("… [troncato]"));
        assert_eq!(clean_output("  \n \t\n", "fallback"), "fallback");
    }

    #[test]
    fn salvataggio_del_riepilogo_e_atomico_e_privato() {
        let tmp = TempDir::new("system-audit-log");
        let path = tmp.join("diag.log");
        let snapshot = DiagnosticSnapshot {
            timestamp: "ora".into(),
            kernel: "kernel di test".into(),
            disk: "disco di test".into(),
            apt: "APT di test".into(),
        };

        save_summary(&path, &snapshot).expect("salvataggio log");
        let saved = fs::read_to_string(&path).expect("log scritto");
        assert_eq!(saved, format_summary(&snapshot));
        let mode = fs::metadata(&path).expect("metadata log").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "il log diagnostico non deve essere leggibile da tutti");
        assert!(
            fs::read_dir(&tmp.path)
                .expect("cartella di test")
                .all(|e| !e.expect("entry").file_name().to_string_lossy().ends_with(".tmp")),
            "nessun file temporaneo dopo la rename"
        );
    }
}
