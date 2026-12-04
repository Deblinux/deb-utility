use crate::i18n::{self, t, tf};
use crate::pages_sec::Config;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// Versione del formato TOML supportata per i profili.
const PROFILE_VERSION: u32 = 1;

fn default_version() -> u32 {
    PROFILE_VERSION
}

fn default_true() -> bool {
    true
}

fn default_lang() -> String {
    i18n::code_of(i18n::detect()).to_string()
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct UserProfile {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub custom_blocked_domains: Vec<String>,
    #[serde(default)]
    pub cleaning_paths: Vec<String>,
    #[serde(default = "default_true")]
    pub telemetry_guard_enabled: bool,
    /// Codice lingua stabile (es. `it`, `en`), non l'indice della tabella.
    #[serde(default = "default_lang")]
    pub lang: String,
    #[serde(default)]
    pub quick_clean: bool,
    #[serde(default = "default_true")]
    pub dark_mode: bool,
    #[serde(default = "default_true")]
    pub check_updates: bool,
}

impl Default for UserProfile {
    fn default() -> Self {
        Self {
            version: PROFILE_VERSION,
            custom_blocked_domains: Vec::new(),
            cleaning_paths: Vec::new(),
            telemetry_guard_enabled: true,
            lang: default_lang(),
            quick_clean: false,
            dark_mode: true,
            check_updates: true,
        }
    }
}

fn valid_domain(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'*'))
}

fn valid_cleaning_path(value: &str) -> bool {
    Path::new(value).is_absolute() && !value.chars().any(char::is_control)
}

fn normalized_values(
    values: &[String],
    label: &str,
    valid: impl Fn(&str) -> bool,
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for value in values {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if value.chars().any(char::is_control) || !valid(value) {
            return Err(tf(
                "Profilo non valido: {} «{}»",
                &[&label, &value],
            ));
        }
        if !out.iter().any(|existing| existing == value) {
            out.push(value.to_string());
        }
    }
    Ok(out)
}

impl UserProfile {
    /// Costruisce il profilo completo a partire dalle preferenze correnti.
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            version: PROFILE_VERSION,
            custom_blocked_domains: cfg.custom_blocked_domains.clone(),
            cleaning_paths: cfg.cleaning_paths.clone(),
            telemetry_guard_enabled: cfg.telemetry_guard_enabled,
            lang: i18n::code_of(cfg.lang).to_string(),
            quick_clean: cfg.quick_clean,
            dark_mode: cfg.dark_mode,
            check_updates: cfg.check_updates,
        }
    }

    /// Valida il profilo e lo applica in modo atomico a `cfg`.
    ///
    /// Se un solo campo non è valido la configurazione originale resta invariata:
    /// l'importazione non deve mai lasciare un profilo applicato a metà.
    pub fn apply_to_config(&self, cfg: &mut Config) -> Result<(), String> {
        if self.version != PROFILE_VERSION {
            return Err(tf(
                "Archivio non valido: {}",
                &[&format!("{} {}", t("Versione"), self.version)],
            ));
        }
        let lang = if self.lang.trim().is_empty() {
            cfg.lang
        } else {
            i18n::index_of(self.lang.trim()).ok_or_else(|| {
                tf("Profilo non valido: lingua «{}»", &[&self.lang])
            })?
        };
        let custom_blocked_domains = normalized_values(
            &self.custom_blocked_domains,
            "dominio",
            valid_domain,
        )?;
        let cleaning_paths = normalized_values(
            &self.cleaning_paths,
            "percorso",
            valid_cleaning_path,
        )?;

        let mut next = cfg.clone();
        next.lang = lang;
        next.quick_clean = self.quick_clean;
        next.dark_mode = self.dark_mode;
        next.check_updates = self.check_updates;
        next.telemetry_guard_enabled = self.telemetry_guard_enabled;
        next.custom_blocked_domains = custom_blocked_domains;
        next.cleaning_paths = cleaning_paths;
        *cfg = next;
        Ok(())
    }
}

