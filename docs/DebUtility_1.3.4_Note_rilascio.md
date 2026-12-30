# DebUtility 1.3.4 — note di rilascio

## Novità rispetto alla 1.3.3
- **Pacchetti Snap (`src/snap.rs` e scheda dedicata)**: migliorata la presentazione degli aggiornamenti con formato `vOLD -> vNEW`, dimensione del download (quando disponibile) e revisione all'hover, insieme alla gestione di `hold` e al fallback senza `snapd`/`pkexec`.
- **Hot-reload degli errori di lingua (`SnapError`)**: i messaggi di errore e di stato del modulo Snap si aggiornano immediatamente al cambio lingua senza richiedere riavvii o riaperture.
- **Allineamento traduzioni e documentazione**: allineamento completo delle traduzioni (2060/2060 chiavi, 0 colonne errate su 11 lingue) e aggiornamento della guida PDF (`DebUtility_1.3.4_Guida_completa.pdf`).
- **Verifica**: suite `cargo test --bin debutility` verde (128/128 test superati) e controllo visivo/testuale della release `1.3.4`.

## Novità rispetto alla 1.3.2
- **Modulo Snap e scheda dedicata**: integrazione di `src/snap.rs` con parsing di `snap list` e `snap refresh --list`, validazione dei nomi, riconoscimento di `hold` e di `snapd` spento, insieme alla pulizia di `ui_snaps` in `src/main.rs`.
- **Fallback senza `snapd`**: la scheda **Pacchetti Snap** gestisce l'assenza di `snap`/`snapd` con un avviso dedicato senza blocchi o panic, mantenendo disabilitati i controlli non applicabili.
- **Verifica**: suite `cargo test --bin debutility` verde (128/128 test superati, inclusi i 5 test di `snap::`), compilazione verificata e controllo visivo del fallback in GUI.

## Novità rispetto alla 1.3.1 / 1.3.2
- **Sicurezza dei symlink in Pulizia**: in `src/pages_clean.rs` la scansione (`orphan_configs_card`) e la rimozione usano `symlink_metadata` e `file_type().is_symlink()` per evitare di seguire o eliminare collegamenti simbolici.
- **Timeout e fallback su `home()` / `passwd_field`**: in `src/util.rs` la lettura tramite `getent` ha un timeout di 2 secondi (`spawn()`, `try_wait()` e terminazione del processo figlio in caso di blocco) con fallback più robusti per `HOME` mancante o utente `root`.
- **Isolamento dei test sull'ambiente**: introdotto `EnvGuard` in `src/test_support.rs` con mutex globale (`OnceLock`, recupero da poison e ripristino RAII) per l'esecuzione affidabile dei test in parallelo.
- **Verifica**: suite `cargo test --bin debutility` verde (123/123 test superati); i warning preesistenti di Clippy su altri moduli sono stati mantenuti fuori dal perimetro della release.

## Novità rispetto alla 1.0.0
- Supporto a sistemi senza systemd (SysVinit/OpenRC: MX Linux, antiX, Devuan): servizi, log, controlli di salute e Fixer usano `service`, `/var/log/*` o `dmesg`.
- Nuova scheda **Lingua di sistema** (gruppo SISTEMA): genera e imposta il locale (`locale-gen`, `localectl`).
- Annullamento della finestra pkexec/Polkit gestito in modo uniforme: messaggio unico, barra di avanzamento chiusa subito.
- Tray: totale combinato APT + Flatpak, icona di segnalazione, sincronizzazione con la scheda Aggiornamenti.
- Esporta/Importa profilo funzionanti (validazione e applicazione atomica); File shredder con percorsi protetti e conferma con elenco completo; Backup repository senza `chown -R`; script repository POSIX (niente `pipefail`); ritardo autostart con `sh -c`.
- Validazione dei font di sistema prima di caricarli (evita panic su alcune derivate).

## Correzioni delle revisioni precedenti (1.3.0)
- Pulizia di sistema: i comandi privilegiati non si bloccano più al primo errore (`rc=1` finale) — `cleaner.rs`.
- «Cronologia e cookie»: usa la home dell'utente reale invece di `$HOME` (che con pkexec vale `/root`) — `cleaner.rs`.
- Rimozione punti di ripristino: l'esito segnala i fallimenti; `snapshots-ondemand`, `restore` e `lost+found` non sono più mostrati come punti — `restore_points.rs`.
- Pulizia Chirurgica: lista di protezione estesa e copie `file-`/`file~` protette — `app_lifecycle.rs`.
- Audit permessi: non si interrompe se `/etc/sudoers` non esiste — `security_hardening.rs`.
- Ripara database APT: non cancella i lock se APT/dpkg è in esecuzione, anche senza `fuser` — `pages_admin.rs`.
- Impostazioni: la cartella di configurazione non resta di root dopo un avvio con pkexec — `pages_sec.rs`.
- Backup file/repository: `~` viene espanso — `pages_sec.rs`.
- Rilevamento portatile: ignora le batterie di periferiche (scope `Device`) — `pages_clean.rs`.
- Pulizia avanzata: l'elenco mostra tutti gli elementi trovati (virtualizzato); controllo `starts_with` sui percorsi — `pages_clean.rs`.
- Tempi di avvio: parsing corretto delle durate composte (`1min 2.3s`); nome file autostart sicuro — `pages_boot.rs`.
- Chiavi SSH: generate nella home dell'utente reale con proprietà corretta — `pages_sec_audit.rs`.
- `util::username()` risolto una sola volta; pulsanti con snapshot costruiti solo al clic — `util.rs`, `main.rs`.
- Lingua di sistema: `locale.gen` mantiene i permessi originali; lo stato non viene riletto a ogni frame — `pages_locale.rs`.
- Aggiunti 11 test di regressione (123 + 40 test superati).
