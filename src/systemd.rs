//! Rilevamento di systemd e fallback per le derivate Debian che usano SysVinit
//! o OpenRC (MX Linux, antiX, Devuan). Il solo fatto che `systemctl` sia
//! installato non basta: systemd è attivo quando esiste `/run/systemd/system`.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Cerca un comando eseguibile nel `PATH` senza passare da una shell.
pub fn command_exists(command: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;

    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| {
        let candidate = dir.join(command);
        candidate
            .metadata()
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    })
}

/// Rilevamento puro, usato anche dai test con una cartella temporanea.
pub fn systemd_is_active(run_systemd: &Path, systemctl_available: bool) -> bool {
    systemctl_available && run_systemd.is_dir()
}

/// `true` solo se systemd è il gestore attivo e `systemctl` è disponibile.
pub fn has_systemd() -> bool {
    systemd_is_active(Path::new("/run/systemd/system"), command_exists("systemctl"))
}

/// `journalctl` è utile solo insieme a systemd; senza di esso si legge syslog.
pub fn has_journalctl() -> bool {
    has_systemd() && command_exists("journalctl")
}

/// `timedatectl` fa parte di systemd: senza di esso lo stato NTP non è leggibile.
pub fn has_timedatectl() -> bool {
    has_systemd() && command_exists("timedatectl")
}

/// File di log classici provati, in ordine, quando `journalctl` non è disponibile.
pub const SYSTEM_LOG_FILES: [&str; 4] = [
    "/var/log/syslog",
    "/var/log/messages",
    "/var/log/kern.log",
    "/var/log/daemon.log",
];

/// Sorgente effettiva dei messaggi di sistema usata dalle schermate di log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogSource {
    Journal,
    File(PathBuf),
    Dmesg,
    None,
}

/// Primo file esistente tra i candidati; funzione pura per i test.
fn first_existing_file(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|path| path.is_file()).cloned()
}

/// `true` se il file esiste ed è apribile in lettura dall'utente corrente.
fn is_readable_file(path: &Path) -> bool {
    path.is_file() && std::fs::File::open(path).is_ok()
}

/// Primo file esistente e leggibile tra i candidati; funzione pura per i test.
fn first_readable_file(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|path| is_readable_file(path)).cloned()
}

/// Candidati in ordine di preferenza, come percorsi posseduti dal chiamante.
pub fn system_log_candidates() -> Vec<PathBuf> {
    SYSTEM_LOG_FILES.iter().map(PathBuf::from).collect()
}

/// Primo log classico leggibile; `None` se nessun candidato è utilizzabile.
pub fn system_log_path() -> Option<PathBuf> {
    first_readable_file(&system_log_candidates())
}

/// Variante usata quando i comandi girano con privilegi di amministratore:
/// in quel caso basta che il file esista, perché root può leggerlo.
pub fn system_log_path_for(privileged: bool) -> Option<PathBuf> {
    let candidates = system_log_candidates();
    if privileged {
        first_existing_file(&candidates)
    } else {
        first_readable_file(&candidates)
    }
}

/// `dmesg` è l'ultimo fallback quando non c'è alcun file di log leggibile.
pub fn has_dmesg() -> bool {
    command_exists("dmesg")
}

/// Scelta pura della sorgente: journal → file → dmesg → nessun log.
pub fn log_source_with(
    journalctl: bool,
    log_file: Option<PathBuf>,
    dmesg: bool,
) -> LogSource {
    if journalctl {
        LogSource::Journal
    } else if let Some(path) = log_file {
        LogSource::File(path)
    } else if dmesg {
        LogSource::Dmesg
    } else {
        LogSource::None
    }
}

/// Sorgente disponibile sul sistema corrente.
pub fn system_log_source(privileged: bool) -> LogSource {
    if has_journalctl() {
        return LogSource::Journal;
    }
    log_source_with(false, system_log_path_for(privileged), has_dmesg())
}

/// Etichetta della sezione degli errori adatta alla sorgente attiva: mantiene
/// il riferimento al journal solo quando `journalctl` è davvero in uso.
pub fn log_errors_heading(source: &LogSource) -> &'static str {
    match source {
        LogSource::Journal => "Errori di sistema (journal)",
        LogSource::File(_) | LogSource::Dmesg | LogSource::None => {
            "Errori di sistema (log di sistema)"
        }
    }
}

/// Titolo del riquadro con l'output degli errori, coerente con la sorgente.
pub fn log_errors_title(source: &LogSource) -> &'static str {
    match source {
        LogSource::Journal => "Errori del journal:",
        LogSource::File(_) | LogSource::Dmesg | LogSource::None => "Errori dei log di sistema:",
    }
}

/// Descrizione introduttiva della schermata log, senza citare `journalctl`
/// quando il sistema usa il fallback sui log classici o su `dmesg`.
pub fn log_section_intro(source: &LogSource) -> &'static str {
    match source {
        LogSource::Journal => {
            "Mostra gli ultimi eventi e messaggi di sistema registrati da journalctl. Utile per diagnosticare eventuali problemi."
        }
        LogSource::File(_) | LogSource::Dmesg | LogSource::None => {
            "Mostra gli ultimi eventi e messaggi di sistema registrati nei log di sistema. Utile per diagnosticare eventuali problemi."
        }
    }
}

