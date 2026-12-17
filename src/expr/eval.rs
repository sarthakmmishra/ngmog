//! Expression values and evaluation against loaded datasets.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use num_complex::Complex64;

use super::funcs;
use super::parse::{Expr, parse};
use crate::data::{Dataset, Wave, Y};
use crate::meas;

#[derive(Clone, Debug)]
pub enum Value {
    /// Scalar; real when `im == 0`.
    S(Complex64),
    Str(String),
    W(Wave),
    /// One value per sweep member (family of curves, or of scalars).
    F(Vec<(String, Value)>),
}

impl Value {
    pub fn real(v: f64) -> Value {
        Value::S(Complex64::new(v, 0.0))
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Value::S(_) => "number",
            Value::Str(_) => "string",
            Value::W(_) => "waveform",
            Value::F(_) => "family",
        }
    }
    /// True if this holds curves (possibly in a family).
    pub fn is_wave(&self) -> bool {
        match self {
            Value::W(_) => true,
            Value::F(v) => v.iter().any(|(_, x)| x.is_wave()),
            _ => false,
        }
    }
    /// Flatten to labelled curves for plotting.
    pub fn curves(&self) -> Vec<(String, Wave)> {
        match self {
            Value::W(w) => vec![(String::new(), w.clone())],
            Value::F(v) => v
                .iter()
                .flat_map(|(l, x)| {
                    x.curves().into_iter().map(move |(l2, w)| (if l2.is_empty() { l.clone() } else { format!("{l} {l2}") }, w))
                })
                .collect(),
            _ => vec![],
        }
    }
}

pub fn fmt_scalar(c: Complex64, unit: &str) -> String {
    if c.im == 0.0 {
        crate::fmt::eng_digits(c.re, unit, 6)
    } else {
        format!(
            "{} {} j{}  (mag {}, phase {})",
            crate::fmt::eng_digits(c.re, unit, 6),
            if c.im < 0.0 { "-" } else { "+" },
            crate::fmt::eng_digits(c.im.abs(), unit, 6),
            crate::fmt::eng_digits(c.norm(), unit, 6),
            crate::fmt::eng_digits(c.arg().to_degrees(), "°", 5)
        )
    }
}

impl Value {
    /// Display with numbers in `unit` (see `units::unit_of`).
    pub fn show(&self, unit: &str) -> String {
        Shown(self, unit).to_string()
    }
}

struct Shown<'a>(&'a Value, &'a str);

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}", Shown(self, ""))
    }
}

impl std::fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let unit = self.1;
        match self.0 {
            Value::S(c) => write!(f, "{}", fmt_scalar(*c, unit)),
            Value::Str(s) => write!(f, "'{s}'"),
            Value::W(w) if w.len() == 1 => write!(f, "{}", fmt_scalar(w.y.get(0), unit)),
            Value::W(w) => {
                let n = w.len();
                write!(
                    f,
                    "waveform{}: {n} points, {} = {} .. {}",
                    if w.y.is_complex() { " (complex)" } else { "" },
                    w.xname,
                    crate::fmt::eng(w.x.first().copied().unwrap_or(f64::NAN), ""),
                    crate::fmt::eng(w.x.last().copied().unwrap_or(f64::NAN), "")
                )
            }
            Value::F(v) => {
                for (i, (l, x)) in v.iter().enumerate() {
                    if i > 0 {
                        writeln!(f)?;
                    }
                    write!(f, "{l}: {}", Shown(x, unit))?;
                }
                Ok(())
            }
        }
    }
}

/// Where names are looked up: a plot of a loaded file, plus user definitions.
pub struct Ctx<'a> {
    pub data: &'a [Dataset],
    pub file: usize,
    pub plot: usize,
    /// Lowercase name -> expression source.
    pub defs: &'a HashMap<String, String>,
}

/// Definitions already evaluated during one `eval_str`, so a definition used
/// many times (or by a chain of others) is computed once.
type Memo = RefCell<HashMap<String, Value>>;

/// Nodes deep one evaluation may go: inside a 2 MB thread stack even in a debug build.
pub(crate) const MAX_DEPTH: usize = 400;

