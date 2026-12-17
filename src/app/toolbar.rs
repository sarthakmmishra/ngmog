//! Menu bar, icon toolbar and the tab row.

use super::*;

impl App {
    pub(super) fn top_bar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        egui::Panel::top("menu").show(ui, |ui| {
            ui.spacing_mut().interact_size.y = TOOL.y; // row as tall as the toolbar icons
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("Open raw file…   ctrl-O").clicked() {
                        self.open_dialog();
                        ui.close();
                    }
                    if ui.button("Choose netlist…").clicked() {
                        self.pick_netlist();
                        ui.close();
                    }
                    if ui.button("Reload all   ctrl-R").clicked() {
                        (0..self.data.len()).for_each(|i| self.reload(i));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Export traces as CSV…").clicked() {
                        self.export_csv();
                        ui.close();
                    }
                    if ui.button("Save plot as SVG…").clicked() {
                        self.svg_out = rfd::FileDialog::new().add_filter("SVG", &["svg"]).set_file_name("plot.svg").save_file();
                        ui.close();
                    }
                    if ui.button("Save window as PNG…").clicked() {
                        self.export_png(ctx);
                        ui.close();
                    }
                    if ui.button("Save session").clicked() {
                        self.status = match self.save_session() {
                            Ok(p) => format!("Saved {}", p.display()),
                            Err(e) => format!("Error: {e:#}"),
                        };
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Quit").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                ui.menu_button("Edit", |ui| {
                    if ui.add_enabled(!self.undo.is_empty(), egui::Button::new("Undo   ctrl-Z")).clicked() {
                        self.undo();
                        ui.close();
                    }
                    if ui.add_enabled(!self.redo.is_empty(), egui::Button::new("Redo   ctrl-shift-Z")).clicked() {
                        self.redo();
                        ui.close();
                    }
                });
                ui.menu_button("View", |ui| {
                    if ui.button(format!("{}  Settings…", icon::GEAR)).clicked() {
                        self.show_settings = true;
                        ui.close();
                    }
                    ui.separator();
                    ui.checkbox(&mut self.show_signals, "Signals panel   ctrl-B");
                    ui.checkbox(&mut self.drawer, "Results / markers / log drawer   ctrl-J");
                    let mut on = self.listen_on;
                    if ui.checkbox(&mut on, "Listen for xschem (127.0.0.1:2020)").changed() {
                        if on {
                            self.listen(2020);
                        } else {
                            self.listen_on = false;
                        }
                    }
                    if ui.button("Clear previous run").clicked() {
                        self.clear_ghosts();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Fit   F").clicked() {
                        self.fit();
                        ui.close();
                    }
                    if ui.button("Zoom back   Backspace").clicked() {
                        self.zoom_back();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("New strip   N").clicked() {
                        self.new_strip();
                        ui.close();
                    }
                    if ui.button("Remove empty strips").clicked() {
                        self.remove_empty_strips();
                        ui.close();
                    }
                    if ui.button("Clear all traces").clicked() {
                        self.checkpoint();
                        self.strips = vec![Strip::default()];
                        self.cur_strip = 0;
                        self.markers.clear();
                        self.delta = None;
                        ui.close();
                    }
                    if ui.button("Clear markers").clicked() {
                        self.clear_markers();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("New tab   ctrl-T").clicked() {
                        self.new_page(None);
                        ui.close();
                    }
                    if ui.button("Duplicate tab").clicked() {
                        self.new_page(Some(self.page));
                        ui.close();
                    }
                    if ui.add_enabled(self.pages.len() > 1, egui::Button::new("Close tab   ctrl-W")).clicked() {
                        self.close_page(self.page);
                        ui.close();
                    }
                });
                ui.menu_button("Help", |ui| {
                    if ui.button("Keys and mouse   F1").clicked() {
                        self.show_help = true;
                        ui.close();
                    }
                    if ui.button("Calculator functions").clicked() {
                        self.show_funcs = true;
                        ui.close();
                    }
                });
                ui.separator();
                self.toolbar(ui, ctx);
            });
        });
    }

    /// The icon row: the things used every few seconds, so they are one click away.
    pub(super) fn toolbar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        ui.spacing_mut().item_spacing.x = 3.0;
        let gap = |ui: &mut Ui| {
            ui.add_space(3.0);
            ui.separator();
            ui.add_space(3.0);
        };
        if tool_btn(ui, icon::FOLDER_OPEN, "Open raw file (ctrl-O)", false, true, None).clicked() {
            self.open_dialog();
        }
        if tool_btn(ui, icon::ARROW_CLOCKWISE, "Reload all files (ctrl-R)", false, !self.data.is_empty(), None).clicked() {
            (0..self.data.len()).for_each(|i| self.reload(i));
        }
        gap(ui);
        ui.add(TextEdit::singleline(&mut self.netlist).desired_width(160.0).min_size(egui::vec2(0.0, TOOL.y)).align(Align2::LEFT_CENTER).hint_text("netlist.cir"))
            .on_hover_text(if self.netlist.is_empty() { "Netlist to run with ngspice" } else { &self.netlist });
        if tool_btn(ui, icon::DOTS_THREE, "Choose netlist…", false, true, None).clicked() {
            self.pick_netlist();
        }
        if self.run_rx.is_some() {
            if tool_btn(ui, icon::STOP, "Stop ngspice", false, true, Some(Color32::from_rgb(235, 110, 110))).clicked()
                && let Some(c) = &self.run_cancel
            {
                c.cancel();
            }
        } else if tool_btn(ui, icon::PLAY, "Run ngspice (F5)", false, !self.netlist.trim().is_empty(), Some(Color32::from_rgb(110, 200, 110))).clicked() {
            self.start_run(PathBuf::from(self.netlist.trim()), ctx);
        }
        gap(ui);
        if tool_btn(ui, icon::SIDEBAR_SIMPLE, "Signals panel (ctrl-B)", self.show_signals, true, None).clicked() {
            self.show_signals = !self.show_signals;
        }
        if tool_btn(ui, icon::SQUARE_HALF_BOTTOM, "Results / markers / log drawer (ctrl-J)", self.drawer, true, None).clicked() {
            self.drawer = !self.drawer;
        }
        gap(ui);
        if tool_btn(ui, icon::CORNERS_OUT, "Fit all (F)", false, true, None).clicked() {
            self.fit();
        }
        if tool_btn(ui, icon::ARROW_U_UP_LEFT, "Zoom back (Backspace)", false, !self.zoom_hist.is_empty(), None).clicked() {
            self.zoom_back();
        }
        gap(ui);
        for (tool, glyph, tip) in [
            (Tool::V, icon::LINE_VERTICAL, "Vertical marker (V): reads every trace at x"),
            (Tool::H, icon::LINE_SEGMENT, "Horizontal marker (H): reads every crossing"),
            (Tool::P, icon::CROSSHAIR, "Point marker on a trace (M)"),
        ] {
            if tool_btn(ui, glyph, tip, self.place == Some(tool), true, None).clicked() {
                self.place = if self.place == Some(tool) { None } else { Some(tool) };
            }
        }
        if tool_btn(ui, icon::BROOM, "Clear markers (shift-D)", false, !self.markers.is_empty(), None).clicked() {
            self.clear_markers();
        }
        gap(ui);
        if tool_btn(ui, icon::GEAR, "Settings", self.show_settings, true, None).clicked() {
            self.show_settings = !self.show_settings;
        }
        if tool_btn(ui, icon::QUESTION, "Keys and mouse (F1)", self.show_help, true, None).clicked() {
            self.show_help = !self.show_help;
        }
    }

    pub(super) fn page_tabs(&mut self, ui: &mut Ui) {
        let mut action: Option<(usize, u8)> = None; // 0 switch, 1 close, 2 duplicate, 3 rename
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.x = 2.0;
            for i in 0..self.pages.len() {
                if self.renaming == Some(i) {
                    let r = ui.add(TextEdit::singleline(&mut self.pages[i].name).desired_width(110.0));
                    r.request_focus();
                    if r.lost_focus() || ui.input(|i| i.key_pressed(Key::Enter)) {
                        self.renaming = None;
                        if self.pages[i].name.trim().is_empty() {
                            self.pages[i].name = format!("Page {}", i + 1);
                        }
                    }
                    continue;
                }
                let r = ui.add(egui::Button::selectable(i == self.page, &self.pages[i].name));
                if r.clicked() {
                    action = Some((i, 0));
                }
                if r.middle_clicked() {
                    action = Some((i, 1));
                }
                if r.double_clicked() {
                    action = Some((i, 3));
                }
                r.context_menu(|ui| {
                    if ui.button("Rename").clicked() {
                        action = Some((i, 3));
                        ui.close();
                    }
                    if ui.button("Duplicate").clicked() {
                        action = Some((i, 2));
                        ui.close();
                    }
                    if ui.button("Close").clicked() {
                        action = Some((i, 1));
                        ui.close();
                    }
                });
                if i == self.page && ui.small_button(icon::X).on_hover_text("Close tab (ctrl-W)").clicked() {
                    action = Some((i, 1));
                }
            }
            if ui.small_button(icon::PLUS).on_hover_text("New tab (ctrl-T)").clicked() {
                action = Some((self.pages.len(), 4));
            }
        });
        match action {
            Some((i, 0)) => self.switch_page(i),
            Some((i, 1)) => self.close_page(i),
            Some((i, 2)) => self.new_page(Some(i)),
            Some((i, 3)) => self.renaming = Some(i),
            Some((_, 4)) => self.new_page(None),
            _ => {}
        }
    }
}

/// Toolbar button size; the glyph is drawn at `TOOL_ICON` px.
const TOOL_ICON: f32 = 20.0;

/// One toolbar icon: a fixed-size button, highlighted while `on`, greyed when not `enabled`.
fn tool_btn(ui: &mut Ui, glyph: &str, tip: &str, on: bool, enabled: bool, color: Option<Color32>) -> egui::Response {
    let mut text = RichText::new(glyph).size(TOOL_ICON);
    if let Some(c) = color {
        text = text.color(c);
    }
    ui.add_enabled(enabled, egui::Button::selectable(on, text).min_size(TOOL)).on_hover_text(tip)
}