/// Variante libera, utile ai chiamanti che non vogliono usare il metodo.
pub fn apply_profile_to_config(profile: &UserProfile, cfg: &mut Config) -> Result<(), String> {
    profile.apply_to_config(cfg)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn full_profile() -> UserProfile {
        UserProfile {
            version: PROFILE_VERSION,
            custom_blocked_domains: vec!["telemetry.example".into(), "ads.example".into()],
            cleaning_paths: vec!["/var/tmp/debutility-test".into(), "/home/test/cache".into()],
            telemetry_guard_enabled: false,
            lang: i18n::code_of(1).to_string(),
            quick_clean: true,
            dark_mode: false,
            check_updates: false,
        }
    }

    #[test]
    fn esportazione_e_importazione_conservano_il_profilo_completo() {
        let tmp = TempDir::new("profile-roundtrip");
        let path = tmp.join("profilo.toml");
        let profile = full_profile();

        export_profile_to_file(&profile, &path).expect("esportazione profilo");
        let text = fs::read_to_string(&path).expect("profilo scritto");
        assert!(text.contains("custom_blocked_domains"));
        assert!(text.contains("cleaning_paths"));
        assert!(text.contains("telemetry_guard_enabled = false"));
        assert!(text.contains("quick_clean = true"));
        assert!(text.contains("dark_mode = false"));
        assert!(text.contains("check_updates = false"));
        assert!(text.contains("lang ="));

        let imported = import_profile_from_file(&path).expect("importazione profilo");
        assert_eq!(imported, profile);
    }

    #[test]
    fn il_profilo_viene_costruito_dalle_preferenze_reali() {
        let mut cfg = Config::default();
        cfg.custom_blocked_domains = vec!["tracker.example".into()];
        cfg.cleaning_paths = vec!["/tmp/da-pulire".into()];
        cfg.telemetry_guard_enabled = false;
        cfg.quick_clean = true;
        // Tema e telemetry guard sono preferenze distinte: il vecchio export
        // scriveva il tema scuro nel campo del telemetry guard.
        cfg.dark_mode = true;
        cfg.check_updates = false;

        let profile = UserProfile::from_config(&cfg);
        assert_eq!(profile.custom_blocked_domains, cfg.custom_blocked_domains);
        assert_eq!(profile.cleaning_paths, cfg.cleaning_paths);
        assert_eq!(profile.telemetry_guard_enabled, cfg.telemetry_guard_enabled);
        assert!(profile.dark_mode, "il tema scuro non è il telemetry guard");
        assert!(profile.quick_clean);
        assert!(!profile.check_updates);
        assert_eq!(profile.lang, i18n::code_of(cfg.lang));
    }

    #[test]
    fn importazione_applica_tutte_le_preferenze_in_modo_atomico() {
        let mut cfg = Config::default();
        let mut profile = full_profile();
        profile.version = PROFILE_VERSION;

        apply_profile_to_config(&profile, &mut cfg).expect("profilo applicato");
        assert_eq!(cfg.custom_blocked_domains, profile.custom_blocked_domains);
        assert_eq!(cfg.cleaning_paths, profile.cleaning_paths);
        assert_eq!(cfg.telemetry_guard_enabled, profile.telemetry_guard_enabled);
        assert_eq!(cfg.quick_clean, profile.quick_clean);
        assert_eq!(cfg.dark_mode, profile.dark_mode);
        assert_eq!(cfg.check_updates, profile.check_updates);
        assert_eq!(i18n::code_of(cfg.lang), profile.lang);

        let mut invalid = profile.clone();
        invalid.lang = "lingua-inesistente".into();
        let before = cfg.clone();
        assert!(apply_profile_to_config(&invalid, &mut cfg).is_err());
        assert_eq!(cfg.lang, before.lang, "un errore non deve applicare metà profilo");

        let mut wrong_version = profile;
        wrong_version.version = 99;
        let before = cfg.clone();
        assert!(apply_profile_to_config(&wrong_version, &mut cfg).is_err());
        assert_eq!(cfg.lang, before.lang);
    }

    #[test]
    fn profilo_legacy_senza_nuovi_campi_resta_importabile() {
        let tmp = TempDir::new("profile-legacy");
        let path = tmp.join("vecchio.toml");
        fs::write(
            &path,
            "version = 1\ncustom_blocked_domains = []\ncleaning_paths = []\ntelemetry_guard_enabled = true\n",
        )
        .expect("profilo legacy");
        let profile = import_profile_from_file(&path).expect("import legacy");
        assert_eq!(profile.version, PROFILE_VERSION);
        assert!(profile.dark_mode);
        assert!(profile.check_updates);
    }
}
