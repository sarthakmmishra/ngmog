//! Physical unit of an expression's result (V, A, dB, °, %, s, Hz ...), for axis
//! labels and readouts. Inferred from the vector types in the raw file and the
//! functions applied; "" when unknown or mixed.

use std::collections::HashMap;

use super::funcs;
use super::parse::{Expr, parse};
use crate::data::PlotData;

pub fn unit_of(src: &str, p: &PlotData, defs: &HashMap<String, String>) -> String {
    match parse(src, &funcs::is_func) {
        Ok(e) => unit(&e, p, defs, 0),
        Err(_) => String::new(),
    }
}

/// Unit of a raw vector type.
pub fn kind_unit(kind: &str) -> &'static str {
    match kind {
        "voltage" => "V",
        "current" => "A",
        "time" => "s",
        "frequency" => "Hz",
        _ => "",
    }
}

fn unit(e: &Expr, p: &PlotData, defs: &HashMap<String, String>, depth: usize) -> String {
    if depth > super::eval::MAX_DEPTH {
        return String::new();
    }
    let u = |e: &Expr| unit(e, p, defs, depth + 1);
    let xu = kind_unit(&p.vars[0].kind);
    match e {
        Expr::Num(_) | Expr::Str(_) => String::new(),
        Expr::Neg(a) => u(a),
        Expr::Name(n) => name_unit(n, p, defs, depth),
        Expr::Bin(op, a, b) => {
            let (ua, ub) = (u(a), u(b));
            let num = |e: &Expr| matches!(e, Expr::Num(_));
            match op {
                '+' | '-' if ua == ub || num(b) => ua,
                '+' | '-' if num(a) => ub,
                '*' if num(a) => ub,
                '*' | '/' if num(b) => ua,
                '*' if (ua == "V" && ub == "A") || (ua == "A" && ub == "V") => "W".into(),
                '/' if ua == "V" && ub == "A" => "Ω".into(),
                _ => String::new(),
            }
        }
        Expr::Call(f, args) => {
            let a0 = args.first().map(u).unwrap_or_default();
            let per_x = |a: String| if a.is_empty() || xu.is_empty() { String::new() } else { format!("{a}/{xu}") };
            match funcs::canonical(f) {
                "db20" | "db10" | "gainmargin" => "dB".into(),
                "phase" | "phaseunwrap" | "phasemargin" => "°".into(),
                "overshoot" | "thd" | "dutycycle" => "%".into(),
                "frequency" | "unitygainfreq" | "bandwidth" => "Hz".into(),
                "risetime" | "falltime" | "settlingtime" | "period" | "delay" | "cross" | "xmax" | "xmin" | "xval" => xu.into(),
                "slewrate" | "deriv" => per_x(a0),
                "integ" | "integral" if !a0.is_empty() && !xu.is_empty() => format!("{a0}·{xu}"),
                "snr" | "sinad" | "sfdr" => "dB".into(),
                "yield" => "%".into(),
                "eyewidth" | "jitter" => xu.into(),
                "xy" | "infile" => args.get(1).map(u).unwrap_or_default(),
                "abs" | "mag" | "real" | "imag" | "conj" | "clip" | "shift" | "sample" | "value" | "ymax" | "ymin" | "pp"
                | "avg" | "rms" | "min" | "max" | "fft" | "eye" | "eyeheight" | "maxdev" | "sweep" | "mean" | "stddev" => a0,
                _ => String::new(),
            }
        }
    }
}

fn name_unit(name: &str, p: &PlotData, defs: &HashMap<String, String>, depth: usize) -> String {
    let bare = match name.find('(') {
        Some(i) => &name[name[..i].rfind(':').map_or(0, |c| c + 1)..],
        None => name.rsplit(':').next().unwrap_or(name),
    };
    // Only a bare name is a definition, as in eval: `tran1:x` is a vector of that plot.
    if bare.len() == name.len()
        && let Some(src) = defs.get(&bare.to_ascii_lowercase())
    {
        return parse(src, &funcs::is_func).map(|e| unit(&e, p, defs, depth + 1)).unwrap_or_default();
    }
    let idx = p.var_index(bare).or_else(|| p.var_index(&format!("v({bare})")));
    if let Some(i) = idx {
        return kind_unit(&p.vars[i].kind).into();
    }
    let l = bare.to_ascii_lowercase();
    if l.starts_with("v(") {
        "V".into()
    } else if l.starts_with("i(") || l.ends_with("#branch") {
        "A".into()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Dataset;

    #[test]
    fn units() {
        let d = Dataset::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/rc_step.raw")).unwrap();
        let defs = HashMap::from([("p".to_string(), "v(in) * i(v1)".to_string())]);
        let u = |s: &str| unit_of(s, &d.plots[0], &defs);
        assert_eq!(u("v(out)"), "V");
        assert_eq!(u("out"), "V");
        assert_eq!(u("i(v1)"), "A");
        assert_eq!(u("p"), "W");
        assert_eq!(u("deriv(v(out))"), "V/s");
        assert_eq!(u("db20(v(out))"), "dB");
        assert_eq!(u("riseTime(v(out))"), "s");
        assert_eq!(u("2 * avg(v(out)) - 1"), "V");
        assert_eq!(u("v(out) / v(in)"), "");
        assert_eq!(u("overshoot(v(out))"), "%");
    }
}
