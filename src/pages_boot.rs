use crate::i18n::{t, tf};
use crate::{ui, util, App, Msg};
use eframe::egui;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[derive(Clone, Debug)]
pub struct BootService {
    pub name: String,
    pub duration_str: String,
    pub duration_ms: u64,
}

#[derive(Clone, Debug)]
pub struct AutostartItem {
    pub file_path: PathBuf,
    pub name: String,
    pub exec: String,
    pub enabled: bool,
    pub delay_seconds: u32,
}

pub fn read_boot_blame() -> (String, Vec<BootService>) {
    let total_out = Command::new("systemd-analyze").output();
    let total_summary = if let Ok(res) = total_out {
        String::from_utf8_lossy(&res.stdout).trim().to_string()
    } else {
        String::new()
    };

    let mut list = Vec::new();
    let out = Command::new("systemd-analyze")
        .arg("blame")
        .output();

    if let Ok(res) = out {
        let s = String::from_utf8_lossy(&res.stdout);
        for line in s.lines() {
            if let Some((duration_str, name)) = split_blame_line(line) {
                let duration_ms = parse_duration_to_ms(&duration_str);
                list.push(BootService {
                    name,
                    duration_str,
                    duration_ms,
                });
            }
        }
    }
    list.sort_by(|a, b| b.duration_ms.cmp(&a.duration_ms));
    (total_summary, list)
}

/// Converte un singolo termine di durata di `systemd-analyze` ("1.5s", "300ms",
/// "2min", "1h"...) in millisecondi; `None` se non è una durata.
fn duration_token_ms(tok: &str) -> Option<f64> {
    let tok = tok.trim();
    let end = tok.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    if end == 0 {
        return None;
    }
    let value: f64 = tok[..end].parse().ok()?;
    let factor = match &tok[end..] {
        "us" => 0.001,
        "ms" => 1.0,
        "s" => 1_000.0,
        "min" => 60_000.0,
        "h" => 3_600_000.0,
        "d" => 86_400_000.0,
        _ => return None,
    };
    Some(value * factor)
}

/// Somma tutti i termini di una durata, anche composta (es. "1min 2.345s").
fn parse_duration_to_ms(s: &str) -> u64 {
    s.split_whitespace()
        .map(|tok| duration_token_ms(tok).unwrap_or(0.0))
        .sum::<f64>() as u64
}

/// Separa una riga di `systemd-analyze blame` in (durata, nome unità).
/// Le durate oltre un minuto hanno più termini ("1min 2.345s foo.service").
fn split_blame_line(line: &str) -> Option<(String, String)> {
    let mut duration: Vec<&str> = Vec::new();
    let mut name: Vec<&str> = Vec::new();
    for tok in line.split_whitespace() {
        if name.is_empty() && duration_token_ms(tok).is_some() {
            duration.push(tok);
        } else {
            name.push(tok);
        }
    }
    if duration.is_empty() || name.is_empty() {
        None
    } else {
        Some((duration.join(" "), name.join(" ")))
    }
}

/// Nome file sicuro ricavato dal nome digitato: solo lettere, cifre, `-` e `_`,
/// così `/`, `..` o altri caratteri non possono portare fuori da `~/.config/autostart`.
fn autostart_file_stem(name: &str) -> String {
    let slug: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let slug = slug.trim_matches('_');
    if slug.is_empty() {
        "autostart".to_string()
    } else {
        slug.to_string()
    }
}

/// Esegue l'escaping richiesto dal campo `Exec` dei file `.desktop`.
///
/// `%` è un codice di campo e va raddoppiato; il backslash separa gli escape
/// del file di configurazione e va raddoppiato a sua volta.
fn desktop_exec_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '%' => out.push_str("%%"),
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' => out.push(' '),
            _ => out.push(ch),
        }
    }
    out
}

fn desktop_exec_unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '%' if chars.peek() == Some(&'%') => {
                chars.next();
                out.push('%');
            }
            '\\' if chars.peek() == Some(&'\\') => {
                chars.next();
                out.push('\\');
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Rimuove il quoting shell di un singolo argomento, incluso il classico
/// `'\''` usato per rappresentare un apostrofo dentro apici singoli.
fn shell_unquote(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\'' => {
                let mut closed = false;
                for inner in chars.by_ref() {
                    if inner == '\'' {
                        closed = true;
                        break;
                    }
                    out.push(inner);
                }
                if !closed {
                    return None;
                }
            }
            '\\' => out.push(chars.next()?),
            _ => out.push(ch),
        }
    }
    Some(out)
}

