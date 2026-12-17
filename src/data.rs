//! In-memory datasets: files -> plots -> sweep members -> vectors.
//!
//! shortcut: every vector is loaded into RAM (column-major). Multi-GB
//! transients would want mmap + a min/max pyramid; upgrade if files outgrow RAM.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use num_complex::Complex64;

use crate::raw::{self, Column, RawPlot};

/// Y data of a waveform. Complex is kept exact (AC); projections are derived.
#[derive(Clone, Debug)]
pub enum Y {
    Re(Arc<[f64]>),
    Cx(Arc<[Complex64]>),
}

impl Y {
    pub fn len(&self) -> usize {
        match self {
            Y::Re(v) => v.len(),
            Y::Cx(v) => v.len(),
        }
    }
    pub fn is_complex(&self) -> bool {
        matches!(self, Y::Cx(_))
    }
    pub fn get(&self, i: usize) -> Complex64 {
        match self {
            Y::Re(v) => Complex64::new(v[i], 0.0),
            Y::Cx(v) => v[i],
        }
    }
    /// Real view: magnitude for complex data.
    pub fn real_view(&self) -> Arc<[f64]> {
        match self {
            Y::Re(v) => v.clone(),
            Y::Cx(v) => v.iter().map(|c| c.norm()).collect(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Wave {
    pub x: Arc<[f64]>,
    pub y: Y,
    pub log_x: bool,
    /// Name of the sweep variable (`time`, `frequency`, `v(v-sweep)` ...).
    pub xname: String,
}

impl Wave {
    pub fn real(x: Arc<[f64]>, y: Vec<f64>, like: &Wave) -> Wave {
        Wave { x, y: Y::Re(y.into()), log_x: like.log_x, xname: like.xname.clone() }
    }
    pub fn len(&self) -> usize {
        self.x.len().min(self.y.len())
    }
}

/// One run of a plot. A plain analysis has one member; a sweep has several.
#[derive(Clone, Debug)]
pub struct Member {
    pub label: String,
    pub x: Arc<[f64]>,
    /// Same order as `PlotData::vars`; index 0 is the sweep variable itself.
    pub cols: Vec<Y>,
}

#[derive(Clone, Debug)]
pub struct PlotData {
    /// ngspice-style id: tran1, ac1, op1, dc1 ...
    pub id: String,
    pub plotname: String,
    pub title: String,
    pub vars: Vec<raw::RawVar>,
    pub log_x: bool,
    pub complex: bool,
    pub members: Vec<Member>,
}

impl PlotData {
    pub fn xname(&self) -> &str {
        &self.vars[0].name
    }
    pub fn var_index(&self, name: &str) -> Option<usize> {
        self.vars.iter().position(|v| v.name.eq_ignore_ascii_case(name))
    }
    pub fn wave(&self, member: usize, var: usize) -> Wave {
        let m = &self.members[member];
        Wave { x: m.x.clone(), y: m.cols[var].clone(), log_x: self.log_x, xname: self.xname().to_string() }
    }
    pub fn n_points(&self) -> usize {
        self.members.iter().map(|m| m.x.len()).sum()
    }
}

#[derive(Clone, Debug)]
pub struct Dataset {
    pub path: PathBuf,
    pub plots: Vec<PlotData>,
}

impl Dataset {
    pub fn load(path: &Path) -> Result<Dataset> {
        let raws = raw::read_file(path)?;
        Ok(Dataset { path: path.to_path_buf(), plots: build_plots(raws) })
    }
    pub fn file_name(&self) -> String {
        self.path.file_name().map_or_else(|| self.path.display().to_string(), |s| s.to_string_lossy().into_owned())
    }
    pub fn plot(&self, id: &str) -> Option<usize> {
        self.plots.iter().position(|p| p.id.eq_ignore_ascii_case(id))
    }
}

fn plot_prefix(plotname: &str) -> &'static str {
    let p = plotname.to_ascii_lowercase();
    if p.starts_with("transient") {
        "tran"
    } else if p.starts_with("ac") {
        "ac"
    } else if p.starts_with("dc") {
        "dc"
    } else if p.starts_with("operating") {
        "op"
    } else if p.contains("noise") {
        "noise"
    } else if p.contains("pole") || p.contains("zero") {
        "pz"
    } else if p.contains("s-param") || p.contains("sp ") {
        "sp"
    } else if p.contains("distortion") {
        "disto"
    } else if p.contains("transfer") {
        "tf"
    } else if p.contains("sensitivity") {
        "sens"
    } else {
        "plot"
    }
}

fn to_y(c: Column) -> Y {
    match c {
        Column::Real(v) => Y::Re(v.into()),
        Column::Complex(v) => Y::Cx(v.into()),
    }
}

fn same_layout(a: &RawPlot, b: &RawPlot) -> bool {
    a.plotname == b.plotname
        && a.vars.len() == b.vars.len()
        && a.vars.iter().zip(&b.vars).all(|(x, y)| x.name == y.name)
        && a.n_points() > 1
        && b.n_points() > 1
}

/// Group consecutive same-layout plots into one family (foreach / alter loops)
/// and split nested DC sweeps where the sweep variable jumps back.
pub fn build_plots(raws: Vec<RawPlot>) -> Vec<PlotData> {
    let mut groups: Vec<Vec<RawPlot>> = Vec::new();
    for r in raws {
        match groups.last_mut() {
            Some(g) if same_layout(&g[0], &r) => g.push(r),
            _ => groups.push(vec![r]),
        }
    }
    let mut counters: std::collections::HashMap<&str, usize> = Default::default();
    groups
        .into_iter()
        .map(|g| {
            let first = &g[0];
            let prefix = plot_prefix(&first.plotname);
            let n = counters.entry(prefix).or_insert(0);
            *n += 1;
            let id = format!("{prefix}{n}");
            let complex = first.cols.iter().any(|c| matches!(c, Column::Complex(_)));
            let (plotname, title, vars, log_x) =
                (first.plotname.clone(), first.title.clone(), first.vars.clone(), first.log_x);
            let runs: Vec<Vec<Y>> = g.into_iter().map(|r| r.cols.into_iter().map(to_y).collect()).collect();
            // foreach/alter runs: name each by a vector that is constant per run
            // (e.g. v(vdd)=1.8), else by its number.
            let run_var = if runs.len() > 1 {
                label_var(vars.len(), runs.len(), |r, v| match &runs[r][v] {
                    Y::Re(c) => Some(&c[..]),
                    Y::Cx(_) => None,
                })
            } else {
                None
            };
            let mut members = Vec::new();
            for (run, cols) in runs.iter().enumerate() {
                let x: Arc<[f64]> = match &cols[0] {
                    Y::Re(v) => v.clone(),
                    Y::Cx(v) => v.iter().map(|c| c.re).collect(),
                };
                let base = match (runs.len(), run_var) {
                    (1, _) => String::new(),
                    (_, Some(v)) => format!("{}={}", vars[v].name, crate::fmt::eng(cols[v].get(0).re, "")),
                    _ => format!("run {}", run + 1),
                };
                members.extend(split_sweep(&base, x, cols.clone(), &vars));
            }
            PlotData { id, plotname, title, vars, log_x, complex, members }
        })
        .collect()
}

/// Split one block where the sweep variable restarts (nested `.dc`).
fn split_sweep(base: &str, x: Arc<[f64]>, cols: Vec<Y>, vars: &[raw::RawVar]) -> Vec<Member> {
    let n = x.len();
    let mut cuts = vec![0];
    if n > 2 {
        let dir = x.windows(2).map(|w| (w[1] - w[0]).signum()).find(|&d| d != 0.0).unwrap_or(0.0);
        for i in 1..n {
            if dir != 0.0 && (x[i] - x[i - 1]).signum() == -dir {
                cuts.push(i);
            }
        }
    }
    if cuts.len() == 1 {
        return vec![ascending(Member { label: base.to_string(), x, cols })];
    }
    cuts.push(n);
    let segs: Vec<(usize, usize)> = cuts.windows(2).map(|w| (w[0], w[1])).collect();
    // Label each segment by the outer sweep source's node, e.g. v(g)=1.5.
    let label_var = label_var(vars.len(), segs.len(), |k, v| match &cols[v] {
        Y::Re(c) => Some(&c[segs[k].0..segs[k].1]),
        Y::Cx(_) => None,
    });
    segs.iter()
        .enumerate()
        .map(|(k, &(a, b))| {
            let label = match label_var {
                Some(v) => format!("{}={}", vars[v].name, crate::fmt::eng(cols[v].get(a).re, "")),
                None => format!("sweep {}", k + 1),
            };
            let label = if base.is_empty() { label } else { format!("{base} {label}") };
            ascending(Member {
                label,
                x: x[a..b].into(),
                cols: cols
                    .iter()
                    .map(|c| match c {
                        Y::Re(v) => Y::Re(v[a..b].into()),
                        Y::Cx(v) => Y::Cx(v[a..b].into()),
                    })
                    .collect(),
            })
        })
        .collect()
}

/// A vector (not the sweep itself) that is constant within each of `n` groups
/// and differs between them: the outer sweep's source node, e.g. `v(g)`.
fn label_var<'a>(n_vars: usize, n: usize, col: impl Fn(usize, usize) -> Option<&'a [f64]>) -> Option<usize> {
    (1..n_vars).find(|&v| {
        let consts: Option<Vec<f64>> = (0..n)
            .map(|k| {
                let s = col(k, v)?;
                let s0 = *s.first()?;
                s.iter().all(|&y| (y - s0).abs() <= 1e-9 * s0.abs().max(1e-12)).then_some(s0)
            })
            .collect();
        consts.is_some_and(|cs| cs.windows(2).all(|w| w[0] != w[1]))
    })
}

/// Store a member with its sweep ascending (a `.dc V1 5 0 -0.5` runs downwards),
/// so interpolation, clipping and plotting can assume increasing x.
fn ascending(m: Member) -> Member {
    let n = m.x.len();
    if n < 2 || m.x[n - 1] >= m.x[0] {
        return m;
    }
    let rev = |v: &[f64]| -> Arc<[f64]> { v.iter().rev().copied().collect() };
    Member {
        label: m.label,
        x: rev(&m.x),
        cols: m
            .cols
            .iter()
            .map(|c| match c {
                Y::Re(v) => Y::Re(rev(v)),
                Y::Cx(v) => Y::Cx(v.iter().rev().copied().collect()),
            })
            .collect(),
    }
}
