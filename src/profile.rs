use crate::i18n::{t, tf};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// Versione del formato TOML supportata per i profili.
const PROFILE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct UserProfile {
    pub version: u32,
    pub custom_blocked_domains: Vec<String>,
    pub cleaning_paths: Vec<String>,
    pub telemetry_guard_enabled: bool,
}

impl Default for UserProfile {
    fn default() -> Self {
        Self {
            version: PROFILE_VERSION,
            custom_blocked_domains: Vec::new(),
            cleaning_paths: Vec::new(),
            telemetry_guard_enabled: true,
        }
    }
}

// Funzione per salvare il profilo su file TOML
pub fn export_profile_to_file(profile: &UserProfile, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let toml_content = toml::to_string_pretty(profile)
        .map_err(|e| tf("Salvataggio fallito: {}", &[&e.to_string()]))?;
    fs::write(path, toml_content)
        .map_err(|e| tf("Salvataggio fallito: {}", &[&e.to_string()]))?;
    Ok(())
}

// Funzione per caricare il profilo da file TOML
pub fn import_profile_from_file(path: &Path) -> Result<UserProfile, Box<dyn std::error::Error>> {
    let toml_content = fs::read_to_string(path)
        .map_err(|e| tf("Errore di lettura: {}", &[&e.to_string()]))?;
    let profile: UserProfile = toml::from_str(&toml_content)
        .map_err(|e| tf("Archivio non valido: {}", &[&e.to_string()]))?;
    if profile.version != PROFILE_VERSION {
        return Err(tf(
            "Archivio non valido: {}",
            &[&format!("{} {}", t("Versione"), profile.version)],
        )
        .into());
    }
    Ok(profile)
}
