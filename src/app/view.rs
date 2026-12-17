//! Zoom, fit and the limits that keep views on the data.

use super::*;

impl App {
    /// A strip of logic lanes: every trace is digital() or bus().
    pub(super) fn th(&self) -> &'static Theme {
        if self.cfg.light { &LIGHT } else { &DARK }
    }

    pub(super) fn xview(&self, s: usize) -> Option<XView> {
        self.xv.get(&self.dom(s)).copied()
    }

    pub(super) fn fit(&mut self) {
        self.push_zoom(false);
        let doms: Vec<String> = (0..self.strips.len()).map(|s| self.dom(s)).collect();
        for d in doms {
            self.fit_dom(&d);
        }
        for s in &mut self.strips {
            s.y_manual = None;
        }
    }

    pub(super) fn fit_dom(&mut self, dom: &str) {
        if let Some(v) = self.x_extent(dom) {
            self.xv.insert(dom.to_string(), v);
        }
    }

    /// The whole x range of the curves in this domain: what "fit" shows and the
    /// limit for zoom and pan.
    pub(super) fn x_extent(&self, dom: &str) -> Option<XView> {
        let curves: Vec<&Curve> = (0..self.strips.len())
            .filter(|&s| self.dom(s) == dom)
            .flat_map(|s| &self.strips[s].traces)
            .flat_map(|t| &t.curves)
            .collect();
        let log = curves.first().is_some_and(|c| c.log_x);
        let (a, b) = curves.iter().filter_map(|c| c.x_range()).reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))?;
        let (a, b) = if a == b { (a - 0.5_f64.max(a.abs() * 0.1), b + 0.5_f64.max(b.abs() * 0.1)) } else { (a, b) };
        let (a, b) = if log && a <= 0.0 { (b * 1e-3, b) } else { (a, b) };
        Some(XView { x0: a, x1: b, log })
    }

    /// Zoom and pan stay on the data: X within its extent, a manual Y within the
    /// strip's whole data range. Zooming Y out to all of it goes back to auto Y.
    pub(super) fn clamp_views(&mut self) {
        let doms: Vec<String> = self.xv.keys().cloned().collect();
        for d in doms {
            if let Some(e) = self.x_extent(&d)
                && let Some(v) = self.xv.get_mut(&d)
                && v.log == e.log
            {
                v.clamp(e.x0, e.x1);
            }
        }
        for s in 0..self.strips.len() {
            if let Some((a, b)) = self.strips[s].y_manual {
                let auto = self.y_fit(s, self.x_extent(&self.dom(s)));
                self.strips[s].y_manual = plot::clamp_span(a, b, auto.y0, auto.y1);
            }
        }
    }

    pub(super) fn yview(&self, strip: usize) -> YView {
        match self.strips[strip].y_manual {
            Some((a, b)) => YView { y0: a, y1: b },
            None => self.y_auto(strip),
        }
    }

    /// Y range that fits the visible data of a strip.
    pub(super) fn y_auto(&self, strip: usize) -> YView {
        self.y_fit(strip, self.xview(strip))
    }

    /// Y range that fits a strip's shown runs over the x range `xv`.
    pub(super) fn y_fit(&self, strip: usize, xv: Option<XView>) -> YView {
        let s = &self.strips[strip];
        let Some(xv) = xv else { return YView { y0: -1.0, y1: 1.0 } };
        let (x0, x1) = (xv.x0.min(xv.x1), xv.x0.max(xv.x1));
        let mut r: Option<(f64, f64)> = None;
        let visible = s.traces.iter().flat_map(|t| t.curves.iter().enumerate().filter(|(m, _)| !t.hidden.contains(m)).map(|(_, c)| c));
        for c in visible {
            if let Some((a, b)) = c.y_range(x0, x1) {
                r = Some(r.map_or((a, b), |(lo, hi)| (lo.min(a), hi.max(b))));
            }
        }
        r.map_or(YView { y0: -1.0, y1: 1.0 }, |(a, b)| YView::fit(a, b))
    }

    /// Remember the zoom before a change, so "back" can restore it. Bursts (wheel,
    /// drag) are one step: nothing is pushed within 0.7 s of the last push.
    pub(super) fn push_zoom(&mut self, burst: bool) {
        if burst && self.zoom_pushed.elapsed() < Duration::from_millis(700) {
            self.zoom_pushed = Instant::now();
            return;
        }
        self.zoom_pushed = Instant::now();
        self.zoom_hist.push((self.xv.clone(), self.strips.iter().map(|s| s.y_manual).collect()));
        if self.zoom_hist.len() > 50 {
            self.zoom_hist.remove(0);
        }
    }

    pub(super) fn zoom_back(&mut self) {
        if let Some((xv, ys)) = self.zoom_hist.pop() {
            self.xv = xv;
            for (s, y) in self.strips.iter_mut().zip(ys) {
                s.y_manual = y;
            }
        }
    }
}
