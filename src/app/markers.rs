//! Markers: placing, hit testing, readouts, differences, the edit window and drawing.

use super::*;

impl App {
    /// Move the selected marker by pixels: V and H along their axis, a point
    /// marker to the next or previous sample of its curve.
    pub(super) fn nudge_marker(&mut self, dx: f32, dy: f32) {
        let Some(i) = self.sel_marker.and_then(|id| self.markers.iter().position(|m| m.id == id)) else { return };
        let new = match self.markers[i].kind.clone() {
            MKind::V { x, dom } => {
                let Some((s, r)) = (0..self.strips.len()).find(|&s| self.dom(s) == dom).and_then(|s| Some((s, *self.plot_rects.get(s)?)))
                else {
                    return;
                };
                let Some(xv) = self.xview(s) else { return };
                MKind::V { x: xv.from_px(xv.to_px(x, r) + dx, r), dom }
            }
            MKind::H { strip, y } => {
                let Some(r) = self.plot_rects.get(strip).copied() else { return };
                let yv = self.yview(strip);
                MKind::H { strip, y: yv.from_px(yv.to_px(y, r) + dy, r) }
            }
            MKind::P { trace, member, x } => {
                let Some((_, _, c)) = self.curve_of(trace, member) else { return };
                let (n, last) = ((dx.abs() as usize).max(1), c.x.len().saturating_sub(1));
                let i = if dx > 0.0 {
                    (c.x.partition_point(|&v| v <= x) + n - 1).min(last) // n samples after x
                } else if dx < 0.0 {
                    c.x.partition_point(|&v| v < x).saturating_sub(n) // n samples before x
                } else {
                    return;
                };
                let Some(&x) = c.x.get(i) else { return };
                MKind::P { trace, member, x }
            }
        };
        self.markers[i].kind = new;
    }

    pub(super) fn clear_markers(&mut self) {
        if !self.markers.is_empty() {
            self.checkpoint();
            self.markers.clear();
            self.delta = None;
        }
    }

    pub(super) fn delete_marker(&mut self, id: u64) {
        self.checkpoint();
        self.markers.retain(|m| m.id != id);
    }

    pub(super) fn new_marker(&mut self, prefix: &str, kind: MKind) {
        self.checkpoint();
        let n = (1..).find(|k| !self.markers.iter().any(|m| m.name == format!("{prefix}{k}"))).unwrap();
        self.markers.push(Marker { id: self.next_id, name: format!("{prefix}{n}"), kind, color: None });
        self.sel_marker = Some(self.next_id);
        self.next_id += 1;
        self.tab = Tab::Markers;
    }

    pub(super) fn curve_of(&self, trace: u64, member: usize) -> Option<(usize, &Trace, &Curve)> {
        let (s, t) = self.find_trace(trace)?;
        Some((s, t, t.curves.get(member).or(t.curves.first())?))
    }

    /// Screen-space hit test for markers: returns marker id.
    pub(super) fn hit_marker(&self, p: Pos2, rects: &[Rect], yvs: &[YView]) -> Option<u64> {
        let mut best: Option<(u64, f32)> = None;
        let mut consider = |id: u64, d: f32| {
            if d < 7.0 && best.is_none_or(|b| d < b.1) {
                best = Some((id, d));
            }
        };
        for m in &self.markers {
            match m.kind {
                MKind::V { x, ref dom } => {
                    for (s, r) in rects.iter().enumerate() {
                        if self.dom(s) == *dom
                            && r.y_range().contains(p.y)
                            && let Some(xv) = self.xview(s)
                        {
                            consider(m.id, (xv.to_px(x, *r) - p.x).abs());
                        }
                    }
                }
                MKind::H { strip, y } => {
                    if let (Some(r), Some(yv)) = (rects.get(strip), yvs.get(strip))
                        && r.y_range().contains(p.y)
                    {
                        consider(m.id, (yv.to_px(y, *r) - p.y).abs());
                    }
                }
                MKind::P { trace, member, x } => {
                    if let Some((s, _, c)) = self.curve_of(trace, member)
                        && let Some(xv) = self.xview(s)
                        && let (Some(r), Some(yv)) = (rects.get(s), yvs.get(s))
                    {
                        let q = pos2(xv.to_px(x, *r), yv.to_px(c.y_at(x), *r));
                        consider(m.id, q.distance(p) - 2.0);
                    }
                }
            }
        }
        best.map(|b| b.0)
    }

