//! Measurements on exact samples. SPICE timesteps are non-uniform, so every
//! average/integral is trapezoidal in x (time-weighted), like `.meas`.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    Rise,
    Fall,
    Either,
}

impl Edge {
    pub fn parse(s: &str) -> Option<Edge> {
        match s.to_ascii_lowercase().as_str() {
            "rise" | "rising" | "r" => Some(Edge::Rise),
            "fall" | "falling" | "f" => Some(Edge::Fall),
            "either" | "cross" | "any" | "e" => Some(Edge::Either),
            _ => None,
        }
    }
}

/// Index of the last sample with x <= x0 (clamped).
pub fn lower_index(x: &[f64], x0: f64) -> usize {
    x.partition_point(|&v| v <= x0).saturating_sub(1)
}

/// Linear interpolation of y at x0; clamps outside the range.
pub fn value_at(x: &[f64], y: &[f64], x0: f64) -> f64 {
    let n = x.len().min(y.len());
    if n == 0 {
        return f64::NAN;
    }
    if x0 <= x[0] {
        return y[0];
    }
    if x0 >= x[n - 1] {
        return y[n - 1];
    }
    let i = lower_index(&x[..n], x0);
    let (x1, x2) = (x[i], x[i + 1]);
    if x2 == x1 {
        return y[i + 1];
    }
    y[i] + (y[i + 1] - y[i]) * (x0 - x1) / (x2 - x1)
}

/// Every x where y crosses `level` in the given direction, interpolated.
pub fn crossings(x: &[f64], y: &[f64], level: f64, edge: Edge) -> Vec<f64> {
    let n = x.len().min(y.len());
    let mut out = Vec::new();
    for i in 1..n {
        let (a, b) = (y[i - 1] - level, y[i] - level);
        let rise = a < 0.0 && b >= 0.0;
        let fall = a > 0.0 && b <= 0.0;
        let hit = match edge {
            Edge::Rise => rise,
            Edge::Fall => fall,
            Edge::Either => rise || fall,
        };
        if hit {
            out.push(x[i - 1] + (x[i] - x[i - 1]) * a / (a - b));
        }
    }
    out
}

/// n-th crossing (1-based); negative n counts from the end (-1 = last).
pub fn cross(x: &[f64], y: &[f64], level: f64, n: i64, edge: Edge) -> Option<f64> {
    let c = crossings(x, y, level, edge);
    let idx = if n > 0 { n as usize - 1 } else { c.len().checked_sub((-n) as usize)? };
    c.get(idx).copied()
}

/// Trapezoidal running integral.
pub fn integ(x: &[f64], y: &[f64]) -> Vec<f64> {
    let n = x.len().min(y.len());
    let mut out = Vec::with_capacity(n);
    let mut acc = 0.0;
    for i in 0..n {
        if i > 0 {
            acc += 0.5 * (y[i] + y[i - 1]) * (x[i] - x[i - 1]);
        }
        out.push(acc);
    }
    out
}

pub fn integral(x: &[f64], y: &[f64]) -> f64 {
    integ(x, y).last().copied().unwrap_or(0.0)
}

/// Derivative on a non-uniform grid: 3-point (second-order) interior, one-sided ends.
pub fn deriv(x: &[f64], y: &[f64]) -> Vec<f64> {
    let n = x.len().min(y.len());
    if n < 2 {
        return vec![0.0; n];
    }
    let mut d = vec![0.0; n];
    // One-sided at the ends, skipping repeated x (ngspice repeats t=0 and breakpoints).
    let one_sided = |i: usize, j: usize| if x[j] != x[i] { (y[j] - y[i]) / (x[j] - x[i]) } else { 0.0 };
    d[0] = one_sided(0, (1..n).find(|&j| x[j] != x[0]).unwrap_or(1));
    d[n - 1] = one_sided((0..n - 1).rev().find(|&j| x[j] != x[n - 1]).unwrap_or(n - 2), n - 1);
    for i in 1..n - 1 {
        let (h1, h2) = (x[i] - x[i - 1], x[i + 1] - x[i]);
        if h1 <= 0.0 || h2 <= 0.0 {
            d[i] = if h2 > 0.0 {
                (y[i + 1] - y[i]) / h2
            } else if h1 > 0.0 {
                (y[i] - y[i - 1]) / h1
            } else {
                0.0
            };
            continue;
        }
        d[i] = (h1 * h1 * y[i + 1] - h2 * h2 * y[i - 1] + (h2 * h2 - h1 * h1) * y[i]) / (h1 * h2 * (h1 + h2));
    }
    d
}

