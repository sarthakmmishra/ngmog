//! Calculator function library. `FUNCS` is both the dispatch list and the
//! help text shown in the GUI.

use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use num_complex::Complex64;

use super::eval::{Value, broadcast, resample};
use crate::data::{Wave, Y};
use crate::meas::{self, Edge};

/// (name, signature, description). Aliases are listed in `alias`.
pub const FUNCS: &[(&str, &str, &str)] = &[
    // math
    ("abs", "abs(x)", "Absolute value (magnitude for complex)"),
    ("sqrt", "sqrt(x)", "Square root"),
    ("exp", "exp(x)", "e^x"),
    ("ln", "ln(x)", "Natural log"),
    ("log10", "log10(x)", "Base-10 log (also log)"),
    ("sin", "sin(x)", "Sine (radians)"),
    ("cos", "cos(x)", "Cosine (radians)"),
    ("tan", "tan(x)", "Tangent (radians)"),
    ("atan", "atan(x)", "Arctangent (radians)"),
    ("pow", "pow(x, y)", "x^y"),
    ("min", "min(a, b)", "Pointwise smaller of two values"),
    ("max", "max(a, b)", "Pointwise larger of two values"),
    // complex
    ("mag", "mag(x)", "Magnitude"),
    ("db20", "db20(x)", "20·log10|x| (also db, vdb)"),
    ("db10", "db10(x)", "10·log10|x| (power quantities)"),
    ("phase", "phase(x)", "Phase in degrees, wrapped to ±180 (also ph, vp)"),
    ("phaseunwrap", "phaseUnwrap(x)", "Phase in degrees, unwrapped over the sweep (also cph)"),
    ("real", "real(x)", "Real part"),
    ("imag", "imag(x)", "Imaginary part"),
    ("conj", "conj(x)", "Complex conjugate"),
    // calculus / transforms
    ("deriv", "deriv(w)", "Derivative dy/dx"),
    ("integ", "integ(w)", "Running integral (trapezoidal)"),
    ("clip", "clip(w, x1, x2)", "Part of w with x1 <= x <= x2"),
    ("shift", "shift(w, dx)", "Shift along x by dx"),
    ("sample", "sample(w, dx)", "Resample uniformly every dx"),
    ("xval", "xval(w)", "Waveform of the x values of w"),
    ("fft", "fft(w[, 'hann'|'rect'])", "Spectrum (peak amplitude) after uniform resampling"),
    ("thd", "thd(w, f0[, n=10])", "Total harmonic distortion in %, over the last whole periods of f0"),
    ("snr", "snr(w, f0[, n=10])", "Signal-to-noise ratio in dB (harmonics 2..n excluded), coherent over the last whole periods of f0"),
    ("sinad", "sinad(w, f0)", "Signal to noise-and-distortion in dB, coherent over the last whole periods of f0"),
    ("sfdr", "sfdr(w, f0)", "Spurious-free dynamic range in dB: fundamental over the largest other spectral line"),
    ("enob", "enob(w, f0)", "Effective number of bits, (sinad - 1.76) / 6.02"),
    // eye, XY, digital
    ("eye", "eye(w, T[, t0])", "Eye diagram: one curve per unit interval T, starting at t0 (default: start of w)"),
    ("eyeheight", "eyeHeight(w, T[, t0])", "Vertical eye opening at the middle of the unit interval, about the mid level"),
    ("eyewidth", "eyeWidth(w, T[, t0])", "Horizontal eye opening: T minus the spread of mid-level crossings"),
    ("jitter", "jitter(w, T[, t0])", "Peak-to-peak spread of mid-level crossings relative to the clock T"),
    ("xy", "xy(wx, wy)", "wy plotted against wx (Lissajous, transfer curve from a transient, ...)"),
    ("digital", "digital(w[, vth])", "0/1 logic wave: 1 where w > vth (default: mid level), with vertical edges"),
    ("bus", "bus(msb, ..., lsb[, vth])", "Integer value of several bits (each thresholded at vth, default: its mid level)"),
    // checks
    ("monotonic", "monotonic(w[, 'rise'|'fall'])", "1 if w never moves against the direction (default: from first to last value), else 0"),
    ("inbounds", "inBounds(w, lo, hi)", "1 if lo <= w <= hi everywhere (lo, hi: numbers or waveforms, i.e. an envelope), else 0"),
    ("maxdev", "maxDev(w, ref)", "Largest |w - ref| (ref: number or waveform, interpolated onto w)"),
    // sweeps, corners, Monte Carlo
    ("sweep", "sweep(f)", "A family of numbers (one per run) as a waveform over the swept parameter (or run index)"),
    ("mean", "mean(f)", "Mean over the runs of a family of numbers; for a waveform, its time-weighted average"),
    ("stddev", "stddev(f)", "Sample standard deviation over the runs; for a waveform, time-weighted"),
    ("histogram", "histogram(f[, bins])", "Histogram of the runs (or of a waveform's samples) as a step curve"),
    ("yield", "yield(f, lo, hi)", "Percent of runs with lo <= value <= hi (NaN runs count as failures)"),
    ("infile", "infile('file.raw' | n, expr)", "expr evaluated in another open file (by name or 1-based index), same plot id"),
    // scalar measures
    ("ymax", "ymax(w)", "Maximum y"),
    ("ymin", "ymin(w)", "Minimum y"),
    ("xmax", "xmax(w)", "x at maximum y"),
    ("xmin", "xmin(w)", "x at minimum y"),
    ("pp", "pp(w)", "Peak-to-peak"),
    ("avg", "avg(w)", "Time-weighted average (also average, mean)"),
    ("rms", "rms(w)", "Time-weighted RMS"),
    ("integral", "integral(w)", "Definite integral over the whole wave"),
    ("value", "value(w, x)", "y at x, interpolated; error outside the data (also gainAt)"),
    ("cross", "cross(w, level[, n=1[, 'rise'|'fall'|'either']])", "x of the n-th crossing (n<0 counts from the end)"),
    ("ncross", "ncross(w, level[, edge])", "Number of crossings"),
    ("delay", "delay(a, b[, la, lb[, na, nb[, edge_a, edge_b]]])", "cross(b,lb,nb) - cross(a,la,na); default levels 50%"),
    ("risetime", "riseTime(w[, lo%=10, hi%=90])", "First rise time between lo% and hi% of the step from initial to final value"),
    ("falltime", "fallTime(w[, lo%=10, hi%=90])", "First fall time from hi% down to lo% of the step from initial to final value"),
    ("slewrate", "slewRate(w[, lo%=10, hi%=90])", "Rising slew rate over lo%..hi% of the step"),
    ("overshoot", "overshoot(w)", "Overshoot in % of the step from first to last value"),
    ("settlingtime", "settlingTime(w[, tol%=2[, t0]])", "Time from t0 (default: start) until w stays within tol% of its final value"),
    ("frequency", "frequency(w)", "Mean frequency from mid-level rising crossings"),
    ("period", "period(w)", "Mean period"),
    ("dutycycle", "dutyCycle(w)", "Percent of time above mid level"),
    // AC
    (
        "bandwidth",
        "bandwidth(w[, db=3.0103[, 'low'|'high'|'band']])",
        "'low' (default): f where |w| first falls db below its lowest-frequency value; 'high': last f below its highest-frequency value; 'band': width around the peak",
    ),
    ("unitygainfreq", "unityGainFreq(w)", "Frequency where |w| falls through 1 (also ugf)"),
    ("phasemargin", "phaseMargin(w)", "180° + phase of loop gain w at unity gain (w must start near 0°, not inverted)"),
    ("gainmargin", "gainMargin(w)", "−dB of loop gain w where its phase reaches −180° (w must start near 0°, not inverted)"),
];

