//! Tray icon leggero per DebUtility (GTK3 StatusIcon).
//!
//! Questo binario NON carica `eframe`/`egui`: resta in pochi MB di RAM anche
//! quando resta attivo per tutta la sessione su Linux/MATE. Usa una
//! `gtk::StatusIcon` tradizionale, compatibile con X11/MATE, senza richiedere
//! `org.kde.StatusNotifierWatcher`, AppIndicator o bridge esterni.
//!
//! Ogni controllo è in sola lettura e non richiede privilegi:
//!   - `apt-get -s upgrade` (simulazione APT);
//!   - `flatpak remote-ls --updates` (solo se `flatpak` è installato);
//!   - `dpkg --audit` (pacchetti interrotti/dipendenze insoddisfatte).
//!
//! I parser sono funzioni pure: i test non eseguono comandi e non leggono `/etc`.
//!
//! Le etichette del menu e dello stato seguono la lingua rilevata da `LC_ALL`,
//! `LC_MESSAGES`, `LANGUAGE` e `LANG`, usando le traduzioni incorporate da
//! `lang/strings.tsv`.
//!
//! Le voci che aprono DebUtility restano disabilitate finché l'app è in
//! esecuzione, anche quando è stata avviata fuori dalla tray: oltre ai processi
//! figli viene verificato il lock di istanza singola usato da DebUtility
//! (`debutility-single-instance-<uid>.sock`). Il controllo gira sul loop GTK
//! ogni 500 ms, così le voci si riabilitano appena l'app viene chiusa.
//!
//! La voce «Esci» disattiva l'autostart della tray con la stessa logica della
//! casella in Impostazioni di DebUtility: `Hidden=true` nel file desktop e
//! rimozione della riga gestita da `~/.icewm/startup`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::env::split_paths;
use std::ffi::OsStr;
use std::os::unix::fs::FileTypeExt;
use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gtk::prelude::*;
use glib::translate::ToGlibPtr;
use std::ffi::{c_uint, CString};

// Riusa esattamente le stesse funzioni di autostart usate da DebUtility
// (`src/util.rs`): in questo modo l'uscita dalla tray disattiva sia il file
// `~/.config/autostart/debutility-tray.desktop` sia la riga in `~/.icewm/startup`.
#[allow(dead_code)]
#[path = "util.rs"]
mod util;

#[cfg(test)]
#[path = "test_support.rs"]
mod test_support;

/// Primo controllo dopo pochi secondi: il desktop e D-Bus devono già essere attivi.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(5);
/// Controllo periodico ogni due ore.
const CHECK_INTERVAL: Duration = Duration::from_secs(2 * 60 * 60);
/// Limite dei nomi conservati per il tooltip (i contatori restano esatti).
const MAX_LISTED: usize = 16;

/// Registro delle lingue, nello stesso ordine delle colonne di `STRINGS_DATA`.
const LANG_DATA: &str = include_str!("../lang/langs.tsv");
/// Tabella generata da `tools/build_strings.py` (la prima colonna è la chiave italiana).
const STRINGS_DATA: &str = include_str!("../lang/strings.tsv");

const K_HEADER: &str = "Stato aggiornamenti / sistema";
const K_REFRESH: &str = "Controlla ora";
const K_OPEN_UPDATES: &str = "Apri Aggiornamenti";
const K_OPEN_FIXER: &str = "Apri Fixer";
const K_OPEN_CLEAN: &str = "Apri Pulizia";
const K_OPEN_MAIN: &str = "Apri DebUtility";
const K_EXIT: &str = "Esci";
const K_APT_FAILED: &str = "APT: controllo non riuscito";
const K_APT_NONE: &str = "APT: nessun aggiornamento";
const K_APT_WITH_SECURITY: &str = "APT: {} aggiornamenti ({} di sicurezza)";
const K_APT_UPDATES: &str = "APT: {} aggiornamenti";
const K_FLATPAK_MISSING: &str = "Flatpak: non installato";
const K_FLATPAK_FAILED: &str = "Flatpak: controllo non riuscito";
const K_FLATPAK_CURRENT: &str = "Flatpak: aggiornato";
const K_FLATPAK_UPDATES: &str = "Flatpak: {} aggiornamenti";
const K_TOTAL_UPDATES: &str = "Totale: {} aggiornamenti disponibili";
const K_SYSTEM_FAILED: &str = "Sistema: controllo non riuscito";
const K_SYSTEM_OK: &str = "Sistema: nessun problema";
const K_SYSTEM_ISSUES: &str = "Sistema: {} problemi";
const K_CHECKING: &str = "Controllo in corso...";
const K_LAST_CHECK: &str = "Ultimo controllo: {}";
const K_ABOUT_TITLE: &str = "Informazioni su DebUtility";
const K_ABOUT_DESC: &str = "Stato degli aggiornamenti e del sistema";
const K_ABOUT_DEBUTILITY_RUNNING: &str = "DebUtility: in esecuzione";
const K_ABOUT_DEBUTILITY_STOPPED: &str = "DebUtility: non in esecuzione";

#[cfg(test)]
const TRAY_KEYS: &[&str] = &[
    K_HEADER,
    K_REFRESH,
    K_OPEN_UPDATES,
    K_OPEN_FIXER,
    K_OPEN_CLEAN,
    K_OPEN_MAIN,
    K_EXIT,
    K_APT_FAILED,
    K_APT_NONE,
    K_APT_WITH_SECURITY,
    K_APT_UPDATES,
    K_FLATPAK_MISSING,
    K_FLATPAK_FAILED,
    K_FLATPAK_CURRENT,
    K_FLATPAK_UPDATES,
    K_TOTAL_UPDATES,
    K_SYSTEM_FAILED,
    K_SYSTEM_OK,
    K_SYSTEM_ISSUES,
    K_CHECKING,
    K_LAST_CHECK,
    K_ABOUT_TITLE,
    K_ABOUT_DESC,
    K_ABOUT_DEBUTILITY_RUNNING,
    K_ABOUT_DEBUTILITY_STOPPED,
];

// ---------------------------------------------------------------------------
// Parser puri
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AptStatus {
    pub upgrades: usize,
    pub security: usize,
    pub packages: Vec<String>,
    pub failed: bool,
}

/// Analizza l'output di `apt-get -s upgrade` (locale C).
///
/// Ogni riga `Inst pacchete/versione ...` è un aggiornamento simulato; le
/// righe provenienti da `*-security` sono contate anche come sicurezza.
pub fn parse_apt_updates(output: &str) -> AptStatus {
    let mut status = AptStatus::default();
    for line in output.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("Inst ") else {
            continue;
        };
        let target = rest.split_whitespace().next().unwrap_or("");
        let name = target.split('/').next().unwrap_or("").trim();
        if name.is_empty() {
            continue;
        }
        status.upgrades += 1;
        if line.to_ascii_lowercase().contains("security") {
            status.security += 1;
        }
        if status.packages.len() < MAX_LISTED && !status.packages.iter().any(|p| p == name) {
            status.packages.push(name.to_string());
        }
    }
    status
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlatpakStatus {
    pub updates: usize,
    pub apps: Vec<String>,
    pub available: bool,
    pub failed: bool,
}

/// Estrae l'ID applicazione da un token di `flatpak remote-ls`.
///
/// Accetta sia i riferimenti completi (`app/org.gnome.GIMP/x86_64/stable`)
/// sia i soli ID (`org.gnome.GIMP`). Nomi localizzati, intestazioni e versioni
/// numeriche (es. `26.08`) vengono scartati.
fn flatpak_app_id(token: &str) -> Option<&str> {
    let token = token.trim();
    let lower = token.to_ascii_lowercase();
    if lower == "ref"
        || lower == "application"
        || lower == "id"
        || lower == "error:"
        || lower.starts_with("looking")
    {
        return None;
    }
    let id = token.strip_prefix("app/").unwrap_or(token);
    let id = id.split('/').next().unwrap_or("").trim();
    // Un ID Flatpak è un nome reverse-DNS che contiene almeno un punto e
    // delle lettere: così non contiamo una versione come `3.2.8` o `26.08`.
    let looks_like_id = id.contains('.')
        && id.chars().any(|c| c.is_ascii_alphabetic())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    looks_like_id.then_some(id)
}

/// Analizza l'output di `flatpak remote-ls --updates`.
///
/// L'ID applicazione può non essere la prima colonna: senza
/// `--columns=application`, ad esempio, la prima colonna è il nome
/// localizzato (`Firefox`). Cerchiamo quindi l'ID in qualsiasi colonna, così
/// il conteggio coincide con quello della scheda «Aggiornamenti».
pub fn parse_flatpak_updates(output: &str) -> FlatpakStatus {
    let mut status = FlatpakStatus::default();
    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("error:") || lower.starts_with("warning:") {
            continue;
        }
        let Some(id) = line.split_whitespace().find_map(flatpak_app_id) else {
            continue;
        };
        status.updates += 1;
        if status.apps.len() < MAX_LISTED && !status.apps.iter().any(|a| a == id) {
            status.apps.push(id.to_string());
        }
    }
    status
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemIssues {
    pub problems: usize,
    pub packages: Vec<String>,
    pub sections: Vec<String>,
    pub failed: bool,
}

impl SystemIssues {
    pub fn healthy(&self) -> bool {
        self.problems == 0 && !self.failed
    }
}

const DPKG_MARKERS: &[&str] = &[
    "unpacked but not yet configured",
    "unpacked only",
    "not been configured yet",
    "unmet dependencies",
    "half-configured",
    "half-installed",
    "triggered but not processed",
    "not fully installed or removed",
];

fn looks_like_package(token: &str) -> bool {
    !token.is_empty()
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-' | ':' | '_'))
        && token.chars().any(|c| c.is_ascii_alphanumeric())
}

