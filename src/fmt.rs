//! Engineering-notation number formatting (1.5k, 2.2u). Mega is written `Meg`,
//! because SPICE (and the calculator) read `M` as milli: every printed number
//! must parse back to the same value.

/// 4 significant digits with an SI prefix, e.g. `eng(2.2e-6, "s") == "2.2us"`.
pub fn eng(v: f64, unit: &str) -> String {
    eng_digits(v, unit, 4)
}

/// Units read as plain numbers: "-3.01dB", "62.6%", "-162°", never "62.6m%".
fn plain(unit: &str) -> bool {
    matches!(unit, "dB" | "°" | "%")
}

pub fn eng_digits(v: f64, unit: &str, digits: usize) -> String {
    if v == 0.0 {
        return format!("0{unit}");
    }
    if !v.is_finite() {
        return format!("{v}{unit}");
    }
    if plain(unit) && v.abs() >= 1e-4 && v.abs() < 1e7 {
        let int_digits = v.abs().log10().floor() as i32 + 1;
        let dec = (digits as i32 - int_digits).max(0) as usize;
        return format!("{}{unit}", trim(format!("{v:.dec$}")));
    }
    // No P/E: SPICE reads P as pico. Beyond tera, plain exponent notation.
    const P: [(&str, i32); 11] = [
        ("a", -18), ("f", -15), ("p", -12), ("n", -9), ("u", -6), ("m", -3), ("", 0),
        ("k", 3), ("Meg", 6), ("G", 9), ("T", 12),
    ];
    let e = (v.abs().log10().floor() as i32).div_euclid(3) * 3;
    let Some(&(p, e)) = P.iter().find(|&&(_, pe)| pe == e) else {
        return format!("{v:.3e}{unit}");
    };
    let m = v / 10f64.powi(e);
    let int_digits = (m.abs().log10().floor() as i32 + 1).max(1) as usize;
    let dec = digits.saturating_sub(int_digits);
    format!("{}{p}{unit}", trim(format!("{m:.dec$}")))
}

fn trim(s: String) -> String {
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

/// Axis tick label: the number only (the unit is printed once per axis).
pub fn tick(v: f64, unit: &str) -> String {
    if plain(unit) { eng_digits(v, "%", 4).trim_end_matches('%').to_string() } else { eng(v, "") }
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
        assert_eq!(eng(2.5e6, "Hz"), "2.5MegHz");
        assert_eq!(eng(62.62, "%"), "62.62%");
        assert_eq!(eng(0.0025, "%"), "0.0025%");
        assert_eq!(eng(-3.0103, "dB"), "-3.01dB");
        assert_eq!(tick(0.5, "dB"), "0.5");
    }

    #[test]
    fn round_trips_through_the_parser() {
        use crate::expr::parse::{Expr, parse};
        for v in [1.2454e6, 3.3e-3, 4.7e-12, 9.99e9, 1.0, 12.5e3, 2e15, 3e-20] {
            let Ok(Expr::Num(p)) = parse(&eng_digits(v, "", 6), &|_| false) else { panic!("{v}") };
            assert!((p - v).abs() <= 1e-5 * v.abs(), "{v} -> {} -> {p}", eng_digits(v, "", 6));
        }
    }
}