fn alias(name: &str) -> &str {
    match name {
        "log" => "log10",
        "db" | "vdb" => "db20",
        "ph" | "vp" => "phase",
        "cph" => "phaseunwrap",
        "average" => "avg",
        "gainat" => "value",
        "ugf" => "unitygainfreq",
        "vm" => "mag",
        "vr" => "real",
        "vi" => "imag",
        n => n,
    }
}

/// X variable of eye() curves: time within one unit interval.
pub const EYE_X: &str = "time in UI";

/// Canonical (lowercase, de-aliased) function name.
pub fn canonical(name: &str) -> &'static str {
    let l = name.to_ascii_lowercase();
    let a = alias(&l);
    FUNCS.iter().find(|f| f.0 == a).map_or("", |f| f.0)
}

pub fn is_func(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    let a = alias(&l);
    FUNCS.iter().any(|f| f.0 == a)
}

pub fn call(name: &str, args: Vec<Value>) -> Result<Value> {
    let name = alias(name).to_string();
    let Some(&(_, sig, _)) = FUNCS.iter().find(|f| f.0 == name) else { bail!("unknown function") };
    // These look at all runs of a family at once instead of one run at a time.
    if matches!(name.as_str(), "sweep" | "mean" | "stddev" | "histogram" | "yield")
        && let Some(v) = runs(args.first())
    {
        return across_runs(&name, sig, v, &args);
    }
    broadcast(args, &|a| call1(&name, sig, a))
}

/// (label, value) of each run when `v` is a family of numbers.
fn runs(v: Option<&Value>) -> Option<Vec<(String, f64)>> {
    let Some(Value::F(m)) = v else { return None };
    m.iter()
        .map(|(l, v)| match v {
            Value::S(c) => Some((l.clone(), c.re)),
            _ => None,
        })
        .collect()
}

fn across_runs(name: &str, sig: &str, r: Vec<(String, f64)>, a: &[Value]) -> Result<Value> {
    let vals: Vec<f64> = r.iter().map(|v| v.1).filter(|v| v.is_finite()).collect();
    if vals.is_empty() {
        bail!("no run has a value");
    }
    let n = vals.len() as f64;
    let mean = vals.iter().sum::<f64>() / n;
    Ok(match name {
        "mean" => Value::real(mean),
        "stddev" => {
            Value::real(if vals.len() < 2 { 0.0 } else { (vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt() })
        }
        "yield" => {
            let (lo, hi) = (num(a, 1, None, sig)?, num(a, 2, None, sig)?);
            Value::real(100.0 * r.iter().filter(|v| v.1 >= lo && v.1 <= hi).count() as f64 / r.len() as f64)
        }
        "histogram" => Value::W(histogram(&vals, num(a, 1, Some(0.0), sig)?)),
        _ => {
            // sweep: x is the parameter that changes between runs ("v(vdd)=1.8"), else the run number.
            let param = |l: &str, k: usize| {
                l.split_whitespace().filter_map(|t| t.split_once('=')).nth(k).map(|(n, v)| (n.to_string(), v.to_string()))
            };
            let k = (0..4).find(|&k| {
                let ps: Vec<_> = r.iter().map(|(l, _)| param(l, k)).collect();
                ps.iter().all(|p| p.as_ref().is_some_and(|p| crate::expr::parse::parse_number(&p.1).is_some()))
                    && ps.windows(2).any(|w| w[0].as_ref().map(|p| &p.1) != w[1].as_ref().map(|p| &p.1))
            });
            let (xname, mut pts): (String, Vec<(f64, f64)>) = match k {
                Some(k) => (
                    param(&r[0].0, k).unwrap().0,
                    r.iter().map(|(l, v)| (crate::expr::parse::parse_number(&param(l, k).unwrap().1).unwrap(), *v)).collect(),
                ),
                None => ("run".into(), r.iter().enumerate().map(|(i, (_, v))| ((i + 1) as f64, *v)).collect()),
            };
            pts.sort_by(|a, b| a.0.total_cmp(&b.0));
            let x: Arc<[f64]> = pts.iter().map(|p| p.0).collect();
            Value::W(Wave { x, y: Y::Re(pts.iter().map(|p| p.1).collect()), log_x: false, xname })
        }
    })
}

/// Step-shaped histogram of `v`; bins = 0 picks sqrt(n), at most 100.
fn histogram(v: &[f64], bins: f64) -> Wave {
    let (lo, hi) = v.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &x| (a.min(x), b.max(x)));
    let nb = if bins >= 1.0 { bins as usize } else { (v.len() as f64).sqrt().ceil() as usize }.clamp(1, 100);
    let (lo, hi) = if hi > lo { (lo, hi) } else { (lo - 0.5, hi + 0.5) };
    let w = (hi - lo) / nb as f64;
    let mut c = vec![0.0; nb];
    for &x in v {
        c[(((x - lo) / w) as usize).min(nb - 1)] += 1.0;
    }
    let (mut x, mut y) = (vec![lo], vec![0.0]);
    for (i, &n) in c.iter().enumerate() {
        let (a, b) = (lo + i as f64 * w, lo + (i + 1) as f64 * w);
        x.extend([a, b]);
        y.extend([n, n]);
    }
    x.push(hi);
    y.push(0.0);
    Wave { x: x.into(), y: Y::Re(y.into()), log_x: false, xname: "value".into() }
}

