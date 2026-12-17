//! Plot area: stacked strips sharing one X axis, min/max decimation per pixel
//! column, axes, and marker drawing. Pure drawing + geometry; app.rs owns state.

use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Shape, Stroke, pos2, vec2};
use serde::{Deserialize, Serialize};

use crate::fmt::eng;
use crate::meas;

/// One drawable curve (a family member, or the only curve of a trace).
#[derive(Clone)]
pub struct Curve {
    pub label: String,
    pub x: Arc<[f64]>,
    /// Real view of the data (magnitude if the expression is complex).
    pub y: Arc<[f64]>,
    pub color: Color32,
    pub log_x: bool,
}

impl Curve {
    pub fn y_at(&self, x: f64) -> f64 {
        meas::value_at(&self.x, &self.y, x)
    }
    /// (min, max) of finite y over [x0, x1].
    pub fn y_range(&self, x0: f64, x1: f64) -> Option<(f64, f64)> {
        let n = self.x.len().min(self.y.len());
        let a = meas::lower_index(&self.x[..n], x0);
        let b = self.x[..n].partition_point(|&v| v <= x1).min(n - 1) + 1;
        let mut r: Option<(f64, f64)> = None;
        for &v in &self.y[a..b.min(n)] {
            if v.is_finite() {
                r = Some(r.map_or((v, v), |(lo, hi)| (lo.min(v), hi.max(v))));
            }
        }
        r
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct XView {
    pub x0: f64,
    pub x1: f64,
    pub log: bool,
}

impl XView {
    pub fn t(&self, x: f64) -> f64 {
        if self.log { x.log10() } else { x }
    }
    pub fn inv(&self, u: f64) -> f64 {
        if self.log { 10f64.powf(u) } else { u }
    }
    pub fn to_px(&self, x: f64, r: Rect) -> f32 {
        let (a, b) = (self.t(self.x0), self.t(self.x1));
        r.left() + ((self.t(x) - a) / (b - a)) as f32 * r.width()
    }
    pub fn from_px(&self, px: f32, r: Rect) -> f64 {
        let (a, b) = (self.t(self.x0), self.t(self.x1));
        self.inv(a + (b - a) * ((px - r.left()) / r.width()) as f64)
    }
    /// Zoom by `factor` (<1 zooms in) about data x `at`.
    pub fn zoom(&mut self, factor: f64, at: f64) {
        let (a, b, c) = (self.t(self.x0), self.t(self.x1), self.t(at));
        self.x0 = self.inv(c + (a - c) * factor);
        self.x1 = self.inv(c + (b - c) * factor);
    }
    pub fn pan_px(&mut self, dpx: f32, r: Rect) {
        let (a, b) = (self.t(self.x0), self.t(self.x1));
        let d = (b - a) * (dpx / r.width()) as f64;
        self.x0 = self.inv(a - d);
        self.x1 = self.inv(b - d);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct YView {
    pub y0: f64,
    pub y1: f64,
}

impl YView {
    pub fn to_px(&self, y: f64, r: Rect) -> f32 {
        r.bottom() - ((y - self.y0) / (self.y1 - self.y0)) as f32 * r.height()
    }
    pub fn from_px(&self, py: f32, r: Rect) -> f64 {
        self.y0 + (self.y1 - self.y0) * ((r.bottom() - py) / r.height()) as f64
    }
    /// Autoscale with 6% padding; a flat or tiny-swing signal gets a sane window.
    pub fn fit(lo: f64, hi: f64) -> YView {
        let span = hi - lo;
        let floor = 1e-6 * lo.abs().max(hi.abs()) + 1e-15;
        if span <= floor {
            let d = (lo.abs() * 0.1).max(1e-3);
            return YView { y0: lo - d, y1: hi + d };
        }
        YView { y0: lo - 0.06 * span, y1: hi + 0.06 * span }
    }
}

/// "Nice" linear ticks: steps of 1, 2 or 5 x 10^k.
pub fn lin_ticks(a: f64, b: f64, max_n: usize) -> Vec<f64> {
    let span = (b - a).abs();
    if span <= 0.0 || !span.is_finite() {
        return vec![];
    }
    let raw = span / max_n.max(1) as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0].iter().map(|m| m * mag).find(|&s| s >= raw).unwrap_or(10.0 * mag);
    let start = (a.min(b) / step).ceil() as i64;
    let end = (a.max(b) / step).floor() as i64;
    (start..=end).map(|k| k as f64 * step).map(|v| if v.abs() < step * 1e-9 { 0.0 } else { v }).collect()
}

/// Log ticks: (value, is_major). Majors at decades (or 1-2-5 when few decades).
pub fn log_ticks(a: f64, b: f64) -> Vec<(f64, bool)> {
    if a <= 0.0 || b <= 0.0 {
        return vec![];
    }
    let (la, lb) = (a.log10().floor() as i32, b.log10().ceil() as i32);
    let few = lb - la <= 2;
    let mut out = vec![];
    for d in la..=lb {
        let base = 10f64.powi(d);
        for m in 1..10 {
            let v = base * m as f64;
            if v >= a && v <= b {
                out.push((v, m == 1 || (few && (m == 2 || m == 5))));
            }
        }
    }
    out
}

/// Screen points for a curve: real samples when sparse, a min/max envelope
/// per pixel column when dense. Non-finite samples break the line.
pub fn curve_paths(c: &Curve, xv: &XView, yv: &YView, r: Rect) -> Vec<Vec<Pos2>> {
    let n = c.x.len().min(c.y.len());
    if n == 0 {
        return vec![];
    }
    let (x0, x1) = (xv.x0.min(xv.x1), xv.x0.max(xv.x1));
    let a = meas::lower_index(&c.x[..n], x0);
    let b = (c.x[..n].partition_point(|&v| v <= x1) + 1).min(n);
    let ypx = |y: f64| yv.to_px(y, r).clamp(r.top() - 1e4, r.bottom() + 1e4);
    let mut paths = vec![];
    let mut cur: Vec<Pos2> = vec![];
    let dense = (b - a) as f32 > 2.0 * r.width();
    if !dense {
        for i in a..b {
            let (x, y) = (c.x[i], c.y[i]);
            if y.is_finite() && (!xv.log || x > 0.0) {
                cur.push(pos2(xv.to_px(x, r), ypx(y)));
            } else if !cur.is_empty() {
                paths.push(std::mem::take(&mut cur));
            }
        }
    } else {
        // Per column: first, min, max, last (min/max in sample order).
        let mut col = i32::MIN;
        let (mut first, mut lo, mut hi, mut last) = (0.0, 0.0, 0.0, 0.0);
        let (mut ilo, mut ihi) = (0, 0);
        let flush = |cur: &mut Vec<Pos2>, col: i32, f: f64, lo: f64, hi: f64, l: f64, lo_first: bool| {
            let px = col as f32 + 0.5;
            cur.push(pos2(px, ypx(f)));
            let (m1, m2) = if lo_first { (lo, hi) } else { (hi, lo) };
            cur.push(pos2(px, ypx(m1)));
            cur.push(pos2(px, ypx(m2)));
            cur.push(pos2(px, ypx(l)));
        };
        for i in a..b {
            let (x, y) = (c.x[i], c.y[i]);
            if !y.is_finite() || (xv.log && x <= 0.0) {
                if col != i32::MIN {
                    flush(&mut cur, col, first, lo, hi, last, ilo < ihi);
                    col = i32::MIN;
                }
                if !cur.is_empty() {
                    paths.push(std::mem::take(&mut cur));
                }
                continue;
            }
            let px = xv.to_px(x, r).floor() as i32;
            if px != col {
                if col != i32::MIN {
                    flush(&mut cur, col, first, lo, hi, last, ilo < ihi);
                }
                col = px;
                (first, lo, hi, last, ilo, ihi) = (y, y, y, y, i, i);
            } else {
                if y < lo {
                    lo = y;
                    ilo = i;
                }
                if y > hi {
                    hi = y;
                    ihi = i;
                }
                last = y;
            }
        }
        if col != i32::MIN {
            flush(&mut cur, col, first, lo, hi, last, ilo < ihi);
        }
    }
    if !cur.is_empty() {
        paths.push(cur);
    }
    paths
}

pub fn text_bg(p: &egui::Painter, pos: Pos2, anchor: Align2, text: &str, color: Color32) -> Rect {
    let font = FontId::monospace(11.0);
    let galley = p.layout_no_wrap(text.to_string(), font, color);
    let rect = anchor.anchor_size(pos, galley.size()).expand(2.0);
    p.rect_filled(rect, 2.0, Color32::from_black_alpha(190));
    p.galley(rect.min + vec2(2.0, 2.0), galley, color);
    rect
}

/// Axis grid + labels for one strip. X labels only when `x_labels`.
pub fn draw_axes(p: &egui::Painter, r: Rect, xv: &XView, yv: &YView, x_labels: bool, x_unit: &str, y_unit: &str, grid: Color32, text: Color32) {
    let font = FontId::monospace(10.5);
    let stroke = Stroke::new(1.0, grid);
    let faint = Stroke::new(1.0, grid.gamma_multiply(0.45));
    if xv.log {
        for (v, major) in log_ticks(xv.x0.min(xv.x1), xv.x0.max(xv.x1)) {
            let x = xv.to_px(v, r);
            p.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], if major { stroke } else { faint });
            if major && x_labels {
                p.text(pos2(x, r.bottom() + 3.0), Align2::CENTER_TOP, eng(v, x_unit), font.clone(), text);
            }
        }
    } else {
        for v in lin_ticks(xv.x0, xv.x1, (r.width() / 90.0).max(2.0) as usize) {
            let x = xv.to_px(v, r);
            p.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], stroke);
            if x_labels {
                p.text(pos2(x, r.bottom() + 3.0), Align2::CENTER_TOP, eng(v, x_unit), font.clone(), text);
            }
        }
    }
    // The unit is printed once, in the top-left corner of the gutter; tick labels are bare numbers.
    let unit_rect = (!y_unit.is_empty()).then(|| {
        p.text(pos2(r.left() - 4.0, r.top()), Align2::RIGHT_TOP, y_unit, FontId::proportional(11.5), text.gamma_multiply(1.4))
    });
    for v in lin_ticks(yv.y0, yv.y1, (r.height() / 35.0).max(2.0) as usize) {
        let y = yv.to_px(v, r);
        p.line_segment([pos2(r.left(), y), pos2(r.right(), y)], stroke);
        if unit_rect.is_none_or(|u| y > u.bottom() + 6.0) {
            p.text(pos2(r.left() - 4.0, y), Align2::RIGHT_CENTER, crate::fmt::tick(v, y_unit), font.clone(), text);
        }
    }
    p.rect_stroke(r, 0.0, Stroke::new(1.0, grid.gamma_multiply(1.6)), egui::StrokeKind::Inside);
}

