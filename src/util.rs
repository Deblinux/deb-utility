use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

pub fn uid() -> u32 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|u| u.parse().ok())
        })
        // Valore sentinella: se non riusciamo a leggere l'UID non dobbiamo
        // considerarci root e avviare operazioni privilegiate.
        .unwrap_or(u32::MAX)
}

pub fn is_root() -> bool {
    uid() == 0
}

/// Costruisce il comando di sistema condiviso da `run_shell` e `run_stream`:
/// ambiente non interattivo e, se richiesto, elevazione tramite pkexec.
fn system_command(script: &str, privileged: bool) -> Command {
    let full = format!("export DEBIAN_FRONTEND=noninteractive LC_ALL=C; {script}");
    if privileged && !is_root() {
        // `pkexec` scrive i propri messaggi (es. `Request dismissed`) su stderr.
        // Avvolgendo l'elevazione in `sh` e redirigendo `2>&1`, anche
        // `run_stream` può riconoscere l'annullamento: con `stderr(Stdio::null())`
        // il messaggio andrebbe perso e la barra resterebbe bloccata.
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "exec pkexec sh -c \"$1\" 2>&1", "sh", &full]);
        cmd
    } else {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", &full]);
        cmd
    }
}

/// Esegue uno script di shell. Se `privileged` e non siamo root usa pkexec
/// (finestra grafica di richiesta password).
pub fn run_shell(script: &str, privileged: bool) -> (bool, String) {
    let mut cmd = system_command(script, privileged);
    match cmd.output() {
        Ok(o) => {
            let mut t = String::from_utf8_lossy(&o.stdout).to_string();
            t.push_str(&String::from_utf8_lossy(&o.stderr));
            (o.status.success(), t)
        }
        Err(e) => (false, format!("Impossibile eseguire il comando: {e}")),
    }
}

/// Espande il prefisso `~` nei percorsi digitati dall'utente nei campi di testo.
/// La shell non espande la tilde quando il percorso arriva come argomento.
pub fn expand_path(s: &str) -> String {
    let s = s.trim();
    if s == "~" {
        return home();
    }
    if let Some(rest) = s.strip_prefix("~/") {
        let h = home();
        if !h.is_empty() {
            return format!("{h}/{rest}");
        }
    }
    s.to_string()
}

pub fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

/// Racchiude una stringa tra apici singoli per la shell.
pub fn shq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Home dell'utente che ha avviato DebUtility.
///
/// Se il programma gira come root (pkexec/sudo), `$HOME` sarebbe `/root` e
/// tutte le operazioni sulla home finirebbero nel posto sbagliato: in quel
/// caso risolviamo la home dell'utente reale tramite `PKEXEC_UID`/`SUDO_USER`.
pub fn home() -> String {
    if is_root() {
        let accounts = [
            std::env::var("PKEXEC_UID").ok(),
            std::env::var("SUDO_USER").ok(),
        ];
        for account in accounts.into_iter().flatten() {
            if let Some(h) = home_for_account(&account) {
                return h;
            }
        }
    }
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| {
            if is_root() {
                "/root".to_string()
            } else {
                // Senza HOME, risolvere la home reale evita percorsi relativi
                // alla cartella corrente (pericolosi nelle operazioni di pulizia).
                home_for_account(&uid().to_string()).unwrap_or_default()
            }
        })
}

/// Campo di `getent passwd` per un uid numerico o un nome utente.
fn passwd_field(account: &str, index: usize) -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let account = account.trim();
    if account.is_empty() {
        return None;
    }
    let mut child = Command::new("getent")
        .args(["passwd", account])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let deadline = Instant::now() + Duration::from_secs(2);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => return None,
        }
    };
    if !status.success() {
        return None;
    }

    let mut stdout = String::new();
    child.stdout.take()?.read_to_string(&mut stdout).ok()?;
    stdout
        .lines()
        .next()
        .and_then(|line| line.split(':').nth(index))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Ricava la home di un utente (uid numerico o nome) da `getent passwd`.
fn home_for_account(account: &str) -> Option<String> {
    passwd_field(account, 5)
}

pub fn username() -> String {
    // Il nome utente non cambia durante la vita del processo: lo si risolve una
    // volta sola (da root richiede un processo `getent`, e veniva ripetuto a ogni frame).
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(resolve_username).clone()
}

fn resolve_username() -> String {
    // Con pkexec/sudo `$USER` è root: risolvere l'account reale evita di
    // leggere/modificare i gruppi (o generare chiavi) dell'utente sbagliato.
    if is_root() {
        for account in [
            std::env::var("PKEXEC_UID").ok(),
            std::env::var("SUDO_USER").ok(),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(name) = passwd_field(&account, 0) {
                return name;
            }
        }
    }
    std::env::var("USER")
        .ok()
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| run_shell("id -un", false).1.trim().to_string())
}

/// Apre il selettore di file del sistema (zenity, yad o kdialog).
/// Restituisce None se nessuno è installato, un elenco vuoto se l'utente annulla.
pub fn pick_paths(dirs: bool) -> Option<Vec<String>> {
    let script = if dirs {
        "if command -v zenity >/dev/null 2>&1; then zenity --file-selection --directory --multiple --separator='|' --filename=\"$HOME/\" 2>/dev/null; \
         elif command -v yad >/dev/null 2>&1; then yad --file --directory --multiple --separator='|' --filename=\"$HOME/\" 2>/dev/null; \
         elif command -v kdialog >/dev/null 2>&1; then kdialog --getexistingdirectory \"$HOME\" 2>/dev/null; \
         else echo '::NODIALOG::'; fi"
    } else {
        "if command -v zenity >/dev/null 2>&1; then zenity --file-selection --multiple --separator='|' --filename=\"$HOME/\" 2>/dev/null; \
         elif command -v yad >/dev/null 2>&1; then yad --file --multiple --separator='|' --filename=\"$HOME/\" 2>/dev/null; \
         elif command -v kdialog >/dev/null 2>&1; then kdialog --getopenfilename \"$HOME\" --multiple --separate-output 2>/dev/null; \
         else echo '::NODIALOG::'; fi"
    };
    let (_, out) = run_shell(script, false);
    if out.contains("::NODIALOG::") {
        return None;
    }
    Some(
        out.split(|c| c == '|' || c == '\n')
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
    )
}