/// Costruisce la riga `Exec=`: con un ritardo il comando deve passare da una
/// shell esplicita, perché `Exec` non interpreta `&&`.
pub(crate) fn autostart_exec_line(delay: u32, command: &str) -> String {
    let command = command.trim();
    if delay == 0 {
        return desktop_exec_escape(command);
    }
    let shell_command = format!("sleep {} && {}", delay, command);
    format!("sh -c {}", desktop_exec_escape(&util::shq(&shell_command)))
}

/// Estrae comando e ritardo sia dal nuovo wrapper `sh -c 'sleep N && ...'`
/// sia dal vecchio formato `sleep N && ...`.
pub(crate) fn parse_autostart_exec(raw: &str) -> (String, u32) {
    let value = desktop_exec_unescape(raw.trim());
    let inner = match value
        .strip_prefix("sh -c ")
        .or_else(|| value.strip_prefix("/bin/sh -c "))
    {
        Some(rest) => shell_unquote(rest).unwrap_or_else(|| rest.to_string()),
        None => value,
    };
    if let Some(rest) = inner.strip_prefix("sleep ") {
        if let Some((seconds, command)) = rest.split_once("&&") {
            if let Ok(delay) = seconds.trim().parse::<u32>() {
                return (command.trim().to_string(), delay);
            }
        }
    }
    (inner.trim().to_string(), 0)
}

pub fn read_autostart_items() -> Vec<AutostartItem> {
    let mut items = Vec::new();
    // `util::home()` risolve l'utente reale anche sotto pkexec/root.
    let home = util::home();
    if home.is_empty() {
        return items;
    }

    let dirs = vec![
        PathBuf::from(&home).join(".config").join("autostart"),
        PathBuf::from(&home).join(".local").join("share").join("autostart"),
    ];

    for dir in dirs {
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some("desktop") {
                    if let Ok(content) = fs::read_to_string(&path) {
                        let mut name = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
                        let mut exec = String::new();
                        let mut enabled = true;
                        let mut delay_seconds = 0u32;

                        for line in content.lines() {
                            let line = line.trim();
                            if let Some(n) = line.strip_prefix("Name=") {
                                name = n.to_string();
                            } else if let Some(e) = line.strip_prefix("Exec=") {
                                let (parsed_exec, parsed_delay) = parse_autostart_exec(e);
                                exec = parsed_exec;
                                delay_seconds = parsed_delay;
                            } else if let Some(h) = line.strip_prefix("Hidden=") {
                                if h.to_lowercase() == "true" {
                                    enabled = false;
                                }
                            } else if let Some(en) = line.strip_prefix("X-GNOME-Autostart-enabled=") {
                                if en.to_lowercase() == "false" {
                                    enabled = false;
                                }
                            }
                        }

                        items.push(AutostartItem {
                            file_path: path,
                            name,
                            exec,
                            enabled,
                            delay_seconds,
                        });
                    }
                }
            }
        }
    }

    items
}