impl Ctx<'_> {
    pub fn eval_str(&self, src: &str) -> Result<Value> {
        self.eval_depth(src, 0, &Memo::default())
    }

    fn eval_depth(&self, src: &str, depth: usize, memo: &Memo) -> Result<Value> {
        // `depth` counts every nested node, definitions included: a chain of long
        // definitions must not overflow the stack any more than one long expression.
        if depth > MAX_DEPTH {
            bail!("expression nests too deeply (a recursive definition?)");
        }
        let e = parse(src, &funcs::is_func)?;
        self.eval(&e, depth, memo)
    }

    fn eval(&self, e: &Expr, depth: usize, memo: &Memo) -> Result<Value> {
        if depth > MAX_DEPTH {
            bail!("expression nests too deeply (a recursive definition?)");
        }
        let depth = depth + 1;
        Ok(match e {
            Expr::Num(v) => Value::real(*v),
            Expr::Str(s) => Value::Str(s.clone()),
            Expr::Name(n) => self.resolve(n, depth, memo)?,
            Expr::Neg(a) => neg(self.eval(a, depth, memo)?)?,
            Expr::Bin(op, a, b) => binop(*op, self.eval(a, depth, memo)?, self.eval(b, depth, memo)?)?,
            Expr::Call(f, args) if funcs::canonical(f) == "infile" => self.in_file(args, depth)?,
            Expr::Call(f, args) => {
                let args = args.iter().map(|a| self.eval(a, depth, memo)).collect::<Result<Vec<_>>>()?;
                funcs::call(f, args).map_err(|err| anyhow!("{f}(): {err}"))?
            }
        })
    }

    fn resolve(&self, name: &str, depth: usize, memo: &Memo) -> Result<Value> {
        let head_end = name.find('(').unwrap_or(name.len());
        let parts: Vec<&str> = name[..head_end].split(':').collect();
        let tail_start = name[..head_end].rfind(':').map_or(0, |i| i + 1);
        let vec_name = &name[tail_start..];
        let (file, plot) = match parts.len() {
            1 => (self.file, self.plot),
            2 => {
                let d = self.data.get(self.file).ok_or_else(|| anyhow!("no file loaded"))?;
                match d.plot(parts[0]) {
                    Some(p) => (self.file, p),
                    None => {
                        let f = self.find_file(parts[0])?;
                        let id = &self.data[self.file].plots[self.plot].id;
                        (f, self.data[f].plot(id).ok_or_else(|| anyhow!("{} has no plot {id}", parts[0]))?)
                    }
                }
            }
            _ => {
                let f = self.find_file(parts[0])?;
                (f, self.data[f].plot(parts[1]).ok_or_else(|| anyhow!("{} has no plot {}", parts[0], parts[1]))?)
            }
        };
        // ngspice shorthands like `ac1:vdb(out)` = db20(ac1:v(out)).
        if let Some((f, inner)) = vec_name.split_once('(')
            && funcs::is_func(f)
            && parts.len() > 1
        {
            let qual = &name[..tail_start];
            let inner = inner.strip_suffix(')').unwrap_or(inner);
            let arg = self.resolve(&format!("{qual}{inner}"), depth, memo)?;
            return funcs::call(&f.to_ascii_lowercase(), vec![arg]);
        }
        let key = vec_name.to_ascii_lowercase();
        if parts.len() == 1
            && let Some(src) = self.defs.get(&key)
        {
            if let Some(v) = memo.borrow().get(&key) {
                return Ok(v.clone());
            }
            let v = self.eval_depth(src, depth + 1, memo)?;
            memo.borrow_mut().insert(key, v.clone());
            return Ok(v);
        }
        let d = self.data.get(file).ok_or_else(|| anyhow!("no file loaded"))?;
        let p = d.plots.get(plot).ok_or_else(|| anyhow!("no such plot"))?;
        let idx = p
            .var_index(vec_name)
            .or_else(|| p.var_index(&format!("v({vec_name})")))
            .or_else(|| {
                // v(x) when the file stores a bare name.
                let l = vec_name.to_ascii_lowercase();
                l.strip_prefix("v(").and_then(|s| s.strip_suffix(')')).and_then(|s| p.var_index(s))
            });
        if let Some(i) = idx {
            return Ok(if p.members.len() == 1 {
                Value::W(p.wave(0, i))
            } else {
                Value::F(p.members.iter().enumerate().map(|(m, mm)| (mm.label.clone(), Value::W(p.wave(m, i)))).collect())
            });
        }
        if parts.len() == 1 {
            match vec_name.to_ascii_lowercase().as_str() {
                "pi" => return Ok(Value::real(std::f64::consts::PI)),
                "j" => return Ok(Value::S(Complex64::i())),
                _ => {}
            }
        }
        bail!("{}", unknown_name(name, p))
    }

    /// infile('run2.raw' | n, expr): expr in another open file, same plot id.
    fn in_file(&self, args: &[Expr], depth: usize) -> Result<Value> {
        let [which, e] = args else { bail!("infile(): takes a file and an expression — infile('file.raw' | n, expr)") };
        let f = match self.eval(which, depth, &Memo::default())? {
            Value::Str(s) => self.find_file(&s)?,
            Value::S(c) if c.re >= 1.0 && (c.re as usize) <= self.data.len() => c.re as usize - 1,
            v => bail!("infile(): file must be a name in quotes or a number 1..{}, got {}", self.data.len(), match v {
                Value::S(c) => crate::fmt::eng(c.re, ""),
                v => v.kind().to_string(),
            }),
        };
        let id = &self.data[self.file].plots[self.plot].id;
        let plot = self.data[f].plot(id).ok_or_else(|| anyhow!("infile(): {} has no plot {id}", self.data[f].file_name()))?;
        // Fresh memo: a definition means something else in the other file.
        Ctx { file: f, plot, ..*self }.eval(e, depth, &Memo::default())
    }

    fn find_file(&self, name: &str) -> Result<usize> {
        self.data
            .iter()
            .position(|d| d.file_name().eq_ignore_ascii_case(name) || d.path.to_string_lossy() == name)
            .ok_or_else(|| anyhow!("no open file named '{name}'"))
    }
}

