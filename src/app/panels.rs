//! Signal browser, bottom drawer, calculator bar, windows and keyboard shortcuts.

use super::*;

impl App {
    pub(super) fn browser(&mut self, ui: &mut Ui) {
        ui.add_space(2.0);
        ui.add(
            TextEdit::singleline(&mut self.filter)
                .hint_text(format!("{}  filter signals", icon::MAGNIFYING_GLASS))
                .desired_width(f32::INFINITY),
        );
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.spacing_mut().indent = 12.0;
        let mut action: Option<(String, usize, String, PlotMode)> = None;
        let mut insert: Option<String> = None;
        let mut reload = None;
        let mut close = None;
        let filter = self.filter.to_ascii_lowercase();
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            if !self.def_order.is_empty() && !self.data.is_empty() {
                egui::CollapsingHeader::new(RichText::new("Definitions").strong()).default_open(true).show(ui, |ui| {
                    let mut del = None;
                    for n in &self.def_order {
                        let body = self.defs.get(&n.to_ascii_lowercase()).cloned().unwrap_or_default();
                        let r = ui.selectable_label(false, n.as_str()).on_hover_text(format!("{n} = {body}"));
                        let (f, p) = (self.sel.0, self.data[self.sel.0].plots[self.sel.1].id.clone());
                        if r.clicked() {
                            if ui.input(|i| i.modifiers.command) {
                                insert = Some(n.clone());
                            } else {
                                let mode = if ui.input(|i| i.modifiers.shift) { PlotMode::NewStrip } else { PlotMode::Here };
                                action = Some((n.clone(), f, p.clone(), mode));
                            }
                        }
                        r.context_menu(|ui| {
                            if ui.button("Edit in calculator").clicked() {
                                insert = Some(format!("{n} = {body}"));
                                ui.close();
                            }
                            if ui.button("Delete").clicked() {
                                del = Some(n.clone());
                                ui.close();
                            }
                        });
                    }
                    if let Some(n) = del {
                        self.defs.remove(&n.to_ascii_lowercase());
                        self.def_order.retain(|x| *x != n);
                        self.refresh();
                    }
                });
            }
            for (fi, d) in self.data.iter().enumerate() {
                let h = egui::CollapsingHeader::new(RichText::new(d.file_name()).strong()).id_salt(("file", fi)).default_open(true).show(
                    ui,
                    |ui| {
                        let nplots = d.plots.len();
                        for (pi, p) in d.plots.iter().enumerate() {
                            let title = format!(
                                "{} · {}{}",
                                p.id,
                                p.plotname,
                                if p.members.len() > 1 { format!(" ({} runs)", p.members.len()) } else { String::new() }
                            );
                            let is_sel = self.sel == (fi, pi);
                            let title =
                                if is_sel { RichText::new(title).color(Color32::from_rgb(140, 190, 255)) } else { RichText::new(title) };
                            egui::CollapsingHeader::new(title)
                                .id_salt(("plot", fi, pi))
                                .default_open(pi + 1 == nplots || !filter.is_empty())
                                .show(ui, |ui| {
                                    let mut tree = Node::default();
                                    let skip_x = p.members.iter().all(|m| m.x.len() > 1);
                                    for (vi, v) in p.vars.iter().enumerate() {
                                        if (vi == 0 && skip_x) || (!filter.is_empty() && !v.name.to_ascii_lowercase().contains(&filter)) {
                                            continue;
                                        }
                                        tree.insert(&v.name, vi);
                                    }
                                    tree.show(ui, &format!("{fi}/{pi}"), &mut |ui, vi| {
                                        let name = &p.vars[vi].name;
                                        let q = quote(name);
                                        let leaf = leaf_name(name);
                                        // An operating point has one value per signal: show it instead of a plot.
                                        let text = if skip_x {
                                            leaf
                                        } else {
                                            let c = p.members[0].cols[vi].get(0);
                                            let u = units::kind_unit(&p.vars[vi].kind);
                                            let v = if c.im == 0.0 {
                                                eng(c.re, u)
                                            } else {
                                                format!("{} @ {:.1}°", eng(c.norm(), u), c.arg().to_degrees())
                                            };
                                            format!("{leaf}   {v}")
                                        };
                                        let r = ui.selectable_label(false, text).on_hover_text(format!("{name} ({})", p.vars[vi].kind));
                                        let def = if p.complex { format!("db20({q})") } else { q.clone() };
                                        if r.clicked() {
                                            let m = ui.input(|i| i.modifiers);
                                            if m.command {
                                                insert = Some(q.clone());
                                            } else {
                                                let mode = if m.shift { PlotMode::NewStrip } else { PlotMode::Here };
                                                action = Some((def.clone(), fi, p.id.clone(), mode));
                                            }
                                        }
                                        r.context_menu(|ui| {
                                            let opts: &[(&str, String)] = if p.complex {
                                                &[
                                                    ("dB20", format!("db20({q})")),
                                                    ("phase (deg)", format!("phase({q})")),
                                                    ("phase unwrapped", format!("phaseUnwrap({q})")),
                                                    ("magnitude", format!("mag({q})")),
                                                    ("real", format!("real({q})")),
                                                    ("imaginary", format!("imag({q})")),
                                                ]
                                            } else {
                                                &[
                                                    ("plot", q.clone()),
                                                    ("derivative", format!("deriv({q})")),
                                                    ("integral", format!("integ({q})")),
                                                ]
                                            };
                                            for (label, e) in opts {
                                                if ui.button(*label).clicked() {
                                                    action = Some((e.clone(), fi, p.id.clone(), PlotMode::Here));
                                                    ui.close();
                                                }
                                            }
                                            if p.complex && ui.button("dB + phase (Bode, new strips)").clicked() {
                                                action = Some((format!("db20({q})"), fi, p.id.clone(), PlotMode::NewStrip));
                                                insert = Some(format!("\u{0}{}", q)); // marker: also add phase strip
                                                ui.close();
                                            }
                                            if ui.button("plot in new strip").clicked() {
                                                action = Some((def.clone(), fi, p.id.clone(), PlotMode::NewStrip));
                                                ui.close();
                                            }
                                            if ui.button("insert name in calculator").clicked() {
                                                insert = Some(q.clone());
                                                ui.close();
                                            }
                                        });
                                    });
                                });
                        }
                    },
                );
                h.header_response.context_menu(|ui| {
                    if ui.button("Reload").clicked() {
                        reload = Some(fi);
                        ui.close();
                    }
                    if ui.button("Close").clicked() {
                        close = Some(fi);
                        ui.close();
                    }
                });
            }
        });
        if let Some(i) = reload {
            self.reload(i);
        }
        if let Some(i) = close {
            self.close_file(i);
        }
        let bode = insert.as_ref().is_some_and(|s| s.starts_with('\u{0}'));
        if let Some((expr, f, p, mode)) = action {
            if let Some(pi) = self.data.get(f).and_then(|d| d.plot(&p)) {
                self.sel = (f, pi);
            }
            if self.add_trace(&expr, f, &p, mode) && bode {
                let q = insert.as_ref().unwrap()[1..].to_string();
                self.add_trace(&format!("phaseUnwrap({q})"), f, &p, PlotMode::NewStrip);
            }
        }
        if let Some(s) = insert.filter(|_| !bode) {
            self.insert_calc(&s);
        }
    }

    /// Bottom drawer: calculator history, marker table, ngspice log.
    pub(super) fn drawer_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Calc, format!("{} Results", icon::FUNCTION));
            let fails = self.failed_measures();
            let ml = format!(
                "{} Measures ({}{})",
                icon::CHECK_SQUARE,
                self.measures.len(),
                if fails > 0 { format!(", {fails} fail") } else { String::new() }
            );
            ui.selectable_value(&mut self.tab, Tab::Measures, if fails > 0 { RichText::new(ml).color(FAIL) } else { RichText::new(ml) });
            ui.selectable_value(&mut self.tab, Tab::Markers, format!("{} Markers ({})", icon::MAP_PIN, self.markers.len()));
            ui.selectable_value(
                &mut self.tab,
                Tab::Log,
                format!("{} ngspice log{}", icon::TERMINAL_WINDOW, if self.run_rx.is_some() { " (running)" } else { "" }),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button(icon::X).on_hover_text("Hide drawer (ctrl-J)").clicked() {
                    self.drawer = false;
                }
            });
        });
        ui.separator();
        match self.tab {
            Tab::Calc => self.results_ui(ui),
            Tab::Measures => self.measures_ui(ui),
            Tab::Markers => self.markers_ui(ui),
            Tab::Log => {
                egui::ScrollArea::both().stick_to_bottom(true).auto_shrink([false; 2]).show(ui, |ui| {
                    for l in &self.run_log {
                        ui.label(RichText::new(l).monospace().small());
                    }
                });
            }
        }
    }

    /// One line under the plot: context, expression, last result.
    pub(super) fn calc_bar(&mut self, ui: &mut Ui) {
        let mut mode = None;
        let mut input = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon::CALCULATOR).size(16.0)).on_hover_text("Calculator (E)");
            if self.data.is_empty() {
                ui.add_enabled(
                    false,
                    TextEdit::singleline(&mut String::new())
                        .hint_text("open a raw file to use the calculator")
                        .desired_width(f32::INFINITY),
                );
                return;
            }
            let d = &self.data[self.sel.0];
            let p = &d.plots[self.sel.1];
            let many = self.data.len() > 1;
            let cur = if many { format!("{}:{}", d.file_name(), p.id) } else { p.id.clone() };
            egui::ComboBox::from_id_salt("ctx")
                .selected_text(RichText::new(cur).small())
                .width(70.0)
                .show_ui(ui, |ui| {
                    for (fi, d) in self.data.iter().enumerate() {
                        for (pi, p) in d.plots.iter().enumerate() {
                            ui.selectable_value(&mut self.sel, (fi, pi), format!("{} : {} · {}", d.file_name(), p.id, p.plotname));
                        }
                    }
                })
                .response
                .on_hover_text("Plot the expression's names refer to");
            let last = self.results.last().cloned();
            let res_w =
                last.as_ref().map_or(0.0, |(_, r, ..)| (r.chars().count().min(48) as f32 * 7.5 + 20.0).min(ui.available_width() * 0.4));
            let w = (ui.available_width() - res_w - 70.0).max(120.0);
            let r = ui.add(
                TextEdit::singleline(&mut self.calc)
                    .id_salt("calc_input")
                    .font(TextStyle::Monospace)
                    .desired_width(w)
                    .hint_text("db20(v(out)/v(in))  ·  gain = v(out)/v(in)  ·  phaseMargin(v(out))  ·  cross(v(out), 0.5, 1, 'rise')"),
            );
            if ui.button(icon::ARROW_RIGHT).on_hover_text("Plot (Enter) · shift-Enter: new strip · ctrl-Enter: value only").clicked() {
                mode = Some(PlotMode::Here);
            }
            if let Some((src, res, err, _)) = last {
                let color = if err { Color32::from_rgb(255, 120, 120) } else { Color32::from_gray(220) };
                let shown: String = if res.chars().count() > 48 { res.chars().take(47).collect::<String>() + "…" } else { res.clone() };
                let l = ui
                    .add(egui::Label::new(RichText::new(shown).monospace().color(color)).sense(Sense::click()))
                    .on_hover_text(format!("{src}\n= {res}\n\nclick: copy · all results in the drawer (ctrl-J)"));
                if l.clicked() {
                    ui.ctx().copy_text(res);
                }
            }
            input = Some(r);
        });
        let Some(r) = input else { return };
        if self.focus_calc {
            r.request_focus();
            self.focus_calc = false;
        }
        if r.has_focus() || r.lost_focus() {
            let (enter, up, down, esc, m) = ui.input(|i| {
                (
                    i.key_pressed(Key::Enter),
                    i.key_pressed(Key::ArrowUp),
                    i.key_pressed(Key::ArrowDown),
                    i.key_pressed(Key::Escape),
                    i.modifiers,
                )
            });
            if enter {
                mode = Some(if m.command {
                    PlotMode::EvalOnly
                } else if m.shift {
                    PlotMode::NewStrip
                } else {
                    PlotMode::Here
                });
                r.request_focus();
            }
            if esc {
                r.surrender_focus();
            }
            if (up || down) && !self.history.is_empty() {
                let n = self.history.len();
                let p = match (self.hist_pos, up) {
                    (None, true) => Some(n - 1),
                    (None, false) => None,
                    (Some(p), true) => Some(p.saturating_sub(1)),
                    (Some(p), false) => Some((p + 1).min(n - 1)),
                };
                if let Some(p) = p {
                    self.hist_pos = Some(p);
                    self.calc = self.history[p].clone();
                }
            }
        }
        // Completion of the identifier being typed, in a popup above the input.
        let prefix: String =
            self.calc.chars().rev().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<Vec<_>>().into_iter().rev().collect();
        if prefix.len() >= 2 && r.has_focus() {
            let pl = prefix.to_ascii_lowercase();
            let p = &self.data[self.sel.0].plots[self.sel.1];
            let mut sugg: Vec<(String, String)> = funcs::FUNCS
                .iter()
                .filter(|f| f.0.starts_with(&pl))
                .map(|f| (f.1.to_string(), format!("{}(", f.1.split('(').next().unwrap())))
                .collect();
            sugg.extend(
                p.vars
                    .iter()
                    .map(|v| leaf_inner(&v.name))
                    .filter(|n| n.to_ascii_lowercase().starts_with(&pl))
                    .map(|n| (n.to_string(), n.to_string())),
            );
            sugg.extend(self.def_order.iter().filter(|n| n.to_ascii_lowercase().starts_with(&pl)).map(|n| (n.clone(), n.clone())));
            sugg.truncate(10);
            if !sugg.is_empty() {
                egui::Area::new(egui::Id::unique("calc_sugg"))
                    .order(egui::Order::Foreground)
                    .pivot(Align2::LEFT_BOTTOM)
                    .fixed_pos(r.rect.left_top() - vec2(0.0, 2.0))
                    .show(ui.ctx(), |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            for (label, ins) in sugg {
                                if ui.selectable_label(false, RichText::new(label).monospace()).clicked() {
                                    let keep = self.calc.len() - prefix.len();
                                    self.calc.truncate(keep);
                                    self.calc.push_str(&ins);
                                    self.focus_calc = true;
                                }
                            }
                        });
                    });
            }
        }
        if let Some(m) = mode {
            self.submit(m);
        }
    }

    pub(super) fn results_ui(&mut self, ui: &mut Ui) {
        let mut edit = None;
        let mut act: Option<(u8, String)> = None;
        if self.results.is_empty() {
            ui.label(
                RichText::new("Results of the calculator appear here. Scalars (bandwidth, cross, phaseMargin ...) print; waveforms plot.")
                    .small(),
            );
        }
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            for (src, res, err, runs) in self.results.iter().rev() {
                if *runs {
                    ui.horizontal(|ui| {
                        for (k, label, tip) in [
                            (0, "plot vs sweep", "sweep(): the value of each run against the swept parameter"),
                            (1, "histogram", "histogram(): distribution over the runs"),
                            (2, "mean, σ", "mean() and stddev() over the runs"),
                        ] {
                            if ui.small_button(label).on_hover_text(tip).clicked() {
                                act = Some((k, src.clone()));
                            }
                        }
                    });
                }
                let color = if *err { Color32::from_rgb(255, 120, 120) } else { ui.visuals().text_color() };
                let r =
                    ui.add(egui::Label::new(RichText::new(format!("{src}\n    = {res}")).monospace().color(color)).sense(Sense::click()));
                let r = r.on_hover_text("click: copy result · right-click: edit expression");
                if r.clicked() {
                    ui.ctx().copy_text(res.clone());
                }
                if r.secondary_clicked() {
                    edit = Some(src.clone());
                }
            }
        });
        if let Some(e) = edit {
            self.calc = e;
            self.focus_calc = true;
        }
        if let Some((k, src)) = act {
            // A definition's source is "name = expr": its name stands for it.
            let e = match split_def(&src) {
                (Some(n), _) => n.to_string(),
                (None, e) => e.to_string(),
            };
            let (file, plot) = (self.sel.0, self.data[self.sel.0].plots[self.sel.1].id.clone());
            match k {
                0 => _ = self.add_trace(&format!("sweep({e})"), file, &plot, PlotMode::NewStrip),
                1 => _ = self.add_trace(&format!("histogram({e})"), file, &plot, PlotMode::NewStrip),
                _ => {
                    self.calc_result(file, &plot, &format!("mean({e})"));
                    self.calc_result(file, &plot, &format!("stddev({e})"));
                }
            }
        }
    }

    pub(super) fn measures_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let src = self.calc.trim().to_string();
            if ui
                .add_enabled(
                    !src.is_empty() && !self.data.is_empty(),
                    egui::Button::new(format!("{} Add the calculator expression", icon::PLUS)),
                )
                .on_hover_text("Measured in the calculator's file and plot, again after every reload or run")
                .clicked()
            {
                let plot = self.data[self.sel.0].plots[self.sel.1].id.clone();
                self.measures.push(Measure { expr: src, file: self.sel.0, plot, ..Default::default() });
                self.recheck();
            }
            ui.label(
                RichText::new(
                    "Limits take SPICE suffixes (1meg, 2.5u); leave empty for none. Saved with the session; `ngmog check` runs them.",
                )
                .small(),
            );
        });
        let mut changed = false;
        let mut del = None;
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            egui::Grid::new("measures").striped(true).num_columns(6).show(ui, |ui| {
                for h in ["Expression", "min", "max", "Result", "", ""] {
                    ui.label(RichText::new(h).strong());
                }
                ui.end_row();
                for (i, m) in self.measures.iter_mut().enumerate() {
                    for (f, w) in [(&mut m.expr, 280.0), (&mut m.lo, 70.0), (&mut m.hi, 70.0)] {
                        let r = ui.add_sized([w, 20.0], egui::TextEdit::singleline(f).font(egui::TextStyle::Monospace));
                        changed |= r.lost_focus();
                    }
                    let o = self.measure_out.get(i);
                    let text = o.map_or("", |o| o.text.as_str());
                    let (word, color) = match o.and_then(|o| o.pass) {
                        Some(true) => ("PASS", PASS),
                        Some(false) => ("FAIL", FAIL),
                        None => ("", Color32::GRAY),
                    };
                    ui.label(RichText::new(text).monospace()).on_hover_text(text);
                    ui.label(RichText::new(word).strong().color(color));
                    if ui.small_button(icon::TRASH).on_hover_text("Delete").clicked() {
                        del = Some(i);
                    }
                    ui.end_row();
                }
            });
        });
        if let Some(i) = del {
            self.measures.remove(i);
            changed = true;
        }
        if changed {
            self.recheck();
        }
    }

    pub(super) fn windows(&mut self, ctx: &egui::Context) {
        self.settings_window(ctx);
        self.marker_window(ctx);
        egui::Window::new("Keys and mouse").open(&mut self.show_help).resizable(false).show(ctx, |ui| {
            egui::Grid::new("keys").striped(true).show(ui, |ui| {
                for (k, v) in KEYS {
                    ui.label(RichText::new(*k).monospace().strong());
                    ui.label(*v);
                    ui.end_row();
                }
            });
        });
        let mut ins = None;
        egui::Window::new("Calculator functions").open(&mut self.show_funcs).default_size([560.0, 480.0]).show(ctx, |ui| {
            ui.label(
                RichText::new(
                    "Names: v(out), i(vdd), v(a,b), bare node names, \"odd names\", plot:v(x), \"file.raw:plot:v(x)\".  \
                 Numbers take SPICE suffixes (2.2u, 10meg). Phase is in degrees. On a sweep family every function \
                 applies per run. Define with  name = expr ;  delete with  name = .",
                )
                .small(),
            );
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::Grid::new("funcs").striped(true).show(ui, |ui| {
                    for (name, sig, desc) in funcs::FUNCS {
                        if ui.link(RichText::new(*sig).monospace()).on_hover_text("insert").clicked() {
                            let n = sig.split('(').next().unwrap_or(name);
                            ins = Some(format!("{n}("));
                        }
                        ui.label(*desc);
                        ui.end_row();
                    }
                });
            });
        });
        if let Some(s) = ins {
            self.insert_calc(&s);
        }
        if let Some(id) = self.stats {
            let key = self.find_trace(id).and_then(|(s, t)| {
                let xv = self.xview(s)?;
                let data = t.curves.iter().map(|c| std::sync::Arc::as_ptr(&c.y) as *const f64 as usize).collect();
                Some((id, xv.x0, xv.x1, t.hidden.clone(), data))
            });
            let Some(key) = key else {
                self.stats = None;
                return;
            };
            if self.stats_cache.as_ref().is_none_or(|c| c.0 != key) {
                let Some(rows) = self.stats_rows(id) else {
                    self.stats = None;
                    return;
                };
                self.stats_cache = Some((key, rows));
            }
            let Some((_, (title, rows))) = self.stats_cache.clone() else { return };
            let mut open = true;
            egui::Window::new("Statistics").id(egui::Id::unique("stats")).open(&mut open).default_width(620.0).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&title).small());
                    if ui.small_button(format!("{} Copy", icon::COPY)).clicked() {
                        let t: String = rows.iter().map(|r| r.join("\t") + "\n").collect();
                        ui.ctx().copy_text(format!("trace\tavg\trms\tmin\tmax\tpp\tintegral\n{t}"));
                    }
                });
                egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                    egui::Grid::new("stats_grid").striped(true).num_columns(7).show(ui, |ui| {
                        for h in ["", "avg", "rms", "min", "max", "pp", "integral"] {
                            ui.label(RichText::new(h).strong());
                        }
                        ui.end_row();
                        for r in &rows {
                            for c in r {
                                ui.label(RichText::new(c).monospace());
                            }
                            ui.end_row();
                        }
                    });
                });
                ui.label(RichText::new("Follows zoom and pan. avg and rms are weighted by x.").small().weak());
            });
            if !open {
                self.stats = None;
            }
        }
    }

    pub(super) fn hotkeys(&mut self, ctx: &egui::Context) {
        // Window-level shortcuts work even while typing in the calculator.
        let (o, b, j, t, w, pgup, pgdn) = ctx.input_mut(|i| {
            use egui::{KeyboardShortcut as K, Modifiers as M};
            (
                i.consume_shortcut(&K::new(M::COMMAND, Key::O)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::B)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::J)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::T)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::W)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::PageUp)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::PageDown)),
            )
        });
        if o {
            self.open_dialog();
        }
        if b {
            self.show_signals = !self.show_signals;
        }
        if j {
            self.drawer = !self.drawer;
        }
        if t {
            self.new_page(None);
        }
        if w && self.pages.len() > 1 {
            self.close_page(self.page);
        }
        if pgup && self.page > 0 {
            self.switch_page(self.page - 1);
        }
        if pgdn {
            self.switch_page(self.page + 1);
        }
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let (keys, m) = ctx.input(|i| {
            let k: Vec<Key> = [
                Key::V,
                Key::H,
                Key::M,
                Key::D,
                Key::F,
                Key::N,
                Key::E,
                Key::R,
                Key::Delete,
                Key::Backspace,
                Key::F1,
                Key::F5,
                Key::Escape,
                Key::Z,
                Key::Y,
                Key::ArrowLeft,
                Key::ArrowRight,
                Key::ArrowUp,
                Key::ArrowDown,
            ]
            .into_iter()
            .filter(|k| i.key_pressed(*k))
            .collect();
            (k, i.modifiers)
        });
        let hover = self.hover;
        let plain = !m.command && !m.alt;
        for k in keys {
            match k {
                Key::F1 => self.show_help = !self.show_help,
                Key::Z if m.command && m.shift => self.redo(),
                Key::Z if m.command => self.undo(),
                Key::Y if m.command => self.redo(),
                Key::F5 if !self.netlist.trim().is_empty() => self.start_run(PathBuf::from(self.netlist.trim()), ctx),
                Key::R if m.command => (0..self.data.len()).for_each(|i| self.reload(i)),
                Key::F if plain => self.fit(),
                Key::Backspace => self.zoom_back(),
                Key::N if plain => self.new_strip(),
                Key::E if plain => self.focus_calc = true,
                Key::Escape => {
                    self.box_start = None;
                    self.selected = None;
                    self.sel_marker = None;
                    self.place = None;
                }
                Key::Delete => {
                    if let Some(id) = self.sel_marker.take() {
                        self.delete_marker(id);
                    } else if let Some(id) = self.selected {
                        self.remove_trace(id);
                    }
                }
                Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown => {
                    let step = if m.shift { 10.0 } else { 1.0 };
                    let (dx, dy) = match k {
                        Key::ArrowLeft => (-step, 0.0),
                        Key::ArrowRight => (step, 0.0),
                        Key::ArrowUp => (0.0, -step),
                        _ => (0.0, step),
                    };
                    if self.sel_marker.is_some() {
                        self.checkpoint_burst();
                    }
                    self.nudge_marker(dx, dy);
                }
                Key::D if plain && m.shift => self.clear_markers(),
                Key::D if plain => {
                    if let Some(id) = hover.and_then(|h| self.marker_at(h.pos)) {
                        self.delete_marker(id);
                    }
                }
                Key::V | Key::H | Key::M if plain => {
                    let tool = match k {
                        Key::V => Tool::V,
                        Key::H => Tool::H,
                        _ => Tool::P,
                    };
                    if let Some(h) = hover {
                        self.place_marker(tool, h, k == Key::M && m.shift);
                    }
                }
                _ => {}
            }
        }
    }
}