    /// Rows for the marker table: [marker, trace, x, y].
    pub(super) fn marker_rows(&self) -> Vec<(u64, [String; 4])> {
        let mut rows = vec![];
        for m in &self.markers {
            match m.kind {
                MKind::V { x, ref dom } => {
                    let unit = x_unit(dom);
                    let ts = (0..self.strips.len()).filter(|&s| self.dom(s) == *dom).flat_map(|s| &self.strips[s].traces);
                    for t in ts {
                        for (_, c) in t.curves.iter().enumerate().filter(|(m, _)| !t.hidden.contains(m)) {
                            rows.push((m.id, [m.name.clone(), trace_label(t, c), eng(x, unit), eng(c.y_at(x), &t.unit)]));
                        }
                    }
                }
                MKind::H { strip, y } => {
                    let unit = x_unit(&self.dom(strip));
                    for t in self.strips.get(strip).map_or(&[][..], |s| &s.traces[..]) {
                        for (_, c) in t.curves.iter().enumerate().filter(|(m, _)| !t.hidden.contains(m)) {
                            for xc in crate::meas::crossings(&c.x, &c.y, y, crate::meas::Edge::Either) {
                                rows.push((m.id, [m.name.clone(), trace_label(t, c), eng(xc, unit), eng(y, &t.unit)]));
                            }
                        }
                    }
                }
                MKind::P { trace, member, x } => {
                    if let Some((_, t, c)) = self.curve_of(trace, member) {
                        rows.push((m.id, [m.name.clone(), trace_label(t, c), eng(x, x_unit(&t.xname)), eng(c.y_at(x), &t.unit)]));
                    }
                }
            }
        }
        if let Some((name, dx, dy)) = self.delta_text() {
            rows.push((0, [name, String::new(), dx, dy]));
        }
        rows
    }

    /// Where a marker sits: (x, y, x domain, y unit, strip). V has no y, H no x.
    pub(super) fn marker_pos(&self, id: u64) -> Option<(Option<f64>, Option<f64>, String, String, usize)> {
        let m = self.markers.iter().find(|m| m.id == id)?;
        Some(match &m.kind {
            MKind::V { x, dom } => {
                let s = (0..self.strips.len()).find(|&s| self.dom(s) == *dom).unwrap_or(0);
                (Some(*x), None, dom.clone(), String::new(), s)
            }
            MKind::H { strip, y } => (None, Some(*y), self.dom(*strip), self.strip_unit(*strip), *strip),
            MKind::P { trace, member, x } => {
                let (s, t, c) = self.curve_of(*trace, *member)?;
                (Some(*x), Some(c.y_at(*x)), self.dom(s), t.unit.clone(), s)
            }
        })
    }

