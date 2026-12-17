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
    /// x never decreases. False for xy() curves, which are drawn point to point.
    pub sorted: bool,
    pub mm: Arc<MinMax>,
}

impl Curve {
    pub fn new(label: String, x: Arc<[f64]>, y: Arc<[f64]>, color: Color32, log_x: bool) -> Curve {
        let sorted = x.windows(2).all(|w| !(w[1] < w[0]));
        let mm = Arc::new(MinMax::new(&y));
        Curve { label, x, y, color, log_x, sorted, mm }
    }
    fn n(&self) -> usize {
        self.x.len().min(self.y.len())
    }
    /// (min, max) of finite x (positive only on a log axis). Cheap when sorted.
    pub fn x_range(&self) -> Option<(f64, f64)> {
        let ok = |x: &&f64| x.is_finite() && (!self.log_x || **x > 0.0);
        if self.sorted {
            Some((*self.x.iter().find(ok)?, *self.x.iter().rev().find(ok)?))
        } else {
            self.x.iter().filter(ok).fold(None, |r, &x| Some(r.map_or((x, x), |(a, b): (f64, f64)| (a.min(x), b.max(x)))))
        }
    }
    pub fn y_at(&self, x: f64) -> f64 {
        if !self.sorted {
            return f64::NAN;
        }
        meas::value_at(&self.x, &self.y, x)
    }
    /// Index range of samples with x0 <= x <= x1, plus one on each side.
    fn span(&self, x0: f64, x1: f64) -> (usize, usize) {
        let n = self.n();
        let a = meas::lower_index(&self.x[..n], x0);
        let b = (self.x[..n].partition_point(|&v| v <= x1) + 1).min(n);
        (a, b)
    }
    /// (min, max) of finite y over [x0, x1].
    pub fn y_range(&self, x0: f64, x1: f64) -> Option<(f64, f64)> {
        let n = self.n();
        if n == 0 {
            return None;
        }
        let (a, b) = if self.sorted { self.span(x0, x1) } else { (0, n) };
        let (lo, hi) = self.mm.range(&self.y[..n], a, b);
        (lo <= hi).then_some((lo, hi))
    }
}

/// Min/max of blocks of 64, 64², ... samples, so the envelope of any index
/// range costs O(64·levels) instead of O(n): large transients stay smooth to
/// zoom and pan.
#[derive(Default)]
pub struct MinMax {
    levels: Vec<(Vec<f64>, Vec<f64>)>,
}

const B: usize = 64;

impl MinMax {
    pub fn new(y: &[f64]) -> MinMax {
        let mut levels: Vec<(Vec<f64>, Vec<f64>)> = vec![];
        let (mut lo, mut hi): (&[f64], &[f64]) = (y, y);
        while lo.len() >= 4 * B {
            let l: Vec<f64> = lo.chunks(B).map(|c| c.iter().copied().fold(f64::INFINITY, f64::min)).collect();
            let h: Vec<f64> = hi.chunks(B).map(|c| c.iter().copied().fold(f64::NEG_INFINITY, f64::max)).collect();
            levels.push((l, h));
            let last = levels.last().unwrap();
            (lo, hi) = (&last.0[..], &last.1[..]);
        }
        MinMax { levels }
    }

    /// (min, max) of the finite values of y[a..b]; (inf, -inf) if none.
    pub fn range(&self, y: &[f64], a: usize, b: usize) -> (f64, f64) {
        self.q(0, y, y, a, b.min(y.len()))
    }

