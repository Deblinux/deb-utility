use crate::i18n::{t, tf};
use crate::{ui, App};
use eframe::egui;

const TOKENS: &[&[&[&str]]] = &[
    &[&["out of memory"], &["oom-killer"], &["oom_reaper"]],
    &[&["no space left on device"], &["disk full"], &["not enough free space"]],
    &[&["i/o error"], &["ext4-fs error"], &["blk_update_request"], &["buffer i/o error"], &["medium error"], &["failed command"]],
    &[&["failed to start"], &["entered failed state"], &["failed with result"]],
    &[&["segfault"], &["general protection fault"], &["core dumped"]],
    &[&["direct firmware load"], &["failed to load firmware"], &["firmware: failed"], &["missing firmware"], &["firmware", "not found"]],
    &[&["network is unreachable"], &["temporary failure in name resolution"], &["dhcp", "timeout"], &["carrier lost"]],
    &[&["temperature above threshold"], &["cpu clock throttled"], &["thermal", "critical"], &["overheat"]],
    &[&["authentication failure"], &["failed password"], &["pam_unix", "failure"]],
    &[&["unable to enumerate usb device"], &["device descriptor read"], &["usb", "error -71"]],
    &[&["acpi", "error"]],
    &[&["bluetooth", "fail"], &["bluetooth", "error"], &["hci", "timeout"]],
    &[&["pipewire", "fail"], &["pulseaudio", "fail"], &["pipewire", "error"], &["wireplumber", "fail"]],
    &[&["dpkg", "error"], &["dpkg", "interrupted"], &["unmet dependencies"], &["broken", "packages"]],
    &[&["gpu hang"], &["gpu fault"], &["amdgpu", "error"], &["nouveau", "error"], &["drm", "error"]],
];

// SOLUTIONS-BEGIN
const TEXTS: &[(&str, &str)] = &[
    (
        "Memoria RAM esaurita: il sistema ha chiuso dei programmi",
        "Chiudi i programmi che non usi e controlla i «Processi» più pesanti. Attiva la zRAM in «Ottimizza RAM» per avere più margine. Se succede spesso, il computer ha poca RAM per l'uso che ne fai.",
    ),
    (
        "Disco pieno",
        "Libera spazio con «Pulizia» (anche «Pulizia avanzata») ed elimina i file grandi da «Disco» → «File grandi».",
    ),
    (
        "Errori di lettura o scrittura del disco: il disco potrebbe essere in avaria",
        "Fai subito un backup dei dati importanti, poi controlla la salute del disco in «Disco» → «Analisi disco» → «Stato e attributi». Se il disco risulta danneggiato, valuta di sostituirlo.",
    ),
    (
        "Un servizio non si è avviato",
        "Apri «Pulizia» → «Servizi di sistema», controlla lo stato del servizio e riavvialo. Sui sistemi con systemd puoi anche usare il «Fixer» e premere «Correggi» su «Servizi systemd».",
    ),
    (
        "Un programma si è chiuso in modo anomalo (crash)",
        "Riavvia il programma. Se succede ancora, aggiornalo dalla scheda «Aggiornamenti» oppure reinstallalo da «App installate».",
    ),
    (
        "Manca un firmware per una periferica (Wi-Fi, scheda video, audio...)",
        "Apri «Repository e driver», premi «Rileva hardware e driver» e installa i firmware consigliati. Poi riavvia il computer.",
    ),
    (
        "Problemi con la connessione di rete",
        "Apri la scheda «Rete»: premi «Test diagnostico» e, se una spia è rossa, «Ripristina rete e Wi-Fi». Controlla anche il cavo o il segnale Wi-Fi.",
    ),
    (
        "Il processore si surriscalda",
        "Pulisci dalla polvere le prese d'aria e le ventole. In «Temperature» attiva la «Modalità di raffreddamento» finché il problema non si risolve.",
    ),
    (
        "Tentativi di accesso con password errata",
        "Se non sei stato tu, cambia la password e attiva il firewall in «Sicurezza e firewall». Se sei stato tu, puoi ignorare il messaggio.",
    ),
    (
        "Un dispositivo USB non viene riconosciuto",
        "Prova un'altra porta USB o un altro cavo e collega il dispositivo direttamente al computer, senza hub.",
    ),
    (
        "Avviso ACPI del BIOS (informativo, non critico)",
        "Di solito è innocuo e si può ignorare se il computer funziona bene. Un aggiornamento del BIOS del produttore può eliminarlo.",
    ),
    (
        "Problema con il Bluetooth",
        "In «Pulizia» → «Servizi di sistema» controlla il servizio bluetooth e avvialo; in «Repository e driver» installa i firmware consigliati.",
    ),
    (
        "Problema con l'audio",
        "In «Kernel, Grub e Recovery» → «Recovery» premi «Riavvia audio». Se non basta, riavvia il computer.",
    ),
    (
        "Problemi con i pacchetti installati",
        "Apri il «Fixer» e premi «Correggi tutto», oppure «Correggi dipendenze rotte» e «Riconfigura pacchetti».",
    ),
    (
        "Errori della scheda video",
        "Installa i driver adatti in «Repository e driver» → «Driver manager» e aggiorna il sistema da «Aggiornamenti». Se il problema resta, prova ad avviare con un kernel diverso.",
    ),
];
// SOLUTIONS-END

