//! Traces and strips: evaluate expressions, add and remove traces, the calculator.

use super::*;

impl App {
    pub(super) fn eval_in(&self, file: usize, plot: &str, src: &str) -> anyhow::Result<Value> {
        let d = self.data.get(file).ok_or_else(|| anyhow::anyhow!("file not open"))?;
        let p = d.plot(plot).ok_or_else(|| anyhow::anyhow!("{} has no plot {plot}", d.file_name()))?;
        Ctx { data: &self.data, file, plot: p, defs: &self.defs }.eval_str(src)
    }

    pub(super) fn unit_in(&self, file: usize, plot: &str, src: &str) -> String {
        let p = self.data.get(file).and_then(|d| d.plot(plot).map(|i| &d.plots[i]));
        p.map(|p| units::unit_of(src, p, &self.defs)).unwrap_or_default()
    }

    /// A strip of logic lanes: every trace is digital() or bus().
    pub(super) fn strip_digital(&self, s: usize) -> bool {
        self.strips.get(s).is_some_and(|s| !s.traces.is_empty() && s.traces.iter().all(|t| matches!(t.style, Style::Digital | Style::Bus)))
    }

    pub(super) fn lanes(&self, s: usize) -> usize {
        self.strips[s].traces.iter().map(|t| (0..t.curves.len()).filter(|m| !t.hidden.contains(m)).count()).sum()
    }

    /// Unit shared by every trace of a strip, "" when mixed or unknown.
    pub(super) fn strip_unit(&self, s: usize) -> String {
        let mut us = self.strips.get(s).into_iter().flat_map(|s| &s.traces).filter(|t| t.error.is_none()).map(|t| t.unit.as_str());
        let first = us.next().unwrap_or("");
        if us.all(|u| u == first) { first.to_string() } else { String::new() }
    }

    pub(super) fn eval_trace(&self, t: &mut Trace) {
        t.curves.clear();
        t.error = None;
        t.unit = self.unit_in(t.file, &t.plot, &t.expr);
        t.style = style_of(&t.expr);
        match self.eval_in(t.file, &t.plot, &t.expr) {
            Ok(v) if v.is_wave() => {
                let cs = v.curves();
                let n = cs.len();
                let base = PALETTE[t.color % PALETTE.len()];
                t.xname = cs.first().map(|c| c.1.xname.clone()).unwrap_or_default();
                let eye = t.style == Style::Eye;
                t.curves = cs
                    .into_iter()
                    .enumerate()
                    .map(|(k, (label, w))| {
                        let color = if eye { base.gamma_multiply(0.35) } else { plot::shade(base, k, n) };
                        Curve::new(label, w.x, w.y.real_view(), color, w.log_x)
                    })
                    .collect();
            }
            Ok(v) => t.error = Some(format!("{} is a {}, not a waveform", t.expr, v.kind())),
            Err(e) => t.error = Some(format!("{e:#}")),
        }
    }

    /// Re-evaluate every trace on every page (after a reload or a changed definition).
    pub(super) fn refresh(&mut self) {
        let mut strips = std::mem::take(&mut self.strips);
        let mut pages = std::mem::take(&mut self.pages);
        for t in strips.iter_mut().chain(pages.iter_mut().flat_map(|p| &mut p.strips)).flat_map(|s| &mut s.traces) {
            self.eval_trace(t);
        }
        self.strips = strips;
        self.pages = pages;
        self.recheck();
    }

    pub(super) fn recheck(&mut self) {
        self.measure_out = self.measures.iter().map(|m| measures::check(&self.data, m.file, &self.defs, m)).collect();
    }

    pub(super) fn failed_measures(&self) -> usize {
        self.measure_out.iter().filter(|o| o.pass == Some(false)).count()
    }

    /// A first look at a small result with no saved session: plot its few signals.
    pub(super) fn auto_plot(&mut self) {
        if self.strips.iter().any(|s| !s.traces.is_empty()) || self.pages.len() > 1 {
            return;
        }
        let Some(d) = self.data.first() else { return };
        let Some(pi) = d.plots.iter().rposition(|p| p.members.iter().all(|m| m.x.len() > 1)) else { return };
        let p = &d.plots[pi];
        if p.vars.len() > 5 {
            return;
        }
        let id = p.id.clone();
        let exprs: Vec<String> =
            p.vars[1..].iter().map(|v| if p.complex { format!("db20({})", quote(&v.name)) } else { quote(&v.name) }).collect();
        self.sel = (0, pi);
        for e in exprs {
            self.add_trace(&e, 0, &id, PlotMode::Here);
        }
    }

