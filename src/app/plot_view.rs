//! The plot: mouse interaction, drawing and the right-click menu.

use super::*;

#[derive(Clone, Copy)]
enum TAct {
    Stats,
    Fft,
    Adc,
    Overlay(usize),
    Diff(usize),
}

impl App {
    /// Nearest curve to a screen point within a strip: (trace id, member, distance px).
    pub(super) fn nearest_curve(&self, strip: usize, p: Pos2, r: Rect, yv: &YView) -> Option<(u64, usize, f32)> {
        let xv = self.xview(strip)?;
        let x = xv.from_px(p.x, r);
        let mut best: Option<(u64, usize, f32)> = None;
        for t in &self.strips.get(strip)?.traces {
            for (k, c) in t.curves.iter().enumerate() {
                if t.hidden.contains(&k) || c.x.is_empty() || x < c.x[0] || x > c.x[c.x.len() - 1] {
                    continue;
                }
                let y = c.y_at(x);
                if !y.is_finite() {
                    continue;
                }
                let d = (yv.to_px(y, r) - p.y).abs();
                if best.is_none_or(|b| d < b.2) {
                    best = Some((t.id, k, d));
                }
            }
        }
        best
    }

    pub(super) fn plot_ui(&mut self, ui: &mut Ui) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let area = resp.rect;
        // Traces that failed still get a strip, so their legend shows the error.
        let has_traces = self.strips.iter().any(|s| !s.traces.is_empty());
        if !has_traces {
            painter.text(
                area.center(),
                Align2::CENTER_CENTER,
                if self.data.is_empty() { "Open a raw file or run a netlist" } else { "Click a signal on the left to plot it" },
                FontId::proportional(16.0),
                self.th().text,
            );
            self.hover = None;
            self.plot_rects.clear();
            return;
        }
        let ns = self.strips.len();
        let doms: Vec<String> = (0..ns).map(|s| self.dom(s)).collect();
        let mut views = self.xv.clone();
        for d in &doms {
            if !views.contains_key(d) {
                self.fit_dom(d);
                views = self.xv.clone();
            }
        }
        let fallback = XView { x0: 0.0, x1: 1.0, log: false };
        let view = |views: &HashMap<String, XView>, s: usize| views.get(&doms[s]).copied().unwrap_or(fallback);
        // X labels under the last strip of each run of strips sharing a domain.
        let labels: Vec<bool> = (0..ns).map(|s| s + 1 == ns || doms[s + 1] != doms[s]).collect();
        let plot = Rect::from_min_max(area.min + vec2(64.0, 6.0), area.max - vec2(14.0, 22.0));
        if plot.width() < 20.0 || plot.height() < 20.0 {
            return;
        }
        let gaps: Vec<f32> = (0..ns.saturating_sub(1)).map(|s| if labels[s] { 26.0 } else { 8.0 }).collect();
        // Logic strips get a fixed lane height; analog strips share the rest.
        let avail = plot.height() - gaps.iter().sum::<f32>();
        let lanes: Vec<usize> = (0..ns).map(|s| if self.strip_digital(s) { self.lanes(s).max(1) } else { 0 }).collect();
        let n_an = lanes.iter().filter(|&&l| l == 0).count();
        let total_lanes = lanes.iter().sum::<usize>().max(1) as f32;
        let lane_h = 22f32.min(avail * if n_an > 0 { 0.6 } else { 1.0 } / total_lanes).max(8.0);
        let fixed: f32 = lanes.iter().filter(|&&l| l > 0).map(|&l| l as f32 * lane_h + 6.0).sum();
        let ha = if n_an > 0 { ((avail - fixed) / n_an as f32).max(30.0) } else { 0.0 };
        let mut rects = vec![];
        let mut top = plot.top();
        for s in 0..ns {
            let h = if lanes[s] > 0 { lanes[s] as f32 * lane_h + 6.0 } else { ha };
            rects.push(Rect::from_min_size(pos2(plot.left(), top), vec2(plot.width(), h)));
            top += h + gaps.get(s).copied().unwrap_or(0.0);
        }
        self.plot_rects = rects.clone();
        let mut yvs: Vec<YView> = (0..ns).map(|i| self.yview(i)).collect();
        let strip_at = |p: Pos2| {
            rects.iter().enumerate().position(|(s, r)| {
                let below = gaps.get(s).copied().unwrap_or(30.0);
                p.y >= r.top() - 4.0 && p.y <= r.bottom() + below
            })
        };