/// Last k whole periods of f0, rectangular window: harmonic h lands on bin h*k.
fn coherent(w: &Wave, f0: f64) -> Result<(Vec<f64>, usize)> {
    if w.y.is_complex() {
        bail!("needs a real (transient) waveform");
    }
    let (t0, t1) = (w.x[0], w.x[w.len() - 1]);
    let k = ((t1 - t0) * f0 * (1.0 + 1e-9)).floor();
    if !(f0 > 0.0) || k < 1.0 {
        bail!("needs at least one whole period of f0");
    }
    let w = clip_wave(w, t1 - k / f0, t1)?;
    let (_, amp) = spectrum(&w, "rect")?;
    let p: Vec<f64> = amp.iter().map(|c| c.norm_sqr()).collect();
    if p.get(k as usize).is_none_or(|&v| v == 0.0) {
        bail!("no signal at f0");
    }
    Ok((p, k as usize))
}

/// Mid level of a real wave.
fn mid(y: &[f64]) -> f64 {
    let (lo, hi) = meas::argminmax(y).unwrap_or((0, 0));
    0.5 * (y[lo] + y[hi])
}

/// Step wave of a predicate sampled between events: (x0, v0), (t1, v0), (t1, v1) ...
fn steps(x0: f64, x1: f64, events: &mut Vec<f64>, value_at: impl Fn(f64) -> f64, like: &Wave) -> Wave {
    events.sort_by(f64::total_cmp);
    events.dedup();
    let mut bounds = vec![x0];
    bounds.extend(events.iter().copied().filter(|&t| t > x0 && t < x1));
    bounds.push(x1);
    let (mut x, mut y) = (vec![], vec![]);
    for seg in bounds.windows(2) {
        let v = value_at(0.5 * (seg[0] + seg[1]));
        x.extend([seg[0], seg[1]]);
        y.extend([v, v]);
    }
    Wave { x: x.into(), y: Y::Re(y.into()), log_x: like.log_x, xname: like.xname.clone() }
}

/// Mid-level crossings of w, as phases in [0, T) of the clock T starting at t0.
fn crossing_phases(x: &[f64], y: &[f64], t: f64, t0: f64) -> Vec<f64> {
    let m = mid(y);
    let mut ph: Vec<f64> = meas::crossings(x, y, m, Edge::Either).iter().map(|c| (c - t0).rem_euclid(t)).collect();
    ph.sort_by(f64::total_cmp);
    ph
}

/// Largest gap between crossing phases around the clock circle = eye width.
fn eye_opening(ph: &[f64], t: f64) -> Result<f64> {
    if ph.len() < 2 {
        bail!("needs at least two mid-level crossings");
    }
    let mut gap = ph[0] + t - ph[ph.len() - 1];
    for w in ph.windows(2) {
        gap = gap.max(w[1] - w[0]);
    }
    Ok(gap)
}

// ---- argument helpers ------------------------------------------------------

fn wave(a: &[Value], i: usize, sig: &str) -> Result<Wave> {
    match a.get(i) {
        Some(Value::W(w)) if w.len() == 0 => bail!("argument {} is an empty waveform", i + 1),
        Some(Value::W(w)) => Ok(w.clone()),
        Some(v) => bail!("argument {} must be a waveform, got {} — {sig}", i + 1, v.kind()),
        None => bail!("missing argument {} — {sig}", i + 1),
    }
}

fn num(a: &[Value], i: usize, default: Option<f64>, sig: &str) -> Result<f64> {
    match a.get(i) {
        Some(Value::S(c)) => Ok(c.re),
        Some(Value::W(w)) if w.len() == 1 => Ok(w.y.get(0).re),
        Some(v) => bail!("argument {} must be a number, got {} — {sig}", i + 1, v.kind()),
        None => default.ok_or_else(|| anyhow!("missing argument {} — {sig}", i + 1)),
    }
}

fn edge(a: &[Value], i: usize, sig: &str) -> Result<Edge> {
    match a.get(i) {
        None => Ok(Edge::Either),
        Some(Value::Str(s)) => Edge::parse(s).ok_or_else(|| anyhow!("edge must be 'rise', 'fall' or 'either'")),
        Some(v) => bail!("argument {} must be 'rise'|'fall'|'either', got {} — {sig}", i + 1, v.kind()),
    }
}

