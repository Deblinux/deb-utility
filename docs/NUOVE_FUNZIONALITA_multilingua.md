# Nuove funzionalità — DebUtility 1.3.4

Documento multilingua: Italiano · English · Español · Français · Deutsch (storico funzionale avviato dalla 0.2.0, allineato alla 1.3.4).

## Italiano

### Aggiornamenti della release 1.3.4
- **Pacchetti Snap**: scheda dedicata con indicazione degli aggiornamenti (`vOLD -> vNEW`), dimensione (quando disponibile), revisione all'hover, gestione di `hold` e fallback senza `snapd`/`pkexec`.
- **Traduzioni e messaggi**: aggiornamento immediato dei messaggi al cambio lingua e allineamento documentale con la guida PDF (`DebUtility_1.3.4_Guida_completa.pdf`).

### Rimozione e disabilitazione dei repository

In **Repository e driver → App repository** o **Repository Manager** puoi gestire le sorgenti APT configurate:

- seleziona le righe `deb`/`deb-src` di `/etc/apt/sources.list` e dei file `.list` in `/etc/apt/sources.list.d/`;
- seleziona interi file `.list` o `.sources` presenti in `/etc/apt/sources.list.d/`;
- premi **Rimuovi selezionati** per eliminare le righe o i file, oppure **Disabilita selezionati** per commentare le righe e rinominare i file con il suffisso `.disabled`.

Prima di procedere appare una conferma con il numero di sorgenti selezionate. Il job gira in background con `pkexec`: crea un backup in `/etc/apt/debutility-backups/`, applica la modifica, esegue `apt-get update` e aggiorna l'output e l'elenco visualizzato. Vengono accettati solo `/etc/apt/sources.list` e file regolari direttamente in `/etc/apt/sources.list.d/`: symlink e percorsi non ammessi sono ignorati. Errori di permesso o di aggiornamento vengono segnalati senza bloccare l'interfaccia; in caso di errore ripristina il file dal backup.

### Rilevazione e rimozione dei punti di ripristino

La funzione è integrata nella scheda esistente **Backup → Punti di ripristino**, senza una nuova voce di menu. Premi **Aggiorna elenco**: DebUtility esegue `timeshift --list --scripted` quando Timeshift è installato e cerca anche le cartelle snapshot in `/timeshift/snapshots` e nella posizione usata dai backup esterni montati (`/run/timeshift/backup/timeshift/snapshots`). Se Timeshift non è presente o non risponde, vengono mostrate comunque le cartelle trovate. I risultati non vengono duplicati e sono ordinati per data.

La tabella mostra nome, data, tipo (Timeshift o cartella, con tag dello snapshot) e dimensione di ogni punto. Puoi selezionare una singola riga cliccando sul nome — che compila anche il campo per il ripristino — oppure spuntare più caselle. **Seleziona tutto** e **Deseleziona tutto** gestiscono la selezione multipla. **Rimuovi selezionati** ed **Elimina tutto** chiedono conferma con il numero di punti coinvolti; la rimozione viene eseguita in background con `pkexec` usando `timeshift --delete --snapshot <id> --yes` per gli snapshot noti a Timeshift e la cancellazione delle sole cartelle figlie delle root ammesse per gli altri. Nomi e percorsi sono validati e i symlink ignorati: nessun percorso arbitrario può essere cancellato.

Durante la scansione e la rimozione la barra di avanzamento mostra la percentuale e lo stato corrente; il menu laterale resta bloccato per tutta l'operazione. A fine job l'elenco si aggiorna da solo e il messaggio di esito compare nella pagina. La vecchia creazione/ripristino con Timeshift resta disponibile in un riquadro separato.

### Blocco del menu laterale