/// Comando per avviare/fermare/riavviare un servizio sul backend corrente.
pub fn service_action_script(name: &str, action: &str) -> String {
    service_action_script_with(has_systemd(), name, action)
}

pub fn service_action_script_with(systemd: bool, name: &str, action: &str) -> String {
    let quoted = crate::util::shq(name);
    if systemd {
        format!("systemctl {action} {quoted}")
    } else {
        format!("service {quoted} {action}")
    }
}

/// Azione su più servizi: systemd accetta più unità, SysV/OpenRC no.
pub fn service_bulk_action_script(systemd: bool, action: &str, names: &[String]) -> String {
    if systemd {
        let args = names
            .iter()
            .map(|name| crate::util::shq(name))
            .collect::<Vec<_>>()
            .join(" ");
        format!("systemctl {action} {args}")
    } else {
        names
            .iter()
            .map(|name| service_action_script_with(false, name, action))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Disattiva l'avvio automatico del servizio sul backend corrente.
pub fn disable_service_script(name: &str) -> String {
    let quoted = crate::util::shq(name);
    if has_systemd() {
        format!("systemctl disable {quoted}")
    } else {
        format!("update-rc.d {quoted} disable 2>/dev/null || true")
    }
}

/// Mostra lo stato del servizio con un marcatore `active`/`inactive` comune.
pub fn service_state_script(name: &str) -> String {
    let quoted = crate::util::shq(name);
    if has_systemd() {
        format!(
            "systemctl is-active {quoted}; echo; systemctl status {quoted} --no-pager -l 2>&1 | head -15"
        )
    } else {
        format!(
            "if service {quoted} status >/dev/null 2>&1; then echo active; else echo inactive; fi; \
             echo; service {quoted} status 2>&1 | head -15"
        )
    }
}

/// Esegue un'azione e stampa lo stato risultante in un formato comune.
pub fn service_action_verify_script(name: &str, action: &str) -> String {
    let quoted = crate::util::shq(name);
    if has_systemd() {
        format!("systemctl {action} {quoted}; systemctl is-active {quoted}")
    } else {
        format!(
            "service {quoted} {action}; \
             if service {quoted} status >/dev/null 2>&1; then echo active; else echo inactive; fi"
        )
    }
}

/// Su systemd "smaschera" l'unità; su SysV/OpenRC riabilita lo script di avvio.
pub fn unblock_service_script(name: &str) -> String {
    let quoted = crate::util::shq(name);
    if has_systemd() {
        format!("systemctl unmask {quoted} && systemctl enable --now {quoted}")
    } else {
        format!(
            "update-rc.d {quoted} defaults 2>/dev/null || true; service {quoted} start"
        )
    }
}

/// Log di un singolo servizio, con fallback sui log classici o su `dmesg`.
pub fn service_log_script(name: &str) -> String {
    service_log_script_with(has_journalctl(), name, system_log_path().as_deref())
}

fn service_log_script_with(journalctl: bool, name: &str, log_path: Option<&Path>) -> String {
    let quoted = crate::util::shq(name);
    if journalctl {
        format!("journalctl -u {quoted} -n 50 --no-pager")
    } else if let Some(log_path) = log_path {
        format!(
            "grep -i -- {quoted} {} 2>/dev/null | tail -n 50",
            crate::util::shq(&log_path.to_string_lossy())
        )
    } else {
        format!("dmesg 2>/dev/null | grep -i -- {quoted} | tail -n 50")
    }
}

/// Voce di `service --status-all`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyService {
    pub name: String,
    pub running: bool,
}

/// Interpreta l'output di `service --status-all` (`[ + ]`, `[ - ]`, `[ ? ]`).
pub fn parse_service_status_all(output: &str) -> Vec<LegacyService> {
    let mut services = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('[') else {
            continue;
        };
        let Some(close) = rest.find(']') else {
            continue;
        };
        let mark = rest[..close].trim();
        let name = rest[close + 1..].trim();
        if name.is_empty() {
            continue;
        }
        let running = match mark {
            "+" => true,
            "-" | "?" => false,
            _ => continue,
        };
        services.push(LegacyService {
            name: name.to_string(),
            running,
        });
    }
    services
}