/// Error text for a name that is neither a vector, a definition nor a constant,
/// with the most likely fix.
fn unknown_name(name: &str, p: &crate::data::PlotData) -> String {
    let l = name.to_ascii_lowercase();
    if ["rise", "fall", "either", "hann", "rect", "low", "high", "band"].contains(&l.as_str()) {
        return format!("unknown name '{name}': text arguments take single quotes, e.g. '{l}'");
    }
    if let Some((head, _)) = l.split_once('(')
        && !matches!(head, "v" | "i")
    {
        let near = closest(head, super::funcs::FUNCS.iter().map(|f| f.1.split('(').next().unwrap_or(f.0)));
        return match near {
            Some(f) => format!("unknown function '{head}': did you mean {f}?"),
            None => format!("unknown function '{head}' (see Help > Calculator functions)"),
        };
    }
    if l.starts_with("i(") && !["i(v", "i(e", "i(h", "i(l", "i(b"].iter().any(|p| l.starts_with(p)) {
        return format!(
            "'{name}' is not in {}: ngspice saves currents of voltage sources only (add a 0 V source, or .save @r1[i])",
            p.id
        );
    }
    let leaf = l.trim_start_matches("v(").trim_end_matches(')');
    let mut near: Vec<&str> = p
        .vars
        .iter()
        .map(|v| v.name.as_str())
        .filter(|v| {
            let vl = v.to_ascii_lowercase();
            let vleaf = vl.trim_start_matches("v(").trim_end_matches(')');
            levenshtein(leaf, vleaf) <= 2 || (leaf.len() >= 3 && vleaf.contains(leaf))
        })
        .take(6)
        .collect();
    if near.is_empty() {
        near = p.vars.iter().skip(1).take(8).map(|v| v.name.as_str()).collect();
        let more = if p.vars.len() > 9 { ", ..." } else { "" };
        return format!("unknown name '{name}' in {}; it has {}{more}", p.id, near.join(", "));
    }
    format!("unknown name '{name}' in {}; did you mean {}?", p.id, near.join(" or "))
}