Quando è attiva un'operazione con barra di avanzamento o percentuale — aggiornamento, scansione, installazione, rimozione repository, scansione o rimozione dei punti di ripristino o altro job in background — le voci del menu laterale sinistro sono disabilitate e compare un avviso leggibile che invita ad attendere. Il menu torna cliccabile automaticamente quando l'operazione finisce, evitando cambi di scheda a metà esecuzione.

---

## English

### Release 1.3.4 updates
- **Snap packages**: dedicated view with upgrade details (`vOLD -> vNEW`), size (when available), hover revision, `hold` handling, and fallback without `snapd`/`pkexec`.
- **Translations and status messages**: immediate message refresh on language switch and documentation alignment with `DebUtility_1.3.4_Guida_completa.pdf`.

### Removing and disabling repositories

In **Repositories and drivers → App repository** or **Repository Manager** you can manage configured APT sources:

- select `deb`/`deb-src` lines in `/etc/apt/sources.list` and in `.list` files under `/etc/apt/sources.list.d/`;
- select whole `.list` or `.sources` files in `/etc/apt/sources.list.d/`;
- click **Remove selected** to delete lines or files, or **Disable selected** to comment out lines and rename files with the `.disabled` suffix.

A confirmation shows how many sources are selected. The job runs in the background through `pkexec`: it creates a backup in `/etc/apt/debutility-backups/`, applies the change, runs `apt-get update`, then refreshes the output and the selectable list. Only `/etc/apt/sources.list` and regular files directly in `/etc/apt/sources.list.d/` are accepted: symlinks and disallowed paths are ignored. Permission or update errors are reported without freezing the UI; restore the file from the backup if needed.

### Detecting and removing restore points

The feature is integrated into the existing **Backup → Restore points** tab, with no new menu entry. Click **Refresh list**: DebUtility runs `timeshift --list --scripted` when Timeshift is installed and also searches the snapshot folders in `/timeshift/snapshots` and in the location used by mounted external backups (`/run/timeshift/backup/timeshift/snapshots`). If Timeshift is missing or unresponsive, the folders found are still shown. Results are de-duplicated and sorted by date.

The table shows name, date, type (Timeshift or folder, with the snapshot tag) and size for each point. You can select a single row by clicking its name — which also fills the restore field — or tick several checkboxes. **Select all** and **Deselect all** handle multiple selection. **Remove selected** and **Remove all** ask for confirmation with the number of points involved; removal runs in the background through `pkexec`, using `timeshift --delete --snapshot <id> --yes` for snapshots known to Timeshift and deleting only direct child folders of the allowed roots for the others. Names and paths are validated and symlinks ignored: no arbitrary path can be deleted.

During scanning and removal the progress bar shows the percentage and the current status; the sidebar stays locked for the whole operation. When the job ends the list refreshes automatically and the outcome message appears in the page. The old Timeshift create/restore controls remain available in a separate panel.

### Left sidebar lock

While an operation with a progress bar or percentage is active — update, scan, installation, repository removal, restore point scanning or removal, or another background job — the left sidebar entries are disabled and a readable notice asks you to wait. The menu becomes clickable again automatically as soon as the operation ends, preventing tab switches halfway through a job.

---

## Español

### Novedades de la versión 1.3.4
- **Paquetes Snap**: vista dedicada con detalles de actualización (`vOLD -> vNEW`), tamaño (cuando está disponible), revisión al pasar el cursor, gestión de `hold` y alternativa sin `snapd`/`pkexec`.
- **Traducciones y mensajes**: actualización inmediata de los mensajes al cambiar de idioma y alineación documental con `DebUtility_1.3.4_Guida_completa.pdf`.

### Eliminar y desactivar repositorios

En **Repositorios y controladores → App repository** o **Repository Manager** puedes gestionar las fuentes APT configuradas:

- selecciona las líneas `deb`/`deb-src` de `/etc/apt/sources.list` y de los archivos `.list` en `/etc/apt/sources.list.d/`;
- selecciona archivos completos `.list` o `.sources` en `/etc/apt/sources.list.d/`;
- pulsa **Eliminar seleccionados** para borrar líneas o archivos, o **Desactivar seleccionados** para comentar las líneas y renombrar los archivos con el sufijo `.disabled`.