    /// The difference readout: ("M1→M2", x text, y text). Only axes both markers have.
    pub(super) fn delta_text(&self) -> Option<(String, String, String)> {
        let (from, to) = self.delta?;
        let name = |id| self.markers.iter().find(|m| m.id == id).map(|m| m.name.clone());
        let (a, b) = (self.marker_pos(from)?, self.marker_pos(to)?);
        let unit = x_unit(&a.2);
        let same_dom = a.2 == b.2;
        let dx = a.0.zip(b.0).filter(|_| same_dom).map(|(xa, xb)| (xa, xb, xb - xa));
        // Δy only between the same quantity (not volts minus amps).
        let yu = a.3.as_str();
        let dy = a.1.zip(b.1).filter(|_| a.3 == b.3).map(|(ya, yb)| yb - ya);
        let xt = match dx {
            Some((_, _, d)) if unit == "s" => format!("Δx={}  1/Δx={}", eng(d, unit), eng(1.0 / d, "Hz")),
            Some((_, _, d)) => format!("Δx={}", eng(d, unit)),
            None => String::new(),
        };
        let yt = match (dy, dx) {
            (Some(d), Some((xa, xb, ddx))) => {
                let log = self.xview(a.4).is_some_and(|v| v.log);
                let slope = if log && xa > 0.0 && xb > 0.0 {
                    format!("{}/dec", eng(d / (xb / xa).log10(), yu))
                } else {
                    format!("{}/{}", eng(d / ddx, yu), if unit.is_empty() { "x" } else { unit })
                };
                format!("Δy={}  slope={slope}", eng(d, yu))
            }
            (Some(d), None) => format!("Δy={}", eng(d, yu)),
            (None, _) => String::new(),
        };
        if xt.is_empty() && yt.is_empty() {
            return None; // e.g. a vertical and a horizontal marker: no common axis
        }
        Some((format!("{}→{}", name(from)?, name(to)?), xt, yt))
    }