    fn q(&self, level: usize, lo: &[f64], hi: &[f64], a: usize, b: usize) -> (f64, f64) {
        let scan = |a: usize, b: usize| {
            let l = lo[a..b].iter().copied().fold(f64::INFINITY, f64::min);
            let h = hi[a..b].iter().copied().fold(f64::NEG_INFINITY, f64::max);
            (l, h)
        };
        if a >= b {
            return (f64::INFINITY, f64::NEG_INFINITY);
        }
        if b - a <= 2 * B || level >= self.levels.len() {
            return scan(a, b);
        }
        let (ba, bb) = (a.div_ceil(B), b / B);
        let (l1, h1) = scan(a, ba * B);
        let (l2, h2) = scan(bb * B, b);
        let up = &self.levels[level];
        let (l3, h3) = self.q(level + 1, &up.0, &up.1, ba, bb);
        (l1.min(l2).min(l3), h1.max(h2).max(h3))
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
    /// Keep the view inside [lo, hi]: never wider, and slid back in at the ends.
    pub fn clamp(&mut self, lo: f64, hi: f64) {
        match clamp_span(self.t(self.x0), self.t(self.x1), self.t(lo), self.t(hi)) {
            None => (self.x0, self.x1) = (lo, hi),
            Some((a, b)) => (self.x0, self.x1) = (self.inv(a), self.inv(b)),
        }
    }
    pub fn pan_px(&mut self, dpx: f32, r: Rect) {
        let (a, b) = (self.t(self.x0), self.t(self.x1));
        let d = (b - a) * (dpx / r.width()) as f64;
        self.x0 = self.inv(a - d);
        self.x1 = self.inv(b - d);
    }
}

/// [a, b] slid inside [l, h]; None when it is at least as wide (then all of [l, h] shows).
pub fn clamp_span(a: f64, b: f64, l: f64, h: f64) -> Option<(f64, f64)> {
    if b - a >= (h - l) * (1.0 - 1e-9) {
        None
    } else if a < l {
        Some((l, b + (l - a)))
    } else if b > h {
        Some((a - (b - h), h))
    } else {
        Some((a, b))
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
    let n = c.n();
    if n == 0 {
        return vec![];
    }
    let ypx = |y: f64| yv.to_px(y, r).clamp(r.top() - 1e4, r.bottom() + 1e4);
    let mut paths = vec![];
    let mut cur: Vec<Pos2> = vec![];
    let ok = |x: f64, y: f64| y.is_finite() && x.is_finite() && (!xv.log || x > 0.0);
    if !c.sorted {
        // xy(): point to point, skipping points that land on the previous pixel.
        for i in 0..n {
            let (x, y) = (c.x[i], c.y[i]);
            if !ok(x, y) {
                if !cur.is_empty() {
                    paths.push(std::mem::take(&mut cur));
                }
                continue;
            }
            let p = pos2(xv.to_px(x, r).clamp(r.left() - 1e4, r.right() + 1e4), ypx(y));
            if cur.last().is_none_or(|q: &Pos2| (q.x - p.x).abs() + (q.y - p.y).abs() > 0.7) {
                cur.push(p);
            }
        }
        if !cur.is_empty() {
            paths.push(cur);
        }
        return paths;
    }
    let (x0, x1) = (xv.x0.min(xv.x1), xv.x0.max(xv.x1));
    let (a, b) = c.span(x0, x1);
    if (b - a) as f32 <= 2.0 * r.width() {
        for i in a..b {
            let (x, y) = (c.x[i], c.y[i]);
            if ok(x, y) {
                cur.push(pos2(xv.to_px(x, r), ypx(y)));
            } else if !cur.is_empty() {
                paths.push(std::mem::take(&mut cur));
            }
        }
    } else {
        // Per pixel column: first, min, max, last. The extremes come from the
        // min/max pyramid, so this costs O(width · log n), not O(n).
        let xs = &c.x[..n];
        let mut i = a;
        let mut col = r.left().floor();
        while i < b && col <= r.right() + 1.0 {
            let edge = xv.from_px(col + 1.0, r);
            let j = (i + xs[i..b].partition_point(|&v| v < edge)).max(i + 1);
            let (lo, hi) = c.mm.range(&c.y[..n], i, j);
            let (first, last) = (c.y[i], c.y[j - 1]);
            if lo <= hi {
                let px = xv.to_px(xs[i], r).max(col) + 0.5;
                let (m1, m2) = if last >= first { (lo, hi) } else { (hi, lo) };
                for v in [first, m1, m2, last] {
                    if v.is_finite() {
                        cur.push(pos2(px, ypx(v)));
                    }
                }
            } else if !cur.is_empty() {
                paths.push(std::mem::take(&mut cur));
            }
            i = j;
            col = (xv.to_px(xs[i.min(n - 1)], r).floor()).max(col + 1.0);
        }
    }
    if !cur.is_empty() {
        paths.push(cur);
    }
    paths
}

/// Light plot theme: label backgrounds turn white. Set by the app each frame.
pub static LIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn text_bg(p: &egui::Painter, pos: Pos2, anchor: Align2, text: &str, color: Color32) -> Rect {
    let font = FontId::monospace(11.0);
    let galley = p.layout_no_wrap(text.to_string(), font, color);
    let rect = anchor.anchor_size(pos, galley.size()).expand(2.0);
    let bg = if LIGHT.load(std::sync::atomic::Ordering::Relaxed) { Color32::from_white_alpha(215) } else { Color32::from_black_alpha(190) };
    p.rect_filled(rect, 2.0, bg);
    p.galley(rect.min + vec2(2.0, 2.0), galley, color);
    rect
}

/// Axis grid + labels for one strip. X labels only when `x_labels`.
pub fn draw_axes(
    p: &egui::Painter,
    r: Rect,
    xv: &XView,
    yv: &YView,
    x_labels: bool,
    x_unit: &str,
    y_unit: &str,
    grid: Color32,
    text: Color32,
) {
    draw_x_axis(p, r, xv, x_labels, x_unit, grid, text);
    let font = FontId::monospace(10.5);
    let stroke = Stroke::new(1.0, grid);
    // The unit is printed once, in the top-left corner of the gutter; tick labels are bare numbers.
    let unit_rect = (!y_unit.is_empty())
        .then(|| p.text(pos2(r.left() - 4.0, r.top()), Align2::RIGHT_TOP, y_unit, FontId::proportional(11.5), text.gamma_multiply(1.4)));
    for v in lin_ticks(yv.y0, yv.y1, (r.height() / 35.0).max(2.0) as usize) {
        let y = yv.to_px(v, r);
        p.line_segment([pos2(r.left(), y), pos2(r.right(), y)], stroke);
        if unit_rect.is_none_or(|u| y > u.bottom() + 6.0) {
            p.text(pos2(r.left() - 4.0, y), Align2::RIGHT_CENTER, crate::fmt::tick(v, y_unit), font.clone(), text);
        }
    }
    p.rect_stroke(r, 0.0, Stroke::new(1.0, grid.gamma_multiply(1.6)), egui::StrokeKind::Inside);
}

/// Vertical grid lines and (when `x_labels`) the X tick labels under the strip.
pub fn draw_x_axis(p: &egui::Painter, r: Rect, xv: &XView, x_labels: bool, x_unit: &str, grid: Color32, text: Color32) {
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

/// A bus lane: one box per value, with the value in hex where it fits.
pub fn draw_bus(p: &egui::Painter, c: &Curve, xv: &XView, r: Rect, color: Color32) {
    let n = c.x.len().min(c.y.len());
    let stroke = Stroke::new(1.2, color);
    let (top, bot, mid) = (r.top() + 3.0, r.bottom() - 3.0, r.center().y);
    let mut i = 0;
    while i + 1 < n {
        let (a, b, v) = (xv.to_px(c.x[i], r).max(r.left()), xv.to_px(c.x[i + 1], r).min(r.right()), c.y[i]);
        i += 2;
        if b < r.left() || a > r.right() || b <= a {
            continue;
        }
        let k = 3f32.min((b - a) / 2.0);
        p.add(Shape::closed_line(
            vec![pos2(a, mid), pos2(a + k, top), pos2(b - k, top), pos2(b, mid), pos2(b - k, bot), pos2(a + k, bot)],
            stroke,
        ));
        let label = if v.is_finite() { format!("{:X}", v as u64) } else { "?".into() };
        let font = FontId::monospace(10.0);
        let g = p.layout_no_wrap(label, font, color);
        if g.size().x + 2.0 * k + 2.0 < b - a {
            p.galley(pos2(0.5 * (a + b) - 0.5 * g.size().x, mid - 0.5 * g.size().y), g, color);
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
    fn clamp_stays_inside_data() {
        assert_eq!(clamp_span(-2.0, 3.0, 0.0, 10.0), Some((0.0, 5.0)));
        assert_eq!(clamp_span(8.0, 12.0, 0.0, 10.0), Some((6.0, 10.0)));
        assert_eq!(clamp_span(2.0, 4.0, 0.0, 10.0), Some((2.0, 4.0)));
        assert_eq!(clamp_span(-5.0, 20.0, 0.0, 10.0), None);
        let mut v = XView { x0: 1.0, x1: 1e6, log: true };
        v.clamp(10.0, 1e5);
        assert_eq!((v.x0, v.x1), (10.0, 1e5));
        let mut v = XView { x0: 1.0, x1: 100.0, log: true };
        v.clamp(10.0, 1e5);
        assert!((v.x0 - 10.0).abs() < 1e-9 && (v.x1 - 1000.0).abs() < 1e-6);
    }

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
        let c = Curve::new(String::new(), x, y, Color32::WHITE, false);
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 100.0));
        let xv = XView { x0: 0.0, x1: n as f64, log: false };
        let yv = YView { y0: 0.0, y1: 1.0 };
        let paths = curve_paths(&c, &xv, &yv, r);
        let pts: usize = paths.iter().map(Vec::len).sum();
        assert!(pts <= 4 * 501);
        assert!(paths.iter().flatten().any(|p| p.y.abs() < 1e-3), "spike lost");
    }

    #[test]
    fn pyramid_matches_scan() {
        let y: Vec<f64> = (0..200_000).map(|i| ((i as f64) * 0.37).sin() * (1.0 + (i % 977) as f64)).collect();
        let mm = MinMax::new(&y);
        for (a, b) in [(0, 200_000), (5, 70), (123, 150_001), (4095, 4097), (64, 128), (199_000, 200_000)] {
            let scan = y[a..b].iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), &v| (l.min(v), h.max(v)));
            assert_eq!(mm.range(&y, a, b), scan, "{a}..{b}");
        }
    }
}