Antes de continuar aparece una confirmación con el número de fuentes seleccionadas. El trabajo se ejecuta en segundo plano con `pkexec`: crea una copia de seguridad en `/etc/apt/debutility-backups/`, aplica el cambio, ejecuta `apt-get update` y actualiza la salida y la lista seleccionable. Solo se aceptan `/etc/apt/sources.list` y archivos regulares directamente en `/etc/apt/sources.list.d/`: se ignoran los enlaces simbólicos y las rutas no permitidas. Los errores de permisos o de actualización se muestran sin bloquear la interfaz; si hace falta, restaura el archivo desde la copia de seguridad.

### Detección y eliminación de puntos de restauración

La función está integrada en la pestaña existente **Backup → Puntos de restauración**, sin añadir una entrada al menú. Pulsa **Actualizar lista**: DebUtility ejecuta `timeshift --list --scripted` cuando Timeshift está instalado y también busca las carpetas de instantáneas en `/timeshift/snapshots` y en la ubicación usada por las copias externas montadas (`/run/timeshift/backup/timeshift/snapshots`). Si Timeshift no está presente o no responde, se muestran igualmente las carpetas encontradas. Los resultados no se duplican y se ordenan por fecha.

La tabla muestra nombre, fecha, tipo (Timeshift o carpeta, con la etiqueta de la instantánea) y tamaño de cada punto. Puedes seleccionar una sola fila haciendo clic en su nombre —que también rellena el campo de restauración— o marcar varias casillas. **Seleccionar todo** y **Deseleccionar todo** gestionan la selección múltiple. **Eliminar seleccionados** y **Eliminar todo** piden confirmación con el número de puntos implicados; la eliminación se ejecuta en segundo plano con `pkexec`, usando `timeshift --delete --snapshot <id> --yes` para las instantáneas conocidas por Timeshift y borrando solo las carpetas hijas directas de las raíces permitidas para las demás. Los nombres y las rutas se validan y se ignoran los enlaces simbólicos: ninguna ruta arbitraria puede eliminarse.

Durante el análisis y la eliminación, la barra de progreso muestra el porcentaje y el estado actual; el menú lateral permanece bloqueado durante toda la operación. Al terminar, la lista se actualiza sola y el mensaje de resultado aparece en la página. Los controles antiguos de creación/restauración con Timeshift siguen disponibles en un panel separado.

### Bloqueo del menú lateral

Mientras hay una operación activa con barra de progreso o porcentaje —actualización, análisis, instalación, eliminación de repositorios, análisis o eliminación de puntos de restauración u otro trabajo en segundo plano— las entradas del menú lateral izquierdo están desactivadas y aparece un aviso legible que pide esperar. El menú se reactiva automáticamente cuando la operación termina, evitando cambiar de pestaña a mitad del trabajo.

---

## Français

### Nouveautés de la version 1.3.4
- **Paquets Snap** : vue dédiée avec détails de mise à jour (`vOLD -> vNEW`), taille (si disponible), révision au survol, gestion de `hold` et repli sans `snapd`/`pkexec`.
- **Traductions et messages** : mise à jour immédiate des messages lors du changement de langue et alignement documentaire avec `DebUtility_1.3.4_Guida_completa.pdf`.

### Supprimer et désactiver des dépôts

Dans **Dépôts et pilotes → App repository** ou **Repository Manager**, vous pouvez gérer les sources APT configurées :

- sélectionnez les lignes `deb`/`deb-src` de `/etc/apt/sources.list` et des fichiers `.list` dans `/etc/apt/sources.list.d/` ;
- sélectionnez des fichiers entiers `.list` ou `.sources` dans `/etc/apt/sources.list.d/` ;
- cliquez sur **Supprimer la sélection** pour effacer les lignes ou les fichiers, ou sur **Désactiver la sélection** pour commenter les lignes et renommer les fichiers avec le suffixe `.disabled`.

