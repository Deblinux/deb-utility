use crate::i18n::t;
use crate::{ui, util, App};
use eframe::egui;

#[derive(Clone, Debug, Default)]
pub struct LocaleState {
    pub current_lang: String,
    pub installed: Vec<String>,
    pub available: Vec<String>,
    pub selected: String,
    pub has_localectl: bool,
    pub has_locale_gen: bool,
    pub reload_pending: bool,
    pub was_busy: bool,
    pub status_msg: String,
    pub filter: String,
    /// `true` dopo la prima lettura: evita di rilanciare i comandi a ogni frame
    /// quando il sistema non ha né locale.gen né locale UTF-8 installati.
    pub loaded: bool,
}

fn normalize_locale(s: &str) -> String {
    let s = s.trim();
    if let Some((base, enc)) = s.split_once('.') {
        if enc.eq_ignore_ascii_case("utf-8") || enc.eq_ignore_ascii_case("utf8") {
            return format!("{base}.UTF-8");
        }
    }
    s.to_string()
}

fn has_system_cmd(name: &str) -> bool {
    let q = util::shq(name);
    let cmd = format!(
        "PATH=\"$PATH:/usr/local/sbin:/usr/sbin:/sbin\"; command -v {q} >/dev/null 2>&1 || [ -x /usr/sbin/{q} ] || [ -x /sbin/{q} ]"
    );
    util::run_shell(&cmd, false).0
}

fn parse_locale_gen(text: &str) -> Vec<String> {
    let mut list = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let candidate = trimmed.strip_prefix('#').unwrap_or(trimmed).trim();
        if candidate.is_empty() {
            continue;
        }
        let code = candidate.split_whitespace().next().unwrap_or("");
        if code.to_ascii_lowercase().contains("utf") {
            let norm = normalize_locale(code);
            if !list.contains(&norm) {
                list.push(norm);
            }
        }
    }
    list.sort();
    list
}

fn parse_default_locale(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let unquoted = line.strip_prefix("export ").unwrap_or(line).trim();
        if let Some(val) = unquoted.strip_prefix("LANG=") {
            let v = val.trim_matches('"').trim_matches('\'').trim();
            if !v.is_empty() {
                return Some(normalize_locale(v));
            }
        }
    }
    None
}

pub fn read_locale_state() -> LocaleState {
    let has_localectl = has_system_cmd("localectl");
    let has_locale_gen = has_system_cmd("locale-gen");

    let mut current_lang = String::new();
    if has_localectl {
        let (_, out) = util::run_shell(
            "localectl status 2>/dev/null | sed -n 's/.*LANG=//p' | head -n 1",
            false,
        );
        let v = out.trim();
        if !v.is_empty() {
            current_lang = normalize_locale(v);
        }
    }

    if current_lang.is_empty() {
        if let Ok(txt) = std::fs::read_to_string("/etc/default/locale") {
            if let Some(v) = parse_default_locale(&txt) {
                current_lang = v;
            }
        }
    }

    if current_lang.is_empty() {
        let env_lang = std::env::var("LC_ALL")
            .ok()
            .filter(|s| !s.is_empty())
            .or_else(|| std::env::var("LANG").ok().filter(|s| !s.is_empty()))
            .unwrap_or_default();
        if !env_lang.is_empty() {
            current_lang = normalize_locale(&env_lang);
        }
    }

    let (_, inst_out) = util::run_shell("locale -a 2>/dev/null", false);
    let mut installed: Vec<String> = inst_out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && l.to_ascii_lowercase().contains("utf"))
        .map(normalize_locale)
        .collect();
    installed.sort();
    installed.dedup();

    let mut available = std::fs::read_to_string("/etc/locale.gen")
        .map(|txt| parse_locale_gen(&txt))
        .unwrap_or_default();
    for loc in &installed {
        if !available.contains(loc) {
            available.push(loc.clone());
        }
    }
    available.sort();

    let selected = if !current_lang.is_empty() {
        current_lang.clone()
    } else {
        available
            .first()
            .cloned()
            .unwrap_or_else(|| "C.UTF-8".to_string())
    };

    LocaleState {
        current_lang,
        installed,
        available,
        selected,
        has_localectl,
        has_locale_gen,
        reload_pending: false,
        was_busy: false,
        status_msg: String::new(),
        filter: String::new(),
        loaded: true,
    }
}

fn build_apply_script(locale: &str) -> String {
    let norm = normalize_locale(locale);
    let q = util::shq(&norm);
    // Passiamo il nome normalizzato via env per evitare escaping fragile in awk/grep.
    format!(
        "set -e; \
         export PATH=\"$PATH:/usr/local/sbin:/usr/sbin:/sbin\"; \
         TARGET_LOC={q}; \
         if [ -f /etc/locale.gen ]; then \
           cp -p -n /etc/locale.gen /etc/locale.gen.bak 2>/dev/null || true; \
           tmp=$(mktemp /tmp/locale.gen.XXXXXX); \
           awk -v target=\"$TARGET_LOC\" ' \
             BEGIN {{ found=0 }} \
             {{ \
               line=$0; \
               clean=line; \
               sub(/^[[:space:]]*#[[:space:]]*/, \"\", clean); \
               split(clean, parts, /[[:space:]]+/); \
               if (parts[1] == target) {{ \
                 sub(/^[[:space:]]*#[[:space:]]*/, \"\", line); \
                 found=1; \
               }} \
               print line; \
             }} \
             END {{ \
               if (!found) printf \"%s UTF-8\\n\", target; \
             }}' /etc/locale.gen > \"$tmp\"; \
           install -m 0644 \"$tmp\" /etc/locale.gen; rm -f \"$tmp\"; \
         fi; \
         if command -v locale-gen >/dev/null 2>&1; then \
           locale-gen; \
         fi; \
         if command -v localectl >/dev/null 2>&1 && localectl set-locale \"LANG=$TARGET_LOC\" 2>/dev/null; then \
           true; \
         else \
           cp -p -n /etc/default/locale /etc/default/locale.bak 2>/dev/null || true; \
           printf 'LANG=%s\\n' \"$TARGET_LOC\" > /etc/default/locale; \
         fi"
    )
}