fn closest<'a>(word: &str, options: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    options
        .map(|o| (levenshtein(word, &o.to_ascii_lowercase()), o))
        .filter(|(d, _)| *d <= 2)
        .min_by_key(|(d, _)| *d)
        .map(|(_, o)| o)
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for j in 0..b.len() {
            let cur = row[j + 1];
            row[j + 1] = (prev + (ca != b[j]) as usize).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// Apply `f` to each member of a family, pairing families member by member.
/// A member that fails (e.g. one corner never crosses a level) becomes NaN, so
/// the other members still count; if every member fails, the first error is returned.
pub fn broadcast(args: Vec<Value>, f: &dyn Fn(Vec<Value>) -> Result<Value>) -> Result<Value> {
    let fam = args.iter().find_map(|a| if let Value::F(v) = a { Some(v) } else { None });
    let Some(fam) = fam else { return f(args) };
    let labels: Vec<String> = fam.iter().map(|(l, _)| l.clone()).collect();
    for a in &args {
        if let Value::F(v) = a
            && v.len() != labels.len()
        {
            bail!("families have different sizes ({} vs {})", v.len(), labels.len());
        }
    }
    let out = labels
        .iter()
        .enumerate()
        .map(|(k, l)| {
            let ak = args
                .iter()
                .map(|a| match a {
                    Value::F(v) => v[k].1.clone(),
                    o => o.clone(),
                })
                .collect();
            (l.clone(), broadcast(ak, f))
        })
        .collect::<Vec<_>>();
    if out.iter().all(|(_, r)| r.is_err()) {
        return Err(out.into_iter().next().map(|(_, r)| r.unwrap_err()).unwrap_or_else(|| anyhow!("empty family")));
    }
    Ok(Value::F(out.into_iter().map(|(l, r)| (l, r.unwrap_or(Value::real(f64::NAN)))).collect()))
}

fn neg(a: Value) -> Result<Value> {
    binop('*', Value::real(-1.0), a)
}

fn op_re(op: char, a: f64, b: f64) -> f64 {
    match op {
        '+' => a + b,
        '-' => a - b,
        '*' => a * b,
        '/' => a / b,
        '<' => a.min(b), // min() and max() only: not operators of the language
        '>' => a.max(b),
        _ => a.powf(b),
    }
}

fn op_cx(op: char, a: Complex64, b: Complex64) -> Complex64 {
    match op {
        '+' => a + b,
        '-' => a - b,
        '*' => a * b,
        '/' => a / b,
        _ if b.im == 0.0 && b.re.fract() == 0.0 => a.powi(b.re as i32),
        _ => a.powc(b),
    }
}

fn map_y(y: &Y, s: Complex64, op: char, scalar_left: bool) -> Y {
    match y {
        Y::Re(v) if s.im == 0.0 => {
            Y::Re(v.iter().map(|&a| if scalar_left { op_re(op, s.re, a) } else { op_re(op, a, s.re) }).collect())
        }
        _ => Y::Cx(
            (0..y.len())
                .map(|i| if scalar_left { op_cx(op, s, y.get(i)) } else { op_cx(op, y.get(i), s) })
                .collect(),
        ),
    }
}

pub fn binop(op: char, a: Value, b: Value) -> Result<Value> {
    broadcast(vec![a, b], &|v| {
        let mut it = v.into_iter();
        let (a, b) = (it.next().unwrap(), it.next().unwrap());
        Ok(match (a, b) {
            (Value::S(x), Value::S(y)) => {
                Value::S(if x.im == 0.0 && y.im == 0.0 { Complex64::new(op_re(op, x.re, y.re), 0.0) } else { op_cx(op, x, y) })
            }
            (Value::S(s), Value::W(w)) => Value::W(Wave { y: map_y(&w.y, s, op, true), ..w }),
            (Value::W(w), Value::S(s)) => Value::W(Wave { y: map_y(&w.y, s, op, false), ..w }),
            (Value::W(a), Value::W(b)) => {
                let (x, ya, yb) = align(&a, &b)?;
                let y = match (&ya, &yb) {
                    (Y::Re(p), Y::Re(q)) => Y::Re(p.iter().zip(q.iter()).map(|(&p, &q)| op_re(op, p, q)).collect()),
                    _ => Y::Cx((0..x.len()).map(|i| op_cx(op, ya.get(i), yb.get(i))).collect()),
                };
                Value::W(Wave { x, y, ..a })
            }
            (a, b) => bail!("cannot apply '{op}' to {} and {}", a.kind(), b.kind()),
        })
    })
}

/// Put two waves on one x grid: shared if identical, otherwise the union of
/// their samples over the overlap, both linearly interpolated.
pub fn align(a: &Wave, b: &Wave) -> Result<(Arc<[f64]>, Y, Y)> {
    if Arc::ptr_eq(&a.x, &b.x) || a.x[..] == b.x[..] {
        return Ok((a.x.clone(), a.y.clone(), b.y.clone()));
    }
    let (na, nb) = (a.len(), b.len());
    if na == 0 || nb == 0 {
        bail!("empty waveform");
    }
    if !a.xname.eq_ignore_ascii_case(&b.xname) {
        bail!("cannot combine a waveform over {} with one over {}", a.xname, b.xname);
    }
    let lo = a.x[0].max(b.x[0]);
    let hi = a.x[na - 1].min(b.x[nb - 1]);
    if lo > hi {
        bail!("waveforms do not overlap in {}", a.xname);
    }
    let mut x: Vec<f64> = a.x[..na].iter().chain(&b.x[..nb]).copied().filter(|&v| v >= lo && v <= hi).collect();
    x.sort_by(f64::total_cmp);
    x.dedup();
    let x: Arc<[f64]> = x.into();
    Ok((x.clone(), resample(a, &x), resample(b, &x)))
}

pub fn resample(w: &Wave, x: &[f64]) -> Y {
    let n = w.len();
    match &w.y {
        Y::Re(y) => Y::Re(x.iter().map(|&t| meas::value_at(&w.x[..n], &y[..n], t)).collect()),
        Y::Cx(y) => {
            let re: Vec<f64> = y[..n].iter().map(|c| c.re).collect();
            let im: Vec<f64> = y[..n].iter().map(|c| c.im).collect();
            Y::Cx(
                x.iter()
                    .map(|&t| Complex64::new(meas::value_at(&w.x[..n], &re, t), meas::value_at(&w.x[..n], &im, t)))
                    .collect(),
            )
        }
    }
}