const _: () = assert!(TOKENS.len() == TEXTS.len());

/// Parole che indicano un errore nella riga di log: i nomi dei servizi vengono
/// cercati solo nelle righe che descrivono davvero un guasto.
const LOG_ERROR_MARKERS: &[&str] = &[
    "fail",
    "error",
    "fatal",
    "critical",
    "unable",
    "could not",
    "cannot",
    "timed out",
    "timeout",
    "refused",
    "exited with",
    "not found",
    "denied",
    "segfault",
    "main process exited",
    "exception",
];

/// Servizi di sistema riconoscibili nei log, con i nomi alternativi usati
/// talvolta dai messaggi (nome dell'unità, del demone o del programma).
const KNOWN_SERVICES: &[(&str, &[&str])] = &[
    ("saned", &["saned"]),
    ("cups", &["cups", "cups-browsed"]),
    ("bluetooth", &["bluetooth", "bluetoothd"]),
    (
        "NetworkManager",
        &["networkmanager", "network-manager", "network manager"],
    ),
    ("ssh", &["ssh", "sshd", "openssh"]),
    ("avahi-daemon", &["avahi-daemon", "avahi"]),
    ("cron", &["cron", "crond"]),
    ("smbd", &["smbd", "samba"]),
    ("docker", &["docker"]),
    ("ufw", &["ufw"]),
    ("networking", &["networking"]),
    ("apache2", &["apache2", "httpd"]),
    ("nginx", &["nginx"]),
    ("postfix", &["postfix"]),
    ("rpcbind", &["rpcbind"]),
];

/// Servizio di sistema individuato in una riga di errore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedService {
    /// Nome da passare a `systemctl` oppure a `service`.
    pub name: String,
}

fn line_has_error(line: &str) -> bool {
    LOG_ERROR_MARKERS.iter().any(|marker| line.contains(marker))
}

/// `true` se nei log compare un guasto legato a `org.freedesktop.systemd1`.
/// Su MX Linux/SysVinit è un avviso atteso: non va trattato come riparabile.
pub fn has_systemd1_failure(out: &str) -> bool {
    out.lines()
        .map(|line| line.to_lowercase())
        .any(|line| line.contains("org.freedesktop.systemd1") && line_has_error(&line))
}

/// Estrae i nomi delle unità `.service` citate in una riga (già minuscola).
fn service_units(line: &str) -> Vec<String> {
    let mut units = Vec::new();
    let mut from = 0usize;
    while let Some(rel) = line[from..].find(".service") {
        let end = from + rel;
        let mut start = end;
        while start > 0 {
            let byte = line.as_bytes()[start - 1];
            let ch = byte as char;
            if ch.is_ascii_alphanumeric() || matches!(ch, '@' | '_' | '-' | '.') {
                start -= 1;
            } else {
                break;
            }
        }
        let name = line[start..end].trim_matches('.');
        if !name.is_empty() {
            units.push(name.to_string());
        }
        from = end + ".service".len();
    }
    units
}

fn canonical_service_name(name: &str) -> String {
    let trimmed = name.trim_matches(|c: char| {
        matches!(c, '\'' | '"' | ':' | '[' | ']' | '.' | ',' | ';')
    });
    for (canonical, aliases) in KNOWN_SERVICES {
        if canonical.eq_ignore_ascii_case(trimmed)
            || aliases.iter().any(|alias| alias.eq_ignore_ascii_case(trimmed))
        {
            return (*canonical).to_string();
        }
    }
    trimmed.to_string()
}

/// Un nome è gestibile se non punta a systemd stesso o a unità sintetiche
/// generate da D-Bus, che non hanno senso con `service <nome> restart`.
fn manageable_service_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '_' | '-'))
        && !lower.contains("systemd")
        && !lower.starts_with("dbus-org.")
}