/// Esegue uno script e comunica ogni riga di output appena compare.
/// `emit(testo, definitiva)`: definitiva = true se la riga è terminata da un a capo;
/// false per righe parziali o barre di avanzamento che verranno sostituite.
pub fn run_stream(script: &str, privileged: bool, mut emit: impl FnMut(&str, bool)) -> bool {
    use std::io::Read;
    use std::process::Stdio;
    // `exec 2>&1` manda stderr sullo stesso pipe di stdout: il resto della
    // costruzione del comando è identica a `run_shell`.
    let mut cmd = system_command(&format!("exec 2>&1; {script}"), privileged);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            emit(&format!("Impossibile eseguire il comando: {e}"), true);
            return false;
        }
    };
    let mut buf = [0u8; 4096];
    let mut cur: Vec<u8> = Vec::new();
    let mut last_partial: Option<String> = None;
    if let Some(mut out) = child.stdout.take() {
        loop {
            let n = match out.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            for &b in &buf[..n] {
                match b {
                    b'\n' => {
                        if cur.is_empty() {
                            if let Some(p) = last_partial.take() {
                                emit(&p, true);
                                continue;
                            }
                        }
                        emit(&String::from_utf8_lossy(&cur), true);
                        cur.clear();
                        last_partial = None;
                    }
                    b'\r' => {
                        if !cur.is_empty() {
                            let p = String::from_utf8_lossy(&cur).to_string();
                            emit(&p, false);
                            last_partial = Some(p);
                        }
                        cur.clear();
                    }
                    _ => cur.push(b),
                }
            }
            if !cur.is_empty() {
                emit(&String::from_utf8_lossy(&cur), false);
            }
        }
    }
    if !cur.is_empty() {
        emit(&String::from_utf8_lossy(&cur), true);
    } else if let Some(p) = last_partial.take() {
        // Output terminato con `\r`: committiamo anche l'ultima riga parziale.
        emit(&p, true);
    }
    child.wait().map(|s| s.success()).unwrap_or(false)
}

/// Riconosce un rifiuto o l'annullamento della finestra Polkit/pkexec.
///
/// I messaggi arrivano in inglese da pkexec (es. `Request dismissed`) e non
/// dipendono dalla lingua dell'interfaccia: il confronto è quindi sul testo
/// grezzo prodotto dal comando. Va usato solo per operazioni privilegiate,
/// altrimenti un normale `Permission denied` del filesystem sarebbe ambiguo.
pub fn is_privilege_cancelled(output: &str) -> bool {
    let low = output.to_lowercase();
    [
        "request dismissed",
        "dismissed",
        "not authorized",
        "authentication failed",
        "authentication failure",
        "authentication error",
        "cancelled by user",
        "canceled by user",
    ]
    .iter()
    .any(|needle| low.contains(needle))
}

/// Se DebUtility gira elevato, restituisce la cartella di stato all'utente
/// che ha richiesto l'elevazione: altrimenti la CLI `--user` non potrebbe
/// più leggere/scrivere lo stato.
pub fn chown_to_invoking_user(path: &Path) {
    if !is_root() {
        return;
    }
    // pkexec e sudo espongono variabili diverse: usare il primo pair valido.
    for (uid_var, gid_var) in [("PKEXEC_UID", "PKEXEC_GID"), ("SUDO_UID", "SUDO_GID")] {
        if let (Ok(uid), Ok(gid)) = (
            std::env::var(uid_var),
            std::env::var(gid_var),
        ) {
            if !uid.is_empty()
                && !gid.is_empty()
                && uid.bytes().all(|b| b.is_ascii_digit())
                && gid.bytes().all(|b| b.is_ascii_digit())
            {
                let _ = Command::new("chown")
                    .arg(format!("{uid}:{gid}"))
                    .arg(path)
                    .status();
                return;
            }
        }
    }
}

/// Cartella di stato per i dati scritti dalla modalità headless.
///
/// Usa `XDG_STATE_HOME/debutility` o `~/.local/state/debutility`; se la home non
/// è scrivibile ripiega su `~/.config/debutility` e infine su una cartella
/// privata in `/tmp`. Restituisce un errore esplicito se nessuna è utilizzabile.
pub fn state_dir() -> Result<PathBuf, String> {
    let home = home();
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(xdg) = std::env::var("XDG_STATE_HOME") {
        if xdg.starts_with('/') {
            candidates.push(PathBuf::from(xdg).join("debutility"));
        }
    }
    if !home.is_empty() {
        candidates.push(PathBuf::from(&home).join(".local/state/debutility"));
        candidates.push(PathBuf::from(&home).join(".config/debutility"));
    }
    candidates.push(PathBuf::from("/tmp").join(format!("debutility-state-{}", uid())));

    let mut last_error = String::new();
    for dir in candidates {
        match std::fs::create_dir_all(&dir) {
            Ok(()) => {
                // La cartella contiene lo stato della pulizia: solo l'utente
                // che la crea deve poterla leggere/scrivere.
                std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
                    .map_err(|e| format!("Impossibile proteggere {}: {e}", dir.display()))?;
                // Se l'app gira con pkexec la cartella è di root: restituirla
                // all'utente reale, altrimenti la CLI non può leggerla.
                chown_to_invoking_user(&dir);
                return Ok(dir);
            }
            Err(e) => last_error = format!("{}: {e}", dir.display()),
        }
    }
    Err(format!(
        "Impossibile creare una cartella di stato per DebUtility ({last_error})"
    ))
}

/// Cartelle di stato usate dalle versioni precedenti, lette in fallback.
///
/// Non vengono create né modificate: servono solo a recuperare `last-run.json`
/// e `last-run.log` scritti quando l'applicazione si chiamava debclean.
pub fn legacy_state_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(xdg) = std::env::var("XDG_STATE_HOME") {
        if xdg.starts_with('/') {
            dirs.push(PathBuf::from(xdg).join("debclean"));
        }
    }
    let home = home();
    if !home.is_empty() {
        dirs.push(PathBuf::from(&home).join(".local/state/debclean"));
        dirs.push(PathBuf::from(&home).join(".config/debclean"));
    }
    dirs.push(PathBuf::from("/tmp").join(format!("debclean-state-{}", uid())));
    dirs
}