/// Analizza l'output di `dpkg --audit` senza richiedere root.
///
/// Le intestazioni di sezione e i nomi pacchetto indentati sono entrambi
/// indicatori di problema; le righe di dipendenza (`pkg : Depends: ...`)
/// vengono ignorate per non contare due volte lo stesso pacchetto.
pub fn parse_dpkg_audit(output: &str) -> SystemIssues {
    let mut issues = SystemIssues::default();
    let mut sections = 0usize;
    for line in output.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if DPKG_MARKERS.iter().any(|m| lower.contains(m)) {
            sections += 1;
            if issues.sections.len() < MAX_LISTED {
                issues.sections.push(trimmed.to_string());
            }
            continue;
        }
        if lower.starts_with("dpkg: error") || lower.starts_with("error:") {
            issues.failed = true;
            continue;
        }
        // I pacchetti problematici sono indentati; le spiegazioni contengono
        // spazi o ':' seguiti da testo e non sono nomi validi.
        if !line.starts_with(char::is_whitespace) || trimmed.contains(char::is_whitespace) {
            continue;
        }
        let token = trimmed.trim_end_matches(':');
        if !looks_like_package(token) {
            continue;
        }
        if !issues.packages.iter().any(|p| p == token) {
            if issues.packages.len() < MAX_LISTED {
                issues.packages.push(token.to_string());
            }
        }
    }
    issues.problems = if issues.packages.is_empty() {
        sections
    } else {
        issues.packages.len()
    };
    issues
}

/// Ore e minuti (UTC) da secondi epoch, senza dipendenze da crate di date.
pub fn format_clock(secs: u64) -> String {
    let minutes = secs / 60 % 60;
    let hours = secs / 3600 % 24;
    format!("{hours:02}:{minutes:02}")
}

// ---------------------------------------------------------------------------
// Lingua di sistema e traduzioni (funzioni pure, senza /etc né comandi)
// ---------------------------------------------------------------------------

/// Codici lingua nell'ordine delle colonne di `lang/langs.tsv` (il primo è
/// quello delle chiavi italiane).
pub fn language_codes(data: &str) -> Vec<&str> {
    data.lines()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .filter_map(|line| line.trim_start_matches('\u{feff}').split('\t').next())
        .map(str::trim)
        .filter(|code| !code.is_empty())
        .collect()
}

/// Normalizza un tag locale (`it_IT.UTF-8@euro` → `it_IT`), scartando i
/// pseudo-locale POSIX che non sono lingue.
fn canonical_code(raw: &str) -> Option<String> {
    let value = raw.trim().trim_matches(|c: char| c == '"' || c == '\'');
    let tag = value.split(['.', '@']).next().unwrap_or("").trim();
    if tag.is_empty() || tag.eq_ignore_ascii_case("C") || tag.eq_ignore_ascii_case("POSIX") {
        return None;
    }
    let mut parts = tag.split(['_', '-']).filter(|p| !p.is_empty());
    let language = parts.next()?.to_ascii_lowercase();
    if !language.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let language = match language.as_str() {
        "iw" => "he".to_string(),
        "in" => "id".to_string(),
        "ji" => "yi".to_string(),
        _ => language,
    };
    let region = parts.next().filter(|p| {
        p.len() == 2 && p.bytes().all(|b| b.is_ascii_alphabetic())
    });
    Some(match region {
        Some(region) => format!("{}_{}", language, region.to_ascii_uppercase()),
        None => language,
    })
}

/// Catena di fallback: `ll_CC.UTF-8` → `ll_CC` → `ll`; accetta anche elenchi
/// separati da `:` come in `LANGUAGE`.
fn locale_chain(raw: &str) -> Vec<String> {
    let mut chain: Vec<String> = Vec::new();
    for item in raw.trim().split([':', ',', ';']) {
        if let Some(mut code) = canonical_code(item) {
            loop {
                if !chain.contains(&code) {
                    chain.push(code.clone());
                }
                match code.rfind('_') {
                    Some(index) if index > 0 => code.truncate(index),
                    _ => break,
                }
            }
        }
    }
    chain
}

fn code_index(code: &str, codes: &[&str]) -> Option<usize> {
    let wanted = canonical_code(code)?;
    codes
        .iter()
        .position(|candidate| canonical_code(candidate).as_deref() == Some(wanted.as_str()))
}

/// Lingua di fallback: inglese se registrato, altrimenti la lingua originale.
fn fallback_index(codes: &[&str]) -> usize {
    codes
        .iter()
        .position(|code| code.eq_ignore_ascii_case("en"))
        .unwrap_or(0)
}

/// Valori grezzi delle variabili d'ambiente; `from_system` è l'unico punto che
/// legge l'ambiente, mentre `detect_language` resta puro e testabile.
#[derive(Clone, Debug, Default)]
pub struct LocaleEnv {
    pub lc_all: Option<String>,
    pub lc_messages: Option<String>,
    pub language: Option<String>,
    pub lang: Option<String>,
}

impl LocaleEnv {
    fn from_system() -> Self {
        Self {
            lc_all: std::env::var("LC_ALL").ok(),
            lc_messages: std::env::var("LC_MESSAGES").ok(),
            language: std::env::var("LANGUAGE").ok(),
            lang: std::env::var("LANG").ok(),
        }
    }
}

/// Rileva l'indice della lingua da `LC_ALL`, `LC_MESSAGES`, `LANGUAGE` e `LANG`.
/// Nessuna variabile utilizzabile ricade su `en` (o sulla prima lingua registrata).
pub fn detect_language(env: &LocaleEnv, codes: &[&str]) -> usize {
    let values = [
        env.lc_all.as_deref(),
        env.lc_messages.as_deref(),
        env.language.as_deref(),
        env.lang.as_deref(),
    ];
    for raw in values.into_iter().flatten() {
        for candidate in locale_chain(raw) {
            if let Some(index) = code_index(&candidate, codes) {
                return index;
            }
        }
    }
    fallback_index(codes)
}

/// Cerca una chiave nella tabella incorporata; `lang` è un indice di `codes`.
pub fn lookup_translation<'a>(
    data: &'a str,
    codes: &[&str],
    key: &'a str,
    lang: usize,
) -> Option<&'a str> {
    if codes.is_empty() {
        return None;
    }
    let column = lang.min(codes.len() - 1);
    for line in data.lines() {
        let line = line.trim_start_matches('\u{feff}');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let mut fields = line.split('\t');
        if fields.next().map(str::trim) != Some(key) {
            continue;
        }
        if column == 0 {
            return Some(key);
        }
        let value = fields.nth(column - 1).unwrap_or("").trim();
        return if value.is_empty() { None } else { Some(value) };
    }
    None
}

/// Traduzione di una chiave tray; il testo italiano fa da fallback sicuro.
pub fn tr(key: &'static str, lang: usize) -> &'static str {
    lookup_translation(STRINGS_DATA, &language_codes(LANG_DATA), key, lang).unwrap_or(key)
}

/// Sostituisce i segnaposto `{}` con gli argomenti, senza format macro dinamiche.
pub fn trf(key: &'static str, lang: usize, args: &[&str]) -> String {
    let mut text = tr(key, lang).to_string();
    for arg in args {
        if let Some(position) = text.find("{}") {
            text.replace_range(position..position + 2, arg);
        } else {
            break;
        }
    }
    text
}

// ---------------------------------------------------------------------------
// Stato aggregato (testabile senza eseguire alcun comando)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub apt: AptStatus,
    pub flatpak: FlatpakStatus,
    pub issues: SystemIssues,
    pub last_check: Option<u64>,
    pub checking: bool,
}

/// Versione localizzata: `lang` è un indice di `language_codes(LANG_DATA)`.
pub fn describe_apt_in(apt: &AptStatus, lang: usize) -> String {
    if apt.failed {
        tr(K_APT_FAILED, lang).to_string()
    } else if apt.upgrades == 0 {
        tr(K_APT_NONE, lang).to_string()
    } else if apt.security > 0 {
        let upgrades = apt.upgrades.to_string();
        let security = apt.security.to_string();
        trf(K_APT_WITH_SECURITY, lang, &[&upgrades, &security])
    } else {
        let upgrades = apt.upgrades.to_string();
        trf(K_APT_UPDATES, lang, &[&upgrades])
    }
}

/// Compatibilità con i test esistenti: lingua originale (italiano).
pub fn describe_apt(apt: &AptStatus) -> String {
    describe_apt_in(apt, 0)
}

pub fn describe_flatpak_in(flatpak: &FlatpakStatus, lang: usize) -> String {
    if !flatpak.available {
        tr(K_FLATPAK_MISSING, lang).to_string()
    } else if flatpak.failed {
        tr(K_FLATPAK_FAILED, lang).to_string()
    } else if flatpak.updates == 0 {
        tr(K_FLATPAK_CURRENT, lang).to_string()
    } else {
        let updates = flatpak.updates.to_string();
        trf(K_FLATPAK_UPDATES, lang, &[&updates])
    }
}

pub fn describe_flatpak(flatpak: &FlatpakStatus) -> String {
    describe_flatpak_in(flatpak, 0)
}

pub fn describe_issues_in(issues: &SystemIssues, lang: usize) -> String {
    if issues.failed {
        tr(K_SYSTEM_FAILED, lang).to_string()
    } else if issues.healthy() {
        tr(K_SYSTEM_OK, lang).to_string()
    } else {
        let problems = issues.problems.to_string();
        trf(K_SYSTEM_ISSUES, lang, &[&problems])
    }
}

pub fn describe_issues(issues: &SystemIssues) -> String {
    describe_issues_in(issues, 0)
}

/// Riga compatta mostrata nella tray e nel tooltip, nella lingua scelta.
pub fn status_summary_in(status: &Status, lang: usize) -> String {
    if status.checking {
        return tr(K_CHECKING, lang).to_string();
    }
    format!(
        "{} · {} · {}",
        describe_apt_in(&status.apt, lang),
        describe_flatpak_in(&status.flatpak, lang),
        describe_issues_in(&status.issues, lang)
    )
}

pub fn status_summary(status: &Status) -> String {
    status_summary_in(status, 0)
}

// ---------------------------------------------------------------------------
// Dati informativi della finestra About / Info (formattazione pura, testabile)
// ---------------------------------------------------------------------------

pub fn about_apt_line(apt: &AptStatus, lang: usize) -> String {
    describe_apt_in(apt, lang)
}

pub fn about_flatpak_line(flatpak: &FlatpakStatus, lang: usize) -> String {
    describe_flatpak_in(flatpak, lang)
}

