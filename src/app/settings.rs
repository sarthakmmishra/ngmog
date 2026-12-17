//! Preferences saved in ~/.config/ngmog/settings.json, and their window.

use super::*;

/// Preferences kept between sessions in ~/.config/ngmog/settings.json.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Settings {
    pub(super) light: bool,
    /// UI zoom: text, icons and panels together (ctrl +/- also changes it).
    pub(super) scale: f32,
    /// Trace line width in points.
    pub(super) line: f32,
    /// Keep the curves from before a reload, faintly, for comparison.
    pub(super) ghosts: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { light: false, scale: 1.0, line: 1.4, ghosts: true }
    }
}

impl Settings {
    fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("ngmog").join("settings.json"))
    }

    pub(super) fn load() -> Settings {
        Settings::path().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub(super) fn save(&self) -> anyhow::Result<()> {
        let p = Settings::path().ok_or_else(|| anyhow::anyhow!("no HOME"))?;
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(p, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
}

impl App {
    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        let before = self.cfg.clone();
        let mut open = self.show_settings;
        egui::Window::new("Settings").open(&mut open).resizable(false).show(ctx, |ui| {
            egui::Grid::new("settings").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                ui.label("Theme");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.cfg.light, false, format!("{} Dark", icon::MOON));
                    ui.selectable_value(&mut self.cfg.light, true, format!("{} Light", icon::SUN));
                });
                ui.end_row();
                ui.label("Interface size");
                ui.add(
                    egui::Slider::new(&mut self.cfg.scale, 0.75..=2.0)
                        .step_by(0.05)
                        .clamping(egui::SliderClamping::Never)
                        .custom_formatter(|v, _| format!("{:.0} %", v * 100.0)),
                )
                .on_hover_text("Text, icons and panels. ctrl + / ctrl - also change it.");
                ui.end_row();
                ui.label("Trace width");
                ui.add(egui::Slider::new(&mut self.cfg.line, 0.5..=4.0).step_by(0.1).suffix(" px"));
                ui.end_row();
                ui.label("After a reload");
                ui.checkbox(&mut self.cfg.ghosts, "keep the previous run, faintly");
                ui.end_row();
            });
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Defaults").clicked() {
                    self.cfg = Settings::default();
                }
                ui.label(RichText::new("Saved in ~/.config/ngmog").small().weak());
            });
        });
        self.show_settings = open;
        if self.cfg != before {
            if self.cfg.scale != before.scale {
                ctx.set_zoom_factor(self.cfg.scale);
            }
            if before.ghosts && !self.cfg.ghosts {
                self.clear_ghosts();
            }
        }
    }
}