/// Argomenti di `flatpak` per elencare gli aggiornamenti disponibili.
///
/// `--columns=application,version` è essenziale: senza di esso la prima
/// colonna è il nome localizzato dell'app (es. `Firefox`), non l'ID, e i
/// parser che leggono l'ID rischiano di contare zero aggiornamenti.
pub const FLATPAK_UPDATES_ARGS: [&str; 3] =
    ["remote-ls", "--updates", "--columns=application,version"];

/// Comando shell equivalente, condiviso con la scheda «Aggiornamenti».
pub const FLATPAK_UPDATES_SHELL: &str =
    "command -v flatpak >/dev/null 2>&1 && flatpak remote-ls --updates --columns=application,version 2>/dev/null";

/// Nome del file condiviso in cui la scheda «Aggiornamenti» pubblica i
/// conteggi APT/Flatpak letti dalla tray.
const UPDATE_COUNTS_FILE: &str = "update-counts";

/// Somma gli aggiornamenti APT e Flatpak in un unico totale.
///
/// Esempio: 3 pacchetti APT + 7 app Flatpak = 10 aggiornamenti disponibili.
pub fn combined_update_total(apt: usize, flatpak: usize) -> usize {
    apt.saturating_add(flatpak)
}

/// Conteggi pubblicati dalla scheda «Aggiornamenti» per la tray.
///
/// `None` significa «sorgente non ancora controllata»: la tray conserva il
/// valore che ha già rilevato con il proprio controllo periodico.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UpdateCounts {
    pub apt: Option<usize>,
    pub flatpak: Option<usize>,
    /// Secondi epoch dell'ultima scrittura: la tray scarta i valori più vecchi
    /// del proprio controllo periodico.
    pub updated_at: u64,
}

/// Secondi trascorsi dall'epoch UNIX (0 se l'orologio di sistema è invalido).
pub fn epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl UpdateCounts {
    pub fn new(apt: Option<usize>, flatpak: Option<usize>) -> Self {
        Self {
            apt,
            flatpak,
            updated_at: 0,
        }
    }

    /// Conteggi appena letti dalla scheda «Aggiornamenti».
    pub fn now(apt: Option<usize>, flatpak: Option<usize>) -> Self {
        Self {
            apt,
            flatpak,
            updated_at: epoch_secs(),
        }
    }

    /// Totale combinato delle sorgenti note.
    pub fn total(&self) -> usize {
        combined_update_total(self.apt.unwrap_or(0), self.flatpak.unwrap_or(0))
    }

    /// Formato stabile `apt=<n|->` / `flatpak=<n|->` / `updated=<epoch>`:
    /// niente dipendenze extra, così anche la tray leggera può decodificarlo.
    pub fn encode(&self) -> String {
        fn field(name: &str, value: Option<usize>) -> String {
            match value {
                Some(n) => format!("{name}={n}"),
                None => format!("{name}=-"),
            }
        }
        format!(
            "{}\n{}\nupdated={}\n",
            field("apt", self.apt),
            field("flatpak", self.flatpak),
            self.updated_at
        )
    }

    /// Legge il formato prodotto da [`UpdateCounts::encode`]. Restituisce
    /// `None` se il file non contiene alcun campo riconosciuto.
    pub fn decode(text: &str) -> Option<Self> {
        fn parse_field(value: &str) -> Option<Option<usize>> {
            let value = value.trim();
            if value == "-" {
                return Some(None);
            }
            value.parse::<usize>().ok().map(Some)
        }

        let mut counts = Self::default();
        let mut seen = false;
        for line in text.lines() {
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            // `updated` è un timestamp, non un conteggio: va letto a parte.
            if name.trim() == "updated" {
                if let Ok(secs) = value.trim().parse::<u64>() {
                    counts.updated_at = secs;
                }
                continue;
            }
            let Some(parsed) = parse_field(value) else {
                continue;
            };
            match name.trim() {
                "apt" => {
                    counts.apt = parsed;
                    seen = true;
                }
                "flatpak" => {
                    counts.flatpak = parsed;
                    seen = true;
                }
                _ => {}
            }
        }
        seen.then_some(counts)
    }
}

/// Percorso del file condiviso dei conteggi aggiornamenti.
pub fn update_counts_path() -> Result<PathBuf, String> {
    Ok(state_dir()?.join(UPDATE_COUNTS_FILE))
}

/// Pubblica i conteggi per la tray in modo atomico.
pub fn publish_update_counts(counts: UpdateCounts) -> Result<(), String> {
    let path = update_counts_path()?;
    write_atomic(&path, &counts.encode())?;
    // Se la GUI gira con pkexec il file nasce di root: la tray, che gira come
    // utente, deve poterlo leggere.
    chown_to_invoking_user(&path);
    Ok(())
}

/// Legge i conteggi pubblicati dalla GUI, se presenti e validi.
pub fn read_update_counts() -> Option<UpdateCounts> {
    let text = std::fs::read_to_string(update_counts_path().ok()?).ok()?;
    UpdateCounts::decode(&text)
}

/// Percorso della copia `.bak` di un file: il suffisso viene aggiunto al nome
/// completo, come fa `cp -p -n -- "$file" "$file.bak"` nella UI.
pub fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".bak");
    PathBuf::from(name)
}

/// Crea una copia di sicurezza `.bak` senza sovrascrivere quella esistente
/// (stessa semantica di `cp -n`). Usata quando DebUtility gira già come root;
/// negli altri casi la copia avviene dentro il job privilegiato.
pub fn create_backup(path: &Path) -> Result<PathBuf, String> {
    let backup = backup_path(path);
    if std::fs::symlink_metadata(&backup).is_ok() {
        return Ok(backup);
    }
    std::fs::copy(path, &backup)
        .map_err(|e| format!("Impossibile creare il backup {}: {e}", backup.display()))?;
    Ok(backup)
}

