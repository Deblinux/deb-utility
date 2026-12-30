//! Scheda «Pacchetti Snap»: elenco, rilevamento aggiornamenti, aggiornamento e
//! rimozione. Tutti i comandi esterni girano in thread di lavoro (mai a ogni
//! frame `egui`), con timeout, senza `unwrap()` sull'output dei programmi.

use crate::i18n::{t, tf};
use crate::{admin_cancel_message, ui, App, Chan, Job, Msg};
use eframe::egui;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Dettagli di un aggiornamento disponibile letti da `snap refresh --list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapUpdateInfo {
    pub name: String,
    pub version: String,
    pub revision: String,
    /// Peso dell'aggiornamento (`""` se non indicato o `-`).
    pub size: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapApp {
    pub name: String,
    pub version: String,
    pub revision: String,
    pub publisher: String,
    /// `true` se `snap refresh --list` segnala un aggiornamento disponibile.
    pub update_available: bool,
    /// Versione proposta dallo store, se nota.
    pub update_version: Option<String>,
    /// Revisione proposta dallo store, se nota.
    pub update_revision: Option<String>,
    /// Peso dell'aggiornamento, se noto.
    pub update_size: Option<String>,
    /// `true` se lo snap è in hold (aggiornamenti automatici sospesi).
    pub held: bool,
}

/// Errore memorizzato come chiave/flag non tradotta: `t(...)` viene chiamato
/// solo al momento del disegno, così un cambio lingua aggiorna il messaggio
/// senza dover ricaricare l'elenco.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapError {
    NotInstalled,
    CannotRun,
    SnapdDown,
    StoreTimeout,
    /// Primo rigo non vuoto di stderr restituito da `snap refresh --list`.
    StoreFailed(String),
}

impl SnapError {
    /// Traduce l'errore al momento del rendering della scheda.
    pub(crate) fn render(&self) -> String {
        match self {
            Self::NotInstalled => t("Snap non è installato sul sistema.").to_string(),
            Self::CannotRun => t("Impossibile eseguire il comando snap.").to_string(),
            Self::SnapdDown => t("Il servizio snapd non è attivo sul sistema.").to_string(),
            Self::StoreTimeout => tf(
                "Controllo aggiornamenti non riuscito: {}",
                &[&t("Tempo scaduto: lo store Snap non risponde.")],
            ),
            Self::StoreFailed(detail) => tf("Controllo aggiornamenti non riuscito: {}", &[detail]),
        }
    }
}

/// Stato del controllo aggiornamenti: serve a eseguirlo una sola volta
/// (all'apertura della scheda) o su richiesta, mai a ogni frame.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SnapCheck {
    #[default]
    Idle,
    Running,
    Done,
    Failed(SnapError),
}

const LIST_TIMEOUT: Duration = Duration::from_secs(15);
const REFRESH_LIST_TIMEOUT: Duration = Duration::from_secs(45);

enum RunError {
    NotFound,
    Failed,
    Timeout,
}

struct Captured {
    ok: bool,
    stdout: String,
    stderr: String,
}

/// Esegue `snap <args>` con `LC_ALL=C` (intestazioni non tradotte) e timeout.
fn run_snap(args: &[&str], timeout: Duration) -> Result<Captured, RunError> {
    let mut child = Command::new("snap")
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                RunError::NotFound
            } else {
                RunError::Failed
            }
        })?;
    let read_all = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };
    let h_out = read_all(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let h_err = read_all(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(RunError::Failed);
            }
        }
    };
    let stdout = h_out.join().unwrap_or_default();
    let stderr = h_err.join().unwrap_or_default();
    match status {
        Some(s) => Ok(Captured { ok: s.success(), stdout, stderr }),
        None => Err(RunError::Timeout),
    }
}

/// Nome snap valido: minuscole, cifre e `-`, mai con `-` iniziale (niente opzioni).
pub(crate) fn is_valid_snap_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && !name.starts_with('-')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Interpreta l'output di `snap list` (colonne: Name Version Rev Tracking
/// Publisher Notes). Righe incomplete o intestazione vengono ignorate.
pub(crate) fn parse_snap_list(stdout: &str) -> Vec<SnapApp> {
    let mut apps = Vec::new();
    for line in stdout.lines() {
        let p: Vec<&str> = line.split_whitespace().collect();
        if p.len() < 4 || p[0] == "Name" {
            continue;
        }
        let (publisher, notes) = match p.len() {
            4 => (p[3], ""),
            5 => (p[4], ""),
            _ => (p[4], p[5]),
        };
        apps.push(SnapApp {
            name: p[0].to_string(),
            version: p[1].to_string(),
            revision: p[2].to_string(),
            publisher: publisher.to_string(),
            update_available: false,
            update_version: None,
            update_revision: None,
            update_size: None,
            held: notes.split(',').any(|n| n.trim() == "held"),
        });
    }
    apps
}

/// Aggiornamenti disponibili da `snap refresh --list` (Name Version Rev Size
/// Publisher Notes). Righe incomplete o intestazione vengono ignorate.
pub(crate) fn parse_refresh_list(stdout: &str) -> Vec<SnapUpdateInfo> {
    stdout
        .lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.split_whitespace().collect();
            if p.len() < 4 || p[0] == "Name" || !is_valid_snap_name(p[0]) {
                return None;
            }
            Some(SnapUpdateInfo {
                name: p[0].to_string(),
                version: p[1].to_string(),
                revision: p[2].to_string(),
                size: if p[3] == "-" { String::new() } else { p[3].to_string() },
            })
        })
        .collect()
}

/// Segna gli snap aggiornabili e conserva versione, revisione e peso proposti;
/// tutti gli altri risultano aggiornati.
pub(crate) fn mark_updates(apps: &mut [SnapApp], updatable: &[SnapUpdateInfo]) {
    for a in apps.iter_mut() {
        match updatable.iter().find(|u| u.name == a.name) {
            Some(u) => {
                a.update_available = true;
                a.update_version = Some(u.version.clone());
                a.update_revision = Some(u.revision.clone());
                a.update_size = (!u.size.is_empty()).then(|| u.size.clone());
            }
            None => {
                a.update_available = false;
                a.update_version = None;
                a.update_revision = None;
                a.update_size = None;
            }
        }
    }
}

/// Conserva i dati di aggiornamento già noti quando l'elenco viene riletto.
pub(crate) fn carry_over(old: &[SnapApp], new: &mut [SnapApp]) {
    for a in new.iter_mut() {
        if let Some(o) = old.iter().find(|o| o.name == a.name && o.update_available) {
            a.update_available = true;
            a.update_version = o.update_version.clone();
            a.update_revision = o.update_revision.clone();
            a.update_size = o.update_size.clone();
        } else {
            a.update_available = false;
        }
    }
}

fn snapd_down(stderr: &str) -> bool {
    let s = stderr.to_lowercase();
    s.contains("cannot communicate with server") || s.contains("is snapd running") || s.contains("snapd.socket")
}

/// Restituisce l'elenco dei pacchetti Snap installati sul sistema.
pub fn get_installed_snaps() -> Result<Vec<SnapApp>, SnapError> {
    match run_snap(&["list"], LIST_TIMEOUT) {
        Err(RunError::NotFound) => Err(SnapError::NotInstalled),
        Err(_) => Err(SnapError::CannotRun),
        Ok(c) if !c.ok => Err(SnapError::SnapdDown),
        Ok(c) => Ok(parse_snap_list(&c.stdout)),
    }
}

/// Interroga lo store (`snap refresh --list`): da chiamare solo in un thread di lavoro.
pub fn get_refresh_list() -> Result<Vec<SnapUpdateInfo>, SnapError> {
    match run_snap(&["refresh", "--list"], REFRESH_LIST_TIMEOUT) {
        Err(RunError::NotFound) => Err(SnapError::NotInstalled),
        Err(RunError::Timeout) => Err(SnapError::StoreTimeout),
        Err(RunError::Failed) => Err(SnapError::CannotRun),
        Ok(c) if !c.ok && snapd_down(&c.stderr) => Err(SnapError::SnapdDown),
        Ok(c) if !c.ok => {
            let first = c.stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("snap").trim().to_string();
            Err(SnapError::StoreFailed(first))
        }
        Ok(c) => Ok(parse_refresh_list(&c.stdout)),
    }
}

fn pkexec_snap(args: &[&str], base_error: &str) -> Result<(), String> {
    let output = Command::new("pkexec")
        .arg("snap")
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| tf("Errore esecuzione pkexec: {}", &[&e]))?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr);
    if crate::util::is_privilege_cancelled(&detail) {
        return Err(admin_cancel_message().to_string());
    }
    let detail = detail.trim();
    Err(if detail.is_empty() { base_error.to_string() } else { format!("{base_error}: {detail}") })
}

/// Disinstalla un pacchetto Snap richiedendo i privilegi di amministratore.
pub fn remove_snap(package_name: &str) -> Result<(), String> {
    if !is_valid_snap_name(package_name) {
        return Err(t("Nome del pacchetto Snap non valido.").to_string());
    }
    pkexec_snap(&["remove", package_name], t("Rimozione terminata con errori: controlla l'output."))
}

/// Aggiorna un pacchetto Snap specifico o tutti se non viene specificato il nome.
pub fn refresh_snap(package_name: Option<&str>) -> Result<(), String> {
    match package_name {
        Some(pkg) if !is_valid_snap_name(pkg) => Err(t("Nome del pacchetto Snap non valido.").to_string()),
        Some(pkg) => pkg_refresh(&["refresh", pkg]),
        None => pkg_refresh(&["refresh"]),
    }
}

fn pkg_refresh(args: &[&str]) -> Result<(), String> {
    pkexec_snap(args, t("Operazione terminata con errori"))
}

/// Rilegge elenco e aggiornamenti a fine job (la UI non scandisce mai da sola).
fn reload(ch: &Chan) {
    ch.send(Msg::InstalledSnaps(get_installed_snaps()));
    ch.send(Msg::SnapUpdates(get_refresh_list()));
}

fn log_outcome(ch: &Chan, ok_msg: String, err_prefix: &str, res: Result<(), String>) {
    match res {
        Ok(()) => ch.send(Msg::Log(ok_msg)),
        Err(e) if e == admin_cancel_message() => ch.send(Msg::Log(format!("✘ {e}"))),
        Err(e) => ch.send(Msg::Log(format!("✘ {err_prefix}: {e}"))),
    }
}

fn update_one_job(name: String) -> Job {
    Box::new(move |ch: &Chan| {
        ch.send(Msg::Log(format!("▶ Aggiorno lo snap '{name}'...")));
        let res = refresh_snap(Some(&name));
        log_outcome(ch, format!("✔ Snap '{name}' aggiornato."), "Errore aggiornamento snap", res);
        reload(ch);
    })
}

fn update_all_job() -> Job {
    Box::new(|ch: &Chan| {
        ch.send(Msg::Log("▶ Aggiorno tutti i pacchetti Snap...".into()));
        log_outcome(ch, "✔ Aggiornamento Snap completato.".into(), "Errore aggiornamento Snap", refresh_snap(None));
        reload(ch);
    })
}

fn remove_job(name: String) -> Job {
    Box::new(move |ch: &Chan| {
        ch.send(Msg::Log(format!("▶ Rimuovo lo snap '{name}'...")));
        let res = remove_snap(&name);
        log_outcome(ch, format!("✔ Snap '{name}' rimosso con successo."), "Errore rimozione snap", res);
        reload(ch);
    })
}

/// Azione richiesta da una riga o dalla barra degli strumenti.
enum Action {
    UpdateOne(String),
    Remove(String),
    UpdateAll,
    Reload,
    CheckUpdates,
}

impl App {
    /// Applica l'elenco riletto conservando i flag di aggiornamento già noti.
    pub(crate) fn apply_installed_snaps(&mut self, result: Result<Vec<SnapApp>, SnapError>) {
        self.installed_snaps = Some(match result {
            Ok(mut new) => {
                if let Some(Ok(old)) = &self.installed_snaps {
                    carry_over(old, &mut new);
                }
                Ok(new)
            }
            Err(e) => Err(e),
        });
    }

    /// Applica l'esito di `snap refresh --list`; in caso di errore nessun
    /// pacchetto resta evidenziato come aggiornabile (lo stato non è noto).
    pub(crate) fn apply_snap_updates(&mut self, result: Result<Vec<SnapUpdateInfo>, SnapError>) {
        let names = result.as_ref().map(|v| v.as_slice()).unwrap_or(&[]);
        if let Some(Ok(apps)) = &mut self.installed_snaps {
            mark_updates(apps, names);
        }
        self.snap_check = match result {
            Ok(_) => SnapCheck::Done,
            Err(e) => SnapCheck::Failed(e),
        };
    }

    fn start_snap_check(&mut self, ctx: &egui::Context) {
        self.snap_check = SnapCheck::Running;
        self.bg(ctx, |ch| ch.send(Msg::SnapUpdates(get_refresh_list())));
    }

    pub(crate) fn ui_snaps(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui::title(ui, t("Pacchetti Snap"));
        ui::hint(
            ui,
            t("Gestisci i pacchetti Snap installati sul sistema. Puoi aggiornarli o rimuoverli singolarmente."),
        );
        // Quando nulla è in coda né in esecuzione, nessuna riga può essere "in attesa".
        if !self.busy && self.job_queue.is_empty() {
            self.snap_pending.clear();
        }
        // Controllo automatico una sola volta (e solo se snap funziona).
        let has_list = matches!(&self.installed_snaps, Some(Ok(a)) if !a.is_empty());
        if has_list && self.snap_check == SnapCheck::Idle {
            self.start_snap_check(ctx);
        }

        let mut action: Option<Action> = None;
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(self.action_enabled(), egui::Button::new(t("Aggiorna tutti gli Snap"))).clicked() {
                action = Some(Action::UpdateAll);
            }
            let can_check = has_list && self.snap_check != SnapCheck::Running;
            if ui.add_enabled(can_check, egui::Button::new(t("Cerca aggiornamenti"))).clicked() {
                action = Some(Action::CheckUpdates);
            }
            if ui.add_enabled(self.action_enabled(), egui::Button::new(t("🔄 Ricarica elenco"))).clicked() {
                action = Some(Action::Reload);
            }
            if self.busy || self.snap_check == SnapCheck::Running {
                ui.spinner();
            }
        });

        let updatable = match &self.installed_snaps {
            Some(Ok(apps)) => apps.iter().filter(|a| a.update_available).count(),
            _ => 0,
        };
        match &self.snap_check {
            SnapCheck::Running => {
                ui.label(egui::RichText::new(t("Controllo aggiornamenti Snap in corso...")).color(ui::text_dim()));
            }
            SnapCheck::Done if updatable > 0 => {
                ui.colored_label(
                    ui::semantic_text(ui::WARN),
                    tf("Aggiornamenti Snap disponibili: {}", &[&updatable]),
                );
                ui.checkbox(&mut self.snap_only_updatable, t("Solo aggiornabili"));
            }
            SnapCheck::Done => {
                ui.label(egui::RichText::new(t("Tutti gli Snap sono aggiornati.")).color(ui::text_dim()));
            }
            SnapCheck::Failed(e) => {
                ui.colored_label(ui::semantic_text(ui::WARN), e.render().as_str());
            }
            SnapCheck::Idle => {}
        }

        ui.add_space(5.0);
        let only_updatable = self.snap_only_updatable && updatable > 0;
        let snaps = self.installed_snaps.clone();
        let busy_row = |pending: &std::collections::HashSet<String>, n: &str| pending.contains(n);
        ui::card(ui, |ui| match snaps {
            None => {
                ui.label(t("Caricamento dell'elenco Snap..."));
            }
            Some(Ok(apps)) if apps.is_empty() => {
                ui.label(t("Nessun pacchetto Snap installato."));
            }
            Some(Ok(apps)) => {
                for app in apps.iter().filter(|a| !only_updatable || a.update_available) {
                    let pending = busy_row(&self.snap_pending, &app.name);
                    let enabled = self.action_enabled() && !pending;
                    ui.horizontal(|ui| {
                        let title = match app.update_version.as_deref() {
                            Some(new_version) => format!("{} (v{} -> v{})", app.name, app.version, new_version),
                            None => format!("{} (v{})", app.name, app.version),
                        };
                        let title = ui.label(egui::RichText::new(title).strong().size(15.0));
                        if let Some(new_rev) = app.update_revision.as_deref() {
                            let _ = title.on_hover_text(tf("Revisione: {} -> {}", &[&app.revision, &new_rev]));
                        }
                        ui.label(egui::RichText::new(format!("[{}]", app.publisher)).color(ui::text_dim()));
                        if let Some(size) = app.update_size.as_deref() {
                            ui.label(egui::RichText::new(size).color(ui::text_dim()));
                        }
                        if app.update_available {
                            ui.label(egui::RichText::new(t("Aggiornabile")).strong().color(ui::semantic_text(ui::WARN)));
                        }
                        if app.held {
                            ui.label(egui::RichText::new(t("Bloccato (hold)")).color(ui::text_dim()))
                                .on_hover_text(t(
                                    "Aggiornamenti automatici sospesi (hold): l'aggiornamento manuale resta possibile.",
                                ));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let remove = egui::Button::new(egui::RichText::new(t("Rimuovi")).color(ui::semantic_text(ui::BAD)));
                            if ui
                                .add_enabled(enabled, remove)
                                .on_disabled_hover_text(t("Operazione in coda o in esecuzione per questo pacchetto."))
                                .clicked()
                            {
                                action = Some(Action::Remove(app.name.clone()));
                            }
                            if ui
                                .add_enabled(enabled, egui::Button::new(t("Aggiorna")))
                                .on_disabled_hover_text(t("Operazione in coda o in esecuzione per questo pacchetto."))
                                .clicked()
                            {
                                action = Some(Action::UpdateOne(app.name.clone()));
                            }
                        });
                    });
                    ui.add_space(3.0);
                }
                if only_updatable && !apps.iter().any(|a| a.update_available) {
                    ui.label(t("Tutti gli Snap sono aggiornati."));
                }
            }
            Some(Err(e)) => {
                ui.colored_label(ui::semantic_text(ui::BAD), e.render());
                ui.label(t("Assicurati che snapd sia installato e attivo sul sistema."));
            }
        });

        match action {
            Some(Action::UpdateAll) => self.spawn(ctx, update_all_job()),
            Some(Action::Reload) => self.spawn(ctx, reload),
            Some(Action::CheckUpdates) => self.start_snap_check(ctx),
            Some(Action::UpdateOne(name)) => {
                self.snap_pending.insert(name.clone());
                self.spawn(ctx, update_one_job(name));
            }
            Some(Action::Remove(name)) => {
                self.snap_pending.insert(name.clone());
                self.spawn(ctx, remove_job(name));
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "Name    Version   Rev   Tracking       Publisher   Notes\n\
core22  20240111  1033  latest/stable  canonical** base,held\n\
firefox 121.0     3626  latest/stable  mozilla**   -\n\
broken  1.0\n";

    #[test]
    fn snap_list_usa_publisher_e_non_tracking_e_riconosce_hold() {
        let apps = parse_snap_list(LIST);
        assert_eq!(apps.len(), 2, "riga incompleta e intestazione ignorate");
        assert_eq!(apps[0].publisher, "canonical**");
        assert_eq!(apps[1].publisher, "mozilla**");
        assert!(apps[0].held && !apps[1].held);
        assert!(apps.iter().all(|a| !a.update_available));
    }

    #[test]
    fn refresh_list_vuoto_o_con_intestazione() {
        assert!(parse_refresh_list("").is_empty());
        let out = "Name  Version  Rev  Size  Publisher  Notes\n\
firefox 122.0 3700 250MB mozilla** -\n\
core22 20240201 1044 - canonical** base\n\
broken 1.0\n";
        assert_eq!(
            parse_refresh_list(out),
            vec![
                SnapUpdateInfo {
                    name: "firefox".into(),
                    version: "122.0".into(),
                    revision: "3700".into(),
                    size: "250MB".into(),
                },
                SnapUpdateInfo {
                    name: "core22".into(),
                    version: "20240201".into(),
                    revision: "1044".into(),
                    size: String::new(),
                },
            ]
        );
    }

    #[test]
    fn nomi_snap_validi_e_non_validi() {
        assert!(is_valid_snap_name("core22") && is_valid_snap_name("my-app"));
        for bad in ["", "-rf", "Foo", "a b", "a;b", "../x"] {
            assert!(!is_valid_snap_name(bad), "{bad:?}");
        }
        assert!(refresh_snap(Some("--all")).is_err());
        assert!(remove_snap("-x").is_err());
    }

    #[test]
    fn flag_di_aggiornamento_segnati_e_conservati() {
        let mut apps = parse_snap_list(LIST);
        let updates = parse_refresh_list(
            "Name  Version  Rev  Size  Publisher  Notes\nfirefox 122.0 3700 250MB mozilla** -\n",
        );
        mark_updates(&mut apps, &updates);
        assert!(!apps[0].update_available && apps[1].update_available);
        assert_eq!(apps[1].update_version.as_deref(), Some("122.0"));
        assert_eq!(apps[1].update_revision.as_deref(), Some("3700"));
        assert_eq!(apps[1].update_size.as_deref(), Some("250MB"));

        let mut fresh = parse_snap_list(LIST);
        carry_over(&apps, &mut fresh);
        assert!(fresh[1].update_available);
        assert_eq!(fresh[1].update_version.as_deref(), Some("122.0"));
        assert_eq!(fresh[1].update_revision.as_deref(), Some("3700"));
        assert_eq!(fresh[1].update_size.as_deref(), Some("250MB"));

        mark_updates(&mut fresh, &[]);
        assert!(fresh.iter().all(|a| {
            !a.update_available && a.update_version.is_none() && a.update_revision.is_none() && a.update_size.is_none()
        }));
    }

    #[test]
    fn snapd_spento_riconosciuto_dallo_stderr() {
        assert!(snapd_down("error: cannot communicate with server: Get ... connect: no such file"));
        assert!(!snapd_down("error: unable to contact snap store"));
    }
}