fn some(v: Option<f64>, what: &str) -> Result<Value> {
    v.map(Value::real).ok_or_else(|| anyhow!("{what} not found"))
}

fn is_complex(v: &Value) -> bool {
    match v {
        Value::S(c) => c.im != 0.0,
        Value::W(w) => w.y.is_complex(),
        _ => false,
    }
}

fn ac_only(w: &Wave) -> Result<()> {
    if !w.xname.eq_ignore_ascii_case("frequency") {
        bail!("needs an AC waveform over frequency, got one over {}", w.xname);
    }
    Ok(())
}

/// Margins need the phase, which only the complex AC data has.
fn complex_only(w: &Wave) -> Result<()> {
    if !w.y.is_complex() {
        bail!("needs the complex loop gain (e.g. v(out)), not mag(), db20() or phase() of it");
    }
    Ok(())
}

/// Gain functions take a magnitude (or complex) wave: values at or below zero mean dB or phase.
fn not_db(w: &Wave) -> Result<()> {
    if let Y::Re(y) = &w.y
        && y.iter().any(|v| *v <= 0.0)
    {
        bail!("needs the complex wave or its mag(); this one has values ≤ 0 (dB or phase?)");
    }
    Ok(())
}

/// Part of w with lo <= x <= hi, with interpolated end points so measurements
/// see the exact window.
fn clip_wave(w: &Wave, x1: f64, x2: f64) -> Result<Wave> {
    let (lo, hi) = (x1.min(x2), x1.max(x2));
    let n = w.len();
    if lo < w.x[0] || hi > w.x[n - 1] {
        let a = w.x[..n].partition_point(|&v| v < lo);
        let b = w.x[..n].partition_point(|&v| v <= hi);
        if a >= b {
            bail!("range outside the waveform");
        }
        return Ok(slice_wave(w, a, b));
    }
    let mut x = vec![lo];
    // Only the samples inside: eye() clips once per unit interval of a long wave.
    let (a, b) = (w.x[..n].partition_point(|&v| v <= lo), w.x[..n].partition_point(|&v| v < hi));
    x.extend_from_slice(&w.x[a..b.max(a)]);
    x.push(hi);
    let x: Arc<[f64]> = x.into();
    Ok(Wave { y: resample(w, &x), x, ..w.clone() })
}

/// Unwrapped loop-gain phase. An inverted loop gain (−T, starting near +180°)
/// would give a margin that looks plausible but is wrong, so it is refused.
fn loop_phase(w: &Wave, name: &str) -> Result<Vec<f64>> {
    let ph = unwrapped_phase(w);
    if ph[0] > 90.0 {
        bail!("loop gain starts at {:.0}° phase, so it looks inverted (−T); use {name}(-w) for the loop gain T", ph[0]);
    }
    Ok(ph)
}

/// Real samples (magnitude if complex), trimmed to the common length.
fn xy(w: &Wave) -> (Arc<[f64]>, Arc<[f64]>) {
    let n = w.len();
    let y = w.y.real_view();
    if w.x.len() == n && y.len() == n { (w.x.clone(), y) } else { (w.x[..n].into(), y[..n].into()) }
}

/// Apply a pointwise function to numbers and waves.
fn pointwise(v: &Value, re: fn(f64) -> f64, cx: fn(Complex64) -> Complex64, sig: &str) -> Result<Value> {
    Ok(match v {
        Value::S(c) if c.im == 0.0 => Value::real(re(c.re)),
        Value::S(c) => Value::S(cx(*c)),
        Value::W(w) => Value::W(Wave {
            y: match &w.y {
                Y::Re(y) => Y::Re(y.iter().map(|&v| re(v)).collect()),
                Y::Cx(y) => Y::Cx(y.iter().map(|&v| cx(v)).collect()),
            },
            ..w.clone()
        }),
        v => bail!("expects a number or waveform, got {} — {sig}", v.kind()),
    })
}

/// Apply a complex -> real projection.
fn project(v: &Value, f: fn(Complex64) -> f64, sig: &str) -> Result<Value> {
    Ok(match v {
        Value::S(c) => Value::real(f(*c)),
        Value::W(w) => Value::W(Wave { y: Y::Re((0..w.y.len()).map(|i| f(w.y.get(i))).collect()), ..w.clone() }),
        v => bail!("expects a number or waveform, got {} — {sig}", v.kind()),
    })
}

/// Apply a whole-wave real transform to re and im separately.
fn per_part(w: &Wave, f: impl Fn(&[f64], &[f64]) -> Vec<f64>) -> Wave {
    let n = w.len();
    let x = &w.x[..n];
    let y = match &w.y {
        Y::Re(y) => Y::Re(f(x, &y[..n]).into()),
        Y::Cx(y) => {
            let re: Vec<f64> = y[..n].iter().map(|c| c.re).collect();
            let im: Vec<f64> = y[..n].iter().map(|c| c.im).collect();
            Y::Cx(f(x, &re).into_iter().zip(f(x, &im)).map(|(a, b)| Complex64::new(a, b)).collect())
        }
    };
    Wave { x: x.into(), y, ..w.clone() }
}

fn db20(c: Complex64) -> f64 {
    20.0 * c.norm().log10()
}

fn slice_wave(w: &Wave, a: usize, b: usize) -> Wave {
    Wave {
        x: w.x[a..b].into(),
        y: match &w.y {
            Y::Re(y) => Y::Re(y[a..b].into()),
            Y::Cx(y) => Y::Cx(y[a..b].into()),
        },
        ..w.clone()
    }
}

/// Unwrapped phase (degrees), offset so the first point is within ±180.
fn unwrapped_phase(w: &Wave) -> Vec<f64> {
    let ph: Vec<f64> = (0..w.len()).map(|i| w.y.get(i).arg().to_degrees()).collect();
    meas::unwrap_deg(&ph)
}