pub fn about_system_line(issues: &SystemIssues, lang: usize) -> String {
    describe_issues_in(issues, lang)
}

pub fn about_last_check_line(status: &Status, lang: usize) -> String {
    match status.last_check {
        Some(secs) => trf(K_LAST_CHECK, lang, &[&format_clock(secs)]),
        None => trf(K_LAST_CHECK, lang, &[tr("n/d", lang)]),
    }
}

pub fn about_debutility_line(running: bool, lang: usize) -> String {
    if running {
        tr(K_ABOUT_DEBUTILITY_RUNNING, lang).to_string()
    } else {
        tr(K_ABOUT_DEBUTILITY_STOPPED, lang).to_string()
    }
}

pub fn about_text_in(status: &Status, debutility_running: bool, lang: usize) -> String {
    format!(
        "{}\n{}\n\n{}\n{}\n{}\n{}\n{}",
        tr(K_ABOUT_TITLE, lang),
        tr(K_ABOUT_DESC, lang),
        about_apt_line(&status.apt, lang),
        about_flatpak_line(&status.flatpak, lang),
        about_system_line(&status.issues, lang),
        about_last_check_line(status, lang),
        about_debutility_line(debutility_running, lang)
    )
}

pub fn about_window_text_in(status: &Status, debutility_running: bool, lang: usize) -> String {
    about_text_in(status, debutility_running, lang)
}

pub fn format_about_in(status: &Status, debutility_running: bool, lang: usize) -> String {
    about_text_in(status, debutility_running, lang)
}

pub fn info_text_in(status: &Status, debutility_running: bool, lang: usize) -> String {
    about_text_in(status, debutility_running, lang)
}

pub fn about_details_in(status: &Status, debutility_running: bool, lang: usize) -> String {
    about_text_in(status, debutility_running, lang)
}

/// Totale combinato degli aggiornamenti APT e Flatpak (es. 3 + 7 = 10).
pub fn total_updates(status: &Status) -> usize {
    util::combined_update_total(status.apt.upgrades, status.flatpak.updates)
}

/// Stato visivo scelto per la tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayIconState {
    /// Nessun aggiornamento: logo normale.
    Normal,
    /// Almeno un aggiornamento APT o Flatpak: logo rosso di segnalazione.
    Updates,
}

/// Decisione pura dello stato visivo della tray, basata sul totale combinato.
pub fn tray_icon_state(status: &Status) -> TrayIconState {
    if total_updates(status) > 0 {
        TrayIconState::Updates
    } else {
        TrayIconState::Normal
    }
}

/// Compatibilità: `true` quando la tray deve segnalare aggiornamenti.
pub fn has_updates(status: &Status) -> bool {
    tray_icon_state(status) == TrayIconState::Updates
}

/// Applica i conteggi pubblicati dalla scheda «Aggiornamenti» allo stato della
/// tray. Le sorgenti `None` restano invariate: la tray conserva il valore del
/// proprio controllo periodico finché la GUI non le ha controllate.
pub fn merge_published_counts(status: &mut Status, published: util::UpdateCounts) {
    if let Some(apt) = published.apt {
        status.apt.upgrades = apt;
        status.apt.failed = false;
        if apt == 0 {
            status.apt.security = 0;
        }
    }
    if let Some(flatpak) = published.flatpak {
        // Un conteggio positivo prova che Flatpak è installato; con 0 non
        // forziamo la disponibilità, così «non installato» resta corretto.
        if flatpak > 0 {
            status.flatpak.available = true;
        }
        status.flatpak.updates = flatpak;
        status.flatpak.failed = false;
    }
}

fn status_tooltip_in(status: &Status, lang: usize) -> String {
    let mut text = status_summary_in(status, lang);
    let total = total_updates(status);
    if !status.checking && total > 0 {
        text.push('\n');
        text.push_str(&trf(K_TOTAL_UPDATES, lang, &[&total.to_string()]));
    }
    if let Some(secs) = status.last_check {
        let clock = format_clock(secs);
        text.push('\n');
        text.push_str(&trf(K_LAST_CHECK, lang, &[&clock]));
    }
    text
}

#[cfg(test)]
fn status_tooltip(status: &Status) -> String {
    status_tooltip_in(status, 0)
}

// ---------------------------------------------------------------------------
// Comandi in sola lettura e risoluzione del percorso di DebUtility
// ---------------------------------------------------------------------------

fn run_capture(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!("{program} terminato con {}", output.status));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn flatpak_available() -> bool {
    Command::new("flatpak")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Sceglie `debutility` prima accanto all'eseguibile corrente, poi nel PATH.
/// `exists` è passato come parametro per poter testare la precedenza senza
/// toccare il filesystem reale.
fn pick_debutility(
    current_exe: Option<&Path>,
    path_var: Option<&OsStr>,
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let name = Path::new("debutility");
    if let Some(parent) = current_exe.and_then(Path::parent) {
        let sibling = parent.join(name);
        if exists(&sibling) {
            return Some(sibling);
        }
    }
    let path_var = path_var?;
    for dir in split_paths(path_var) {
        let candidate = dir.join(name);
        if exists(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn resolve_debutility() -> Option<PathBuf> {
    pick_debutility(
        std::env::current_exe().ok().as_deref(),
        std::env::var_os("PATH").as_deref(),
        |p| p.is_file(),
    )
}

// ---------------------------------------------------------------------------
// Lock di istanza singola di DebUtility (parser puri, nessun comando)
// ---------------------------------------------------------------------------

/// Nome del socket di lock creato da `DebUtility` all'avvio della GUI.
const INSTANCE_SOCKET_PREFIX: &str = "debutility-single-instance-";

/// UID reale del processo, ricavato da `/proc/self/status` senza comandi.
fn current_uid() -> Option<u32> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    parse_proc_status_uid(&status)
}

/// Estrae il primo valore della riga `Uid:` di `/proc/<pid>/status`.
pub fn parse_proc_status_uid(status: &str) -> Option<u32> {
    status.lines().find_map(|line| {
        let rest = line.strip_prefix("Uid:")?;
        rest.split_whitespace().next()?.parse().ok()
    })
}

fn instance_socket_name(uid: u32) -> String {
    format!("{INSTANCE_SOCKET_PREFIX}{uid}.sock")
}

/// Possibili percorsi del lock, nello stesso ordine di `DebUtility`:
/// `XDG_RUNTIME_DIR`, `~/.cache/debutility`, `/run/user/<uid>`.
///
/// Vengono restituiti tutti i candidati (non solo il primo) perché la tray e
/// una GUI avviata da un ambiente diverso potrebbero aver risolto directory
/// differenti. `xdg_runtime_dir` e `home` sono parametri per restare puri.
pub fn instance_socket_paths_in(
    xdg_runtime_dir: Option<&Path>,
    home: Option<&Path>,
    uid: u32,
) -> Vec<PathBuf> {
    let name = instance_socket_name(uid);
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut push_dir = |dir: PathBuf| {
        let candidate = dir.join(&name);
        if !paths.contains(&candidate) {
            paths.push(candidate);
        }
    };
    if let Some(dir) = xdg_runtime_dir.filter(|dir| dir.is_absolute()) {
        push_dir(dir.to_path_buf());
    }
    if let Some(home) = home.filter(|home| !home.as_os_str().is_empty()) {
        push_dir(home.join(".cache/debutility"));
    }
    push_dir(PathBuf::from(format!("/run/user/{uid}")));
    paths
}

fn instance_socket_paths() -> Vec<PathBuf> {
    let uid = match current_uid() {
        Some(uid) => uid,
        None => return Vec::new(),
    };
    let xdg = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    instance_socket_paths_in(xdg.as_deref(), home.as_deref(), uid)
}

/// Percorsi dei socket Unix elencati in `/proc/net/unix` (parser puro).
///
/// Le righe senza percorso (socket anonimi o astratti) vengono ignorate.
pub fn parse_unix_socket_paths(data: &str) -> Vec<&str> {
    data.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let slot = fields.next()?;
            if !slot.ends_with(':') {
                return None;
            }
            fields.nth(6)
        })
        .collect()
}

/// `true` se uno dei percorsi candidati ha un socket vivo in `/proc/net/unix`.
/// A differenza di una connessione di prova non accoda connessioni sul listener.
pub fn instance_running_in(proc_net_unix: &str, candidates: &[PathBuf]) -> bool {
    let paths = parse_unix_socket_paths(proc_net_unix);
    candidates.iter().any(|candidate| {
        paths
            .iter()
            .any(|path| Path::new(*path) == candidate.as_path())
    })
}

/// Verifica se una GUI di DebUtility è attiva tramite il lock di istanza.
fn debutility_instance_running() -> bool {
    let candidates = instance_socket_paths();
    if candidates.is_empty() {
        return false;
    }
    // Stesso controllo di main.rs: tenta la connessione al socket di lock (UnixStream::connect).
    candidates.iter().any(|path| UnixStream::connect(path).is_ok())
}

fn check_all() -> Status {
    let apt = match run_capture("apt-get", &["-s", "upgrade"]) {
        Ok(out) => parse_apt_updates(&out),
        Err(_) => AptStatus {
            failed: true,
            ..AptStatus::default()
        },
    };
    let flatpak = if flatpak_available() {
        match run_capture("flatpak", &util::FLATPAK_UPDATES_ARGS) {
            Ok(out) => {
                let mut parsed = parse_flatpak_updates(&out);
                parsed.available = true;
                parsed
            }
            Err(_) => FlatpakStatus {
                available: true,
                failed: true,
                ..FlatpakStatus::default()
            },
        }
    } else {
        FlatpakStatus::default()
    };
    let issues = match run_capture("dpkg", &["--audit"]) {
        Ok(out) => parse_dpkg_audit(&out),
        Err(_) => SystemIssues {
            failed: true,
            ..SystemIssues::default()
        },
    };
    let last_check = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs());
    Status {
        apt,
        flatpak,
        issues,
        last_check,
        checking: false,
    }
}

// ---------------------------------------------------------------------------
// Tray icon GTK e ciclo di controllo in background
// ---------------------------------------------------------------------------