    pub(super) fn add_trace(&mut self, expr: &str, file: usize, plot: &str, mode: PlotMode) -> bool {
        let mut t = Trace {
            id: self.next_id,
            expr: expr.to_string(),
            file,
            plot: plot.to_string(),
            color: self.next_color,
            curves: vec![],
            error: None,
            xname: String::new(),
            unit: String::new(),
            hidden: vec![],
            style: Style::Line,
            ghost: vec![],
        };
        self.eval_trace(&mut t);
        if let Some(e) = &t.error {
            self.status = format!("Error: {e}");
            return false;
        }
        self.next_id += 1;
        self.next_color += 1;
        let dom = t.xname.to_ascii_lowercase();
        let other_dom = !self.dom(self.cur_strip).is_empty() && self.dom(self.cur_strip) != dom;
        // V and A (or dB and °) on one Y axis make neither readable: give the new unit its own strip.
        let su = self.strip_unit(self.cur_strip);
        let other_unit = !su.is_empty() && !t.unit.is_empty() && su != t.unit;
        let pre = self.snap();
        if (mode == PlotMode::NewStrip || other_dom || other_unit) && !self.strips[self.cur_strip].traces.is_empty() {
            self.strips.push(Strip::default());
            self.cur_strip = self.strips.len() - 1;
        }
        let log = t.curves.first().is_some_and(|c| c.log_x);
        self.selected = Some(t.id);
        self.status = format!("Plotted {} [{}]", t.expr, t.plot);
        self.push_undo(pre);
        self.strips[self.cur_strip].traces.push(t);
        if self.xv.get(&dom).is_none_or(|x| x.log != log) {
            self.fit_dom(&dom);
        }
        true
    }

    /// Sweep domain of a strip: the x variable of its first trace.
    pub(super) fn dom(&self, s: usize) -> String {
        self.strips
            .get(s)
            .and_then(|s| s.traces.iter().find(|t| !t.xname.is_empty()))
            .map(|t| t.xname.to_ascii_lowercase())
            .unwrap_or_default()
    }

    pub(super) fn find_trace(&self, id: u64) -> Option<(usize, &Trace)> {
        self.strips.iter().enumerate().find_map(|(i, s)| s.traces.iter().find(|t| t.id == id).map(|t| (i, t)))
    }

    pub(super) fn remove_trace(&mut self, id: u64) {
        self.checkpoint();
        for s in &mut self.strips {
            s.traces.retain(|t| t.id != id);
        }
        self.markers.retain(|m| !matches!(m.kind, MKind::P { trace, .. } if trace == id));
        if self.selected == Some(id) {
            self.selected = None;
        }
    }

    pub(super) fn remove_empty_strips(&mut self) {
        if self.strips.iter().all(|s| !s.traces.is_empty()) {
            return;
        }
        self.checkpoint();
        self.zoom_hist.clear(); // it holds Y ranges by strip position
        let mut idx = 0;
        let mut map = vec![];
        self.strips.retain(|s| {
            let keep = !s.traces.is_empty();
            map.push(if keep { Some(idx) } else { None });
            idx += keep as usize;
            keep
        });
        self.markers.retain_mut(|m| match &mut m.kind {
            MKind::H { strip, .. } => map.get(*strip).copied().flatten().map(|n| *strip = n).is_some(),
            _ => true,
        });
        if self.strips.is_empty() {
            self.strips.push(Strip::default());
        }
        self.cur_strip = self.cur_strip.min(self.strips.len() - 1);
    }