pub fn draw_curve(p: &egui::Painter, c: &Curve, xv: &XView, yv: &YView, r: Rect, width: f32) {
    let stroke = Stroke::new(width, c.color);
    for path in curve_paths(c, xv, yv, r) {
        if path.len() == 1 {
            p.circle_filled(path[0], width + 1.0, c.color);
        } else {
            p.add(Shape::line(path, stroke));
        }
    }
}

pub fn dashed_v(p: &egui::Painter, x: f32, r: Rect, color: Color32) {
    p.extend(Shape::dashed_line(&[pos2(x, r.top()), pos2(x, r.bottom())], Stroke::new(1.2, color), 6.0, 4.0));
}

pub fn dashed_h(p: &egui::Painter, y: f32, r: Rect, color: Color32) {
    p.extend(Shape::dashed_line(&[pos2(r.left(), y), pos2(r.right(), y)], Stroke::new(1.2, color), 6.0, 4.0));
}

pub const PALETTE: [Color32; 10] = [
    Color32::from_rgb(0x4e, 0xa8, 0xff),
    Color32::from_rgb(0xff, 0x9f, 0x40),
    Color32::from_rgb(0x5c, 0xd6, 0x6e),
    Color32::from_rgb(0xff, 0x5c, 0x7a),
    Color32::from_rgb(0xc0, 0x8b, 0xff),
    Color32::from_rgb(0xf5, 0xd5, 0x47),
    Color32::from_rgb(0x3f, 0xd8, 0xd0),
    Color32::from_rgb(0xff, 0x8a, 0xd8),
    Color32::from_rgb(0xa8, 0xd0, 0x5a),
    Color32::from_rgb(0xd0, 0xa0, 0x70),
];