struct TrayState {
    status: Mutex<Status>,
    refresh: Sender<()>,
    ui_dirty: AtomicBool,
    /// Indice in `language_codes(LANG_DATA)`, rilevato all'avvio.
    lang: usize,
    /// Ultimi conteggi pubblicati dalla scheda «Aggiornamenti».
    published: Mutex<Option<util::UpdateCounts>>,
    /// Percorso del file condiviso, risolto una sola volta all'avvio.
    update_counts_path: Option<PathBuf>,
}

impl TrayState {
    fn summary(&self) -> String {
        let status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        status_summary_in(&status, self.lang)
    }

    /// Legge il file pubblicato dalla GUI, se disponibile.
    fn read_published_counts(&self) -> Option<util::UpdateCounts> {
        let path = self.update_counts_path.as_ref()?;
        let text = std::fs::read_to_string(path).ok()?;
        util::UpdateCounts::decode(&text)
    }

    /// Rilegge i conteggi pubblicati e li applica allo stato della tray.
    /// Restituisce `true` solo quando il valore cambia, così l'icona viene
    /// ridisegnata subito senza farlo a ogni tick del loop GTK.
    fn sync_published_counts(&self) -> bool {
        let Some(published) = self.read_published_counts() else {
            return false;
        };
        let mut slot = self.published.lock().unwrap_or_else(|e| e.into_inner());
        if *slot == Some(published) {
            return false;
        }
        *slot = Some(published);
        drop(slot);
        let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        merge_published_counts(&mut status, published);
        true
    }

    /// Conteggi pubblicati noti (file o ultimo valore letto).
    fn latest_published_counts(&self) -> Option<util::UpdateCounts> {
        if let Some(published) = self.read_published_counts() {
            *self.published.lock().unwrap_or_else(|e| e.into_inner()) = Some(published);
            return Some(published);
        }
        *self.published.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Voci che aprono DebUtility: a ciascuna corrisponde un figlio monitorato.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum LaunchAction {
    Updates,
    Fixer,
    Clean,
    Main,
}

impl LaunchAction {
    fn args(self) -> &'static [&'static str] {
        match self {
            LaunchAction::Updates => &["--updates"],
            LaunchAction::Fixer => &["--fixer"],
            LaunchAction::Clean => &["--clean-ui"],
            LaunchAction::Main => &[],
        }
    }
}

/// Stato GTK delle voci di avvio: resta sul thread principale (`Rc`), mai nel
/// `TrayState` condiviso con il worker di controllo.
struct LaunchGuard {
    items: RefCell<HashMap<LaunchAction, gtk::MenuItem>>,
    children: RefCell<HashMap<LaunchAction, Child>>,
}

impl LaunchGuard {
    fn new() -> Self {
        Self {
            items: RefCell::new(HashMap::new()),
            children: RefCell::new(HashMap::new()),
        }
    }

    /// Fa il reap dei figli terminati e dice se almeno uno è ancora attivo.
    fn reap(&self) -> bool {
        let mut children = self.children.borrow_mut();
        children.retain(|_, child| !child_finished(child.try_wait()));
        !children.is_empty()
    }

    /// Abilita o disabilita insieme tutte le voci che aprono DebUtility.
    fn set_launch_enabled(&self, enabled: bool) {
        for item in self.items.borrow().values() {
            item.set_sensitive(enabled);
        }
    }
}

/// DebUtility è "aperto" se un figlio avviato dalla tray è ancora vivo oppure
/// se esiste il lock di istanza singola (avvio esterno alla tray).
fn debutility_running(guard: &LaunchGuard) -> bool {
    guard.reap() || debutility_instance_running()
}

fn spawn_debutility(args: &'static [&'static str]) -> Result<Child, String> {
    let exe = resolve_debutility().ok_or_else(|| "eseguibile debutility non trovato".to_string())?;
    Command::new(exe)
        .args(args)
        .spawn()
        .map_err(|e| format!("impossibile aprire l'app: {e}"))
}

fn launch_action(action: LaunchAction, guard: &Rc<LaunchGuard>) {
    // Controllo ripetuto al clic: copre la corsa tra popup e avvio esterno.
    if debutility_running(guard) {
        guard.set_launch_enabled(false);
        return;
    }
    match spawn_debutility(action.args()) {
        Ok(child) => {
            guard.children.borrow_mut().insert(action, child);
            // Una sola finestra alla volta: tutte le voci restano disattive
            // finché il processo (o il lock) non sparisce.
            guard.set_launch_enabled(false);
        }
        Err(e) => eprintln!("DebUtility tray: impossibile aprire {action:?}: {e}"),
    }
}

/// `Ok(None)` = ancora vivo; `Ok(Some(_))` e `Err(_)` = da riabilitare.
fn child_finished(poll: io::Result<Option<ExitStatus>>) -> bool {
    !matches!(poll, Ok(None))
}

/// Chiamata ogni 500 ms dal loop GTK: allinea le voci di avvio allo stato
/// reale di DebUtility (figlio della tray oppure lock di istanza singola).
fn sync_launch_items(guard: &LaunchGuard) {
    let running = debutility_running(guard);
    guard.set_launch_enabled(!running);
}

fn append_menu_item(menu: &gtk::Menu, label: &str, enabled: bool, activate: impl Fn() + 'static) {
    let item = gtk::MenuItem::with_label(label);
    item.set_sensitive(enabled);
    item.connect_activate(move |_| activate());
    menu.append(&item);
}

fn append_launch_item(
    menu: &gtk::Menu,
    action: LaunchAction,
    label: &str,
    enabled: bool,
    guard: &Rc<LaunchGuard>,
) {
    let item = gtk::MenuItem::with_label(label);
    item.set_sensitive(enabled);
    guard.items.borrow_mut().insert(action, item.clone());
    let launch_guard = Rc::clone(guard);
    item.connect_activate(move |_| launch_action(action, &launch_guard));
    menu.append(&item);
}

/// Eseguibile da indicare nel file di autostart quando la tray viene chiusa.
/// In esecuzione coincide con il binario corrente; i fallback coprono solo i
/// casi in cui `current_exe` non sia disponibile.
fn tray_autostart_executable() -> PathBuf {
    std::env::current_exe()
        .ok()
        .filter(|path| path.is_file())
        .or_else(util::debutility_tray_executable)
        .unwrap_or_else(|| PathBuf::from("debutility-tray"))
}

/// Disattiva l'autostart della tray con la stessa logica usata da DebUtility:
/// `Hidden=true` in `~/.config/autostart/debutility-tray.desktop` e rimozione
/// della riga gestita da `~/.icewm/startup`.
fn disable_tray_autostart_with(tray_exec: &Path) {
    if let Err(e) = util::set_debutility_tray_autostart(false, tray_exec) {
        eprintln!("DebUtility tray: impossibile disattivare l'autostart: {e}");
    }
}

fn disable_tray_autostart() {
    disable_tray_autostart_with(&tray_autostart_executable());
}

fn build_menu(state: &Arc<TrayState>, guard: &Rc<LaunchGuard>) -> gtk::Menu {
    let menu = gtk::Menu::new();
    let summary = state.summary();
    let lang = state.lang;

    let header = gtk::MenuItem::with_label(tr(K_HEADER, lang));
    header.set_sensitive(false);
    menu.append(&header);

    let status_item = gtk::MenuItem::with_label(&summary);
    status_item.set_sensitive(false);
    menu.append(&status_item);

    menu.append(&gtk::SeparatorMenuItem::new());

    let refresh_state = Arc::clone(state);
    append_menu_item(&menu, tr(K_REFRESH, lang), true, move || {
        let _ = refresh_state.refresh.send(());
    });

    menu.append(&gtk::SeparatorMenuItem::new());

    // Stato aggiornato al momento dell'apertura del menu: evita di mostrare
    // voci attive se DebUtility è stato aperto da un'altra sessione.
    let can_launch = !debutility_running(guard);
    append_launch_item(
        &menu,
        LaunchAction::Updates,
        tr(K_OPEN_UPDATES, lang),
        can_launch,
        guard,
    );
    append_launch_item(
        &menu,
        LaunchAction::Fixer,
        tr(K_OPEN_FIXER, lang),
        can_launch,
        guard,
    );
    append_launch_item(
        &menu,
        LaunchAction::Clean,
        tr(K_OPEN_CLEAN, lang),
        can_launch,
        guard,
    );
    append_launch_item(
        &menu,
        LaunchAction::Main,
        tr(K_OPEN_MAIN, lang),
        can_launch,
        guard,
    );

    menu.append(&gtk::SeparatorMenuItem::new());

    append_menu_item(&menu, tr(K_EXIT, lang), true, || {
        // Come la casella «Mostra l'icona di stato nella tray.» di DebUtility:
        // all'uscita esplicita l'autostart viene disattivato, così riaprendo
        // l'app la spunta risulta deselezionata.
        disable_tray_autostart();
        gtk::main_quit();
    });

    menu.show_all();
    menu
}

#[derive(Clone)]
struct StatusIcon {
    ptr: *mut gtk::ffi::GtkStatusIcon,
}

impl StatusIcon {
    fn new_from_icon_name(name: &str) -> Self {
        let c_name = CString::new(name).unwrap_or_else(|_| CString::new("application-x-executable").unwrap());
        let ptr = unsafe { gtk::ffi::gtk_status_icon_new_from_icon_name(c_name.as_ptr()) };
        Self { ptr }
    }

    fn set_visible(&self, visible: bool) {
        unsafe { gtk::ffi::gtk_status_icon_set_visible(self.ptr, visible as i32) };
    }

    fn set_title(&self, title: &str) {
        let c_title = CString::new(title).unwrap_or_else(|_| CString::new("DebUtility").unwrap());
        unsafe { gtk::ffi::gtk_status_icon_set_title(self.ptr, c_title.as_ptr()) };
    }

    fn set_tooltip_text(&self, text: &str) {
        let c_text = CString::new(text).unwrap_or_else(|_| CString::new("DebUtility").unwrap());
        unsafe { gtk::ffi::gtk_status_icon_set_tooltip_text(self.ptr, c_text.as_ptr()) };
    }

    fn set_from_icon_name(&self, name: &str) {
        let c_name = CString::new(name).unwrap_or_else(|_| CString::new("application-x-executable").unwrap());
        unsafe { gtk::ffi::gtk_status_icon_set_from_icon_name(self.ptr, c_name.as_ptr()) };
    }