fn ugf(w: &Wave) -> Option<f64> {
    let db: Vec<f64> = (0..w.len()).map(|i| db20(w.y.get(i))).collect();
    meas::cross(&w.x[..w.len()], &db, 0.0, 1, Edge::Fall)
}

/// Uniform resampling + window + FFT. Returns (frequencies, complex peak amplitudes).
fn spectrum(w: &Wave, window: &str) -> Result<(Vec<f64>, Vec<Complex64>)> {
    let (x, y) = xy(w);
    let n0 = x.len();
    if n0 < 4 {
        bail!("needs at least 4 points");
    }
    let n = n0.next_power_of_two().clamp(64, 1 << 20);
    let (t0, t1) = (x[0], x[n0 - 1]);
    let dt = (t1 - t0) / n as f64;
    let win: Vec<f64> = match window {
        "rect" | "rectangular" | "none" => vec![1.0; n],
        "hann" | "hanning" => (0..n).map(|k| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * k as f64 / n as f64).cos()).collect(),
        _ => bail!("window must be 'hann' or 'rect'"),
    };
    let cg: f64 = win.iter().sum::<f64>() / n as f64;
    let mut buf: Vec<Complex64> = (0..n).map(|k| Complex64::new(meas::value_at(&x, &y, t0 + k as f64 * dt) * win[k], 0.0)).collect();
    rustfft::FftPlanner::new().plan_fft_forward(n).process(&mut buf);
    let half = n / 2 + 1;
    let f: Vec<f64> = (0..half).map(|k| k as f64 / (n as f64 * dt)).collect();
    let amp: Vec<Complex64> = buf[..half].iter().enumerate().map(|(k, c)| c * (if k == 0 { 1.0 } else { 2.0 } / (n as f64 * cg))).collect();
    Ok((f, amp))
}