        // ---- interaction ----
        let pointer = resp.hover_pos();
        self.hover = pointer.and_then(|p| {
            let s = strip_at(p)?;
            Some(Hover { pos: p, strip: s, x: view(&views, s).from_px(p.x, rects[s]), y: yvs[s].from_px(p.y, rects[s]) })
        });
        if let Some(p) = pointer
            && let Some(s) = strip_at(p)
        {
            let (scroll, shift) = ui.input(|i| (i.smooth_scroll_delta, i.modifiers.shift));
            let d = scroll.y + scroll.x;
            if d != 0.0 {
                self.push_zoom(true);
                let f = (-d as f64 * 0.003).exp();
                if shift || p.x < plot.left() {
                    let yv = yvs[s];
                    let c = yv.from_px(p.y, rects[s]);
                    let ny = (c + (yv.y0 - c) * f, c + (yv.y1 - c) * f);
                    self.strips[s].y_manual = Some(ny);
                    yvs[s] = YView { y0: ny.0, y1: ny.1 };
                } else if let Some(v) = views.get_mut(&doms[s]) {
                    let at = v.from_px(p.x, rects[s]);
                    v.zoom(f, at);
                }
            }
        }
        if resp.drag_started_by(PointerButton::Primary) || resp.drag_started_by(PointerButton::Middle) {
            let p = resp.interact_pointer_pos().unwrap_or_default();
            let start = p - resp.drag_delta();
            self.drag = match self.hit_marker(start, &rects, &yvs) {
                Some(id) if resp.drag_started_by(PointerButton::Primary) => {
                    self.checkpoint();
                    self.sel_marker = Some(id);
                    Some(Drag::Marker(id))
                }
                _ => Some(Drag::Pan),
            };
            if matches!(self.drag, Some(Drag::Pan)) {
                self.push_zoom(false);
            }
            if let Some(s) = strip_at(start) {
                self.set_cur_strip(s);
            }
        }
        if resp.dragged_by(PointerButton::Primary) || resp.dragged_by(PointerButton::Middle) {
            let delta = resp.drag_delta();
            let p = resp.interact_pointer_pos().unwrap_or_default();
            match self.drag {
                Some(Drag::Marker(id)) => {
                    let kind = self.markers.iter().find(|m| m.id == id).map(|m| m.kind.clone());
                    let new_kind = match kind {
                        Some(MKind::V { dom, .. }) => {
                            let s = doms.iter().position(|d| *d == dom).unwrap_or(0);
                            Some(MKind::V { x: view(&views, s).from_px(p.x, rects[s]), dom })
                        }
                        Some(MKind::H { strip, .. }) if strip < ns => Some(MKind::H { strip, y: yvs[strip].from_px(p.y, rects[strip]) }),
                        Some(MKind::P { trace, member, .. }) => {
                            self.curve_of(trace, member).filter(|c| !c.2.x.is_empty()).map(|(s, _, c)| {
                                let (a, b) = (c.x[0], c.x[c.x.len() - 1]);
                                let x = view(&views, s).from_px(p.x, rects[s]).max(a.min(b)).min(a.max(b));
                                MKind::P { trace, member, x }
                            })
                        }
                        _ => None,
                    };
                    if let (Some(k), Some(m)) = (new_kind, self.markers.iter_mut().find(|m| m.id == id)) {
                        m.kind = k;
                    }
                }
                _ => {
                    let s = self.cur_strip.min(ns - 1);
                    if let Some(v) = views.get_mut(&doms[s]) {
                        v.pan_px(delta.x, plot);
                    }
                    if let Some((a, b)) = self.strips[s].y_manual {
                        let dy = (b - a) * (delta.y / rects[s].height()) as f64;
                        self.strips[s].y_manual = Some((a + dy, b + dy));
                        yvs[s] = YView { y0: a + dy, y1: b + dy };
                    }
                }
            }
        }
        if resp.drag_stopped() {
            self.drag = None;
        }
        // Right-drag box zoom; right-click opens the context menu.
        if resp.drag_started_by(PointerButton::Secondary) {
            self.box_start = resp.interact_pointer_pos().map(|p| p - resp.drag_delta());
        }
        if resp.drag_stopped_by(PointerButton::Secondary)
            && let (Some(a), Some(b)) = (self.box_start.take(), resp.interact_pointer_pos())
            && let Some(s) = strip_at(a)
        {
            let r = rects[s];
            self.push_zoom(false);
            if (b.x - a.x).abs() > 6.0
                && a.x >= plot.left()
                && let Some(v) = views.get_mut(&doms[s])
            {
                let (x0, x1) = (v.from_px(a.x.min(b.x), r), v.from_px(a.x.max(b.x), r));
                (v.x0, v.x1) = (x0, x1);
            }
            if (b.y - a.y).abs() > 6.0 && a.y <= r.bottom() {
                let (y0, y1) = (yvs[s].from_px(a.y.max(b.y), r), yvs[s].from_px(a.y.min(b.y), r));
                self.strips[s].y_manual = Some((y0, y1));
                yvs[s] = YView { y0, y1 };
            }
        }
        if resp.secondary_clicked() {
            self.menu_at = self.hover;
            if let Some(h) = self.hover {
                self.set_cur_strip(h.strip);
            }
        }
        if resp.clicked()
            && let Some(p) = pointer
        {
            if let (Some(tool), Some(h)) = (self.place, self.hover) {
                self.set_cur_strip(h.strip);
                self.place_marker(tool, h, false);
                if !ui.input(|i| i.modifiers.shift) {
                    self.place = None; // shift-click keeps placing
                }
            } else if let Some(id) = self.hit_marker(p, &rects, &yvs) {
                if ui.input(|i| i.modifiers.command)
                    && let Some(from) = self.sel_marker.filter(|&f| f != id)
                {
                    self.checkpoint();
                    self.delta = Some((from, id));
                }
                self.sel_marker = Some(id);
                self.selected = None;
            } else if let Some(&(_, id, m)) = self.member_hits.iter().find(|(r, ..)| r.contains(p)) {
                // Click a run in the legend to hide or show it.
                self.checkpoint();
                if let Some(t) = self.strips.iter_mut().flat_map(|s| &mut s.traces).find(|t| t.id == id) {
                    if let Some(i) = t.hidden.iter().position(|&h| h == m) {
                        t.hidden.remove(i);
                    } else {
                        t.hidden.push(m);
                    }
                }
            } else if let Some((_, id)) = self.legend_hits.iter().find(|(r, _)| r.contains(p)) {
                self.selected = Some(*id);
                if ui.input(|i| i.modifiers.command) {
                    self.stats = Some(*id); // ctrl-click: statistics over the visible range, as in LTspice
                }
            } else if let Some(s) = strip_at(p) {
                self.set_cur_strip(s);
                self.sel_marker = None;
                self.selected = self.nearest_curve(s, p, rects[s], &yvs[s]).filter(|c| c.2 < 8.0).map(|c| c.0);
            }
        }
        if self.place.is_some() && pointer.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        } else if matches!(self.drag, Some(Drag::Marker(_))) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if pointer.is_some_and(|p| self.hit_marker(p, &rects, &yvs).is_some()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        // Reject degenerate views (zoomed past float precision, log through zero).
        for (k, v) in views.iter_mut() {
            if (!v.x0.is_finite() || !v.x1.is_finite() || v.x1 <= v.x0 || (v.log && v.x0 <= 0.0))
                && let Some(old) = self.xv.get(k)
            {
                *v = *old;
            }
        }
        self.xv = views;
        self.plot_menu(&resp, &rects, &yvs);
        self.clamp_views();
        let yvs: Vec<YView> = (0..ns).map(|i| self.yview(i)).collect();
        let xvs: Vec<XView> = (0..ns).map(|s| view(&self.xv, s)).collect();

        // ---- drawing ----
        self.legend_hits.clear();
        self.member_hits.clear();
        let th = self.th();
        for (s, r) in rects.iter().enumerate() {
            let clip = painter.with_clip_rect(*r);
            if lanes[s] > 0 {
                plot::draw_x_axis(&painter, *r, &xvs[s], labels[s], x_unit(&doms[s]), th.grid, th.text);
                painter.rect_stroke(*r, 0.0, Stroke::new(1.0, th.grid.gamma_multiply(1.6)), egui::StrokeKind::Inside);
                let mut k = 0;
                for t in &self.strips[s].traces {
                    let w = if Some(t.id) == self.selected { self.cfg.line + 0.8 } else { self.cfg.line };
                    for (m, c) in t.curves.iter().enumerate() {
                        if t.hidden.contains(&m) {
                            continue;
                        }
                        let lane = Rect::from_min_size(pos2(r.left(), r.top() + 3.0 + k as f32 * lane_h), vec2(r.width(), lane_h));
                        k += 1;
                        let name = if t.curves.len() > 1 { format!("{} {}", t.expr, c.label) } else { t.expr.clone() };
                        let short: String =
                            if name.chars().count() > 9 { name.chars().take(8).collect::<String>() + "…" } else { name.clone() };
                        let rr = painter.text(
                            pos2(r.left() - 4.0, lane.center().y),
                            Align2::RIGHT_CENTER,
                            short,
                            FontId::monospace(10.0),
                            c.color,
                        );
                        self.legend_hits.push((rr, t.id));
                        if t.style == Style::Bus {
                            plot::draw_bus(&clip, c, &xvs[s], lane, c.color);
                        } else {
                            plot::draw_curve(&clip, c, &xvs[s], &YView { y0: -0.25, y1: 1.25 }, lane, w);
                        }
                    }
                }
                continue;
            }
            plot::draw_axes(&painter, *r, &xvs[s], &yvs[s], labels[s], x_unit(&doms[s]), &self.strip_unit(s), th.grid, th.text);
            if s == self.cur_strip && ns > 1 {
                painter.rect_stroke(*r, 0.0, Stroke::new(1.5, th.sel), egui::StrokeKind::Outside);
            }
            for t in &self.strips[s].traces {
                for c in &t.ghost {
                    plot::draw_curve(&clip, c, &xvs[s], &yvs[s], *r, 1.0);
                }
            }
            for t in &self.strips[s].traces {
                let w = if Some(t.id) == self.selected {
                    self.cfg.line + 1.2
                } else if t.style == Style::Eye {
                    (self.cfg.line * 0.7).max(0.5)
                } else {
                    self.cfg.line
                };
                for (m, c) in t.curves.iter().enumerate() {
                    if !t.hidden.contains(&m) {
                        plot::draw_curve(&clip, c, &xvs[s], &yvs[s], *r, w);
                    }
                }
            }
            // Legend.
            let mut y = r.top() + 4.0;
            for t in &self.strips[s].traces {
                let color = PALETTE[t.color % PALETTE.len()];
                let mut text = t.expr.clone();
                if t.curves.len() > 1 {
                    let shown = t.curves.len() - t.hidden.iter().filter(|&&m| m < t.curves.len()).count();
                    text += &if shown == t.curves.len() {
                        format!("  ({} runs)", t.curves.len())
                    } else {
                        format!("  ({shown} of {} runs)", t.curves.len())
                    };
                }
                if !t.ghost.is_empty() {
                    text += "  (faint: previous run)";
                }
                if t.xname != doms[s] && !t.xname.is_empty() {
                    text += &format!("  [x = {}]", t.xname);
                }
                if let Some(e) = &t.error {
                    text += &format!("  [error: {e}]");
                }
                let rr = plot::text_bg(&painter, pos2(r.left() + 6.0, y), Align2::LEFT_TOP, &text, color);
                if Some(t.id) == self.selected {
                    painter.rect_stroke(rr, CornerRadius::same(2), Stroke::new(1.0, color), egui::StrokeKind::Outside);
                }
                self.legend_hits.push((rr, t.id));
                y = rr.bottom() + 2.0;
                if t.curves.len() > 1 && t.curves.len() <= 8 && t.style != Style::Eye {
                    for (m, c) in t.curves.iter().enumerate() {
                        let col = if t.hidden.contains(&m) { c.color.gamma_multiply(0.35) } else { c.color };
                        let rr = plot::text_bg(&painter, pos2(r.left() + 18.0, y), Align2::LEFT_TOP, &c.label, col);
                        self.member_hits.push((rr, t.id, m));
                        y = rr.bottom() + 1.0;
                    }
                }
            }
        }
        self.draw_markers(&painter, &rects, &yvs, &xvs, &doms);
        if let Some(path) = self.svg_out.take() {
            // Everything above is on the painter's layer now: write it out as vectors.
            let shapes: Vec<(Rect, egui::Shape)> = ui.ctx().graphics(|g| {
                g.get(painter.layer_id()).map(|l| l.all_entries().map(|c| (c.clip_rect, c.shape.clone())).collect()).unwrap_or_default()
            });
            let svg = crate::svg::from_shapes(shapes.iter().map(|(c, s)| (*c, s)), area, self.th().bg);
            self.status = match std::fs::write(&path, svg) {
                Ok(()) => format!("Saved {}", path.display()),
                Err(e) => format!("SVG export failed: {e}"),
            };
        }
        if let Some(a) = self.box_start
            && let Some(b) = pointer
        {
            painter.rect_stroke(Rect::from_two_pos(a, b), 0.0, Stroke::new(1.0, Color32::from_rgb(200, 200, 90)), egui::StrokeKind::Inside);
        }
        if let Some(hv) = self.hover
            && self.drag.is_none()
            && plot.x_range().contains(hv.pos.x)
        {
            let r = rects[hv.strip];
            painter.line_segment([pos2(hv.pos.x, r.top()), pos2(hv.pos.x, r.bottom())], Stroke::new(1.0, Color32::from_white_alpha(70)));
            let shown = self.strips[hv.strip]
                .traces
                .iter()
                .flat_map(|t| t.curves.iter().enumerate().filter(|(m, _)| !t.hidden.contains(m)).map(|(_, c)| c));
            for c in shown {
                if c.x.is_empty() || hv.x < c.x[0] || hv.x > c.x[c.x.len() - 1] {
                    continue;
                }
                let py = yvs[hv.strip].to_px(c.y_at(hv.x), r);
                if r.y_range().contains(py) {
                    painter.circle_filled(pos2(hv.pos.x, py), 3.0, c.color);
                }
            }
        }
    }

    pub(super) fn plot_menu(&mut self, resp: &egui::Response, rects: &[Rect], yvs: &[YView]) {
        let Some(h) = self.menu_at else { return };
        let pre = self.snap(); // for edits made inside the menu (runs shown)
        let mut runs_changed = false;
        let marker = self.hit_marker(h.pos, rects, yvs);
        let near =
            rects.get(h.strip).and_then(|r| self.nearest_curve(h.strip, h.pos, *r, &yvs[h.strip])).filter(|c| c.2 < 12.0).map(|c| c.0);
        // A legend entry, else the curve under the pointer.
        let near = self.legend_hits.iter().find(|(r, _)| r.contains(h.pos)).map(|(_, id)| *id).or(near);
        let near = near
            .and_then(|id| self.find_trace(id))
            .map(|(_, t)| (t.id, t.expr.clone(), t.file, t.plot.clone(), t.xname.eq_ignore_ascii_case("time"), t.curves.len()));
        let mut tool = None;
        let mut act = 0u8;
        let mut tact = None;
        let shown = resp.context_menu(|ui| {
            for (t, glyph, label) in [
                (Tool::V, icon::LINE_VERTICAL, "Vertical marker here"),
                (Tool::H, icon::LINE_SEGMENT, "Horizontal marker here"),
                (Tool::P, icon::CROSSHAIR, "Point marker on nearest trace"),
            ] {
                if ui.button(format!("{glyph}  {label}")).clicked() {
                    tool = Some(t);
                    ui.close();
                }
            }
            if marker.is_some() && ui.button(format!("{}  Edit this marker…", icon::PENCIL_SIMPLE)).clicked() {
                self.sel_marker = marker;
                ui.close();
            }
            if let (Some(m), Some(r)) = (marker, self.sel_marker)
                && m != r
                && ui.button(format!("{}  Difference from the selected marker   ctrl-click", icon::ARROWS_LEFT_RIGHT)).clicked()
            {
                self.checkpoint();
                self.delta = Some((r, m));
                ui.close();
            }
            if marker.is_some() && ui.button(format!("{}  Delete this marker", icon::TRASH)).clicked() {
                act = 1;
                ui.close();
            }
            ui.separator();
            if let Some((id, e, file, _, time, n)) = &near {
                ui.label(RichText::new(if e.len() > 40 { "trace" } else { e }).strong());
                if ui.button(format!("{}  Statistics of the visible range   ctrl-click", icon::SIGMA)).clicked() {
                    tact = Some(TAct::Stats);
                    ui.close();
                }
                if *time {
                    if ui.button(format!("{}  Spectrum (FFT, dB)", icon::WAVE_SINE)).clicked() {
                        tact = Some(TAct::Fft);
                        ui.close();
                    }
                    if ui.button(format!("{}  SNR / SINAD / SFDR / ENOB / THD", icon::FUNCTION)).clicked() {
                        tact = Some(TAct::Adc);
                        ui.close();
                    }
                }
                if *n > 1 {
                    ui.menu_button(format!("{}  Runs shown", icon::STACK), |ui| {
                        let Some(t) = self.strips.iter_mut().flat_map(|s| &mut s.traces).find(|t| t.id == *id) else { return };
                        ui.horizontal(|ui| {
                            if ui.button("All").clicked() {
                                t.hidden.clear();
                                runs_changed = true;
                            }
                            if ui.button("None").clicked() {
                                t.hidden = (0..t.curves.len()).collect();
                                runs_changed = true;
                            }
                        });
                        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                            for (m, c) in t.curves.iter().enumerate() {
                                let mut on = !t.hidden.contains(&m);
                                if ui.checkbox(&mut on, &c.label).changed() {
                                    runs_changed = true;
                                    if on {
                                        t.hidden.retain(|&k| k != m);
                                    } else {
                                        t.hidden.push(m);
                                    }
                                }
                            }
                        });
                    });
                }
                if self.data.len() > 1 {
                    ui.menu_button(format!("{}  Compare with file", icon::GIT_DIFF), |ui| {
                        for (j, d) in self.data.iter().enumerate().filter(|(j, _)| j != file) {
                            if ui.button(format!("Overlay from {}", d.file_name())).clicked() {
                                tact = Some(TAct::Overlay(j));
                                ui.close();
                            }
                            if ui.button(format!("Difference to {}", d.file_name())).clicked() {
                                tact = Some(TAct::Diff(j));
                                ui.close();
                            }
                        }
                    });
                }
                if ui.button(format!("{}  Remove", icon::X)).clicked() {
                    act = 2;
                    ui.close();
                }
                ui.separator();
            }
            if ui.button(format!("{}  Zoom out", icon::MAGNIFYING_GLASS_MINUS)).clicked() {
                act = 3;
                ui.close();
            }
            if ui.add_enabled(!self.zoom_hist.is_empty(), egui::Button::new(format!("{}  Zoom back", icon::ARROW_U_UP_LEFT))).clicked() {
                act = 4;
                ui.close();
            }
            if ui.button(format!("{}  Fit all", icon::CORNERS_OUT)).clicked() {
                act = 5;
                ui.close();
            }
            if self.strips.get(h.strip).is_some_and(|s| s.y_manual.is_some())
                && ui.button(format!("{}  Auto Y for this strip", icon::ARROWS_OUT_LINE_VERTICAL)).clicked()
            {
                act = 6;
                ui.close();
            }
        });
        if shown.is_none() {
            self.menu_at = None;
        }
        if runs_changed {
            self.push_undo(pre);
        }
        if let Some(t) = tool {
            self.place_marker(t, h, false);
        }
        match act {
            1 => {
                if let Some(id) = marker {
                    self.delete_marker(id);
                }
            }
            2 => {
                if let Some((id, ..)) = near {
                    self.remove_trace(id);
                }
            }
            3 => {
                self.push_zoom(false);
                let d = self.dom(h.strip);
                if let Some(v) = self.xv.get_mut(&d) {
                    v.zoom(2.0, h.x);
                }
            }
            4 => self.zoom_back(),
            5 => self.fit(),
            6 => {
                self.push_zoom(false);
                if let Some(s) = self.strips.get_mut(h.strip) {
                    s.y_manual = None;
                }
            }
            _ => {}
        }
        if let (Some(a), Some((id, e, file, plot, ..))) = (tact, near) {
            let names: Vec<String> = self.data.iter().map(|d| quote_str(&d.file_name())).collect();
            let f = |j: usize| names[j].clone();
            match a {
                TAct::Stats => self.stats = Some(id),
                TAct::Fft => {
                    self.add_trace(&format!("db20(fft({e}))"), file, &plot, PlotMode::NewStrip);
                }
                TAct::Adc => {
                    for m in ["snr", "sinad", "sfdr", "enob", "thd"] {
                        self.calc_result(file, &plot, &format!("{m}({e}, frequency({e}))"));
                    }
                    (self.drawer, self.tab) = (true, Tab::Calc);
                }
                TAct::Overlay(j) => {
                    let src = format!("infile({}, {e})", f(j));
                    self.add_trace(&src, file, &plot, PlotMode::Here);
                }
                TAct::Diff(j) => {
                    let src = format!("({e}) - infile({}, {e})", f(j));
                    self.add_trace(&src, file, &plot, PlotMode::NewStrip);
                }
            }
        }
    }
}