/// Contatore per distinguere più scritture avviate nello stesso istante.
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Scrive un file in modo atomico (scrittura temporanea + rename).
pub fn write_atomic(path: &Path, contents: &str) -> Result<(), String> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Impossibile creare {}: {e}", dir.display()))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(
        ".debutility-{}-{stamp}-{seq}.tmp",
        std::process::id()
    ));
    // create_new evita di seguire un link simbolico preesistente; mode(0o600)
    // impedisce che un file di stato privato diventi leggibile da tutti dopo
    // la rename.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("Impossibile creare {}: {e}", tmp.display()))?;
    if let Err(e) = file.write_all(contents.as_bytes()).and_then(|_| file.sync_all()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Impossibile scrivere {}: {e}", tmp.display()));
    }
    drop(file);
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let cleanup = std::fs::remove_file(&tmp)
                .err()
                .map(|c| format!("; impossibile rimuovere {}: {c}", tmp.display()))
                .unwrap_or_default();
            Err(format!(
                "Impossibile sostituire {}: {e}{cleanup}",
                path.display()
            ))
        }
    }
}

/// Data/ora leggibile per i file di stato. `date` è presente su ogni Debian;
/// se manca viene usato il timestamp epoch, sempre non ambiguo.
pub fn timestamp() -> String {
    Command::new("date")
        .arg("+%Y-%m-%d %H:%M:%S %z")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("epoch {secs}")
        })
}

fn executable_file(p: &Path) -> bool {
    std::fs::metadata(p)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// Eseguibile da mettere nell'unità systemd.
///
/// Usa il percorso del processo in esecuzione; se non è disponibile o non è
/// eseguibile cerca `debutility` nel PATH. Come ultima risorsa accetta anche il
/// vecchio eseguibile `debclean`, così le unità systemd precedenti restano
/// utilizzabili finché non vengono migrate.
pub fn debutility_executable() -> String {
    if let Ok(p) = std::env::current_exe() {
        if executable_file(&p) {
            return p.to_string_lossy().to_string();
        }
    }
    let mut legacy = None;
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(':').filter(|d| !d.is_empty()) {
            let candidate = Path::new(dir).join("debutility");
            if executable_file(&candidate) {
                return candidate.to_string_lossy().to_string();
            }
            if legacy.is_none() {
                let old = Path::new(dir).join("debclean");
                if executable_file(&old) {
                    legacy = Some(old.to_string_lossy().to_string());
                }
            }
        }
    }
    legacy.unwrap_or_else(|| "debutility".to_string())
}