fn push_detected(found: &mut Vec<DetectedService>, name: &str) {
    let name = canonical_service_name(name);
    if !manageable_service_name(&name) {
        return;
    }
    if !found.iter().any(|service| service.name.eq_ignore_ascii_case(&name)) {
        found.push(DetectedService { name });
    }
}

/// Riconosce i servizi di sistema citati negli errori dei log, nell'ordine in
/// cui compaiono. È una funzione pura: la UI la usa per mostrare i pulsanti
/// di riavvio rapido adatti al backend disponibile (`systemctl` o `service`).
pub fn detect_services(out: &str) -> Vec<DetectedService> {
    let mut found = Vec::new();
    for raw in out.lines() {
        let line = raw.to_lowercase();
        if !line_has_error(&line) {
            continue;
        }
        for (canonical, aliases) in KNOWN_SERVICES {
            if aliases.iter().any(|alias| line.contains(alias)) {
                push_detected(&mut found, canonical);
            }
        }
        for unit in service_units(&line) {
            push_detected(&mut found, &unit);
        }
    }
    found
}

fn matching(
    out: &str,
    skip_systemd_service: bool,
) -> Vec<&'static (&'static str, &'static str)> {
    let lines: Vec<String> = out.lines().map(|l| l.to_lowercase()).collect();
    let mut hits = Vec::new();
    for (i, alts) in TOKENS.iter().enumerate() {
        if skip_systemd_service && TEXTS[i].0.starts_with("Un servizio non si è avviato") {
            continue;
        }
        let hit = lines.iter().any(|l| alts.iter().any(|toks| toks.iter().all(|tok| l.contains(*tok))));
        if hit {
            hits.push(&TEXTS[i]);
        }
    }
    hits
}

pub struct CrashFixOption {
    pub problem_title: &'static str,
    pub explanation: &'static str,
    pub fix_label: &'static str,
    pub fix_script: &'static str,
    pub needs_root: bool,
}

pub fn get_active_fixes(out: &str) -> Vec<CrashFixOption> {
    let lines: Vec<String> = out.lines().map(|l| l.to_lowercase()).collect();
    let mut fixes = Vec::new();

    if lines.iter().any(|l| l.contains("out of memory") || l.contains("oom-killer")) {
        fixes.push(CrashFixOption {
            problem_title: t("Memoria RAM esaurita: il sistema ha chiuso dei programmi"),
            explanation: t("Il kernel ha attivato l'OOM Killer. Ottimizziamo la swappiness e liberiamo la cache."),
            fix_label: t("Ottimizza RAM e Swappiness"),
            fix_script: r#"set -e
sync
# Rilascia solo la page cache: non rimuove voci dentry/inode in uso.
echo 1 > /proc/sys/vm/drop_caches 2>/dev/null || true
sysctl -w vm.swappiness=20
printf '%s\n' 'vm.swappiness=20' > /etc/sysctl.d/99-debutility-oom.conf
echo '✔ Memoria ottimizzata'"#,
            needs_root: true,
        });
    }

    if crate::systemd::has_systemd()
        && lines.iter().any(|l| l.contains("failed to start") || l.contains("entered failed state"))
    {
        fixes.push(CrashFixOption {
            problem_title: t("Un servizio di sistema non si è avviato"),
            explanation: t("Uno o più servizi systemd sono in errore. Possiamo azzerare lo stato di errore."),
            fix_label: t("Resetta servizi systemd falliti"),
            fix_script: "systemctl reset-failed && echo '✔ Stato servizi falliti resettato'",
            needs_root: true,
        });
    }

    if lines.iter().any(|l| l.contains("failed to load firmware") || l.contains("firmware: failed")) {
        fixes.push(CrashFixOption {
            problem_title: t("Manca un firmware per una periferica"),
            explanation: t("Il kernel non trova i binari di alcune periferiche. Aggiorniamo i pacchetti firmware."),
            fix_label: t("Installa/aggiorna pacchetti firmware"),
            fix_script: "apt-get update && apt-get install -y firmware-linux firmware-misc-nonfree && echo '✔ Firmware aggiornati'",
            needs_root: true,
        });
    }

    if lines.iter().any(|l| l.contains("dpkg") && (l.contains("error") || l.contains("interrupted"))) {
        fixes.push(CrashFixOption {
            problem_title: t("Problemi con i pacchetti installati (DPKG/APT bloccato)"),
            explanation: t("Il gestore pacchetti è rimasto bloccato da un'installazione interrotta."),
            fix_label: t("Sblocca e ripara database pacchetti"),
            fix_script: r#"set -e
if command -v fuser >/dev/null 2>&1; then
    if fuser /var/lib/dpkg/lock-frontend /var/lib/dpkg/lock /var/lib/apt/lists/lock /var/cache/apt/archives/lock >/dev/null 2>&1; then
        echo 'apt/dpkg è in esecuzione: attendi che finisca prima di riparare.'
        exit 1
    fi
elif command -v pgrep >/dev/null 2>&1 && pgrep -x 'apt|apt-get|dpkg' >/dev/null 2>&1; then
    echo 'apt/dpkg è in esecuzione: attendi che finisca prima di riparare.'
    exit 1
fi
# I lock non vanno cancellati: verrebbero riaperti da apt/dpkg e si rischia
# di interferire con un'installazione ancora in corso.
dpkg --configure -a
apt-get -f install -y
echo '✔ DPKG riparato'"#,
            needs_root: true,
        });
    }

    fixes
}