pub fn avg(x: &[f64], y: &[f64]) -> f64 {
    let n = x.len().min(y.len());
    if n == 0 {
        return f64::NAN;
    }
    let span = x[n - 1] - x[0];
    if span == 0.0 { y.iter().take(n).sum::<f64>() / n as f64 } else { integral(x, y) / span }
}

pub fn rms(x: &[f64], y: &[f64]) -> f64 {
    let sq: Vec<f64> = y.iter().map(|v| v * v).collect();
    avg(x, &sq).sqrt()
}

/// (index of min, index of max)
pub fn argminmax(y: &[f64]) -> Option<(usize, usize)> {
    let first = y.iter().position(|v| !v.is_nan())?;
    let (mut lo, mut hi) = (first, first);
    for (i, &v) in y.iter().enumerate().skip(first) {
        if v < y[lo] {
            lo = i;
        }
        if v > y[hi] {
            hi = i;
        }
    }
    Some((lo, hi))
}

/// Low and high levels of a periodic signal: its extremes.
fn levels(y: &[f64]) -> (f64, f64) {
    let (lo, hi) = argminmax(y).unwrap_or((0, 0));
    (y[lo], y[hi])
}

/// Low and high levels of an edge: the initial and final values when the wave
/// steps between them (so overshoot and ringing don't move the 10/90% points),
/// else the extremes (periodic signal that starts and ends at the same level).
pub fn step_levels(y: &[f64]) -> (f64, f64) {
    let (lo, hi) = levels(y);
    let (a, b) = (y[0], y[y.len() - 1]);
    if (b - a).abs() > 0.3 * (hi - lo) { (a.min(b), a.max(b)) } else { (lo, hi) }
}

/// First rise (or fall) time between lo% and hi% of the swing (`step_levels`).
pub fn edge_time(x: &[f64], y: &[f64], lo_pct: f64, hi_pct: f64, rising: bool) -> Option<f64> {
    if y.is_empty() {
        return None;
    }
    let (lo, hi) = step_levels(y);
    let l1 = lo + (hi - lo) * lo_pct / 100.0;
    let l2 = lo + (hi - lo) * hi_pct / 100.0;
    let (first, second, e) = if rising { (l1, l2, Edge::Rise) } else { (l2, l1, Edge::Fall) };
    let t1 = cross(x, y, first, 1, e)?;
    let t2 = crossings(x, y, second, e).into_iter().find(|&t| t >= t1)?;
    Some(t2 - t1)
}

/// Mean period from rising crossings of the mid level.
pub fn period(x: &[f64], y: &[f64]) -> Option<f64> {
    let (lo, hi) = levels(y);
    let c = crossings(x, y, 0.5 * (lo + hi), Edge::Rise);
    (c.len() >= 2).then(|| (c[c.len() - 1] - c[0]) / (c.len() - 1) as f64)
}

/// Percent of time above the mid level, over whole periods.
pub fn duty_cycle(x: &[f64], y: &[f64]) -> Option<f64> {
    let (lo, hi) = levels(y);
    let mid = 0.5 * (lo + hi);
    let r = crossings(x, y, mid, Edge::Rise);
    if r.len() < 2 {
        return None;
    }
    let (t0, t1) = (r[0], r[r.len() - 1]);
    let f = crossings(x, y, mid, Edge::Fall);
    let mut high = 0.0;
    for &a in &r[..r.len() - 1] {
        if let Some(&b) = f.iter().find(|&&b| b > a) {
            high += b.min(t1) - a;
        }
    }
    Some(100.0 * high / (t1 - t0))
}

/// Overshoot in percent of the step from the first to the last value.
pub fn overshoot(y: &[f64]) -> Option<f64> {
    let (&y0, &y1) = (y.first()?, y.last()?);
    let step = y1 - y0;
    let (lo, hi) = levels(y);
    // A pulse train starts and ends near the same level: no step to overshoot.
    if step == 0.0 || step.abs() <= 0.3 * (hi - lo) {
        return None;
    }
    let peak = if step > 0.0 { hi - y1 } else { y1 - lo };
    Some(100.0 * peak.max(0.0) / step.abs())
}