fn call1(name: &str, sig: &str, a: Vec<Value>) -> Result<Value> {
    let arg0 = || a.first().ok_or_else(|| anyhow!("missing argument — {sig}"));
    Ok(match name {
        "abs" | "mag" => project(arg0()?, |c| c.norm(), sig)?,
        "db20" => project(arg0()?, db20, sig)?,
        "db10" => project(arg0()?, |c| 10.0 * c.norm().log10(), sig)?,
        "phase" => project(arg0()?, |c| c.arg().to_degrees(), sig)?,
        "real" => project(arg0()?, |c| c.re, sig)?,
        "imag" => project(arg0()?, |c| c.im, sig)?,
        "conj" => pointwise(arg0()?, |v| v, |c| c.conj(), sig)?,
        "sqrt" => pointwise(arg0()?, f64::sqrt, |c| c.sqrt(), sig)?,
        "exp" => pointwise(arg0()?, f64::exp, |c| c.exp(), sig)?,
        "ln" => pointwise(arg0()?, f64::ln, |c| c.ln(), sig)?,
        "log10" => pointwise(arg0()?, f64::log10, |c| c.log10(), sig)?,
        "sin" => pointwise(arg0()?, f64::sin, |c| c.sin(), sig)?,
        "cos" => pointwise(arg0()?, f64::cos, |c| c.cos(), sig)?,
        "tan" => pointwise(arg0()?, f64::tan, |c| c.tan(), sig)?,
        "atan" => pointwise(arg0()?, f64::atan, |c| c.atan(), sig)?,
        "pow" => {
            let mut it = a.into_iter();
            let (x, y) = (it.next().ok_or_else(|| anyhow!("{sig}"))?, it.next().ok_or_else(|| anyhow!("{sig}"))?);
            super::eval::binop('^', x, y)?
        }
        "min" | "max" => {
            if a.len() != 2 {
                bail!("takes two arguments; for the extreme of one waveform use y{name}() — {sig}");
            }
            if a.iter().any(is_complex) {
                bail!("needs real values; take mag(), db20(), real() or phase() first");
            }
            // binop aligns waves and handles every number/wave combination; '<' and '>' are min and max.
            super::eval::binop(if name == "max" { '>' } else { '<' }, a[0].clone(), a[1].clone())?
        }
        "phaseunwrap" => {
            let w = wave(&a, 0, sig)?;
            Value::W(Wave::real(w.x[..w.len()].into(), unwrapped_phase(&w), &w))
        }
        "deriv" => Value::W(per_part(&wave(&a, 0, sig)?, meas::deriv)),
        "integ" => Value::W(per_part(&wave(&a, 0, sig)?, meas::integ)),
        "clip" => {
            let w = wave(&a, 0, sig)?;
            Value::W(clip_wave(&w, num(&a, 1, None, sig)?, num(&a, 2, None, sig)?)?)
        }
        "shift" => {
            let w = wave(&a, 0, sig)?;
            let dx = num(&a, 1, None, sig)?;
            Value::W(Wave { x: w.x.iter().map(|v| v + dx).collect(), ..w })
        }
        "sample" => {
            let w = wave(&a, 0, sig)?;
            let dx = num(&a, 1, None, sig)?;
            let (x0, x1) = (w.x[0], w.x[w.len() - 1]);
            if dx <= 0.0 || (x1 - x0) / dx > 1e7 {
                bail!("dx must be positive and give at most 1e7 points");
            }
            let n = ((x1 - x0) / dx).floor() as usize + 1;
            let x: Arc<[f64]> = (0..n).map(|k| x0 + k as f64 * dx).collect();
            Value::W(Wave { y: resample(&w, &x), x, ..w })
        }
        "xval" => {
            let w = wave(&a, 0, sig)?;
            Value::W(Wave::real(w.x.clone(), w.x.to_vec(), &w))
        }
        "fft" => {
            let w = wave(&a, 0, sig)?;
            let win = match a.get(1) {
                Some(Value::Str(s)) => s.to_ascii_lowercase(),
                None => "hann".into(),
                Some(v) => bail!("window must be 'hann' or 'rect', got {}", v.kind()),
            };
            let (f, amp) = spectrum(&w, &win)?;
            Value::W(Wave { x: f.into(), y: Y::Cx(amp.into()), log_x: false, xname: "frequency".into() })
        }
        "thd" | "snr" | "sinad" | "sfdr" | "enob" => {
            let w = wave(&a, 0, sig)?;
            let f0 = num(&a, 1, None, sig)?;
            let (p, k) = coherent(&w, f0)?;
            let nh = (num(&a, 2, Some(10.0), sig)?.max(1.0) as usize).min((p.len() - 1) / k);
            let harm: f64 = (2..=nh).map(|h| p[h * k]).sum();
            let sig_p = p[k];
            // Everything but DC and the fundamental is noise or distortion.
            let rest: f64 = p.iter().enumerate().filter(|&(i, _)| i != 0 && i != k).map(|(_, v)| v).sum();
            let db = |r: f64| 10.0 * r.log10();
            Value::real(match name {
                "thd" => 100.0 * (harm / sig_p).sqrt(),
                "snr" => db(sig_p / (rest - harm)),
                "sinad" => db(sig_p / rest),
                "enob" => (db(sig_p / rest) - 1.76) / 6.02,
                _ => {
                    let spur = p.iter().enumerate().filter(|&(i, _)| i != 0 && i != k).map(|(_, v)| *v).fold(0.0, f64::max);
                    db(sig_p / spur)
                }
            })
        }
        "eye" => {
            let w = wave(&a, 0, sig)?;
            let t = num(&a, 1, None, sig)?;
            let t0 = num(&a, 2, Some(w.x[0]), sig)?;
            let end = w.x[w.len() - 1];
            if !(t > 0.0) {
                bail!("T must be positive");
            }
            let n = ((end - t0) / t * (1.0 + 1e-9)).floor();
            if n < 1.0 {
                bail!("no whole unit interval T after t0");
            }
            if n > 5000.0 {
                bail!("{n} unit intervals; clip() the wave to at most 5000");
            }
            let mut m = vec![];
            for k in 0..n as usize {
                let s = t0 + k as f64 * t;
                let c = clip_wave(&w, s, s + t)?;
                // Its own x domain, so the eye gets its own axis (0..T) beside the transient.
                let x = c.x.iter().map(|v| v - s).collect();
                m.push((format!("UI {}", k + 1), Value::W(Wave { x, xname: EYE_X.into(), ..c })));
            }
            Value::F(m)
        }
        "eyeheight" | "eyewidth" | "jitter" => {
            let w = wave(&a, 0, sig)?;
            if w.y.is_complex() {
                bail!("needs a real (transient) waveform");
            }
            let t = num(&a, 1, None, sig)?;
            let t0 = num(&a, 2, Some(w.x[0]), sig)?;
            if !(t > 0.0) {
                bail!("T must be positive");
            }
            let (x, y) = xy(&w);
            if name == "eyeheight" {
                let m = mid(&y);
                let (mut hi, mut lo) = (f64::INFINITY, f64::NEG_INFINITY);
                let mut k = 0.0;
                loop {
                    let tc = t0 + (k + 0.5) * t;
                    if tc > x[x.len() - 1] {
                        break;
                    }
                    if tc >= x[0] {
                        let v = meas::value_at(&x, &y, tc);
                        if v > m { hi = hi.min(v) } else { lo = lo.max(v) }
                    }
                    k += 1.0;
                }
                if !hi.is_finite() || !lo.is_finite() {
                    bail!("needs both high and low bits at the middle of the unit interval");
                }
                Value::real(hi - lo)
            } else {
                let open = eye_opening(&crossing_phases(&x, &y, t, t0), t)?;
                Value::real(if name == "eyewidth" { open } else { t - open })
            }
        }
        "xy" => {
            let (wx, wy) = (wave(&a, 0, sig)?, wave(&a, 1, sig)?);
            let (_, yx, yy) = super::eval::align(&wx, &wy)?;
            let x: Arc<[f64]> = (0..yx.len()).map(|i| yx.get(i).re).collect();
            Value::W(Wave { x, y: yy, log_x: false, xname: "xy".into() })
        }
        "digital" => {
            let w = wave(&a, 0, sig)?;
            let (x, y) = xy(&w);
            let vth = num(&a, 1, Some(mid(&y)), sig)?;
            let mut ev = meas::crossings(&x, &y, vth, Edge::Either);
            Value::W(steps(x[0], x[x.len() - 1], &mut ev, |t| (meas::value_at(&x, &y, t) > vth) as u8 as f64, &w))
        }
        "bus" => {
            let vth = match a.last() {
                Some(Value::S(c)) => Some(c.re),
                _ => None,
            };
            let bits: Vec<Wave> = (0..a.len() - vth.is_some() as usize).map(|i| wave(&a, i, sig)).collect::<Result<_>>()?;
            if bits.is_empty() || bits.len() > 52 {
                bail!("needs 1 to 52 bit waveforms — {sig}");
            }
            let bits: Vec<(Arc<[f64]>, Arc<[f64]>, f64)> = bits
                .iter()
                .map(|b| {
                    let (x, y) = xy(b);
                    let th = vth.unwrap_or_else(|| mid(&y));
                    (x, y, th)
                })
                .collect();
            let x0 = bits.iter().map(|b| b.0[0]).fold(f64::NEG_INFINITY, f64::max);
            let x1 = bits.iter().map(|b| b.0[b.0.len() - 1]).fold(f64::INFINITY, f64::min);
            if x1 <= x0 {
                bail!("the bits do not overlap in x");
            }
            let mut ev: Vec<f64> = bits.iter().flat_map(|(x, y, th)| meas::crossings(x, y, *th, Edge::Either)).collect();
            let val = |t: f64| bits.iter().fold(0.0, |acc, (x, y, th)| 2.0 * acc + (meas::value_at(x, y, t) > *th) as u8 as f64);
            Value::W(steps(x0, x1, &mut ev, val, &wave(&a, 0, sig)?))
        }
        "inbounds" => {
            let w = wave(&a, 0, sig)?;
            let (lo, hi) = (a.get(1).cloned().ok_or_else(|| anyhow!("{sig}"))?, a.get(2).cloned().ok_or_else(|| anyhow!("{sig}"))?);
            let above = super::eval::binop('-', Value::W(w.clone()), lo)?;
            let below = super::eval::binop('-', hi, Value::W(w))?;
            let ok = |v: &Value| match v {
                Value::W(d) => d.y.real_view().iter().all(|v| *v >= 0.0 || v.is_nan()) && !d.y.is_complex(),
                Value::S(c) => c.re >= 0.0,
                _ => false,
            };
            Value::real((ok(&above) && ok(&below)) as u8 as f64)
        }
        "maxdev" => {
            let w = wave(&a, 0, sig)?;
            let r = a.get(1).cloned().ok_or_else(|| anyhow!("{sig}"))?;
            match super::eval::binop('-', Value::W(w), r)? {
                Value::W(d) => Value::real(d.y.real_view().iter().copied().filter(|v| v.is_finite()).map(f64::abs).fold(0.0, f64::max)),
                Value::S(c) => Value::real(c.norm()),
                v => bail!("got {}", v.kind()),
            }
        }
        "monotonic" => {
            let w = wave(&a, 0, sig)?;
            let (_, y) = xy(&w);
            let rising = match a.get(1) {
                None => y[y.len() - 1] >= y[0],
                Some(Value::Str(s)) if s.eq_ignore_ascii_case("rise") => true,
                Some(Value::Str(s)) if s.eq_ignore_ascii_case("fall") => false,
                Some(_) => bail!("direction must be 'rise' or 'fall'"),
            };
            let ok = y.windows(2).all(|p| if rising { p[1] >= p[0] } else { p[1] <= p[0] });
            Value::real(ok as u8 as f64)
        }
        "sweep" | "yield" => bail!("needs a family of numbers, one per run, e.g. {name}(ugf(v(out))) on a swept plot"),
        "histogram" => {
            let w = wave(&a, 0, sig)?;
            let v: Vec<f64> = w.y.real_view().iter().copied().filter(|v| v.is_finite()).collect();
            Value::W(histogram(&v, num(&a, 1, Some(0.0), sig)?))
        }
        "mean" => {
            let w = wave(&a, 0, sig)?;
            let (x, y) = xy(&w);
            Value::real(meas::avg(&x, &y))
        }
        "stddev" => {
            let w = wave(&a, 0, sig)?;
            let (x, y) = xy(&w);
            let (m, r) = (meas::avg(&x, &y), meas::rms(&x, &y));
            Value::real((r * r - m * m).max(0.0).sqrt())
        }
        "infile" => bail!("infile() is evaluated by the calculator itself"),
        _ => {
            // Scalar measurements on one waveform.
            let w = wave(&a, 0, sig)?;
            if w.y.is_complex() && !matches!(name, "value" | "bandwidth" | "unitygainfreq" | "phasemargin" | "gainmargin") {
                bail!("needs a real waveform, got a complex (AC) one; take mag(), db20(), real() or phase() first");
            }
            let (x, y) = xy(&w);
            let mm = meas::argminmax(&y).ok_or_else(|| anyhow!("empty waveform"))?;
            match name {
                "ymax" => Value::real(y[mm.1]),
                "ymin" => Value::real(y[mm.0]),
                "xmax" => Value::real(x[mm.1]),
                "xmin" => Value::real(x[mm.0]),
                "pp" => Value::real(y[mm.1] - y[mm.0]),
                "avg" => Value::real(meas::avg(&x, &y)),
                "rms" => Value::real(meas::rms(&x, &y)),
                "integral" => Value::real(meas::integral(&x, &y)),
                "value" => {
                    let x0 = num(&a, 1, None, sig)?;
                    let (lo, hi) = (x[0], x[x.len() - 1]);
                    let tol = 1e-9 * (hi - lo).abs();
                    if !(x0 >= lo - tol && x0 <= hi + tol) {
                        bail!(
                            "{} {} is outside the data ({} .. {})",
                            w.xname,
                            crate::fmt::eng(x0, ""),
                            crate::fmt::eng(lo, ""),
                            crate::fmt::eng(hi, "")
                        );
                    }
                    match &w.y {
                        // Magnitude and unwrapped phase, so value(v(out), f) agrees with
                        // value(mag(v(out)), f) and ngspice's FIND on vm().
                        Y::Cx(_) => {
                            let m = meas::value_at(&x, &y, x0);
                            let p = meas::value_at(&x, &unwrapped_phase(&w), x0);
                            Value::S(Complex64::from_polar(m, p.to_radians()))
                        }
                        Y::Re(_) => Value::real(meas::value_at(&x, &y, x0)),
                    }
                }
                "cross" => {
                    let lvl = num(&a, 1, None, sig)?;
                    let n = num(&a, 2, Some(1.0), sig)? as i64;
                    some(meas::cross(&x, &y, lvl, n, edge(&a, 3, sig)?), "crossing")?
                }
                "ncross" => {
                    let lvl = num(&a, 1, None, sig)?;
                    Value::real(meas::crossings(&x, &y, lvl, edge(&a, 2, sig)?).len() as f64)
                }
                "delay" => {
                    let b = wave(&a, 1, sig)?;
                    if b.y.is_complex() {
                        bail!("needs real waveforms; take mag() or db20() first");
                    }
                    let (bx, by) = xy(&b);
                    let la = num(&a, 2, Some(mid(&y)), sig)?;
                    let lb = num(&a, 3, Some(mid(&by)), sig)?;
                    let na = num(&a, 4, Some(1.0), sig)? as i64;
                    let nb = num(&a, 5, Some(1.0), sig)? as i64;
                    let ta = meas::cross(&x, &y, la, na, edge(&a, 6, sig)?).ok_or_else(|| anyhow!("trigger crossing not found"))?;
                    let tb = meas::cross(&bx, &by, lb, nb, edge(&a, 7, sig)?).ok_or_else(|| anyhow!("target crossing not found"))?;
                    Value::real(tb - ta)
                }
                "risetime" | "falltime" | "slewrate" => {
                    let lo = num(&a, 1, Some(10.0), sig)?;
                    let hi = num(&a, 2, Some(90.0), sig)?;
                    if !(0.0..100.0).contains(&lo) || !(lo < hi && hi <= 100.0) {
                        bail!("needs 0 <= lo% < hi% <= 100 (a fall time from 90% to 10% is still fallTime(w, 10, 90))");
                    }
                    let t = some(meas::edge_time(&x, &y, lo, hi, name != "falltime"), "edge")?;
                    if name == "slewrate" {
                        let Value::S(t) = t else { unreachable!() };
                        let (l, h) = meas::step_levels(&y);
                        Value::real((h - l) * (hi - lo) / 100.0 / t.re)
                    } else {
                        t
                    }
                }
                "overshoot" => Value::real(
                    meas::overshoot(&y).ok_or_else(|| anyhow!("no step from the first to the last value; clip() the wave to one edge"))?,
                ),
                "settlingtime" => {
                    let tol = num(&a, 1, Some(2.0), sig)?;
                    let t0 = num(&a, 2, Some(x[0]), sig)?;
                    Value::real(meas::settling_time(&x, &y, tol, t0).map_err(|e| anyhow!("{e}"))?)
                }
                "frequency" => some(meas::period(&x, &y).map(|p| 1.0 / p), "period")?,
                "period" => some(meas::period(&x, &y), "period")?,
                "dutycycle" => some(meas::duty_cycle(&x, &y), "period")?,
                "bandwidth" => {
                    ac_only(&w)?;
                    not_db(&w)?;
                    let drop = num(&a, 1, Some(10.0 * 2f64.log10()), sig)?;
                    let kind = match a.get(2) {
                        None => "low".to_string(),
                        Some(Value::Str(s)) => s.to_ascii_lowercase(),
                        Some(v) => bail!("type must be 'low', 'high' or 'band', got {} — {sig}", v.kind()),
                    };
                    let db: Vec<f64> = y.iter().map(|v| 20.0 * v.log10()).collect();
                    let n = db.len();
                    // The reference end must be flat (a pass band), else a band-pass
                    // would be measured from a point on its skirt.
                    let (xe, xo) = if kind == "high" { (x[n - 1], (0.5 * x[n - 1]).max(x[0])) } else { (x[0], (2.0 * x[0]).min(x[n - 1])) };
                    if kind != "band" && (meas::value_at(&x, &db, xo) - meas::value_at(&x, &db, xe)).abs() > 1.0 {
                        bail!(
                            "gain is not flat at the {} end of the sweep (band-pass? use 'band')",
                            if kind == "high" { "highest-frequency" } else { "lowest-frequency" }
                        );
                    }
                    match kind.as_str() {
                        "low" => some(meas::cross(&x, &db, db[0] - drop, 1, Edge::Fall), "")
                            .map_err(|_| anyhow!("never falls {drop:.4} dB below its lowest-frequency value (band-pass? use 'band')"))?,
                        "high" => some(meas::cross(&x, &db, db[n - 1] - drop, -1, Edge::Rise), "")
                            .map_err(|_| anyhow!("never rises from {drop:.4} dB below its highest-frequency value"))?,
                        "band" => {
                            let pk = mm.1;
                            let c = meas::crossings(&x, &db, db[pk] - drop, Edge::Either);
                            let lower = c.iter().rev().find(|&&f| f < x[pk]);
                            let upper = c.iter().find(|&&f| f > x[pk]);
                            match (lower, upper) {
                                (Some(l), Some(u)) => Value::real(u - l),
                                _ => bail!("does not fall {drop:.4} dB below its peak on both sides"),
                            }
                        }
                        _ => bail!("type must be 'low', 'high' or 'band'"),
                    }
                }
                "unitygainfreq" => {
                    ac_only(&w)?;
                    not_db(&w)?;
                    some(ugf(&w), "unity-gain crossing")?
                }
                "phasemargin" => {
                    ac_only(&w)?;
                    complex_only(&w)?;
                    let ph = loop_phase(&w, "phaseMargin")?;
                    let fu = ugf(&w).ok_or_else(|| anyhow!("no unity-gain crossing"))?;
                    let pm = 180.0 + meas::value_at(&x, &ph, fu);
                    Value::real(pm - 360.0 * ((pm - 180.0) / 360.0).ceil()) // into (-180°, 180°]
                }
                "gainmargin" => {
                    ac_only(&w)?;
                    complex_only(&w)?;
                    let ph = loop_phase(&w, "gainMargin")?;
                    let f180 = meas::cross(&x, &ph, -180.0, 1, Edge::Either).ok_or_else(|| anyhow!("phase never reaches -180°"))?;
                    // Interpolate in dB, like ngspice .meas on vdb().
                    let db: Vec<f64> = y.iter().map(|v| 20.0 * v.log10()).collect();
                    Value::real(-meas::value_at(&x, &db, f180))
                }
                _ => bail!("not implemented"),
            }
        }
    })
}