    fn set_from_pixbuf(&self, pixbuf: &gdk_pixbuf::Pixbuf) {
        unsafe { gtk::ffi::gtk_status_icon_set_from_pixbuf(self.ptr, pixbuf.to_glib_none().0) };
    }

    fn connect_activate<F: Fn() + 'static>(&self, f: F) {
        unsafe extern "C" fn trampoline<F: Fn() + 'static>(
            _icon: *mut gtk::ffi::GtkStatusIcon,
            data: glib::ffi::gpointer,
        ) {
            if data.is_null() {
                return;
            }
            let f: &F = &*(data as *const F);
            f();
        }
        unsafe extern "C" fn destroy<F: Fn() + 'static>(
            data: glib::ffi::gpointer,
            _closure: *mut glib::gobject_ffi::GClosure,
        ) {
            if !data.is_null() {
                drop(Box::from_raw(data as *mut F));
            }
        }
        let f: Box<F> = Box::new(f);
        let data = Box::into_raw(f) as glib::ffi::gpointer;
        let signal = CString::new("activate").unwrap();
        unsafe {
            glib::gobject_ffi::g_signal_connect_data(
                self.ptr as *mut glib::gobject_ffi::GObject,
                signal.as_ptr(),
                Some(std::mem::transmute::<_, unsafe extern "C" fn()>(
                    trampoline::<F> as unsafe extern "C" fn(*mut gtk::ffi::GtkStatusIcon, glib::ffi::gpointer),
                )),
                data,
                Some(destroy::<F>),
                std::mem::zeroed(),
            );
        }
    }

    fn connect_popup_menu<F: Fn(u32, u32) + 'static>(&self, f: F) {
        unsafe extern "C" fn trampoline<F: Fn(u32, u32) + 'static>(
            _icon: *mut gtk::ffi::GtkStatusIcon,
            button: c_uint,
            activate_time: u32,
            data: glib::ffi::gpointer,
        ) {
            if data.is_null() {
                return;
            }
            let f: &F = &*(data as *const F);
            f(button as u32, activate_time);
        }
        unsafe extern "C" fn destroy<F: Fn(u32, u32) + 'static>(
            data: glib::ffi::gpointer,
            _closure: *mut glib::gobject_ffi::GClosure,
        ) {
            if !data.is_null() {
                drop(Box::from_raw(data as *mut F));
            }
        }
        let f: Box<F> = Box::new(f);
        let data = Box::into_raw(f) as glib::ffi::gpointer;
        let signal = CString::new("popup-menu").unwrap();
        unsafe {
            glib::gobject_ffi::g_signal_connect_data(
                self.ptr as *mut glib::gobject_ffi::GObject,
                signal.as_ptr(),
                Some(std::mem::transmute::<_, unsafe extern "C" fn()>(
                    trampoline::<F> as unsafe extern "C" fn(*mut gtk::ffi::GtkStatusIcon, c_uint, u32, glib::ffi::gpointer),
                )),
                data,
                Some(destroy::<F>),
                std::mem::zeroed(),
            );
        }
    }
}

fn popup_menu(menu: &gtk::Menu, button: u32, activate_time: u32) {
    unsafe {
        gtk::ffi::gtk_menu_popup(
            menu.as_ptr() as *mut gtk::ffi::GtkMenu,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            None,
            std::ptr::null_mut(),
            button,
            activate_time,
        );
    }
}

/// Cache dei Pixbuf della tray, costruita una sola volta sul thread GTK.
struct IconCache {
    normal: Option<gdk_pixbuf::Pixbuf>,
    red: Option<gdk_pixbuf::Pixbuf>,
    load_failed: bool,
}

const TRAY_ICON_BYTES: &[u8] = include_bytes!("../assets/debutility.png");

/// Lato del logo mostrato nella finestra «Informazioni su DebUtility».
const ABOUT_LOGO_SIZE: i32 = 64;
/// Link in fondo alla finestra About, aperti nel browser predefinito.
const ABOUT_WEBSITE_URL: &str = "https://www.andrealinux.it";
const ABOUT_WEBSITE_LABEL: &str = "www.andrealinux.it";
const ABOUT_GITHUB_URL: &str = "https://github.com/Deblinux/deb-utility";
const ABOUT_GITHUB_LABEL: &str = "GitHub (deb-utility)";

fn load_normal_pixbuf() -> Option<gdk_pixbuf::Pixbuf> {
    use gdk_pixbuf::prelude::*;
    let loader = gdk_pixbuf::PixbufLoader::new();
    if loader.write(TRAY_ICON_BYTES).is_err() {
        return None;
    }
    if loader.close().is_err() {
        return None;
    }
    loader.pixbuf()
}

/// Logo della finestra About: stessi byte incorporati della tray, ridimensionati
/// in modo pulito a 64x64 px.
fn load_about_logo() -> Option<gdk_pixbuf::Pixbuf> {
    load_normal_pixbuf()?.scale_simple(
        ABOUT_LOGO_SIZE,
        ABOUT_LOGO_SIZE,
        gdk_pixbuf::InterpType::Hyper,
    )
}

/// Apre l'URI nel browser predefinito; se GTK non ci riesce ripiega su
/// `xdg-open`. `parent` serve a GTK per associare la finestra al browser.
fn open_uri_with_fallback(uri: &str, parent: Option<&gtk::Window>) {
    if gtk::show_uri_on_window(parent, uri, gtk::current_event_time()).is_ok() {
        return;
    }
    if let Err(e) = Command::new("xdg-open")
        .arg(uri)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        eprintln!("DebUtility tray: impossibile aprire {uri}: {e}");
    }
}

/// LinkButton che delega l'apertura a `open_uri_with_fallback`, evitando che
/// GTK apra due volte lo stesso URI con il suo handler predefinito.
fn about_link_button(uri: &str, label: &str, window: &gtk::Window) -> gtk::LinkButton {
    let button = gtk::LinkButton::with_label(uri, label);
    let uri = uri.to_string();
    let win = window.clone();
    button.connect_activate_link(move |_| {
        open_uri_with_fallback(&uri, Some(&win));
        gtk::glib::Propagation::Stop
    });
    button
}

fn make_red_pixbuf(normal: &gdk_pixbuf::Pixbuf) -> Option<gdk_pixbuf::Pixbuf> {
    let red = normal.copy()?;
    unsafe {
        let channels = red.n_channels() as usize;
        if channels != 3 && channels != 4 {
            return None;
        }
        let rowstride = red.rowstride() as usize;
        let width = red.width() as usize;
        let height = red.height() as usize;
        let pixels = red.pixels();
        let expected_rowstride = width.checked_mul(channels)?;
        if rowstride < expected_rowstride {
            return None;
        }
        let required_len = rowstride.checked_mul(height)?;
        if pixels.len() < required_len {
            return None;
        }
        for y in 0..height {
            for x in 0..width {
                let pos = y * rowstride + x * channels;
                if channels == 4 && pixels[pos + 3] == 0 {
                    continue;
                }
                pixels[pos] = 255;
                pixels[pos + 1] = 0;
                pixels[pos + 2] = 0;
            }
        }
    }
    Some(red)
}

fn apply_status_to_icon(icon: &StatusIcon, state: &Arc<TrayState>, cache: &Rc<RefCell<IconCache>>) {
    let (tooltip, has_upd) = {
        let status = state.status.lock().unwrap_or_else(|e| e.into_inner());
        (status_tooltip_in(&status, state.lang), has_updates(&status))
    };
    icon.set_title("DebUtility");
    icon.set_tooltip_text(&tooltip);

    let mut cache = cache.borrow_mut();
    if cache.load_failed {
        icon.set_from_icon_name("system-software-update");
        return;
    }
    if cache.normal.is_none() {
        match load_normal_pixbuf() {
            Some(normal) => {
                cache.red = make_red_pixbuf(&normal);
                cache.normal = Some(normal);
            }
            None => {
                cache.load_failed = true;
                icon.set_from_icon_name("system-software-update");
                return;
            }
        }
    }
    let pixbuf = if has_upd {
        cache.red.as_ref().or(cache.normal.as_ref())
    } else {
        cache.normal.as_ref()
    };
    if let Some(pb) = pixbuf {
        icon.set_from_pixbuf(pb);
    } else {
        icon.set_from_icon_name("system-software-update");
    }
}

fn run_check(state: &Arc<TrayState>) {
    {
        let mut status = state.status.lock().unwrap_or_else(|e| e.into_inner());
        status.checking = true;
    }
    state.ui_dirty.store(true, Ordering::Release);

    // Istante di inizio: i conteggi pubblicati dopo questo momento sono più
    // freschi del controllo in corso e non vanno sovrascritti dal risultato.
    let started_at = util::epoch_secs();
    let mut fresh = check_all();
    if let Some(published) = state.latest_published_counts() {
        if published.updated_at >= started_at {
            merge_published_counts(&mut fresh, published);
        }
    }
    {
        let mut status = state.status.lock().unwrap_or_else(|e| e.into_inner());
        *status = fresh;
    }
    state.ui_dirty.store(true, Ordering::Release);
}