/// Esegue `service --status-all` e restituisce i servizi SysV/OpenRC.
pub fn read_legacy_services() -> Vec<LegacyService> {
    let out = Command::new("service").arg("--status-all").output();
    match out {
        Ok(res) => parse_service_status_all(&String::from_utf8_lossy(&res.stdout)),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn systemd_richiede_runtime_dir_e_systemctl() {
        let tmp = crate::test_support::TempDir::new("systemd-detection");
        assert!(!systemd_is_active(&tmp.path, false));
        assert!(!systemd_is_active(&tmp.join("systemd"), true));
        assert!(systemd_is_active(&tmp.path, true));
    }

    #[test]
    fn fallback_servizi_usa_service_non_systemctl() {
        let systemd = service_action_script_with(true, "ssh", "restart");
        assert!(systemd.contains("systemctl restart"), "{systemd}");
        let sysv = service_action_script_with(false, "ssh", "restart");
        assert!(sysv.contains("service"), "{sysv}");
        assert!(!sysv.contains("systemctl"), "{sysv}");

        let bulk = service_bulk_action_script(false, "stop", &["ssh".into(), "cron".into()]);
        assert!(!bulk.contains("systemctl"), "{bulk}");
        assert_eq!(bulk.matches("service ").count(), 2, "{bulk}");
    }

    #[test]
    fn log_servizio_usa_syslog_senza_journalctl() {
        let script =
            service_log_script_with(false, "ssh", Some(Path::new("/var/log/syslog")));
        assert!(script.contains("/var/log/syslog"), "{script}");
        assert!(!script.contains("journalctl"), "{script}");
        let journal =
            service_log_script_with(true, "ssh", Some(Path::new("/var/log/syslog")));
        assert!(journal.starts_with("journalctl -u"), "{journal}");
    }

    #[test]
    fn log_servizio_senza_file_usa_dmesg() {
        let script = service_log_script_with(false, "ssh", None);
        assert!(script.starts_with("dmesg"), "{script}");
        assert!(!script.contains("journalctl"), "{script}");
    }

    #[test]
    fn parse_service_status_all_riconosce_stati_e_nomi() {
        let output = " [ + ]  ssh\n [ - ]  cron\n [ ? ]  unknown\nnot a service\n";
        let services = parse_service_status_all(output);
        assert_eq!(
            services,
            vec![
                LegacyService { name: "ssh".into(), running: true },
                LegacyService { name: "cron".into(), running: false },
                LegacyService { name: "unknown".into(), running: false },
            ]
        );
    }

    #[test]
    fn syslog_sceglie_il_primo_file_esistente() {
        let tmp = crate::test_support::TempDir::new("syslog");
        let syslog = tmp.join("syslog");
        let messages = tmp.join("messages");
        std::fs::write(&messages, "log").expect("creo il log di prova");
        assert_eq!(
            first_existing_file(&[syslog.clone(), messages.clone()]),
            Some(messages.clone())
        );
        std::fs::write(&syslog, "log").expect("creo syslog");
        assert_eq!(
            first_existing_file(&[syslog.clone(), messages]),
            Some(syslog)
        );
    }

    #[test]
    fn candidati_log_nell_ordine_richiesto() {
        assert_eq!(
            SYSTEM_LOG_FILES,
            [
                "/var/log/syslog",
                "/var/log/messages",
                "/var/log/kern.log",
                "/var/log/daemon.log",
            ]
        );
    }

    #[test]
    fn primo_file_leggibile_ignora_mancanti_e_cartelle() {
        let tmp = crate::test_support::TempDir::new("log-leggibile");
        let missing = tmp.join("mancante.log");
        let directory = tmp.join("cartella.log");
        let readable = tmp.join("leggibile.log");
        std::fs::create_dir(&directory).expect("creo la cartella");
        std::fs::write(&readable, "log").expect("creo il log");
        assert_eq!(
            first_readable_file(&[missing, directory, readable.clone()]),
            Some(readable)
        );
    }

    #[test]
    fn fallback_log_usa_file_poi_dmesg_poi_messaggio() {
        let file = PathBuf::from("/var/log/messages");
        assert_eq!(
            log_source_with(false, Some(file.clone()), true),
            LogSource::File(file.clone())
        );
        assert_eq!(
            log_source_with(false, None, true),
            LogSource::Dmesg
        );
        assert_eq!(log_source_with(false, None, false), LogSource::None);
        assert_eq!(
            log_source_with(true, Some(file), false),
            LogSource::Journal
        );
    }

    #[test]
    fn etichette_errori_dipendono_dalla_sorgente() {
        let journal = LogSource::Journal;
        assert_eq!(log_errors_heading(&journal), "Errori di sistema (journal)");
        assert_eq!(log_errors_title(&journal), "Errori del journal:");

        let file = LogSource::File(PathBuf::from("/var/log/syslog"));
        let dmesg = LogSource::Dmesg;
        for source in [&file, &dmesg, &LogSource::None] {
            assert_eq!(
                log_errors_heading(source),
                "Errori di sistema (log di sistema)"
            );
            assert_eq!(log_errors_title(source), "Errori dei log di sistema:");
        }
    }

    #[test]
    fn introduzione_log_non_cita_journalctl_senza_systemd() {
        let journal = log_section_intro(&LogSource::Journal);
        assert!(journal.contains("journalctl"), "{journal}");

        for source in [
            LogSource::File(PathBuf::from("/var/log/syslog")),
            LogSource::Dmesg,
            LogSource::None,
        ] {
            let intro = log_section_intro(&source);
            assert!(!intro.contains("journalctl"), "{intro}");
            assert!(intro.contains("log di sistema"), "{intro}");
        }
    }
}