impl App {
    pub(crate) fn solutions_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, key: &'static str, report_ok: bool) {
        let Some(out) = self.out.get(key) else { return };
        let has_errors = out.lines().any(|l| {
            let l = l.trim();
            !l.is_empty() && !l.starts_with("-- ") && !l.starts_with("Hint:") && !l.starts_with("Notice:")
        });
        if !has_errors {
            if report_ok && !out.trim().is_empty() {
                ui.add_space(3.0);
                ui::card(ui, |ui| {
                    ui.label(
                        egui::RichText::new(t("Nessun errore trovato: il sistema non ha registrato errori in questo avvio."))
                            .size(17.0)
                            .color(ui::semantic_text(ui::GOOD)),
                    );
                });
            }
            return;
        }
        let systemd_notice = !crate::systemd::has_systemd() && has_systemd1_failure(out);
        let hits = matching(out, systemd_notice);
        let active_fixes = get_active_fixes(out);
        let detected_services = detect_services(out);

        if hits.is_empty()
            && active_fixes.is_empty()
            && detected_services.is_empty()
            && !systemd_notice
            && !report_ok
        {
            return;
        }

        ui.add_space(3.0);

        // Avvisi attesi su sistemi senza systemd: nessuna riparazione proposta.
        if systemd_notice {
            ui::card_tinted(ui, ui::ACCENT, |ui| {
                ui.label(
                    egui::RichText::new(t("Nota informativa"))
                        .strong()
                        .size(18.0)
                        .color(ui::semantic_text(ui::ACCENT)),
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(t(
                            "Nota informativa: nei log compare un errore di org.freedesktop.systemd1. Su sistemi senza systemd (SysVinit, MX Linux) è un avviso atteso e non richiede riparazioni.",
                        ))
                        .size(16.0),
                    )
                    .wrap(),
                );
            });
            ui.add_space(3.0);
        }

        // Sezione Pulsanti di Correzione Automatica
        if !active_fixes.is_empty() {
            ui::card(ui, |ui| {
                ui.label(egui::RichText::new(t("Assistente Correzione Crash & Errori")).strong().size(19.0).color(ui::semantic_text(ui::WARN)));
                ui.label(t("In base agli errori riscontrati nei log, DebUtility può applicare le seguenti correzioni automatiche:"));

                for fix in active_fixes {
                    ui.add_space(3.0);
                    ui.label(egui::RichText::new(format!("• {}", t(fix.problem_title))).strong().size(16.0));
                    ui.label(t(fix.explanation));
                    ui.add_space(2.0);

                    self.run_btn(
                        ui,
                        ctx,
                        t(fix.fix_label),
                        key,
                        fix.fix_script,
                        fix.needs_root,
                        Some(t("Vuoi applicare questa correzione automatica al sistema?")),
                    );
                }
            });
            ui.add_space(3.0);
        }

        // Sezione Soluzioni Testuali Consigliate. Il riquadro ha uno
        // scorrimento interno e manda a capo i testi: su finestre compatte
        // l'ultimo suggerimento resta raggiungibile.
        ui::card(ui, |ui| {
            ui.label(egui::RichText::new(t("Possibili soluzioni")).strong().size(19.0));
            if hits.is_empty() && detected_services.is_empty() {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(t("Non ho una soluzione specifica per questi errori. Molti messaggi sono innocui se il computer funziona bene; se noti problemi, copia la riga dell'errore e cercala online."))
                            .size(16.0),
                    )
                    .wrap(),
                );
                return;
            }
            if !hits.is_empty() {
                ui.label(egui::RichText::new(t("In base agli errori trovati ecco cosa puoi provare:")).color(ui::text_dim()));
            }
            let max_height = if ui::compact_pages() { 250.0 } else { 360.0 };
            egui::ScrollArea::vertical()
                .id_salt("solutions_possible_scroll")
                .max_height(max_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (problem, fix) in hits {
                        ui.add_space(3.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!("• {}", t(problem)))
                                    .strong()
                                    .size(17.0)
                                    .color(ui::semantic_text(ui::WARN)),
                            )
                            .wrap(),
                        );
                        ui.add(
                            egui::Label::new(egui::RichText::new(t(fix)).size(16.0))
                                .wrap(),
                        );
                    }
                    if !detected_services.is_empty() {
                        ui.add_space(7.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(t("Servizi di sistema coinvolti negli errori:"))
                                    .strong()
                                    .size(17.0)
                                    .color(ui::semantic_text(ui::WARN)),
                            )
                            .wrap(),
                        );
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(t("Puoi riavviare un servizio con un clic: DebUtility usa systemctl oppure service in base al sistema."))
                                    .size(16.0),
                            )
                            .wrap(),
                        );
                        for service in &detected_services {
                            let script = crate::systemd::service_action_verify_script(&service.name, "restart");
                            let label = tf("Riavvia servizio {}", &[&service.name]);
                            let confirm = tf(
                                "Riavviare il servizio {}? Verrà usato systemctl oppure service in base al sistema.",
                                &[&service.name],
                            );
                            ui.add_space(2.0);
                            self.run_btn(ui, ctx, &label, key, &script, true, Some(&confirm));
                        }
                    }
                });
        });
    }
}