fn spawn_monitor(state: Arc<TrayState>, trigger: Receiver<()>) {
    let _ = std::thread::Builder::new()
        .name("debutility-tray-check".to_string())
        .spawn(move || {
            // Avvio ritardato di pochi secondi: lascia tempo alla sessione grafica.
            let _ = trigger.recv_timeout(FIRST_CHECK_DELAY);
            loop {
                run_check(&state);
                match trigger.recv_timeout(CHECK_INTERVAL) {
                    Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        });
}

/// Percorso del lock di istanza singola di `debutility-tray`.
fn tray_instance_socket_path() -> Option<PathBuf> {
    let uid = current_uid()?;
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        let path = PathBuf::from(xdg);
        if path.is_absolute() {
            return Some(path.join(format!("debutility-tray-{uid}.sock")));
        }
    }
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    Some(home.join(".cache").join("debutility").join(format!("debutility-tray-{uid}.sock")))
}

#[derive(Clone)]
struct AboutLabels {
    window: gtk::Window,
    apt_label: gtk::Label,
    flatpak_label: gtk::Label,
    system_label: gtk::Label,
    last_check_label: gtk::Label,
    debutility_label: gtk::Label,
}

fn update_about_labels(labels: &AboutLabels, state: &Arc<TrayState>, guard: &LaunchGuard) {
    let lang = state.lang;
    let status = state.status.lock().unwrap_or_else(|e| e.into_inner());
    let running = debutility_running(guard);
    labels.apt_label.set_text(&about_apt_line(&status.apt, lang));
    labels.flatpak_label.set_text(&about_flatpak_line(&status.flatpak, lang));
    labels.system_label.set_text(&about_system_line(&status.issues, lang));
    labels.last_check_label.set_text(&about_last_check_line(&status, lang));
    labels.debutility_label.set_text(&about_debutility_line(running, lang));
}

fn create_about_window(
    state: &Arc<TrayState>,
    guard: &LaunchGuard,
    about: &Rc<RefCell<Option<AboutLabels>>>,
) -> AboutLabels {
    let lang = state.lang;
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title(tr(K_ABOUT_TITLE, lang));
    window.set_resizable(false);
    window.set_default_size(360, -1);

    // Stesso pixbuf incorporato della tray (con fallback all'icona di sistema),
    // usato sia come logo nella finestra sia come icona della finestra stessa.
    let logo_pixbuf = load_about_logo();
    if let Some(pixbuf) = logo_pixbuf.as_ref() {
        window.set_icon(Some(pixbuf));
    }
    let logo = match logo_pixbuf.as_ref() {
        Some(pixbuf) => gtk::Image::from_pixbuf(Some(pixbuf)),
        None => gtk::Image::from_icon_name(
            Some("system-software-update"),
            gtk::IconSize::LargeToolbar,
        ),
    };
    logo.set_halign(gtk::Align::Center);

    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 6);
    vbox.set_margin_top(12);
    vbox.set_margin_bottom(12);
    vbox.set_margin_start(12);
    vbox.set_margin_end(12);

    let heading = gtk::Label::new(Some("<b><big>DebUtility</big></b>"));
    heading.set_use_markup(true);
    heading.set_halign(gtk::Align::Center);

    let title = gtk::Label::new(Some(tr(K_ABOUT_TITLE, lang)));
    title.set_halign(gtk::Align::Start);
    let desc = gtk::Label::new(Some(tr(K_ABOUT_DESC, lang)));
    desc.set_halign(gtk::Align::Start);
    desc.set_line_wrap(true);

    let apt_label = gtk::Label::new(None);
    let flatpak_label = gtk::Label::new(None);
    let system_label = gtk::Label::new(None);
    let last_check_label = gtk::Label::new(None);
    let debutility_label = gtk::Label::new(None);
    for l in [&apt_label, &flatpak_label, &system_label, &last_check_label, &debutility_label] {
        l.set_halign(gtk::Align::Start);
        l.set_line_wrap(true);
    }

    vbox.pack_start(&logo, false, false, 0);
    vbox.pack_start(&heading, false, false, 0);
    vbox.pack_start(&title, false, false, 0);
    vbox.pack_start(&desc, false, false, 0);
    vbox.pack_start(&gtk::Separator::new(gtk::Orientation::Horizontal), false, false, 4);
    vbox.pack_start(&apt_label, false, false, 0);
    vbox.pack_start(&flatpak_label, false, false, 0);
    vbox.pack_start(&system_label, false, false, 0);
    vbox.pack_start(&last_check_label, false, false, 0);
    vbox.pack_start(&debutility_label, false, false, 0);

    let links = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    links.set_halign(gtk::Align::Center);
    links.pack_start(
        &about_link_button(ABOUT_WEBSITE_URL, ABOUT_WEBSITE_LABEL, &window),
        false,
        false,
        0,
    );
    links.pack_start(
        &about_link_button(ABOUT_GITHUB_URL, ABOUT_GITHUB_LABEL, &window),
        false,
        false,
        0,
    );
    vbox.pack_start(&links, false, false, 4);

    let close_btn = gtk::Button::with_label(tr("Chiudi", lang));
    let win_for_btn = window.clone();
    close_btn.connect_clicked(move |_| {
        win_for_btn.close();
    });
    vbox.pack_start(&close_btn, false, false, 8);

    window.add(&vbox);
    window.show_all();

    let about_del = Rc::clone(about);
    window.connect_delete_event(move |_, _| {
        *about_del.borrow_mut() = None;
        gtk::glib::Propagation::Proceed
    });

    let win_for_esc = window.clone();
    window.connect_key_press_event(move |_w, event| {
        if event.keyval() == gtk::gdk::keys::constants::Escape {
            win_for_esc.close();
            gtk::glib::Propagation::Stop
        } else {
            gtk::glib::Propagation::Proceed
        }
    });

    let labels = AboutLabels {
        window: window.clone(),
        apt_label,
        flatpak_label,
        system_label,
        last_check_label,
        debutility_label,
    };
    update_about_labels(&labels, state, guard);
    labels
}