    /// The selected marker: name, exact position, colour.
    pub(super) fn marker_window(&mut self, ctx: &egui::Context) {
        let Some(i) = self.sel_marker.and_then(|id| self.markers.iter().position(|m| m.id == id)) else {
            self.sel_marker = None;
            return;
        };
        // What the position means, its unit, a drag speed and (point markers) the y read there.
        let (what, unit, span, info) = match &self.markers[i].kind {
            MKind::V { dom, .. } => {
                let s = (0..self.strips.len()).find(|&s| self.dom(s) == *dom);
                ("x", x_unit(dom).to_string(), s.and_then(|s| self.xview(s)).map_or(1.0, |v| v.x1 - v.x0), String::new())
            }
            MKind::H { strip, .. } => {
                let yv = self.yview(*strip);
                ("y", self.strip_unit(*strip), yv.y1 - yv.y0, String::new())
            }
            MKind::P { trace, member, x } => match self.curve_of(*trace, *member) {
                Some((s, t, c)) => (
                    "x",
                    x_unit(&t.xname).to_string(),
                    self.xview(s).map_or(1.0, |v| v.x1 - v.x0),
                    format!("{}   y = {}", trace_label(t, c), eng(c.y_at(*x), &t.unit)),
                ),
                None => ("x", String::new(), 1.0, String::new()),
            },
        };
        let default = self.th().marker;
        let id = self.markers[i].id;
        let others: Vec<(u64, String)> = self.markers.iter().filter(|m| m.id != id).map(|m| (m.id, m.name.clone())).collect();
        let mut delta_to = self.delta.filter(|d| d.0 == id).map(|d| d.1);
        let delta_was = delta_to;
        let pos = self.plot_rects.first().map(|r| r.right_top() + vec2(-250.0, 8.0));
        let mut open = true;
        let mut delete = false;
        let pre = self.snap();
        let mut edited = false;
        let m = &mut self.markers[i];
        let mut w = egui::Window::new(format!("Marker {}", m.name))
            .id(egui::Id::unique("marker_edit"))
            .open(&mut open)
            .resizable(false)
            .collapsible(false);
        if let Some(p) = pos {
            w = w.default_pos(p);
        }
        w.show(ctx, |ui| {
            egui::Grid::new("marker_edit_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Name");
                edited |= ui.add(TextEdit::singleline(&mut m.name).desired_width(120.0)).gained_focus();
                ui.end_row();
                ui.label(what);
                let v = match &mut m.kind {
                    MKind::V { x, .. } | MKind::P { x, .. } => x,
                    MKind::H { y, .. } => y,
                };
                let u = unit.clone();
                let r = ui
                    .add(
                        egui::DragValue::new(v)
                            .speed((span.abs() / 400.0).max(f64::MIN_POSITIVE))
                            .custom_formatter(move |v, _| eng(v, &u))
                            .custom_parser(|t| {
                                let t = t.trim().trim_end_matches(unit.as_str()).trim().replace('µ', "u");
                                parse_number(&t)
                            }),
                    )
                    .on_hover_text("Drag, or click and type a value such as 1.5u");
                edited |= r.drag_started() || r.gained_focus();
                ui.end_row();
                if !info.is_empty() {
                    ui.label("on");
                    ui.label(RichText::new(&info).monospace());
                    ui.end_row();
                }
                ui.label("Colour");
                ui.horizontal(|ui| {
                    let mut c = m.color.map_or(default, |[r, g, b]| Color32::from_rgb(r, g, b));
                    if ui.color_edit_button_srgba(&mut c).changed() {
                        m.color = Some([c.r(), c.g(), c.b()]);
                        edited = true;
                    }
                    if m.color.is_some() && ui.small_button("theme").clicked() {
                        m.color = None;
                        edited = true;
                    }
                });
                ui.end_row();
                if !others.is_empty() {
                    ui.label("Difference to");
                    let shown = delta_to.and_then(|d| others.iter().find(|o| o.0 == d)).map_or("none", |o| o.1.as_str());
                    egui::ComboBox::from_id_salt("delta_to").selected_text(shown).show_ui(ui, |ui| {
                        ui.selectable_value(&mut delta_to, None, "none");
                        for (oid, n) in &others {
                            ui.selectable_value(&mut delta_to, Some(*oid), n);
                        }
                    });
                    ui.end_row();
                }
            });
            ui.label(RichText::new("arrows move · ctrl-click another: difference").small().weak());
            if ui.button(format!("{}  Delete", icon::TRASH)).clicked() {
                delete = true;
            }
        });
        if edited || delete || delta_to != delta_was {
            // A colour drag is many changes: one undo step.
            if self.undo_burst.elapsed() > Duration::from_millis(700) {
                self.push_undo(pre);
            }
            self.undo_burst = Instant::now();
        }
        if delta_to != delta_was {
            self.delta = delta_to.map(|t| (id, t));
        }
        if delete {
            self.markers.retain(|m| m.id != id);
        }
        if delete || !open {
            self.sel_marker = None;
        }
    }

    pub(super) fn markers_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("V vertical · H horizontal · M point · click selects · ctrl-click another: difference · drag or arrows move · Del deletes").small());
            if ui.button("Copy table").clicked() {
                let t: String = self.marker_rows().iter().map(|r| r.1.join("\t") + "\n").collect();
                ui.ctx().copy_text(format!("marker\ttrace\tx\ty\n{t}"));
            }
            if ui.button("Clear markers").clicked() {
                self.clear_markers();
            }
        });
        let rows = self.marker_rows();
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            egui::Grid::new("markers").striped(true).num_columns(4).min_col_width(80.0).show(ui, |ui| {
                for h in ["Marker", "Trace", "X", "Y"] {
                    ui.label(RichText::new(h).strong());
                }
                ui.end_row();
                for (id, r) in rows {
                    let [name, rest @ ..] = r;
                    if ui.selectable_label(id != 0 && self.sel_marker == Some(id), RichText::new(name).monospace()).clicked() && id != 0 {
                        self.sel_marker = Some(id);
                    }
                    for c in rest {
                        ui.label(RichText::new(c).monospace());
                    }
                    ui.end_row();
                }
            });
        });
    }

    pub(super) fn marker_at(&self, p: Pos2) -> Option<u64> {
        let yvs: Vec<YView> = (0..self.strips.len()).map(|i| self.yview(i)).collect();
        self.hit_marker(p, &self.plot_rects, &yvs)
    }

    /// Put a marker at the pointer. Point markers snap to the selected trace if it
    /// is in this strip, else the nearest one; `peak` moves it to the visible maximum.
    pub(super) fn place_marker(&mut self, tool: Tool, h: Hover, peak: bool) {
        match tool {
            Tool::V => return self.new_marker("M", MKind::V { x: h.x, dom: self.dom(h.strip) }),
            Tool::H => return self.new_marker("H", MKind::H { strip: h.strip, y: h.y }),
            _ => {}
        }
        let Some(r) = self.plot_rects.get(h.strip).copied() else { return };
        let yv = self.yview(h.strip);
        let sel = self.selected.and_then(|id| self.find_trace(id)).filter(|(s, _)| *s == h.strip).map(|(_, t)| (t.id, 0));
        let near = self.nearest_curve(h.strip, h.pos, r, &yv).map(|(id, k, _)| (id, k));
        let Some((trace, member)) = near.filter(|n| sel.is_none_or(|s| s.0 == n.0)).or(sel) else {
            self.status = "No trace under the pointer".into();
            return;
        };
        let mut x = h.x;
        if peak
            && let Some((s, _, c)) = self.curve_of(trace, member)
            && let Some(xv) = self.xview(s)
        {
            let (a, b) = (xv.x0.min(xv.x1), xv.x0.max(xv.x1));
            let mut best = (f64::NEG_INFINITY, x);
            for (xi, yi) in c.x.iter().zip(c.y.iter()) {
                if *xi >= a && *xi <= b && *yi > best.0 {
                    best = (*yi, *xi);
                }
            }
            x = best.1;
        }
        let kind = MKind::P { trace, member, x };
        self.new_marker("P", kind);
    }

    pub(super) fn draw_markers(&self, painter: &egui::Painter, rects: &[Rect], yvs: &[YView], xvs: &[XView], doms: &[String]) {
        let mk = self.th().marker;
        let diff_col = if self.cfg.light { Color32::from_rgb(190, 120, 0) } else { Color32::from_rgb(255, 230, 90) };
        for m in &self.markers {
            let own = m.color.map(|[r, g, b]| Color32::from_rgb(r, g, b));
            let mk = own.unwrap_or(mk);
            let sel = self.sel_marker == Some(m.id);
            match &m.kind {
                MKind::V { x, dom } => {
                    let x = *x;
                    let mut first = true;
                    for (s, r) in rects.iter().enumerate() {
                        if doms[s] != *dom {
                            continue;
                        }
                        let px = xvs[s].to_px(x, *r);
                        if !r.x_range().contains(px) {
                            // Off screen: a tag at the edge it lies beyond.
                            if first {
                                let (at, anchor, txt) = if px < r.left() {
                                    (pos2(r.left() + 2.0, r.bottom() - 2.0), Align2::LEFT_BOTTOM, format!("< {}", m.name))
                                } else {
                                    (pos2(r.right() - 2.0, r.bottom() - 2.0), Align2::RIGHT_BOTTOM, format!("{} >", m.name))
                                };
                                plot::text_bg(painter, at, anchor, &txt, mk.gamma_multiply(0.7));
                                first = false;
                            }
                            continue;
                        }
                        if sel {
                            painter.vline(px, r.y_range(), Stroke::new(2.0, mk));
                        } else {
                            plot::dashed_v(painter, px, *r, mk);
                        }
                        if first {
                            plot::text_bg(
                                painter,
                                pos2(px + 3.0, r.top() + 2.0),
                                Align2::LEFT_TOP,
                                &format!("{} {}", m.name, eng(x, x_unit(dom))),
                                mk,
                            );
                            first = false;
                        }
                        if self.strip_digital(s) {
                            continue; // logic lanes have no y axis to read a value against
                        }
                        let mut placed: Vec<Rect> = vec![];
                        for t in &self.strips[s].traces {
                            for (_, c) in t.curves.iter().enumerate().filter(|(m, _)| !t.hidden.contains(m)) {
                                if c.x.is_empty() || x < c.x[0] || x > c.x[c.x.len() - 1] {
                                    continue;
                                }
                                let y = c.y_at(x);
                                let py = yvs[s].to_px(y, *r);
                                if !r.y_range().contains(py) {
                                    continue;
                                }
                                painter.circle_stroke(pos2(px, py), 3.5, Stroke::new(1.5, c.color));
                                let mut at = pos2(px + 6.0, py);
                                // Nudge labels so they don't stack on top of each other.
                                while placed.iter().any(|q| (q.center().y - at.y).abs() < 13.0) {
                                    at.y += 13.0;
                                }
                                placed.push(plot::text_bg(painter, at, Align2::LEFT_CENTER, &eng(y, &t.unit), c.color));
                            }
                        }
                    }
                }
                MKind::H { strip, y } => {
                    let (strip, y) = (*strip, *y);
                    let (Some(r), Some(yv)) = (rects.get(strip), yvs.get(strip)) else { continue };
                    let py = yv.to_px(y, *r);
                    if !r.y_range().contains(py) {
                        continue;
                    }
                    let unit = x_unit(&doms[strip]);
                    if sel {
                        painter.hline(r.x_range(), py, Stroke::new(2.0, mk));
                    } else {
                        plot::dashed_h(painter, py, *r, mk);
                    }
                    plot::text_bg(
                        painter,
                        pos2(r.right() - 3.0, py - 3.0),
                        Align2::RIGHT_BOTTOM,
                        &format!("{} {}", m.name, eng(y, &self.strip_unit(strip))),
                        mk,
                    );
                    let (x0, x1) = (xvs[strip].x0, xvs[strip].x1);
                    for t in &self.strips[strip].traces {
                        for (_, c) in t.curves.iter().enumerate().filter(|(m, _)| !t.hidden.contains(m)) {
                            // Only the visible part of the curve: a clock has thousands of crossings.
                            let (a, b) = if c.sorted {
                                (
                                    c.x.partition_point(|&v| v < x0).saturating_sub(1),
                                    (c.x.partition_point(|&v| v <= x1) + 1).min(c.x.len().min(c.y.len())),
                                )
                            } else {
                                (0, c.x.len().min(c.y.len()))
                            };
                            for xc in crate::meas::crossings(&c.x[a..b], &c.y[a..b], y, crate::meas::Edge::Either).into_iter().take(12) {
                                let px = xvs[strip].to_px(xc, *r);
                                if !r.x_range().contains(px) {
                                    continue;
                                }
                                painter.circle_stroke(pos2(px, py), 3.5, Stroke::new(1.5, c.color));
                                plot::text_bg(painter, pos2(px + 4.0, py + 4.0), Align2::LEFT_TOP, &eng(xc, unit), c.color);
                            }
                        }
                    }
                }
                MKind::P { trace, member, x } => {
                    let Some((s, t, c)) = self.curve_of(*trace, *member) else { continue };
                    let r = rects[s];
                    let y = c.y_at(*x);
                    let p = pos2(xvs[s].to_px(*x, r), yvs[s].to_px(y, r));
                    if !r.contains(p) {
                        continue;
                    }
                    let col = mk;
                    painter.circle_filled(p, 4.0, c.color);
                    painter.circle_stroke(p, if sel { 7.5 } else { 6.0 }, Stroke::new(if sel { 2.5 } else { 1.5 }, col));
                    let txt = format!("{} ({}, {})", m.name, eng(*x, x_unit(&t.xname)), eng(y, &t.unit));
                    plot::text_bg(painter, p + vec2(8.0, -8.0), Align2::LEFT_BOTTOM, &txt, col);
                }
            }
        }
        if let (Some((name, dx, dy)), Some(r0)) = (self.delta_text(), rects.first()) {
            let txt = [dx, dy].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
            plot::text_bg(painter, pos2(r0.right() - 4.0, r0.bottom() - 4.0), Align2::RIGHT_BOTTOM, &format!("{name}\n{txt}"), diff_col);
        }
    }
}