pub fn fix_missing_gpg_keys_script() -> String {
    r#"
    echo "▶ Analizzo i repository alla ricerca di chiavi GPG mancanti (NO_PUBKEY)..."
    MISSING_KEYS=$(apt update 2>&1 | grep -o 'NO_PUBKEY [A-F0-9]*' | awk '{print $2}' | sort -u)

    if [ -z "$MISSING_KEYS" ]; then
        echo "✔ Nessuna chiave GPG mancante rilevata nell'ultimo aggiornamento."
    else
        for key in $MISSING_KEYS; do
            echo "🔑 Chiave mancante trovata: $key. Recupero in corso..."
            gpg --no-default-keyring --keyring /etc/apt/trusted.gpg.d/debutility-fixed.gpg --keyserver keyserver.ubuntu.com --recv-keys "$key"
        done
        echo "▶ Aggiornamento indici APT con le nuove chiavi..."
        apt update
        echo "✔ Tutte le chiavi GPG sono state ripristinate con successo!"
    fi
    "#.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service_names(out: &str) -> Vec<String> {
        detect_services(out)
            .into_iter()
            .map(|service| service.name)
            .collect()
    }

    #[test]
    fn riconosce_i_servizi_citati_negli_errori() {
        let log = "\
saned[101]: saned.service: Failed with result 'exit-code'.
cupsd[102]: cups: error opening printer.
bluetoothd[103]: bluetooth: failed to start adapter.
NetworkManager[104]: <error> device not ready.
sshd[105]: error: Unable to negotiate with client.
";
        assert_eq!(
            service_names(log),
            vec!["saned", "cups", "bluetooth", "NetworkManager", "ssh"]
        );
    }

    #[test]
    fn riconosce_il_nome_dall_unita_service() {
        let log = "systemd[1]: ssh.service: Main process exited, code=exited, status=255/EXCEPTION";
        assert_eq!(service_names(log), vec!["ssh"]);
    }

    #[test]
    fn ignora_servizi_citati_senza_un_errore() {
        assert!(detect_services("cups.service: started successfully").is_empty());
        assert!(detect_services("bluetooth is available").is_empty());
    }

    #[test]
    fn avviso_systemd1_riconosciuto_e_non_diventa_un_servizio() {
        let log = "dbus-daemon[1]: [system] Activation via systemd failed for unit 'dbus-org.freedesktop.systemd1.service': Unit not found.";
        assert!(has_systemd1_failure(log));
        assert!(
            detect_services(log).is_empty(),
            "unità sintetiche di systemd non devono offrire un riavvio: {:?}",
            detect_services(log)
        );
        assert!(!has_systemd1_failure("systemd1 is running normally"));
    }

    #[test]
    fn nota_systemd1_non_mostra_il_suggerimento_generico() {
        let log = "systemd[1]: org.freedesktop.systemd1 failed to start: Unit not found.";
        let hits = matching(log, true);
        assert!(hits
            .iter()
            .all(|(title, _)| !title.starts_with("Un servizio non si è avviato")));
        assert!(matching(log, false)
            .iter()
            .any(|(title, _)| title.starts_with("Un servizio non si è avviato")));
    }
}
