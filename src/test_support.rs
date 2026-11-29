//! Infrastruttura comune ai test: variabili d'ambiente isolate e cartelle
//! temporanee univoche. Compilata solo con `cfg(test)`, mai nel binario finale.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

/// Le variabili d'ambiente sono globali: tutti i test che le toccano devono
/// prendere questo lock, altrimenti `cargo test` può eseguirli in parallelo.
pub static ENV_LOCK: Mutex<()> = Mutex::new(());

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Salva le variabili indicate, permette di modificarle e le ripristina alla
/// fine del test (anche in caso di panic).
pub struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<OsString>)>,
}

impl EnvGuard {
    pub fn new(vars: &[&'static str]) -> Self {
        let lock = ENV_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let saved = vars
            .iter()
            .map(|key| ((*key).to_string(), std::env::var_os(key)))
            .collect();
        Self { _lock: lock, saved }
    }

    /// Registra il valore originale anche per chiavi non dichiarate in `new`,
    /// così nessuna modifica sopravvive al test.
    fn remember(&mut self, key: &str) {
        if !self.saved.iter().any(|(k, _)| k == key) {
            self.saved.push((key.to_string(), std::env::var_os(key)));
        }
    }

    pub fn set(&mut self, key: &str, value: &str) {
        self.remember(key);
        std::env::set_var(key, value);
    }

    pub fn remove(&mut self, key: &str) {
        self.remember(key);
        std::env::remove_var(key);
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        // In ordine inverso: l'ultima modifica viene annullata per prima.
        for (key, value) in self.saved.iter().rev() {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

/// Cartella univoca sotto `std::env::temp_dir()`, rimossa alla fine del test.
/// Nessun test scrive nella home reale, in `/etc` o in percorsi di sistema.
pub struct TempDir {
    pub path: PathBuf,
}

impl TempDir {
    pub fn new(label: &str) -> Self {
        // L'etichetta è solo informativa: non può introdurre separatori di
        // percorso né `..`, altrimenti la cartella uscirebbe dalla temp dir.
        let label: String = label
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let label = if label.is_empty() { "test".to_string() } else { label };
        let base = std::env::temp_dir();
        let pid = std::process::id();
        for _ in 0..10_000 {
            let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!("debutility-test-{pid}-{seq}-{label}"));
            if std::fs::create_dir(&path).is_ok() {
                return Self { path };
            }
        }
        panic!("impossibile creare una cartella temporanea di test per {label}");
    }

    pub fn join(&self, parts: &str) -> PathBuf {
        self.path.join(parts)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_guard_ripristina_anche_le_chiavi_dinamiche() {
        const KEY: &str = "DEBUTILITY_TEST_GUARD_DYNAMIC";
        let original = std::env::var_os(KEY);
        {
            let mut guard = EnvGuard::new(&[]);
            guard.set(KEY, "valore");
            assert_eq!(std::env::var(KEY).as_deref(), Ok("valore"));
            guard.remove(KEY);
            assert!(std::env::var_os(KEY).is_none());
        }
        assert_eq!(std::env::var_os(KEY), original);
    }

    #[test]
    fn temp_dir_resta_isolata_e_viene_rimossa() {
        let tmp = TempDir::new("../escape");
        assert!(tmp.path.starts_with(std::env::temp_dir()));
        std::fs::write(tmp.join("file.txt"), "contenuto").expect("file nella temp dir");
        let path = tmp.path.clone();
        drop(tmp);
        assert!(!path.exists(), "la cartella temporanea deve essere rimossa");
    }
}
