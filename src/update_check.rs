//! Controllo opzionale degli aggiornamenti di DebUtility.
//!
//! Il controllo viene avviato solo dalla GUI (in `App::new`), su un thread
//! separato: la richiesta non blocca l'interfaccia e, in caso di assenza di
//! rete o di risposta non valida, non produce alcun errore visibile.
//!
//! Per evitare nuove dipendenze Cargo si usa `curl`, già presente sui sistemi
//! Debian: `--max-time 4` limita l'intera richiesta a 4 secondi.

use crate::APP_VERSION;
use std::process::Command;

/// Endpoint GitHub con i dati dell'ultima release.
pub const API_URL: &str = "https://api.github.com/repos/Deblinux/deb-utility/releases/latest";
/// Pagina pubblica delle release, aperta dal pulsante nella Dashboard.
pub const RELEASES_URL: &str = "https://github.com/Deblinux/deb-utility/releases/latest";

const USER_AGENT: &str = "DebUtility";
const TIMEOUT_SECS: &str = "4";

/// Legge il `tag_name` di una risposta GitHub senza dipendere da serde_json.
fn tag_name(body: &str) -> Option<String> {
    let key = "\"tag_name\"";
    let after_key = &body[body.find(key)? + key.len()..];
    // Il valore deve seguire i due punti della coppia chiave/valore: cercare
    // il primo `:` qualsiasi poteva arrivare da un campo successivo.
    let value = after_key.trim_start().strip_prefix(':')?.trim_start();
    let value = value.strip_prefix('"')?;
    let mut tag = String::new();
    let mut escaped = false;
    for c in value.chars() {
        if escaped {
            tag.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            break;
        } else {
            tag.push(c);
        }
    }
    if escaped || tag.is_empty() || tag.len() > 64 {
        return None;
    }
    Some(tag)
}

/// Confronta due versioni per componenti numeriche (ignora prefissi come `v`
/// e suffissi come `-rc1`).
fn newer(latest: &str, current: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        let v = v.trim();
        // I tag GitHub possono avere prefissi (`v`, `release-`, nome del
        // progetto): si confronta la prima sequenza di componenti numeriche.
        let start = v.find(|c: char| c.is_ascii_digit()).unwrap_or(v.len());
        let v = &v[start..];
        let core = v
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .next()
            .unwrap_or("");
        core.split('.')
            .filter_map(|p| p.parse::<u64>().ok())
            .collect()
    }

    let a = parts(latest);
    let b = parts(current);
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        if x != y {
            return x > y;
        }
    }
    false
}

/// Restituisce il tag della versione più recente, oppure `None` in silenzio.
pub fn check_available_update() -> Option<String> {
    let out = Command::new("curl")
        .arg("--silent")
        .arg("--fail")
        .arg("--location")
        .arg("--max-time")
        .arg(TIMEOUT_SECS)
        .arg("--connect-timeout")
        .arg(TIMEOUT_SECS)
        .arg("--header")
        .arg(format!("User-Agent: {USER_AGENT}"))
        .arg(API_URL)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let body = String::from_utf8_lossy(&out.stdout);
    let found = tag_name(&body)?;
    if newer(&found, APP_VERSION) {
        Some(found)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_name_legge_il_valore_della_risposta_github() {
        let tag = format!("v{}", env!("CARGO_PKG_VERSION"));
        let body = format!(r#"{{"tag_name": "{tag}", "draft": false}}"#);
        assert_eq!(tag_name(&body).as_deref(), Some(tag.as_str()));
    }

    #[test]
    fn tag_name_rifiuta_valori_non_validi() {
        assert_eq!(tag_name(r#"{"tag_name": null}"#), None);
        assert_eq!(tag_name(r#"{"tag_name": ""}"#), None);
        assert_eq!(tag_name("risposta senza campo"), None);
        let lungo = format!(r#"{{"tag_name": "{}"}}"#, "a".repeat(65));
        assert_eq!(tag_name(&lungo), None);
    }

    #[test]
    fn tag_name_gestisce_virgolette_escape() {
        let body = r#"{"tag_name": "v1.0\"beta"}"#;
        assert_eq!(tag_name(body).as_deref(), Some("v1.0\"beta"));
    }

    #[test]
    fn confronto_versioni_ignora_prefissi_e_suffissi() {
        let version = env!("CARGO_PKG_VERSION");
        assert!(newer(&format!("v{version}"), "0.3.0"));
        assert!(newer(&format!("release-{version}"), "0.3.0"));
        assert!(newer("1.2.3-rc1", "1.2.2"));
        assert!(newer("1.10.0", "1.9.9"));
        assert!(!newer("v0.3.0", "0.3.0"));
        assert!(!newer("0.3.0", version));
        assert!(!newer("1.2.3", "1.2.3-rc1"));
    }
}