    pub(super) fn submit(&mut self, mode: PlotMode) {
        let src = self.calc.trim().to_string();
        if src.is_empty() || self.data.is_empty() {
            return;
        }
        if self.history.last() != Some(&src) {
            self.history.push(src.clone());
        }
        self.hist_pos = None;
        let (file, plot_id) = (self.sel.0, self.data[self.sel.0].plots[self.sel.1].id.clone());
        let (def, body) = split_def(&src);
        if let Some(name) = def {
            let key = name.to_ascii_lowercase();
            if body.is_empty() {
                self.defs.remove(&key);
                self.def_order.retain(|n| n.to_ascii_lowercase() != key);
                self.results.push((src, "definition removed".into(), false, false));
                self.refresh();
                return;
            }
            let old = self.defs.insert(key.clone(), body.to_string());
            match self.eval_in(file, &plot_id, name) {
                Ok(v) => {
                    if !self.def_order.iter().any(|n| n.to_ascii_lowercase() == key) {
                        self.def_order.push(name.to_string());
                    }
                    let u = self.unit_in(file, &plot_id, name);
                    self.results.push((src.clone(), format!("{name} := {}", v.show(&u)), false, per_run(&v)));
                    self.refresh();
                    if v.is_wave() && mode != PlotMode::EvalOnly {
                        let already = self.strips.iter().flat_map(|s| &s.traces).any(|t| t.expr.eq_ignore_ascii_case(name));
                        if !already {
                            self.add_trace(name, file, &plot_id, mode);
                        }
                    }
                }
                Err(e) => {
                    match old {
                        Some(o) => self.defs.insert(key, o),
                        None => self.defs.remove(&key),
                    };
                    self.results.push((src, format!("{e:#}"), true, false));
                }
            }
            return;
        }
        let u = self.unit_in(file, &plot_id, &src);
        match self.eval_in(file, &plot_id, &src) {
            Ok(v) if v.is_wave() && mode != PlotMode::EvalOnly => {
                self.add_trace(&src, file, &plot_id, mode);
                self.results.push((src, v.show(&u), false, false));
            }
            Ok(v) => {
                let runs = per_run(&v);
                self.results.push((src, v.show(&u), false, runs))
            }
            Err(e) => self.results.push((src, format!("{e:#}"), true, false)),
        }
    }

    pub(super) fn insert_calc(&mut self, text: &str) {
        self.calc.push_str(text);
        self.tab = Tab::Calc;
        self.focus_calc = true;
    }

    /// Empty the active tab: "Clear all traces", or closing the only tab.
    pub(super) fn clear_page(&mut self) {
        self.checkpoint();
        self.strips = vec![Strip::default()];
        self.cur_strip = 0;
        self.markers.clear();
        self.delta = None;
        self.xv.clear();
        self.zoom_hist.clear();
        self.selected = None;
        self.stats = None;
    }

    pub(super) fn new_strip(&mut self) {
        self.checkpoint();
        self.strips.push(Strip::default());
        self.cur_strip = self.strips.len() - 1;
    }

    /// Make strip s current; the calculator follows it to the plot its traces come from.
    pub(super) fn set_cur_strip(&mut self, s: usize) {
        self.cur_strip = s;
        if let Some(t) = self.strips.get(s).and_then(|s| s.traces.first())
            && let Some(pi) = self.data.get(t.file).and_then(|d| d.plot(&t.plot))
        {
            self.sel = (t.file, pi);
        }
    }

    /// Evaluate `src` and list it with the results, as the calculator does.
    pub(super) fn calc_result(&mut self, file: usize, plot: &str, src: &str) {
        let u = self.unit_in(file, plot, src);
        let r = match self.eval_in(file, plot, src) {
            Ok(v) => (src.to_string(), v.show(&u), false, per_run(&v)),
            Err(e) => (src.to_string(), format!("{e:#}"), true, false),
        };
        self.results.push(r);
    }

    /// avg, rms, min, max, peak-peak and integral of each shown run over the visible x range.
    pub(super) fn stats_rows(&self, id: u64) -> Option<(String, Vec<[String; 7]>)> {
        let (s, t) = self.find_trace(id)?;
        let xv = self.xview(s)?;
        let (u, xu) = (t.unit.as_str(), x_unit(&t.xname));
        let iu = if u.is_empty() || xu.is_empty() { format!("{u}{xu}") } else { format!("{u}·{xu}") };
        let rows = t
            .curves
            .iter()
            .enumerate()
            .filter(|(m, _)| !t.hidden.contains(m))
            .map(|(_, c)| {
                let (x, y) = visible(c, xv.x0, xv.x1);
                let (lo, hi) =
                    y.iter().filter(|v| v.is_finite()).fold((f64::INFINITY, f64::NEG_INFINITY), |a, &v| (a.0.min(v), a.1.max(v)));
                let ok = x.len() > 1;
                let e = |v: f64, u: &str| if ok && v.is_finite() { eng(v, u) } else { "-".into() };
                [
                    trace_label(t, c),
                    e(meas::avg(&x, &y), u),
                    e(meas::rms(&x, &y), u),
                    e(lo, u),
                    e(hi, u),
                    e(hi - lo, u),
                    e(meas::integral(&x, &y), &iu),
                ]
            })
            .collect();
        Some((format!("{} from {} to {}", t.expr, eng(xv.x0, xu), eng(xv.x1, xu)), rows))
    }
}