Une confirmation indique le nombre de sources sélectionnées. Le travail s'exécute en arrière-plan via `pkexec` : il crée une sauvegarde dans `/etc/apt/debutility-backups/`, applique la modification, lance `apt-get update`, puis actualise la sortie et la liste affichée. Seuls `/etc/apt/sources.list` et les fichiers réguliers directement dans `/etc/apt/sources.list.d/` sont acceptés : les liens symboliques et les chemins non autorisés sont ignorés. Les erreurs d'autorisation ou de mise à jour sont signalées sans bloquer l'interface ; en cas de problème, restaurez le fichier depuis la sauvegarde.

### Détection et suppression des points de restauration

La fonction est intégrée dans l'onglet existant **Backup → Points de restauration**, sans nouvelle entrée de menu. Appuyez sur **Actualiser la liste** : DebUtility exécute `timeshift --list --scripted` lorsque Timeshift est installé et recherche également les dossiers d'instantanés dans `/timeshift/snapshots` et à l'emplacement utilisé par les sauvegardes externes montées (`/run/timeshift/backup/timeshift/snapshots`). Si Timeshift est absent ou ne répond pas, les dossiers trouvés sont quand même affichés. Les résultats ne sont pas dupliqués et sont triés par date.

Le tableau affiche le nom, la date, le type (Timeshift ou dossier, avec l'étiquette de l'instantané) et la taille de chaque point. Vous pouvez sélectionner une seule ligne en cliquant sur son nom — ce qui remplit aussi le champ de restauration — ou cocher plusieurs cases. **Tout sélectionner** et **Tout désélectionner** gèrent la sélection multiple. **Supprimer la sélection** et **Tout supprimer** demandent confirmation avec le nombre de points concernés ; la suppression s'exécute en arrière-plan via `pkexec`, avec `timeshift --delete --snapshot <id> --yes` pour les instantanés connus de Timeshift et la suppression des seuls dossiers enfants directs des racines autorisées pour les autres. Les noms et les chemins sont validés et les liens symboliques ignorés : aucun chemin arbitraire ne peut être supprimé.

Pendant l'analyse et la suppression, la barre de progression affiche le pourcentage et l'état actuel ; le menu latéral reste verrouillé pendant toute l'opération. À la fin du travail, la liste se met à jour automatiquement et le message de résultat apparaît dans la page. Les anciens contrôles de création/restauration Timeshift restent disponibles dans un panneau séparé.

### Verrouillage du menu latéral

Pendant qu'une opération avec une barre de progression ou un pourcentage est active — mise à jour, analyse, installation, suppression de dépôts, analyse ou suppression des points de restauration ou tout autre tâche en arrière-plan — les éléments du menu latéral gauche sont désactivés et un avertissement lisible invite à patienter. Le menu redevient cliquable automatiquement dès la fin de l'opération, ce qui évite de changer d'onglet en cours d'exécution.

---

## Deutsch

### Neuerungen in Version 1.3.4
- **Snap-Pakete**: eigene Ansicht mit Update-Details (`vOLD -> vNEW`), Größe (falls verfügbar), Revision beim Hover, `hold`-Unterstützung und Fallback ohne `snapd`/`pkexec`.
- **Übersetzungen und Meldungen**: sofortige Aktualisierung der Meldungen beim Sprachwechsel und dokumentarischer Abgleich mit `DebUtility_1.3.4_Guida_completa.pdf`.

### Repositories entfernen und deaktivieren

Unter **Repositories und Treiber → App repository** oder **Repository Manager** können Sie konfigurierte APT-Quellen verwalten:

- wählen Sie `deb`/`deb-src`-Zeilen aus `/etc/apt/sources.list` und aus `.list`-Dateien in `/etc/apt/sources.list.d/` aus;
- wählen Sie ganze `.list`- oder `.sources`-Dateien in `/etc/apt/sources.list.d/` aus;
- klicken Sie auf **Auswahl entfernen**, um Zeilen oder Dateien zu löschen, oder auf **Auswahl deaktivieren**, um Zeilen auszukommentieren und Dateien mit dem Suffix `.disabled` umzubenennen.

Vorher erscheint eine Bestätigung mit der Anzahl der ausgewählten Quellen. Der Vorgang läuft im Hintergrund über `pkexec`: Er erstellt ein Backup in `/etc/apt/debutility-backups/`, wendet die Änderung an, führt `apt-get update` aus und aktualisiert anschließend die Ausgabe und die auswählbare Liste. Akzeptiert werden nur `/etc/apt/sources.list` und reguläre Dateien direkt in `/etc/apt/sources.list.d/`: Symlinks und unzulässige Pfade werden ignoriert. Berechtigungs- oder Aktualisierungsfehler werden gemeldet, ohne die Oberfläche zu blockieren; bei Bedarf stellen Sie die Datei aus dem Backup wieder her.

### Erkennung und Entfernung von Wiederherstellungspunkten

Die Funktion ist in den bestehenden Tab **Backup → Wiederherstellungspunkte** integriert, ohne neuen Menüeintrag. Klicken Sie auf **Liste aktualisieren**: DebUtility führt bei installiertem Timeshift `timeshift --list --scripted` aus und durchsucht zusätzlich die Snapshot-Ordner in `/timeshift/snapshots` sowie den Speicherort eingehängter externer Backups (`/run/timeshift/backup/timeshift/snapshots`). Falls Timeshift fehlt oder nicht antwortet, werden die gefundenen Ordner trotzdem angezeigt. Die Ergebnisse werden nicht doppelt gezählt und nach Datum sortiert.

Die Tabelle zeigt Name, Datum, Typ (Timeshift oder Ordner, mit dem Snapshot-Tag) und Größe jedes Punkts. Sie können eine einzelne Zeile durch Klick auf ihren Namen auswählen — dieser füllt auch das Wiederherstellungsfeld — oder mehrere Kontrollkästchen markieren. **Alle auswählen** und **Alle abwählen** steuern die Mehrfachauswahl. **Auswahl entfernen** und **Alle entfernen** fragen mit der Anzahl der betroffenen Punkte nach Bestätigung; das Entfernen läuft im Hintergrund über `pkexec`, für Timeshift-bekannte Snapshots mit `timeshift --delete --snapshot <id> --yes`, für die übrigen durch Löschen ausschließlich der direkten Unterordner der erlaubten Wurzeln. Namen und Pfade werden validiert, Symlinks ignoriert: kein beliebiger Pfad kann gelöscht werden.

Während des Scannens und Entfernens zeigt der Fortschrittsbalken Prozentwert und aktuellen Status; das Seitenmenü bleibt während des gesamten Vorgangs gesperrt. Nach Abschluss wird die Liste automatisch aktualisiert und die Ergebnismeldung erscheint in der Seite. Die bisherigen Timeshift-Steuerelemente zum Erstellen/Wiederherstellen bleiben in einem eigenen Bereich verfügbar.

### Sperrung des linken Seitenmenüs

Solange ein Vorgang mit Fortschrittsbalken oder Prozentangabe läuft — Aktualisierung, Scan, Installation, Repository-Entfernung, Scannen oder Entfernen von Wiederherstellungspunkten oder ein anderer Hintergrundjob — sind die Einträge des linken Seitenmenüs deaktiviert und ein gut lesbarer Hinweis bittet um Geduld. Das Menü wird automatisch wieder klickbar, sobald der Vorgang endet; so kann nicht mitten in der Ausführung der Tab gewechselt werden.