/// Colour of family member k of n: distinct hues spread around the wheel from
/// the trace's base colour, so neighbouring runs are easy to tell apart.
pub fn shade(c: Color32, k: usize, n: usize) -> Color32 {
    if n <= 1 {
        return c;
    }
    let mut h = egui::ecolor::Hsva::from(c);
    h.h = (h.h + 0.8 * k as f32 / n as f32).fract();
    h.s = h.s.max(0.55);
    h.v = h.v.max(0.85);
    Color32::from(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks() {
        assert_eq!(lin_ticks(0.0, 1.0, 5), vec![0.0, 0.2, 0.4, 0.6000000000000001, 0.8, 1.0]);
        let l = log_ticks(1.0, 1000.0);
        assert_eq!(l.iter().filter(|t| t.1).count(), 4);
    }

    #[test]
    fn decimation_keeps_spike() {
        // 100k flat samples with one spike: the envelope must still reach it.
        let n = 100_000;
        let x: Arc<[f64]> = (0..n).map(|i| i as f64).collect();
        let y: Arc<[f64]> = (0..n).map(|i| if i == 54_321 { 1.0 } else { 0.0 }).collect();
        let c = Curve { label: String::new(), x, y, color: Color32::WHITE, log_x: false };
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 100.0));
        let xv = XView { x0: 0.0, x1: n as f64, log: false };
        let yv = YView { y0: 0.0, y1: 1.0 };
        let paths = curve_paths(&c, &xv, &yv, r);
        let pts: usize = paths.iter().map(Vec::len).sum();
        assert!(pts <= 4 * 501);
        assert!(paths.iter().flatten().any(|p| p.y.abs() < 1e-3), "spike lost");
    }
}