fn main() {
    // Istanza singola: se un'altra tray è attiva, esci senza creare duplicati.
let tray_socket_path = tray_instance_socket_path();
    let _tray_instance_lock: Option<UnixListener> = if let Some(ref path) = tray_socket_path {
        if UnixStream::connect(path).is_ok() {
            std::process::exit(0);
        }
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if !meta.file_type().is_symlink() && meta.file_type().is_socket() {
                let _ = std::fs::remove_file(path);
            }
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match UnixListener::bind(path) {
            Ok(listener) => Some(listener),
            Err(_) => std::process::exit(0),
        }
    } else {
        None
    };

    if gtk::init().is_err() {
        eprintln!("DebUtility tray: impossibile inizializzare GTK");
        std::process::exit(1);
    }

    let codes = language_codes(LANG_DATA);
    let lang = detect_language(&LocaleEnv::from_system(), &codes);

    let (refresh, trigger) = mpsc::channel();
    let state = Arc::new(TrayState {
        status: Mutex::new(Status::default()),
        refresh,
        ui_dirty: AtomicBool::new(true),
        lang,
        published: Mutex::new(None),
        update_counts_path: util::update_counts_path().ok(),
    });
    // Allinea subito la tray ai conteggi eventualmente già pubblicati dalla GUI.
    state.sync_published_counts();
    let launch_guard = Rc::new(LaunchGuard::new());

    let about_window: Rc<RefCell<Option<AboutLabels>>> = Rc::new(RefCell::new(None));

    let icon_cache = Rc::new(RefCell::new(IconCache {
        normal: None,
        red: None,
        load_failed: false,
    }));

    let icon = StatusIcon::new_from_icon_name("system-software-update");
    icon.set_visible(true);
    icon.set_title("DebUtility");
    apply_status_to_icon(&icon, &state, &icon_cache);

    let popup_state = Arc::clone(&state);
    let popup_guard = Rc::clone(&launch_guard);
    icon.connect_popup_menu(move |button, activate_time| {
        let menu = build_menu(&popup_state, &popup_guard);
        popup_menu(&menu, button, activate_time);
    });

    let activate_state = Arc::clone(&state);
    let activate_guard = Rc::clone(&launch_guard);
    let activate_about = Rc::clone(&about_window);
    icon.connect_activate(move || {
        let _ = activate_state.refresh.send(());
        let mut slot = activate_about.borrow_mut();
        if slot.is_none() {
            let labels = create_about_window(&activate_state, &*activate_guard, &activate_about);
            *slot = Some(labels);
        }
        if let Some(labels) = slot.as_ref() {
            update_about_labels(labels, &activate_state, &*activate_guard);
            labels.window.present();
        }
    });

    // Poll leggero sul thread GTK: applica lo stato aggiornato dal worker e,
    // ogni 500 ms, verifica se DebUtility è ancora aperto (figli della tray o
    // lock di istanza singola) per abilitare/disabilitare le voci di avvio.
    let poll_icon = icon.clone();
    let poll_state = Arc::clone(&state);
    let poll_guard = Rc::clone(&launch_guard);
    let poll_cache = Rc::clone(&icon_cache);
    let poll_about = Rc::clone(&about_window);
    gtk::glib::timeout_add_local(Duration::from_millis(500), move || {
        // Prima i conteggi pubblicati dalla GUI: ogni cambio di APT o Flatpak
        // aggiorna immediatamente icona e tooltip.
        let published_changed = poll_state.sync_published_counts();
        if published_changed || poll_state.ui_dirty.swap(false, Ordering::AcqRel) {
            apply_status_to_icon(&poll_icon, &poll_state, &poll_cache);
        }
        sync_launch_items(&poll_guard);
        if let Some(labels) = poll_about.borrow().clone() {
            update_about_labels(&labels, &poll_state, &poll_guard);
        }
        gtk::glib::ControlFlow::Continue
    });

    spawn_monitor(Arc::clone(&state), trigger);
gtk::main();
    if let Some(path) = tray_socket_path {
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if !meta.file_type().is_symlink() && meta.file_type().is_socket() {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn apt_parser_conta_inst_e_segnala_sicurezza() {
        let out = [
            "WARNING: apt does not have a stable CLI interface.",
            "Inst curl/7.88-1 (7.88-2 Debian-bookworm [amd64])",
            "Inst openssl/3.0-1 (3.0-2 Debian-security [amd64]) []",
            "Inst curl/7.88-1 (7.88-2 Debian-bookworm [amd64])",
            "Conf openssl (3.0-2 Debian-security [amd64])",
        ]
        .join("\n");
        let status = parse_apt_updates(&out);
        assert_eq!(status.upgrades, 3);
        assert_eq!(status.security, 1);
        assert_eq!(status.packages, vec!["curl", "openssl"]);
        assert!(!status.failed);
        assert_eq!(parse_apt_updates(""), AptStatus::default());
    }

    #[test]
    fn flatpak_parser_ignora_righe_non_aggiornamento() {
        let out = [
            "Looking for updates…",
            "ref                                     application   version",
            "app/org.signal.Signal/x86_64/stable     1.2.0         1.3.0  flathub",
            "org.gnome.GIMP                          flathub       2.10.30 2.10.36",
            "error: unable to reach remote",
        ]
        .join("\n");
        let status = parse_flatpak_updates(&out);
        assert_eq!(status.updates, 2);
        assert_eq!(status.apps, vec!["org.signal.Signal", "org.gnome.GIMP"]);
        assert_eq!(parse_flatpak_updates(""), FlatpakStatus::default());
    }

    #[test]
    fn flatpak_con_nome_localizzato_conta_gli_id_non_la_prima_colonna() {
        // Output reale di `flatpak remote-ls --updates` senza
        // `--columns`: la prima colonna è il nome, l'ID è la seconda. Il
        // parser precedente leggeva solo la prima colonna e contava 0,
        // mostrando «Flatpak: aggiornato» anche con aggiornamenti disponibili.
        let out = [
            "GNU Image Manipulation Program\torg.gimp.GIMP\t3.2.8\tstable\tx86_64",
            "Firefox\torg.mozilla.firefox\t161.0\tstable\tx86_64",
            "Mesa\torg.freedesktop.Platform.GL.default\t26.2.8\t26.08\tx86_64",
            "Mesa (Extra)\torg.freedesktop.Platform.GL.default\t26.2.8\t26.08-extra\tx86_64",
            "Codecs Extra Extension\torg.freedesktop.Platform.codecs-extra\t\t26.08-extra\tx86_64",
            "Freedesktop Platform\torg.freedesktop.Platform\tfreedesktop-sdk-26.08.5\t26.08\tx86_64",
            "GNOME Application Platform version 51\torg.gnome.Platform\t\t51\tx86_64",
        ]
        .join("\n");
        let status = parse_flatpak_updates(&out);
        assert_eq!(status.updates, 7);
        assert!(status.apps.contains(&"org.gimp.GIMP".to_string()));
        assert!(status.apps.contains(&"org.freedesktop.Platform.GL.default".to_string()));
        assert!(!status.apps.iter().any(|a| a == "Firefox"));
        assert!(!status.apps.iter().any(|a| a == "3.2.8"));

        // Stesso conteggio con le colonne esplicite usate dalla GUI/tray.
        let columns = [
            "org.gimp.GIMP\t3.2.8",
            "org.mozilla.firefox\t161.0",
            "org.freedesktop.Platform.GL.default\t26.2.8",
            "org.freedesktop.Platform.GL.default\t26.2.8",
            "org.freedesktop.Platform.codecs-extra",
            "org.freedesktop.Platform\tfreedesktop-sdk-26.08.5",
            "org.gnome.Platform",
        ]
        .join("\n");
        assert_eq!(parse_flatpak_updates(&columns).updates, status.updates);
    }

    #[test]
    fn dpkg_audit_parser_separa_intestazioni_e_pacchetti() {
        let out = [
            "The following packages have unmet dependencies:",
            "  foo : Depends: bar but it is not installable",
            "The following packages have been unpacked but not yet configured:",
            "  libexample",
            "  libexample",
        ]
        .join("\n");
        let issues = parse_dpkg_audit(&out);
        assert_eq!(issues.problems, 1);
        assert_eq!(issues.packages, vec!["libexample"]);
        assert_eq!(issues.sections.len(), 2);
        assert!(!issues.healthy());

        let only_sections = "The following packages have been unpacked but not yet configured.";
        assert_eq!(parse_dpkg_audit(only_sections).problems, 1);
        assert!(parse_dpkg_audit("").healthy());
        assert!(parse_dpkg_audit("dpkg: error: could not open database").failed);
    }

    #[test]
    fn riepilogo_stato_e_indipendente_da_comandi() {
        let status = Status {
            apt: AptStatus {
                upgrades: 3,
                security: 1,
                packages: vec![],
                failed: false,
            },
            flatpak: FlatpakStatus {
                updates: 0,
                apps: vec![],
                available: true,
                failed: false,
            },
            issues: SystemIssues::default(),
            last_check: Some(45 * 60 + 7),
            checking: false,
        };
        assert_eq!(
            status_summary(&status),
            "APT: 3 aggiornamenti (1 di sicurezza) · Flatpak: aggiornato · Sistema: nessun problema"
        );
        assert!(status_tooltip(&status).contains("Ultimo controllo: 00:45"));
        let mut busy = status.clone();
        busy.checking = true;
        assert_eq!(status_summary(&busy), "Controllo in corso...");
        assert_eq!(format_clock(3661), "01:01");
    }

    #[test]
    fn percorso_di_debutility_preferisce_la_cartella_delleseguibile() {
        let exe = Path::new("/opt/debutility/debutility-tray");
        let path: OsString = OsString::from("/usr/bin:/opt/other");
        let chosen = pick_debutility(Some(exe), Some(&path), |p| {
            p == Path::new("/usr/bin/debutility") || p == Path::new("/opt/debutility/debutility")
        });
        assert_eq!(chosen, Some(PathBuf::from("/opt/debutility/debutility")));

        let from_path = pick_debutility(Some(exe), Some(&path), |p| {
            p == Path::new("/usr/bin/debutility")
        });
        assert_eq!(from_path, Some(PathBuf::from("/usr/bin/debutility")));
        assert_eq!(pick_debutility(None, None, |_| true), None);
    }

    #[test]
    fn rilevamento_lingua_da_variabili_ambiente() {
        let codes = language_codes(LANG_DATA);
        assert_eq!(codes.len(), 12);
        let env = |lc_all: Option<&str>,
                   lc_messages: Option<&str>,
                   language: Option<&str>,
                   lang: Option<&str>| LocaleEnv {
            lc_all: lc_all.map(|s| s.to_string()),
            lc_messages: lc_messages.map(|s| s.to_string()),
            language: language.map(|s| s.to_string()),
            lang: lang.map(|s| s.to_string()),
        };

        assert_eq!(
            detect_language(&env(Some("it_IT.UTF-8"), None, None, None), &codes),
            0
        );
        assert_eq!(
            detect_language(&env(None, Some("fr_FR.UTF-8"), None, None), &codes),
            3
        );
        assert_eq!(
            detect_language(&env(None, None, Some("de:it"), None), &codes),
            4
        );
        assert_eq!(
            detect_language(&env(None, None, None, Some("pt_BR.UTF-8")), &codes),
            5
        );
        // `LC_ALL=C` non è una lingua: si passa a LANG.
        assert_eq!(
            detect_language(&env(Some("C"), None, None, Some("es_ES.UTF-8")), &codes),
            2
        );
        // Locale sconosciuto: fallback sicuro all'inglese.
        assert_eq!(
            detect_language(&env(None, None, None, Some("xx_YY.UTF-8")), &codes),
            1
        );
        assert_eq!(
            locale_chain("nl_NL.UTF-8@euro"),
            vec!["nl_NL".to_string(), "nl".to_string()]
        );
    }

    #[test]
    fn traduzioni_tray_coerenti_con_i_file_di_lingua() {
        let codes = language_codes(LANG_DATA);
        let keys = include_str!("../lang/keys.txt");
        for key in TRAY_KEYS {
            assert!(
                keys.lines().any(|line| line == *key),
                "chiave assente da keys.txt: {key}"
            );
            for (index, code) in codes.iter().enumerate().skip(1) {
                let text = lookup_translation(STRINGS_DATA, &codes, key, index)
                    .unwrap_or_else(|| panic!("traduzione {code} assente per {key}"));
                assert!(!text.trim().is_empty());
            }
        }
        assert_eq!(tr(K_OPEN_FIXER, 1), "Open Fixer");
        assert_eq!(tr(K_OPEN_CLEAN, 1), "Open Cleaning");
        assert_eq!(
            trf(K_APT_WITH_SECURITY, 1, &["3", "1"]),
            "APT: 3 updates (1 security)"
        );
        assert_eq!(trf(K_LAST_CHECK, 1, &["00:45"]), "Last check: 00:45");
    }

    #[test]
    fn riepilogo_stato_tradotto_in_inglese() {
        let status = Status {
            apt: AptStatus {
                upgrades: 3,
                security: 1,
                packages: vec![],
                failed: false,
            },
            flatpak: FlatpakStatus {
                updates: 0,
                apps: vec![],
                available: true,
                failed: false,
            },
            issues: SystemIssues::default(),
            last_check: Some(45 * 60 + 7),
            checking: false,
        };
        assert_eq!(
            status_summary_in(&status, 1),
            "APT: 3 updates (1 security) · Flatpak: up to date · System: no issues"
        );
        assert!(status_tooltip_in(&status, 1).contains("Last check: 00:45"));
        let mut busy = status.clone();
        busy.checking = true;
        assert_eq!(status_summary_in(&busy, 1), "Checking...");
    }

    #[test]
    fn voci_menu_e_stato_dei_processi_figli() {
        assert_eq!(LaunchAction::Updates.args(), &["--updates"][..]);
        assert_eq!(LaunchAction::Fixer.args(), &["--fixer"][..]);
        assert_eq!(LaunchAction::Clean.args(), &["--clean-ui"][..]);
        assert!(LaunchAction::Main.args().is_empty());

        assert!(!child_finished(Ok(None)));
        assert!(child_finished(Err(io::Error::new(
            io::ErrorKind::Other,
            "processo terminato"
        ))));
    }

    #[test]
    fn uid_letto_da_proc_status() {
        let status = "Name:\tdebutility-tray\nUid:\t1000\t1000\t1000\t1000\n";
        assert_eq!(parse_proc_status_uid(status), Some(1000));
        assert_eq!(parse_proc_status_uid("Uid:\t0\t0\t0\t0\n"), Some(0));
        assert_eq!(parse_proc_status_uid("Name:\tdebutility-tray\n"), None);
        assert_eq!(parse_proc_status_uid("Uid:\tnon-numerico\n"), None);
    }

    #[test]
    fn percorsi_del_lock_di_istanza_singola() {
        let paths = instance_socket_paths_in(
            Some(Path::new("/run/user/1000")),
            Some(Path::new("/home/mario")),
            1000,
        );
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/run/user/1000/debutility-single-instance-1000.sock"),
                PathBuf::from(
                    "/home/mario/.cache/debutility/debutility-single-instance-1000.sock"
                ),
            ]
        );

        // XDG relativo e home vuota vengono ignorati: resta `/run/user/<uid>`.
        let paths = instance_socket_paths_in(
            Some(Path::new("relativo")),
            Some(Path::new("")),
            1000,
        );
        assert_eq!(
            paths,
            vec![PathBuf::from(
                "/run/user/1000/debutility-single-instance-1000.sock"
            )]
        );

        // Il fallback `/run/user/<uid>` non duplica il percorso di XDG.
        let paths = instance_socket_paths_in(Some(Path::new("/run/user/1000")), None, 1000);
        assert_eq!(paths.len(), 1);
    }

    #[test]
    fn lock_di_istanza_rilevato_da_proc_net_unix() {
        let data = [
            "Num       RefCount Protocol Flags    Type St Inode Path",
            "0000000000000000: 00000002 00000000 00010000 0001 01 12345 /run/user/1000/debutility-single-instance-1000.sock",
            "0000000000000000: 00000002 00000000 00010000 0001 01 23456 /tmp/.X11-unix/X0",
            "0000000000000000: 00000002 00000000 00010000 0001 01 34567",
        ]
        .join("\n");
        assert_eq!(
            parse_unix_socket_paths(&data),
            vec![
                "/run/user/1000/debutility-single-instance-1000.sock",
                "/tmp/.X11-unix/X0",
            ]
        );

        let running = vec![PathBuf::from(
            "/run/user/1000/debutility-single-instance-1000.sock",
        )];
        assert!(instance_running_in(&data, &running));

        let other_user = vec![PathBuf::from(
            "/run/user/1000/debutility-single-instance-1001.sock",
        )];
        assert!(!instance_running_in(&data, &other_user));
        assert!(!instance_running_in("", &running));
    }

    #[test]
    fn totale_combinato_e_icona_della_tray() {
        let mut status = Status::default();
        assert_eq!(total_updates(&status), 0);
        assert_eq!(tray_icon_state(&status), TrayIconState::Normal);
        assert!(!has_updates(&status));

        status.apt.upgrades = 3;
        status.flatpak.updates = 7;
        status.flatpak.available = true;
        assert_eq!(total_updates(&status), 10);
        assert_eq!(tray_icon_state(&status), TrayIconState::Updates);
        assert!(has_updates(&status));
        let tooltip = status_tooltip(&status);
        assert!(
            tooltip.contains("Totale: 10 aggiornamenti disponibili"),
            "tooltip senza totale combinato: {tooltip:?}"
        );

        // Anche una sola sorgente positiva segnala gli aggiornamenti.
        let mut apt_only = Status::default();
        apt_only.apt.upgrades = 2;
        assert_eq!(tray_icon_state(&apt_only), TrayIconState::Updates);

        let mut flatpak_only = Status::default();
        flatpak_only.flatpak.updates = 1;
        flatpak_only.flatpak.available = true;
        assert_eq!(tray_icon_state(&flatpak_only), TrayIconState::Updates);

        // Tornando a zero la segnalazione sparisce.
        status.apt.upgrades = 0;
        status.flatpak.updates = 0;
        assert_eq!(total_updates(&status), 0);
        assert_eq!(tray_icon_state(&status), TrayIconState::Normal);
        assert!(!has_updates(&status));
        assert!(!status_tooltip(&status).contains("Totale:"));
    }

    #[test]
    fn conteggi_pubblicati_aggiornano_la_tray() {
        let mut status = Status::default();
        status.apt.upgrades = 1;
        status.flatpak.updates = 2;
        status.flatpak.available = true;
        assert_eq!(tray_icon_state(&status), TrayIconState::Updates);

        // La GUI ha ricontrollato solo APT: Flatpak resta quello della tray.
        merge_published_counts(&mut status, util::UpdateCounts::new(Some(0), None));
        assert_eq!(status.apt.upgrades, 0);
        assert_eq!(status.flatpak.updates, 2);
        assert_eq!(total_updates(&status), 2);
        assert_eq!(tray_icon_state(&status), TrayIconState::Updates);

        // La GUI ha completato entrambi: totale 0, segnalazione rimossa.
        merge_published_counts(&mut status, util::UpdateCounts::new(Some(0), Some(0)));
        assert_eq!(total_updates(&status), 0);
        assert_eq!(tray_icon_state(&status), TrayIconState::Normal);

        // Un nuovo totale positivo riaccende subito la segnalazione.
        merge_published_counts(&mut status, util::UpdateCounts::new(Some(3), Some(7)));
        assert_eq!(total_updates(&status), 10);
        assert_eq!(tray_icon_state(&status), TrayIconState::Updates);
    }

    #[test]
    fn flatpak_positivo_pubblicato_aggiorna_stato_icona_e_about() {
        // La tray parte da «aggiornato»: il conteggio positivo pubblicato
        // dalla scheda «Aggiornamenti» deve sostituirlo ovunque.
        let mut status = Status::default();
        status.flatpak.available = true;
        assert!(status_summary(&status).contains("Flatpak: aggiornato"));

        merge_published_counts(&mut status, util::UpdateCounts::new(Some(0), Some(7)));

        assert_eq!(status.flatpak.updates, 7);
        assert!(status.flatpak.available);
        assert_eq!(tray_icon_state(&status), TrayIconState::Updates);
        assert!(has_updates(&status));

        let summary = status_summary(&status);
        assert!(
            summary.contains("Flatpak: 7 aggiornamenti"),
            "stato tray non aggiornato: {summary:?}"
        );
        assert!(!summary.contains("Flatpak: aggiornato"));

        let about = about_text_in(&status, true, 0);
        assert!(
            about.contains("Flatpak: 7 aggiornamenti"),
            "finestra Informazioni non aggiornata: {about:?}"
        );
        assert!(!about.contains("Flatpak: aggiornato"));
    }

    #[test]
    fn formattazione_dati_informativi_about() {
        let status = Status {
            apt: AptStatus {
                upgrades: 3,
                security: 1,
                packages: vec![],
                failed: false,
            },
            flatpak: FlatpakStatus {
                updates: 2,
                apps: vec![],
                available: true,
                failed: false,
            },
            issues: SystemIssues::default(),
            last_check: Some(45 * 60 + 7),
            checking: false,
        };
        let text = about_text_in(&status, true, 0);
        assert!(text.contains("APT: 3 aggiornamenti (1 di sicurezza)"));
        assert!(text.contains("Flatpak: 2 aggiornamenti"));
        assert!(text.contains("Sistema: nessun problema"));
        assert!(text.contains("Ultimo controllo: 00:45"));
        assert!(text.contains("DebUtility: in esecuzione"));

        let stopped = about_debutility_line(false, 0);
        assert_eq!(stopped, "DebUtility: non in esecuzione");

        let last_none = about_last_check_line(&Status::default(), 0);
        assert!(last_none.contains("Ultimo controllo:"));
    }

    #[test]
    fn logo_e_link_della_finestra_about() {
        assert_eq!(ABOUT_WEBSITE_URL, "https://www.andrealinux.it");
        assert_eq!(ABOUT_GITHUB_URL, "https://github.com/Deblinux/deb-utility");
        assert_eq!(ABOUT_WEBSITE_LABEL, "www.andrealinux.it");
        assert_eq!(ABOUT_GITHUB_LABEL, "GitHub (deb-utility)");

        // Il logo usa gli stessi byte incorporati della tray ed esce 64x64.
        let logo = load_about_logo().expect("logo debutility.png non caricato");
        assert_eq!(logo.width(), ABOUT_LOGO_SIZE);
        assert_eq!(logo.height(), ABOUT_LOGO_SIZE);
        assert!(logo.n_channels() == 3 || logo.n_channels() == 4);
    }

    #[test]
    fn uscita_dalla_tray_disattiva_autostart_desktop_e_icewm() {
        let tmp = crate::test_support::TempDir::new("tray-quit-autostart");
        let mut guard = crate::test_support::EnvGuard::new(&[
            "HOME",
            "PKEXEC_UID",
            "SUDO_USER",
            "XDG_CURRENT_DESKTOP",
            "DESKTOP_SESSION",
            "XDG_SESSION_DESKTOP",
        ]);
        guard.set("HOME", tmp.path.to_str().unwrap());
        guard.remove("PKEXEC_UID");
        guard.remove("SUDO_USER");
        guard.remove("XDG_CURRENT_DESKTOP");
        guard.remove("DESKTOP_SESSION");
        guard.remove("XDG_SESSION_DESKTOP");

        let exe = tmp.path.join("debutility-tray");
        std::fs::write(&exe, "").unwrap();
        // IceWM è considerato disponibile solo dopo la creazione di ~/.icewm.
        std::fs::create_dir_all(tmp.path.join(".icewm")).unwrap();
        util::set_debutility_tray_autostart(true, &exe).unwrap();
        assert!(util::debutility_tray_enabled());

        disable_tray_autostart_with(&exe);

        let desktop = std::fs::read_to_string(util::debutility_tray_desktop_path()).unwrap();
        assert!(
            desktop
                .lines()
                .any(|line| line.trim().eq_ignore_ascii_case("Hidden=true")),
            "il file desktop deve risultare disattivato: {desktop:?}"
        );
        let startup = std::fs::read_to_string(util::debutility_tray_icewm_startup_path()).unwrap();
        assert!(!startup.contains("# DebUtility"));
        assert!(!startup.contains("debutility-tray"));
        assert!(
            !util::debutility_tray_enabled(),
            "dopo l'uscita la spunta di DebUtility deve essere deselezionata"
        );
    }

    #[test]
    fn localizzazione_dati_informativi_about_in_inglese() {
        let status = Status {
            apt: AptStatus {
                upgrades: 3,
                security: 1,
                packages: vec![],
                failed: false,
            },
            flatpak: FlatpakStatus {
                updates: 0,
                apps: vec![],
                available: true,
                failed: false,
            },
            issues: SystemIssues::default(),
            last_check: Some(45 * 60 + 7),
            checking: false,
        };
        let text = about_text_in(&status, false, 1);
        assert!(text.contains("APT: 3 updates (1 security)"));
        assert!(text.contains("Flatpak: up to date"));
        assert!(text.contains("System: no issues"));
        assert!(text.contains("Last check: 00:45"));
        assert!(text.contains("DebUtility: not running"));
    }
}