fn refresh_locale_state_preserving(current: &mut LocaleState, status_prefix: &str) {
    let filter = std::mem::take(&mut current.filter);
    let prev_selected = current.selected.clone();
    let mut fresh = read_locale_state();
    if fresh.available.contains(&prev_selected) {
        fresh.selected = prev_selected;
    }
    fresh.filter = filter;
    fresh.status_msg = format!("{status_prefix}: {} locali UTF-8 rilevati", fresh.installed.len());
    *current = fresh;
}

impl App {
    pub(crate) fn ui_locale(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui::title(ui, t("Lingua di sistema"));
        ui::hint(
            ui,
            t("Compatibile con qualsiasi ambiente desktop (GNOME, KDE, XFCE, IceWM, Wayland/X11) e sessioni testuali. L'applicazione completa avviene al nuovo accesso o riavvio."),
        );

        if !self.locale_state.loaded {
            self.locale_state = read_locale_state();
        }

        let busy = !self.action_enabled();
        if self.locale_state.was_busy && !busy && self.locale_state.reload_pending {
            self.locale_state.reload_pending = false;
            refresh_locale_state_preserving(&mut self.locale_state, "Aggiornato dopo operazione");
        }
        self.locale_state.was_busy = busy;

        ui::card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(t("Locale attivo:"));
                let label = if self.locale_state.current_lang.is_empty() {
                    t("Non rilevato")
                } else {
                    self.locale_state.current_lang.as_str()
                };
                ui::pill(ui, label, ui::ACCENT);

                if ui.add_enabled(self.action_enabled(), egui::Button::new(t("Ricarica"))).clicked() {
                    refresh_locale_state_preserving(&mut self.locale_state, "Aggiornato");
                }
            });

            if !self.locale_state.status_msg.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(&self.locale_state.status_msg)
                        .size(12.0)
                        .color(ui::text_dim()),
                );
            }

            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!(
                    "localectl: {} · locale-gen: {}",
                    if self.locale_state.has_localectl { "ok" } else { "fallback /etc/default/locale" },
                    if self.locale_state.has_locale_gen { "ok" } else { "non trovato" }
                ))
                .size(12.0)
                .color(ui::text_dim()),
            );

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(t("Nuovo locale:"));
                egui::ComboBox::from_id_salt("system_locale_combo")
                    .selected_text(&self.locale_state.selected)
                    .show_ui(ui, |ui| {
                        for loc in &self.locale_state.available {
                            ui.selectable_value(&mut self.locale_state.selected, loc.clone(), loc);
                        }
                    });

                let target = self.locale_state.selected.clone();
                if ui::primary_button(ui, t("Genera e imposta"), self.action_enabled() && !target.is_empty()).clicked() {
                    self.locale_state.reload_pending = true;
                    let script = build_apply_script(&target);
                    self.confirm = Some((
                        format!("{} ({target})?", t("Impostare il locale di sistema")).into(),
                        Box::new(move |ch| {
                            let (ok, out) = util::run_shell(&script, true);
                            if !ok && util::is_privilege_cancelled(&out) {
                                let msg = t("Operazione annullata: autorizzazione di amministratore non concessa.").to_string();
                                let _ = ch.send(crate::Msg::Log(msg));
                                return;
                            }
                            let mark = if ok { "✔" } else { "✘" };
                            let line = util::tail(out.trim(), 3).replace('\n', " | ");
                            let summary = format!("{mark} Locale: {line}");
                            let _ = ch.send(crate::Msg::Log(summary));
                        }),
                    ));
                    ctx.request_repaint();
                }
            });
        });

        ui.add_space(4.0);
        ui::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(t("Locale già generati")).strong());
                ui.label(format!("({})", self.locale_state.installed.len()));
            });
            if self.locale_state.installed.is_empty() {
                ui.label(t("Nessun locale UTF-8 rilevato da locale -a."));
            } else {
                ui.horizontal(|ui| {
                    ui.label(t("Filtro:"));
                    ui.text_edit_singleline(&mut self.locale_state.filter);
                });
                let q = self.locale_state.filter.trim().to_lowercase();
                egui::ScrollArea::vertical()
                    .id_salt("installed_locales_scroll")
                    .max_height(180.0)
                    .show(ui, |ui| {
                        for loc in self
                            .locale_state
                            .installed
                            .iter()
                            .filter(|l| q.is_empty() || l.to_lowercase().contains(&q))
                        {
                            ui.label(loc);
                        }
                    });
            }
        });

        self.show_out(ui, "locale", 160.0);
    }
}

#[cfg(test)]
mod regressioni_locale {
    use super::*;

    #[test]
    fn lo_script_non_sostituisce_locale_gen_con_un_file_temporaneo_0600() {
        let script = build_apply_script("it_IT.UTF-8");
        assert!(!script.contains("mv \"$tmp\" /etc/locale.gen"), "mv cambierebbe i permessi del file");

        assert!(!script.contains("cat \"$tmp\" > /etc/locale.gen"), "non troncare locale.gen con cat");
        assert!(script.contains("install -m 0644 \"$tmp\" /etc/locale.gen"));
    }

    #[test]
    fn lo_stato_letto_non_viene_riletto_a_ogni_frame() {
        assert!(!LocaleState::default().loaded);
    }
}
