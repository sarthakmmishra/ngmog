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
    ("bandwidth", "bandwidth(w[, db=3.0103[, 'low'|'high'|'band']])", "'low' (default): f where |w| first falls db below its lowest-frequency value; 'high': last f below its highest-frequency value; 'band': width around the peak"),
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
        "average" | "mean" => "avg",
        "gainat" => "value",
        "ugf" => "unitygainfreq",
        "vm" => "mag",
        "vr" => "real",
        "vi" => "imag",
        n => n,
    }
}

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
    broadcast(args, &|a| call1(&name, sig, a))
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

fn ac_only(w: &Wave, name: &str) -> Result<()> {
    if !w.xname.eq_ignore_ascii_case("frequency") {
        bail!("{name}() needs an AC waveform over frequency, got one over {}", w.xname);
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
    x.extend(w.x[..n].iter().copied().filter(|&v| v > lo && v < hi));
    x.push(hi);
    let x: Arc<[f64]> = x.into();
    Ok(Wave { y: resample(w, &x), x, ..w.clone() })
}

/// Unwrapped loop-gain phase. An inverted loop gain (−T, starting near +180°)
/// would give a margin that looks plausible but is wrong, so it is refused.
fn loop_phase(w: &Wave, name: &str) -> Result<Vec<f64>> {
    let ph = unwrapped_phase(w);
    if ph[0] > 90.0 {
        bail!(
            "loop gain starts at {:.0}° phase, so it looks inverted (−T); use {name}(-w) for the loop gain T",
            ph[0]
        );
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
        Value::W(w) => Value::W(Wave {
            y: Y::Re((0..w.y.len()).map(|i| f(w.y.get(i))).collect()),
            ..w.clone()
        }),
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
    let mut buf: Vec<Complex64> = (0..n)
        .map(|k| Complex64::new(meas::value_at(&x, &y, t0 + k as f64 * dt) * win[k], 0.0))
        .collect();
    rustfft::FftPlanner::new().plan_fft_forward(n).process(&mut buf);
    let half = n / 2 + 1;
    let f: Vec<f64> = (0..half).map(|k| k as f64 / (n as f64 * dt)).collect();
    let amp: Vec<Complex64> = buf[..half]
        .iter()
        .enumerate()
        .map(|(k, c)| c * (if k == 0 { 1.0 } else { 2.0 } / (n as f64 * cg)))
        .collect();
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
            let pick_max = name == "max";
            // min/max(a,b) = (a+b ∓ |a-b|)/2, which works for every number/wave combination.
            let sum = super::eval::binop('+', a[0].clone(), a[1].clone())?;
            let diff = super::eval::binop('-', a[0].clone(), a[1].clone())?;
            let ad = project(&diff, |c| c.re.abs(), sig)?;
            let s = super::eval::binop(if pick_max { '+' } else { '-' }, project(&sum, |c| c.re, sig)?, ad)?;
            super::eval::binop('*', s, Value::real(0.5))?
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
        "thd" => {
            let w = wave(&a, 0, sig)?;
            if w.y.is_complex() {
                bail!("needs a real (transient) waveform");
            }
            let f0 = num(&a, 1, None, sig)?;
            let nh = num(&a, 2, Some(10.0), sig)?;
            let (t0, t1) = (w.x[0], w.x[w.len() - 1]);
            let k = ((t1 - t0) * f0 * (1.0 + 1e-9)).floor();
            if !(f0 > 0.0) || k < 1.0 {
                bail!("needs at least one whole period of f0");
            }
            // Coherent record: the last k whole periods with a rectangular window,
            // so harmonic h lands exactly on bin h*k and nothing leaks.
            let w = clip_wave(&w, t1 - k / f0, t1)?;
            let (_, amp) = spectrum(&w, "rect")?;
            let k = k as usize;
            let bin = |h: usize| amp.get(h * k).map_or(0.0, |c| c.norm());
            let a1 = bin(1);
            if a1 == 0.0 {
                bail!("no signal at f0");
            }
            let nh = (nh.max(1.0) as usize).min(amp.len() / k);
            let h: f64 = (2..=nh).map(|h| bin(h).powi(2)).sum();
            Value::real(100.0 * h.sqrt() / a1)
        }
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
                    let mid = |y: &[f64]| {
                        let (lo, hi) = meas::argminmax(y).unwrap_or((0, 0));
                        0.5 * (y[lo] + y[hi])
                    };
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
                    ac_only(&w, name)?;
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
                    ac_only(&w, name)?;
                    some(ugf(&w), "unity-gain crossing")?
                }
                "phasemargin" => {
                    ac_only(&w, name)?;
                    let ph = loop_phase(&w, "phaseMargin")?;
                    let fu = ugf(&w).ok_or_else(|| anyhow!("no unity-gain crossing"))?;
                    let pm = 180.0 + meas::value_at(&x, &ph, fu);
                    Value::real(pm - 360.0 * ((pm + 180.0) / 360.0).floor())
                }
                "gainmargin" => {
                    ac_only(&w, name)?;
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