/// Racchiude un argomento per `ExecStart=` secondo la sintassi systemd:
/// virgolette doppie, escape C-style e raddoppio di `%` (specifier).
pub fn systemd_arg(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '%' => out.push_str("%%"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Percorso dell'eseguibile `debutility-tray`, se disponibile accanto a
/// `debutility` o nel `PATH`. Usato dalla scheda Impostazioni per mostrare
/// l'opzione solo quando il binario è installato.
pub fn debutility_tray_executable() -> Option<PathBuf> {
    if let Ok(current) = std::env::current_exe() {
        if let Some(parent) = current.parent() {
            let sibling = parent.join("debutility-tray");
            if executable_file(&sibling) {
                return Some(sibling);
            }
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in path_var.split(':') {
            if dir.is_empty() {
                continue;
            }
            let candidate = Path::new(dir).join("debutility-tray");
            if executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// La sezione Impostazioni mostra la gestione della tray solo quando il binario
/// `debutility-tray` è installato (accanto a `debutility` o nel PATH).
pub fn debutility_tray_section_visible(exe: Option<&Path>) -> bool {
    exe.is_some()
}

/// Il pulsante di avvio della tray è attivo solo quando la tray non è già in
/// esecuzione: disabilitato (`false`) mentre un'istanza è attiva.
pub fn debutility_tray_start_sensitive(running: bool) -> bool {
    !running
}

/// Stato mostrato nella voce «Mostra l'icona nella barra di stato» della scheda
/// Impostazioni: `true` quando la tray è già in esecuzione oppure quando
/// l'utente l'ha abilitata.
///
/// Se la tray è attiva deve apparire abilitata anche quando il file di
/// autostart segnala `Hidden=true` (avvio manuale fuori dalla sessione o
/// disallineamento tra preferenza e istanza effettiva): in tal caso il toggle
/// resta coerente con la tray già attiva, e l'avvio passa dal lock di istanza
/// in `start_debutility_tray` che impedisce secondi avvii.
pub fn debutility_tray_show_state(running: bool) -> bool {
    running || debutility_tray_enabled()
}

/// Nome esatto dell'eseguibile della tray, usato per riconoscere il processo.
const DEBUTILITY_TRAY_NAME: &str = "debutility-tray";

/// Estrae lo stato (`R`, `S`, `Z`, ...) da una riga di `/proc/<pid>/stat`.
///
/// Il nome del processo è racchiuso tra parentesi e può contenere spazi e
/// parentesi: lo stato è quindi il primo campo dopo l'ultima `)`.
fn parse_proc_stat_state(stat: &str) -> Option<char> {
    let end = stat.rfind(')')?;
    stat.get(end + 1..)?.split_whitespace().next()?.chars().next()
}

fn proc_is_zombie(state: Option<char>) -> bool {
    matches!(state, Some('Z' | 'X' | 'x'))
}

/// Nome del file eseguibile di un processo, risolto da `/proc/<pid>/exe`.
///
/// Se il binario è stato sostituito durante un aggiornamento il link termina
/// con `" (deleted)"`: il suffisso non fa parte del nome.
fn proc_exe_name(proc_root: &Path, pid: &str) -> Option<String> {
    let target = std::fs::read_link(proc_root.join(pid).join("exe")).ok()?;
    let name = target.file_name()?.to_string_lossy().into_owned();
    Some(
        name.strip_suffix(" (deleted)")
            .unwrap_or(&name)
            .to_string(),
    )
}

/// `true` solo se il processo è vivo ed è riconoscibile come
/// `debutility-tray` (nome dell'eseguibile reale o `comm`).
///
/// Un processo terminato ma non ancora raccolto (zombie) resta visibile in
/// `/proc` con il vecchio `comm`: è proprio questo che faceva risultare la tray
/// attiva dopo la chiusura, quindi gli zombie vengono esclusi prima di
/// guardare il nome.
fn proc_is_live_debutility_tray(proc_root: &Path, pid: &str) -> bool {
    let stat = match std::fs::read_to_string(proc_root.join(pid).join("stat")) {
        Ok(stat) => stat,
        Err(_) => return false,
    };
    if proc_is_zombie(parse_proc_stat_state(&stat)) {
        return false;
    }
    if proc_exe_name(proc_root, pid).as_deref() == Some(DEBUTILITY_TRAY_NAME) {
        return true;
    }
    // Alcune installazioni avviano la tray tramite un link o un wrapper: in
    // quel caso il nome reale dell'eseguibile può differire, ma `comm` resta
    // quello del file invocato. Lo zombie è già stato escluso sopra.
    std::fs::read_to_string(proc_root.join(pid).join("comm"))
        .map(|comm| comm.trim() == DEBUTILITY_TRAY_NAME)
        .unwrap_or(false)
}

/// PID (come stringhe) dei processi `debutility-tray` realmente attivi.
fn live_debutility_tray_pids_in(proc_root: &Path) -> Vec<String> {
    let mut pids = Vec::new();
    let Ok(entries) = std::fs::read_dir(proc_root) else {
        return pids;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid = name.to_string_lossy();
        if !pid.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if proc_is_live_debutility_tray(proc_root, &pid) {
            pids.push(pid.into_owned());
        }
    }
    pids
}

/// Percorsi del lock di istanza singola usato da `debutility-tray`
/// (`debutility-tray-<uid>.sock`, vedi `src/tray.rs`).
///
/// `xdg_runtime_dir` e `home` sono parametri per restare puri nei test.
fn debutility_tray_lock_paths_in(
    xdg_runtime_dir: Option<&Path>,
    home: Option<&Path>,
    uid: u32,
) -> Vec<PathBuf> {
    let name = format!("{DEBUTILITY_TRAY_NAME}-{uid}.sock");
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Some(dir) = xdg_runtime_dir.filter(|dir| dir.is_absolute()) {
        paths.push(dir.join(&name));
    }
    if let Some(home) = home.filter(|home| !home.as_os_str().is_empty()) {
        let candidate = home.join(".cache").join("debutility").join(&name);
        if !paths.contains(&candidate) {
            paths.push(candidate);
        }
    }
    paths
}

fn debutility_tray_lock_paths() -> Vec<PathBuf> {
    let xdg = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    // `src/tray.rs` usa direttamente `$HOME` per il lock: replicarlo evita di
    // cercare il socket nella home sbagliata quando la GUI gira elevata.
    let home = std::env::var_os("HOME").map(PathBuf::from);
    debutility_tray_lock_paths_in(xdg.as_deref(), home.as_deref(), uid())
}

/// `true` se il lock di istanza accetta connessioni. Un file socket rimasto su
/// disco dopo un'uscita anomala non risponde (ECONNREFUSED) e non conta.
fn tray_lock_is_live(path: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(path).is_ok()
}

/// `true` se un vero processo `debutility-tray` è attivo.
///
/// Il controllo non usa `pgrep -f` (che confonderebbe la GUI o la riga di
/// comando di un editor con la tray) e non si fida dei soli file lock rimasti
/// su disco: guarda l'eseguibile reale in `/proc` e, in aggiunta, verifica che
/// il lock di istanza della tray sia vivo.
pub fn debutility_tray_running() -> bool {
    if !live_debutility_tray_pids_in(Path::new("/proc")).is_empty() {
        return true;
    }
    debutility_tray_lock_paths()
        .iter()
        .any(|path| tray_lock_is_live(path))
}

/// Avvia `debutility-tray` se non è già attivo, evitando istanze duplicate.
///
/// Il controllo iniziale e l'attesa del lock di istanza (`debutility-tray-
/// <uid>.sock`) rendono innocuo anche un doppio clic ravvicinato.
pub fn start_debutility_tray() -> Result<(), String> {
    if debutility_tray_running() {
        return Ok(());
    }
    let exe = debutility_tray_executable()
        .ok_or_else(|| "eseguibile debutility-tray non trovato".to_string())?;
    let mut child = std::process::Command::new(&exe)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("impossibile avviare debutility-tray: {e}"))?;
    // Attende che l'istanza prenda il lock: segnala subito un avvio fallito e
    // impedisce che un secondo avvio parta prima che la prima tray sia pronta.
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
    loop {
        if debutility_tray_running() {
            return Ok(());
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                // Un'altra istanza potrebbe aver vinto il lock nel frattempo.
                if debutility_tray_running() {
                    return Ok(());
                }
                return Err(format!(
                    "debutility-tray è terminato durante l'avvio ({status})"
                ));
            }
            Ok(None) => {}
            Err(_) => {}
        }
        if std::time::Instant::now() >= deadline {
            // Il processo è ancora vivo ma lento a registrare il lock: non è un
            // errore, il lock impedirà comunque avvii duplicati.
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

/// Termina tutte le istanze in esecuzione di `debutility-tray`.
///
/// Dopo SIGTERM attende la chiusura effettiva e forza con SIGKILL solo i
/// processi ancora vivi, così al ritorno lo stato risulta già aggiornato.
pub fn stop_debutility_tray() {
    let pids = live_debutility_tray_pids_in(Path::new("/proc"));
    if pids.is_empty() {
        return;
    }
    for pid in &pids {
        let _ = Command::new("kill").arg(pid).status();
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
    while std::time::Instant::now() < deadline {
        if !debutility_tray_running() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    for pid in live_debutility_tray_pids_in(Path::new("/proc")) {
        let _ = Command::new("kill").args(["-KILL", pid.as_str()]).status();
    }
}

/// Marcatore delle righe gestite da DebUtility in `~/.icewm/startup`.
const DEBUTILITY_TRAY_ICEWM_MARKER: &str = "DebUtility";

/// Percorso del file di autostart utente di `debutility-tray`.
pub fn debutility_tray_desktop_path() -> PathBuf {
    PathBuf::from(home()).join(".config").join("autostart").join("debutility-tray.desktop")
}

/// Percorso del file di avvio di IceWM, se usato.
pub fn debutility_tray_icewm_startup_path() -> PathBuf {
    PathBuf::from(home()).join(".icewm").join("startup")
}

/// `true` se la directory `~/.icewm` esiste oppure viene rilevata una sessione
/// IceWM tramite le variabili d'ambiente.
pub fn debutility_tray_icewm_available() -> bool {
    if Path::new(&home()).join(".icewm").exists() {
        return true;
    }
    for key in ["XDG_CURRENT_DESKTOP", "DESKTOP_SESSION", "XDG_SESSION_DESKTOP"] {
        if let Ok(value) = std::env::var(key) {
            if value.to_lowercase().contains("icewm") {
                return true;
            }
        }
    }
    false
}

/// `true` se il tray è abilitato per l'utente (file presente e non `Hidden=true`,
/// oppure riga attiva in `~/.icewm/startup`).
pub fn debutility_tray_enabled() -> bool {
    let desktop_enabled = match std::fs::read_to_string(debutility_tray_desktop_path()) {
        Ok(text) => !text
            .lines()
            .any(|line| line.trim().eq_ignore_ascii_case("Hidden=true")),
        Err(_) => false,
    };
    let icewm_enabled = if debutility_tray_icewm_available() {
        std::fs::read_to_string(debutility_tray_icewm_startup_path())
            .map(|text| {
                text.lines().any(|line| {
                    let trimmed = line.trim();
                    !trimmed.starts_with('#')
                        && trimmed.contains("debutility-tray")
                        && trimmed.contains(DEBUTILITY_TRAY_ICEWM_MARKER)
                })
            })
            .unwrap_or(false)
    } else {
        false
    };
    desktop_enabled || icewm_enabled
}

/// Crea o aggiorna `~/.config/autostart/debutility-tray.desktop` con lo stato
/// richiesto, senza privilegi di root (la cartella è nella home dell'utente).
pub fn set_debutility_tray_autostart(enabled: bool, tray_exec: &Path) -> Result<(), String> {
    let path = debutility_tray_desktop_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("impossibile creare {}: {e}", parent.display()))?;
    }
    let content = format!(
        "[Desktop Entry]\nType=Application\nName=debutility-tray\nExec={}\nTerminal=false\nX-GNOME-Autostart-enabled={}\nHidden={}\n",
        tray_exec.display(),
        if enabled { "true" } else { "false" },
        if enabled { "false" } else { "true" }
    );
    std::fs::write(&path, content)
        .map_err(|e| format!("impossibile scrivere {}: {e}", path.display()))?;
    chown_to_invoking_user(&path);

    // Supporto aggiuntivo per sessioni IceWM pure: aggiorna ~/.icewm/startup
    // solo se la directory esiste o viene rilevata una sessione IceWM.
    if debutility_tray_icewm_available() {
        let startup_path = debutility_tray_icewm_startup_path();
        if let Some(parent) = startup_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("impossibile creare {}: {e}", parent.display()))?;
        }
        let mut lines: Vec<String> = if startup_path.exists() {
            std::fs::read_to_string(&startup_path)
                .map_err(|e| format!("impossibile leggere {}: {e}", startup_path.display()))?
                .lines()
                .map(|l| l.to_string())
                .collect()
        } else {
            Vec::new()
        };
        // Rimuovi sempre le righe già gestite da DebUtility (anche vecchie righe con debutility-tray).
        let managed_comment = format!("# {}", DEBUTILITY_TRAY_ICEWM_MARKER);
        lines.retain(|line| {
            !(line.contains(&managed_comment) || line.contains(DEBUTILITY_TRAY_NAME))
        });
        if enabled {
            let tray_line = format!(
                "{} >/dev/null 2>&1 & # {}",
                tray_exec.display(),
                DEBUTILITY_TRAY_ICEWM_MARKER
            );
            // Inserisci prima dell'ultima riga "exit" / "exit 0" (trim), altrimenti accoda.
            let exit_idx = lines.iter().rposition(|line| {
                let t = line.trim();
                t == "exit" || t == "exit 0"
            });
            if let Some(idx) = exit_idx {
                lines.insert(idx, tray_line);
            } else {
                lines.push(tray_line);
            }
        }
        let new_content = if lines.is_empty() {
            String::new()
        } else {
            format!("{}\n", lines.join("\n"))
        };
        std::fs::write(&startup_path, new_content)
            .map_err(|e| format!("impossibile scrivere {}: {e}", startup_path.display()))?;
        // Mantieni il bit eseguibile (+x) richiesto da IceWM.
        if let Ok(meta) = std::fs::metadata(&startup_path) {
            let mut perms = meta.permissions();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                perms.set_mode(perms.mode() | 0o111);
            }
            let _ = std::fs::set_permissions(&startup_path, perms);
        }
        chown_to_invoking_user(&startup_path);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cartella univoca per test: due test paralleli non devono condividere
    /// (né rimuovere a vicenda) la stessa directory temporanea.
    fn temp_test_dir() -> crate::test_support::TempDir {
        crate::test_support::TempDir::new("util-write-atomic")
    }

    fn leftover_temps(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .expect("cartella di test leggibile")
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(".tmp")))
            .collect()
    }

    #[test]
    fn write_atomic_sostituisce_il_file_senza_lasciare_temporanei() {
        let tmp = temp_test_dir();
        let path = tmp.join("stato.json");

        write_atomic(&path, "primo").expect("prima scrittura");
        assert_eq!(std::fs::read_to_string(&path).expect("file scritto"), "primo");
        write_atomic(&path, "secondo").expect("seconda scrittura");
        assert_eq!(std::fs::read_to_string(&path).expect("file aggiornato"), "secondo");
        assert!(leftover_temps(&tmp.path).is_empty(), "nessun .tmp dopo la rename");
    }

    #[test]
    fn write_atomic_ripulisce_il_temporaneo_se_la_rename_fallisce() {
        let tmp = temp_test_dir();
        let target = tmp.join("destinazione");
        std::fs::create_dir(&target).expect("directory di destinazione");

        assert!(write_atomic(&target, "contenuto").is_err());
        assert!(leftover_temps(&tmp.path).is_empty(), "nessun .tmp dopo l'errore");
    }

    #[test]
    fn conteggio_combinato_apt_e_flatpak() {
        assert_eq!(combined_update_total(3, 7), 10);
        assert_eq!(combined_update_total(0, 0), 0);
        assert_eq!(combined_update_total(4, 0), 4);
        assert_eq!(combined_update_total(0, 5), 5);
        assert_eq!(combined_update_total(usize::MAX, 1), usize::MAX);
    }

    #[test]
    fn comando_flatpak_condiviso_usa_colonne_stabili() {
        // GUI e tray devono chiedere le stesse colonne: senza
        // `--columns=application,version` la prima colonna è il nome
        // localizzato e i conteggi possono divergere.
        assert!(FLATPAK_UPDATES_ARGS.contains(&"--columns=application,version"));
        assert!(FLATPAK_UPDATES_SHELL.contains("flatpak remote-ls --updates"));
        assert!(FLATPAK_UPDATES_SHELL.contains("--columns=application,version"));
    }

    #[test]
    fn conteggi_aggiornamenti_serializzati_e_riletti() {
        let entrambi = UpdateCounts::new(Some(3), Some(7));
        assert_eq!(entrambi.total(), 10);
        assert_eq!(UpdateCounts::decode(&entrambi.encode()), Some(entrambi));

        let solo_apt = UpdateCounts::new(Some(2), None);
        assert_eq!(solo_apt.total(), 2);
        assert_eq!(UpdateCounts::decode(&solo_apt.encode()), Some(solo_apt));

        let vuoto = UpdateCounts::default();
        assert_eq!(vuoto.total(), 0);
        assert_eq!(UpdateCounts::decode(""), None);
        assert_eq!(UpdateCounts::decode("riga non valida"), None);
        // Un campo corrotto non deve impedire la lettura dell'altro.
        assert_eq!(
            UpdateCounts::decode("apt=non-numerico\nflatpak=4\n"),
            Some(UpdateCounts::new(None, Some(4)))
        );
        // Il timestamp viene conservato e riletto.
        let con_tempo = UpdateCounts::decode("apt=1\nflatpak=2\nupdated=1700000000\n")
            .expect("campi validi");
        assert_eq!(con_tempo.updated_at, 1_700_000_000);
        assert_eq!(con_tempo.total(), 3);
        // `now` produce un timestamp utilizzabile per l'ordinamento.
        let adesso = UpdateCounts::now(Some(1), Some(1));
        assert!(adesso.updated_at > 0);
    }

    #[test]
    fn run_stream_separa_righe_parziali_e_definitive() {
        let mut events = Vec::new();
        let ok = run_stream(
            "printf 'prima\\n'; printf 'avanzamento\\r'; printf 'fatto\\n'",
            false,
            |line, commit| events.push((line.to_string(), commit)),
        );

        assert!(ok, "script con successo");
        assert!(events.iter().any(|(l, c)| l == "prima" && *c));
        assert!(events.iter().any(|(l, c)| l == "fatto" && *c));
        assert!(events.iter().any(|(l, c)| l == "avanzamento" && !*c));
    }

    #[test]
    fn run_stream_committa_anche_la_parziale_finale() {
        let mut events = Vec::new();
        let ok = run_stream("printf 'finale\\r'", false, |line, commit| {
            events.push((line.to_string(), commit));
        });

        assert!(ok, "script con successo");
        assert!(events.iter().any(|(l, c)| l == "finale" && *c));
    }

    #[test]
    fn run_stream_riporta_il_fallimento_dello_script() {
        assert!(!run_stream("exit 3", false, |_, _| {}));
    }

    #[test]
    fn riconosce_annullamento_e_rifiuto_di_pkexec() {
        // Messaggi reali prodotti da pkexec/Polkit quando l'utente chiude la
        // finestra o non concede l'autorizzazione.
        assert!(is_privilege_cancelled(
            "Error executing command as another user: Request dismissed"
        ));
        assert!(is_privilege_cancelled(
            "Error executing command as another user: Not authorized"
        ));
        assert!(is_privilege_cancelled("polkit: authentication failed"));
        assert!(is_privilege_cancelled("Operation cancelled by user"));
    }

    #[test]
    fn non_scambia_un_errore_qualsiasi_per_annullamento() {
        assert!(!is_privilege_cancelled(""));
        assert!(!is_privilege_cancelled("E: Unable to locate package foo"));
        assert!(!is_privilege_cancelled("dpkg: error processing archive"));
        assert!(!is_privilege_cancelled("Permission denied"));
        assert!(!is_privilege_cancelled("rm: cannot remove '/etc/foo': Permission denied"));
    }

    #[test]
    fn helper_di_sistema_esporta_ambiente_noninterattivo() {
        let script = "test \"$DEBIAN_FRONTEND\" = noninteractive && test \"$LC_ALL\" = C";
        assert!(system_command(script, false)
            .status()
            .map(|s| s.success())
            .unwrap_or(false));
    }

     fn fake_proc_entry(
         proc_root: &Path,
         pid: &str,
         comm: &str,
         state: char,
         exe: Option<&Path>,
     ) {
         let dir = proc_root.join(pid);
         std::fs::create_dir_all(&dir).unwrap();
         std::fs::write(dir.join("stat"), format!("{pid} ({comm}) {state} 1 1 1\n"))
             .unwrap();
         std::fs::write(dir.join("comm"), format!("{comm}\n")).unwrap();
         if let Some(exe) = exe {
             std::os::unix::fs::symlink(exe, dir.join("exe")).unwrap();
         }
     }

     #[test]
     fn solo_processi_vivi_con_eseguibile_tray_contano() {
         let tmp = crate::test_support::TempDir::new("tray-proc");
         let proc_root = tmp.path.join("proc");
         std::fs::create_dir_all(&proc_root).unwrap();
         let tray_exe = tmp.path.join("debutility-tray");
         std::fs::write(&tray_exe, "").unwrap();
         let gui_exe = tmp.path.join("debutility");
         std::fs::write(&gui_exe, "").unwrap();

         fake_proc_entry(&proc_root, "100", "debutility-tray", 'S', Some(&tray_exe));
         // Zombie: conserva il vecchio comm ma il processo è terminato.
         fake_proc_entry(&proc_root, "101", "debutility-tray", 'Z', Some(&tray_exe));
         // GUI di DebUtility: nome diverso, non è la tray.
         fake_proc_entry(&proc_root, "102", "debutility", 'S', Some(&gui_exe));
         // `/proc/<pid>/exe` non leggibile: si usa comm, ma solo se vivo.
         fake_proc_entry(&proc_root, "103", "debutility-tray", 'S', None);
         // Voci non numeriche presenti in /proc.
         std::fs::create_dir_all(proc_root.join("net")).unwrap();

         let pids = live_debutility_tray_pids_in(&proc_root);
         assert_eq!(pids.len(), 2, "solo i processi vivi e reali: {pids:?}");
         assert!(pids.contains(&"100".to_string()));
         assert!(pids.contains(&"103".to_string()));
         assert!(!pids.contains(&"101".to_string()), "lo zombie non conta");
         assert!(!pids.contains(&"102".to_string()), "la GUI non è la tray");
     }

     #[test]
     fn stato_processo_estratto_anche_con_parentesi_nel_nome() {
         assert_eq!(
             parse_proc_stat_state("42 (debutility-tray) S 1 2 3"),
             Some('S')
         );
         assert_eq!(
             parse_proc_stat_state("42 (nome (strano)) Z 1"),
             Some('Z')
         );
         assert_eq!(parse_proc_stat_state("riga non valida"), None);
     }

     #[test]
     fn lock_di_istanza_conta_solo_se_il_listener_e_attivo() {
         let tmp = crate::test_support::TempDir::new("tray-lock");
         assert!(!tray_lock_is_live(&tmp.path.join("manca.sock")));

         let stale = tmp.path.join("stale.sock");
         std::fs::write(&stale, "").unwrap();
         assert!(
             !tray_lock_is_live(&stale),
             "un file lock residuo non è un'istanza attiva"
         );

         let live = tmp.path.join("live.sock");
         let _listener = std::os::unix::net::UnixListener::bind(&live).unwrap();
         assert!(tray_lock_is_live(&live));

         let paths = debutility_tray_lock_paths_in(
             Some(Path::new("/run/user/1000")),
             Some(Path::new("/home/mario")),
             1000,
         );
         assert_eq!(
             paths,
             vec![
                 PathBuf::from("/run/user/1000/debutility-tray-1000.sock"),
                 PathBuf::from("/home/mario/.cache/debutility/debutility-tray-1000.sock"),
             ]
         );
     }

     #[test]
     fn avvio_e_checkbox_riflettono_lo_stato_della_tray() {
         assert!(debutility_tray_start_sensitive(false));
         assert!(!debutility_tray_start_sensitive(true));
         assert!(debutility_tray_show_state(true));

         let tmp = crate::test_support::TempDir::new("tray-toggle");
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
         assert!(
             !debutility_tray_show_state(false),
             "senza autostart e senza processo la tray è spenta"
         );
     }

     #[test]
     fn debutility_tray_assente_non_genera_avviso() {
         let mut guard = crate::test_support::EnvGuard::new(&["PATH"]);
         guard.set("PATH", "");
         assert!(
             debutility_tray_executable().is_none(),
             "senza binario disponibile non deve essere segnalata la tray"
         );
     }


     #[test]
     fn icewm_startup_gestisce_abilitazione_disabilitazione() {
         let tmp = crate::test_support::TempDir::new("icewm-startup");
         let mut guard = crate::test_support::EnvGuard::new(&["HOME", "PATH", "XDG_CURRENT_DESKTOP"]);
         guard.set("HOME", tmp.path.to_str().unwrap());
         guard.remove("XDG_CURRENT_DESKTOP");
         // Crea la directory ~/.icewm per rendere disponibile il supporto.
         std::fs::create_dir_all(tmp.path.join(".icewm")).unwrap();
         let tray_exec = tmp.path.join("debutility-tray");
         std::fs::write(&tray_exec, "").unwrap();

         // Abilitazione: crea/aggiorna startup, una sola riga gestita, +x.
         set_debutility_tray_autostart(true, &tray_exec).unwrap();
         let startup = debutility_tray_icewm_startup_path();
         let content = std::fs::read_to_string(&startup).unwrap();
         assert!(content.contains("debutility-tray"));
         assert!(content.contains("DebUtility"));
         assert_eq!(content.matches("DebUtility").count(), 1);
         #[cfg(unix)]
         {
             use std::os::unix::fs::PermissionsExt;
             let mode = std::fs::metadata(&startup).unwrap().permissions().mode();
             assert!(mode & 0o111 != 0, "startup deve essere eseguibile");
         }
         assert!(debutility_tray_enabled());

         // Seconda abilitazione: nessun duplicato.
         set_debutility_tray_autostart(true, &tray_exec).unwrap();
         let content2 = std::fs::read_to_string(&startup).unwrap();
         assert_eq!(content2.matches("DebUtility").count(), 1);

         // Disabilitazione: rimuove la riga gestita.
         set_debutility_tray_autostart(false, &tray_exec).unwrap();
         let content3 = std::fs::read_to_string(&startup).unwrap();
         assert!(!content3.contains("DebUtility"));
         assert!(!debutility_tray_enabled());
     }

    #[test]
    fn icewm_startup_inserisce_riga_prima_di_exit_zero() {
        let tmp = crate::test_support::TempDir::new("icewm-startup-exit-zero");
        let mut guard = crate::test_support::EnvGuard::new(&["HOME", "PATH", "XDG_CURRENT_DESKTOP"]);
        guard.set("HOME", tmp.path.to_str().unwrap());
        guard.remove("XDG_CURRENT_DESKTOP");
        std::fs::create_dir_all(tmp.path.join(".icewm")).unwrap();

        let tray_exec = tmp.path.join("debutility-tray");
        let startup = debutility_tray_icewm_startup_path();
        // Script con "exit 0" finale, spazi iniziali/finali e una vecchia riga gestita.
        std::fs::write(
            &startup,
            "#!/bin/sh\necho avvio\n/path/old-debutility-tray & # DebUtility\n  exit 0  \n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&startup, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        set_debutility_tray_autostart(true, &tray_exec).unwrap();
        let content = std::fs::read_to_string(&startup).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 4, "la vecchia riga deve essere sostituita, non duplicata");
        assert!(
            lines[2].contains(&tray_exec.display().to_string())
                && lines[2].contains("# DebUtility"),
            "la riga della tray deve precedere exit 0: {content:?}"
        );
        assert_eq!(lines[3].trim(), "exit 0", "exit 0 deve restare l'ultima riga");
        assert_eq!(content.matches("# DebUtility").count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&startup).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755, "i permessi di startup vanno preservati");
        }

        // La disattivazione rimuove solo la riga gestita, senza toccare exit 0.
        set_debutility_tray_autostart(false, &tray_exec).unwrap();
        let disabled = std::fs::read_to_string(&startup).unwrap();
        assert_eq!(disabled.lines().last().unwrap().trim(), "exit 0");
        assert!(!disabled.contains("# DebUtility"));
        assert!(!disabled.contains("debutility-tray"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&startup).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
    }

}