impl App {
    pub(crate) fn ui_boot(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui::title(ui, t("Gestore Avvio & Autostart Avanzato"));
        ui::hint(
            ui,
            t("Analizza i tempi di boot di systemd e gestisci i programmi all'avvio utente con controllo dei ritardi (delay), ideale per window manager leggeri."),
        );

        ui.add_space(3.0);

        ui.horizontal(|ui| {
            if ui.selectable_label(self.boot_tab == 0, t("⏱ Tempi di Boot (Systemd)")).clicked() {
                self.boot_tab = 0;
            }
            if ui.selectable_label(self.boot_tab == 1, t("🚀 Programmi Autostart & Ritardi")).clicked() {
                self.boot_tab = 1;
                self.autostart_items = read_autostart_items();
            }
        });

        ui.add_space(5.0);

        if self.boot_tab == 0 {
            ui.horizontal(|ui| {
                if ui.add_enabled(self.action_enabled(), egui::Button::new(t("Aggiorna Analisi Avvio"))).clicked() {
                    self.spawn(ctx, move |ch| {
                        ch.send(Msg::Log("▶ Eseguo systemd-analyze blame...".into()));
                        let (summary, items) = read_boot_blame();
                        ch.send(Msg::BootSummary(summary));
                        ch.send(Msg::BootItems(items));
                        ch.send(Msg::Log("✔ Analisi avvio completata.".into()));
                    });
                }
                if self.busy {
                    ui.spinner();
                }
            });

            ui.add_space(4.0);
            self.show_out_follow(ui, "boot", 80.0);
            ui.add_space(3.0);

            if !self.boot_summary.is_empty() {
                ui::card(ui, |ui| {
                    ui.label(egui::RichText::new(&self.boot_summary).strong().color(crate::ui::accent_text()).size(15.0));
                });
                ui.add_space(3.0);
            }

            ui::card(ui, |ui| {
                ui.label(egui::RichText::new(format!("{} ({})", t("Servizi ordinati per tempo di avvio"), self.boot_items.len())).strong().color(crate::ui::accent_text()));
                ui.add_space(3.0);

                if self.boot_items.is_empty() {
                    ui.label(t("Nessun dato disponibile. Clicca su 'Aggiorna Analisi Avvio' per scansionare il sistema."));
                } else {
                    let items = self.boot_items.clone();

                    egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                        for item in &items {
                            ui.horizontal(|ui| {
                                let color = if item.duration_ms > 1500 {
                                    egui::Color32::from_rgb(255, 80, 80)
                                } else if item.duration_ms > 700 {
                                    crate::ui::WARN
                                } else {
                                    crate::ui::GOOD
                                };

                                ui.label(egui::RichText::new(&item.duration_str).strong().monospace().color(color));
                                ui.add_space(5.0);
                                ui.label(egui::RichText::new(&item.name).strong().size(14.0));

                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let name = item.name.clone();
                                    if ui.add_enabled(self.action_enabled(), egui::Button::new(egui::RichText::new(t("Disabilita")))).clicked() {
                                        let script = format!("systemctl disable {}", util::shq(&name));
                                        let job = crate::cmd_job("boot", script, true);
                                        self.spawn(ctx, job);
                                    }
                                });
                            });
                            ui.separator();
                        }
                    });
                }
            });

        } else {
            ui::card(ui, |ui| {
                ui.heading(t("Aggiungi nuova applicazione all'avvio con ritardo"));
                ui.separator();

                ui.horizontal(|ui| {
                    ui.label(t("Nome:"));
                    ui.text_edit_singleline(&mut self.new_autostart_name);
                });
                ui.horizontal(|ui| {
                    ui.label(t("Comando:"));
                    ui.text_edit_singleline(&mut self.new_autostart_exec);
                });
                ui.horizontal(|ui| {
                    ui.label(t("Ritardo (secondi):"));
                    ui.text_edit_singleline(&mut self.new_autostart_delay);
                });

                ui.add_space(3.0);
                if ui.button(egui::RichText::new(t("➕ Crea programma in autostart")).strong().size(14.0)).clicked() {
                    self.add_autostart_item();
                }
            });

            ui.add_space(5.0);

            ui::card(ui, |ui| {
                ui.heading(t("Programmi registrati in autostart utente"));
                ui.separator();

                if self.autostart_items.is_empty() {
                    ui.label(t("Nessun programma trovato in ~/.config/autostart/."));
                } else {
                    let items = self.autostart_items.clone();
                    for (i, item) in items.iter().enumerate() {
                        ui.horizontal(|ui| {
                            let mut enabled = item.enabled;
                            if ui.checkbox(&mut enabled, "").changed() {
                                self.toggle_autostart_item(i, enabled);
                            }

                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(&item.name).strong());
                                    if item.delay_seconds > 0 {
                                        ui.colored_label(crate::ui::accent_text(), tf("(Ritardo: {}s)", &[&item.delay_seconds]));
                                    }
                                });
                                ui.label(egui::RichText::new(&item.exec).color(crate::ui::text_dim()).size(12.0));
                            });

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button(t("🗑 Elimina")).clicked() {
                                    self.remove_autostart_item(i);
                                }
                            });
                        });
                        ui.separator();
                    }
                }
            });
        }
    }

    fn log_autostart_error(&mut self, message: String) {
        self.log.push_str(&message);
        self.log.push('\n');
    }

    fn add_autostart_item(&mut self) {
        if self.new_autostart_name.is_empty() || self.new_autostart_exec.is_empty() {
            return;
        }

        let home = util::home();
        if home.is_empty() {
            self.log_autostart_error(t("✘ Errore autostart: home dell'utente non disponibile").to_string());
            return;
        }

        let autostart_dir = PathBuf::from(&home).join(".config").join("autostart");
        if let Err(e) = fs::create_dir_all(&autostart_dir) {
            self.log_autostart_error(tf(
                "✘ Errore creazione cartella autostart ({}): {}",
                &[&autostart_dir.display(), &e],
            ));
            return;
        }

        let filename = format!("{}.desktop", autostart_file_stem(&self.new_autostart_name));
        let file_path = autostart_dir.join(filename);

        let delay: u32 = self.new_autostart_delay.trim().parse().unwrap_or(0);
        let final_exec = autostart_exec_line(delay, &self.new_autostart_exec);

        let content = format!(
            "[Desktop Entry]\nType=Application\nName={}\nExec={}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
            self.new_autostart_name, final_exec
        );

        if let Err(e) = fs::write(&file_path, content) {
            self.log_autostart_error(tf(
                "✘ Errore scrittura autostart ({}): {}",
                &[&file_path.display(), &e],
            ));
            return;
        }
        self.autostart_items = read_autostart_items();
        self.new_autostart_name.clear();
        self.new_autostart_exec.clear();
        self.new_autostart_delay.clear();
    }

    fn toggle_autostart_item(&mut self, index: usize, enabled: bool) {
        if let Some(item) = self.autostart_items.get_mut(index) {
            item.enabled = enabled;
            let path = item.file_path.clone();
            let content = match fs::read_to_string(&path) {
                Ok(content) => content,
                Err(e) => {
                    item.enabled = !enabled;
                    self.log_autostart_error(tf(
                        "✘ Errore lettura autostart ({}): {}",
                        &[&path.display(), &e],
                    ));
                    return;
                }
            };

            let mut new_content = String::new();
            for line in content.lines() {
                if line.starts_with("Hidden=") || line.starts_with("X-GNOME-Autostart-enabled=") {
                    continue;
                }
                new_content.push_str(line);
                new_content.push('\n');
            }
            if !enabled {
                new_content.push_str("Hidden=true\n");
                new_content.push_str("X-GNOME-Autostart-enabled=false\n");
            }
            if let Err(e) = fs::write(&path, new_content) {
                item.enabled = !enabled;
                self.log_autostart_error(tf(
                    "✘ Errore scrittura autostart ({}): {}",
                    &[&path.display(), &e],
                ));
            }
        }
    }

    fn remove_autostart_item(&mut self, index: usize) {
        if index < self.autostart_items.len() {
            let item = self.autostart_items[index].clone();
            if let Err(e) = fs::remove_file(&item.file_path) {
                self.log_autostart_error(tf(
                    "✘ Errore rimozione autostart ({}): {}",
                    &[&item.file_path.display(), &e],
                ));
                return;
            }
            self.autostart_items = read_autostart_items();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_con_ritardo_usa_una_shell_esplicita() {
        let line = autostart_exec_line(5, "/usr/bin/foo --flag");
        assert_eq!(line, "sh -c 'sleep 5 && /usr/bin/foo --flag'");
        assert!(line.starts_with("sh -c "), "Exec non interpreta && da solo");
        assert!(
            !line.starts_with("sleep "),
            "sleep non deve essere il programma eseguito direttamente"
        );
    }

    #[test]
    fn autostart_con_ritardo_zero_resta_il_comando_diretto() {
        assert_eq!(autostart_exec_line(0, "/usr/bin/foo"), "/usr/bin/foo");
    }

    #[test]
    fn parsing_roundtrip_del_wrapper_con_apostrofi_e_percentuali() {
        let original = "printf '%s' 'ciao'";
        let line = autostart_exec_line(12, original);
        assert!(line.contains("100%%") == false);
        let (command, delay) = parse_autostart_exec(&line);
        assert_eq!(delay, 12);
        assert_eq!(command, original);

        let (command, delay) = parse_autostart_exec(&line.replace("ciao", "100%"));
        assert_eq!(delay, 12);
        assert_eq!(command, "printf '%s' '100%'");
    }

    #[test]
    fn parsing_supporta_il_vecchio_formato_senza_shell() {
        let (command, delay) = parse_autostart_exec("sleep 7 && /usr/bin/foo");
        assert_eq!(delay, 7);
        assert_eq!(command, "/usr/bin/foo");
    }
}

#[cfg(test)]
mod regressioni_avvio {
    use super::*;

    #[test]
    fn blame_con_durate_composte_mantiene_nome_e_tempo() {
        let (d, n) = split_blame_line("1min 2.345s apt-daily.service").unwrap();
        assert_eq!(d, "1min 2.345s");
        assert_eq!(n, "apt-daily.service");
        assert_eq!(parse_duration_to_ms(&d), 62_345);
        let (d, n) = split_blame_line("  850ms NetworkManager.service").unwrap();
        assert_eq!((d.as_str(), n.as_str()), ("850ms", "NetworkManager.service"));
        assert_eq!(parse_duration_to_ms("1.5s"), 1500);
        assert!(split_blame_line("solo-nome.service").is_none());
    }

    #[test]
    fn il_nome_del_file_autostart_non_esce_dalla_cartella() {
        assert_eq!(autostart_file_stem("../../etc/Mio Programma"), "etc_mio_programma");
        assert_eq!(autostart_file_stem("   "), "autostart");
        assert!(!autostart_file_stem("a/b").contains('/'));
    }
}
