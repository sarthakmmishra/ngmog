//! Measurements with pass/fail limits. They are saved in the session and checked
//! again after every reload or run, in the viewer and by `ngmog check`.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::data::Dataset;
use crate::expr::parse::parse_number;
use crate::expr::{Ctx, Value, units};
use crate::fmt::eng;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Measure {
    /// A calculator expression giving a number (or one number per run).
    pub expr: String,
    /// Index into the session's files.
    #[serde(default)]
    pub file: usize,
    pub plot: String,
    /// Limits as typed (SPICE suffixes allowed); empty means no limit.
    #[serde(default)]
    pub lo: String,
    #[serde(default)]
    pub hi: String,
}

pub struct Outcome {
    pub text: String,
    /// None when the measure has no limits.
    pub pass: Option<bool>,
}

fn limit(s: &str) -> Result<Option<f64>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    parse_number(s).map(Some).ok_or_else(|| format!("bad limit '{s}'"))
}

/// Evaluate `m` in `data[file]`. On a sweep every run must be within the limits; NaN fails.
pub fn check(data: &[Dataset], file: usize, defs: &HashMap<String, String>, m: &Measure) -> Outcome {
    let fail = |text: String| Outcome { text, pass: Some(false) };
    let (lo, hi) = match (limit(&m.lo), limit(&m.hi)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return fail(e),
    };
    let Some(d) = data.get(file) else { return fail("file not open".into()) };
    let Some(plot) = d.plot(&m.plot) else { return fail(format!("{} has no plot {}", d.file_name(), m.plot)) };
    let v = match (Ctx { data, file, plot, defs }).eval_str(&m.expr) {
        Ok(v) => v,
        Err(e) => return fail(format!("{e:#}")),
    };
    let nums: Vec<f64> = match &v {
        Value::S(c) => vec![c.re],
        // An operating point is a one-sample wave: it reads as a number everywhere else too.
        Value::W(w) if w.len() == 1 => vec![w.y.get(0).re],
        Value::F(ms) if ms.iter().all(|(_, v)| matches!(v, Value::S(_))) => {
            ms.iter().map(|(_, v)| if let Value::S(c) = v { c.re } else { f64::NAN }).collect()
        }
        v => return fail(format!("gives a {}, not a number", v.kind())),
    };
    let u = units::unit_of(&m.expr, &d.plots[plot], defs);
    let text = match nums[..] {
        [] => return fail("no runs".into()),
        [x] => eng(x, &u),
        _ => {
            let (a, b) = nums.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |a, &v| (a.0.min(v), a.1.max(v)));
            format!("{} .. {} ({} runs)", eng(a, &u), eng(b, &u), nums.len())
        }
    };
    let pass = (lo.is_some() || hi.is_some())
        .then(|| nums.iter().all(|&x| x.is_finite() && lo.is_none_or(|l| x >= l) && hi.is_none_or(|h| x <= h)));
    Outcome { text, pass }
}
