# DebUtility 1.3.0 — note di rilascio

## Novità rispetto alla 1.0.0
- Supporto a sistemi senza systemd (SysVinit/OpenRC: MX Linux, antiX, Devuan): servizi, log, controlli di salute e Fixer usano `service`, `/var/log/*` o `dmesg`.
- Nuova scheda **Lingua di sistema** (gruppo SISTEMA): genera e imposta il locale (`locale-gen`, `localectl`).
- Annullamento della finestra pkexec/Polkit gestito in modo uniforme: messaggio unico, barra di avanzamento chiusa subito.
- Tray: totale combinato APT + Flatpak, icona di segnalazione, sincronizzazione con la scheda Aggiornamenti.
- Esporta/Importa profilo funzionanti (validazione e applicazione atomica); File shredder con percorsi protetti e conferma con elenco completo; Backup repository senza `chown -R`; script repository POSIX (niente `pipefail`); ritardo autostart con `sh -c`.
- Validazione dei font di sistema prima di caricarli (evita panic su alcune derivate).

## Correzioni di questa revisione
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