/// Time from `t0` until y stays within tol% of the step (from y(t0) to the
/// final value) around the final value. The final value is the last sample, so
/// a wave still moving in the last 5% of the window counts as not settled.
pub fn settling_time(x: &[f64], y: &[f64], tol_pct: f64, t0: f64) -> Result<f64, &'static str> {
    let n = x.len().min(y.len());
    if n < 2 {
        return Err("needs at least 2 points");
    }
    let (x, y) = (&x[..n], &y[..n]);
    let start = x.partition_point(|&v| v < t0);
    if start >= n - 1 {
        return Err("start time is past the end of the waveform");
    }
    let (y0, y1) = (value_at(x, y, t0), y[n - 1]);
    let (lo, hi) = levels(&y[start..]);
    if (y1 - y0).abs() <= 0.01 * (hi - lo) || hi == lo {
        return Err("no step: the start and final values are equal (clip() to one edge)");
    }
    let band = (y1 - y0).abs() * tol_pct / 100.0;
    let t = match y[start..].iter().rposition(|&v| (v - y1).abs() > band).map(|i| i + start) {
        None => x[start],
        Some(i) => {
            // Interpolate where it re-enters the band.
            let target = if y[i] > y1 { y1 + band } else { y1 - band };
            let (a, b) = (y[i] - target, y[i + 1] - target);
            if a == b { x[i + 1] } else { x[i] + (x[i + 1] - x[i]) * a / (a - b) }
        }
    };
    if t > x[n - 1] - 0.05 * (x[n - 1] - t0) {
        return Err("does not settle before the end of the simulation");
    }
    Ok(t - t0)
}

/// Unwrapped phase in degrees, continuous across the whole sweep.
pub fn unwrap_deg(ph_deg: &[f64]) -> Vec<f64> {
    let mut out = Vec::with_capacity(ph_deg.len());
    let mut off = 0.0f64;
    for (i, &p) in ph_deg.iter().enumerate() {
        if i > 0 {
            let d: f64 = p + off - out[i - 1];
            off -= 360.0 * (d / 360.0).round();
        }
        out.push(p + off);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basics() {
        let x = [0.0, 1.0, 2.0, 4.0];
        let y = [0.0, 1.0, 0.0, 2.0];
        assert_eq!(value_at(&x, &y, 0.5), 0.5);
        assert_eq!(value_at(&x, &y, 3.0), 1.0);
        assert_eq!(crossings(&x, &y, 0.5, Edge::Either), vec![0.5, 1.5, 2.5]);
        assert_eq!(cross(&x, &y, 0.5, -1, Edge::Rise), Some(2.5));
        assert_eq!(integral(&x, &y), 0.5 + 0.5 + 2.0);
        assert_eq!(avg(&x, &y), 3.0 / 4.0);
    }

    #[test]
    fn deriv_exact_for_quadratic() {
        let x = [0.0, 0.1, 0.3, 0.6, 1.0];
        let y: Vec<f64> = x.iter().map(|v| v * v).collect();
        let d = deriv(&x, &y);
        for i in 1..4 {
            assert!((d[i] - 2.0 * x[i]).abs() < 1e-12, "{i}: {}", d[i]);
        }
    }

    #[test]
    fn repeated_x() {
        let x = [0.0, 0.0, 0.0, 1.0, 2.0];
        let y = [0.0, 0.0, 0.0, 1.0, 2.0];
        assert!(deriv(&x, &y).iter().all(|v| v.is_finite()));
        assert_eq!(argminmax(&[f64::NAN, 1.0, -1.0]), Some((2, 1)));
    }

    #[test]
    fn edges_use_final_value() {
        // Step 0 -> 1 with 50% overshoot: 10..90% of the step, not of 0..1.5.
        let x = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let y = [0.0, 0.0, 1.0, 1.5, 1.0, 1.0, 1.0];
        assert!((edge_time(&x, &y, 10.0, 90.0, true).unwrap() - 0.8).abs() < 1e-12);
        assert!((settling_time(&x, &y, 2.0, 0.0).unwrap() - 3.96).abs() < 1e-12);
        assert!((settling_time(&x, &y, 2.0, 1.0).unwrap() - 2.96).abs() < 1e-12);
        // Still moving at the end, and a pulse with no net step.
        assert!(settling_time(&x[..4], &y[..4], 2.0, 0.0).is_err());
        assert!(settling_time(&x, &[0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0], 2.0, 0.0).is_err());
    }

    #[test]
    fn unwrap() {
        assert_eq!(unwrap_deg(&[170.0, -170.0, -10.0]), vec![170.0, 190.0, 350.0]);
    }
}
