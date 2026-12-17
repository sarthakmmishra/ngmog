//! Engineering-notation number formatting (1.5k, 2.2u).

/// 4 significant digits with an SI prefix, e.g. `eng(2.2e-6, "s") == "2.2us"`.
pub fn eng(v: f64, unit: &str) -> String {
    eng_digits(v, unit, 4)
}

pub fn eng_digits(v: f64, unit: &str, digits: usize) -> String {
    if v == 0.0 {
        return format!("0{unit}");
    }
    if !v.is_finite() {
        return format!("{v}{unit}");
    }
    const P: [(&str, i32); 13] = [
        ("a", -18), ("f", -15), ("p", -12), ("n", -9), ("u", -6), ("m", -3), ("", 0),
        ("k", 3), ("M", 6), ("G", 9), ("T", 12), ("P", 15), ("E", 18),
    ];
    let e = (v.abs().log10().floor() as i32).div_euclid(3) * 3;
    let Some(&(p, e)) = P.iter().find(|&&(_, pe)| pe == e) else {
        return format!("{v:.3e}{unit}");
    };
    let m = v / 10f64.powi(e);
    let int_digits = (m.abs().log10().floor() as i32 + 1).max(1) as usize;
    let dec = digits.saturating_sub(int_digits);
    let mut s = format!("{m:.dec$}");
    if s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    format!("{s}{p}{unit}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats() {
        assert_eq!(eng(2.2e-6, "s"), "2.2us");
        assert_eq!(eng(1500.0, "Hz"), "1.5kHz");
        assert_eq!(eng(-0.5, "V"), "-500mV");
        assert_eq!(eng(1.0, ""), "1");
        assert_eq!(eng(123456.0, ""), "123.5k");
    }
}
