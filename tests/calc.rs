//! Calculator results cross-checked against ngspice `.meas` (see tests/data/*.log).
use std::collections::HashMap;
use std::path::Path;

use ngmog::data::Dataset;
use ngmog::expr::{Ctx, Value};

fn eval(file: &str, plot: usize, src: &str) -> Value {
    let d = Dataset::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(file)).unwrap();
    let data = [d];
    let defs = HashMap::from([("gain".to_string(), "v(out)/v(in)".to_string())]);
    Ctx { data: &data, file: 0, plot, defs: &defs }.eval_str(src).unwrap_or_else(|e| panic!("{src}: {e:#}"))
}

fn num(file: &str, src: &str) -> f64 {
    match eval(file, 0, src) {
        Value::S(c) => c.re,
        v => panic!("{src}: expected number, got {v}"),
    }
}

fn close(got: f64, want: f64, rel: f64) {
    assert!((got - want).abs() <= rel * want.abs(), "got {got}, want {want}");
}

#[test]
fn transient_meas() {
    let f = "rc_step.raw";
    close(num(f, "cross(v(out),0.9,1,'rise') - cross(v(out),0.1,1,'rise')"), 2.19720e-06, 1e-5);
    close(num(f, "avg(v(out))"), 5.00074e-01, 1e-5);
    close(num(f, "rms(v(out))"), 6.34028e-01, 1e-5);
    close(num(f, "ymax(v(out))"), 9.93342e-01, 1e-5);
    close(num(f, "xmax(v(out))"), 1.60100e-05, 1e-5);
    close(num(f, "delay(v(in), v(out), 0.5, 0.5)"), 6.93152e-07, 1e-5);
    close(num(f, "cross(v(out), 0.5, 1, 'fall')"), 6.70141e-06, 1e-5);
    close(num(f, "frequency(v(in))"), 1e5, 1e-6);
    // integ of a derivative returns the signal (minus its start value)
    close(num(f, "value(integ(deriv(v(out))), 16u)"), num(f, "value(v(out), 16u)"), 1e-3);
}

#[test]
fn ac_meas() {
    let f = "rlc_ac.raw";
    close(num(f, "ymax(db20(v(out)))"), -8.27879e-01, 1e-5);
    close(num(f, "cross(phase(v(out)), 0, 1)"), 5.03312e+03, 1e-5);
    close(num(f, "cross(vdb(out), -3.9, 1, 'rise')"), 1.32746e+03, 1e-5);
    close(num(f, "ymax(db(gain))"), -8.27879e-01, 1e-5);
    let g = "opamp_ac.raw";
    close(num(g, "unityGainFreq(v(out))"), 3.08199e+06, 1e-5);
    close(num(g, "value(cph(v(out)), ugf(v(out)))"), (-2.88893f64).to_degrees(), 1e-5);
    close(num(g, "phaseMargin(v(out))"), 180.0 + (-2.88893f64).to_degrees(), 1e-4);
}

#[test]
fn families_broadcast() {
    let Value::F(v) = eval("family.raw", 0, "ymax(v(out)) * 2") else { panic!() };
    assert_eq!(v.len(), 3);
    let Value::F(v) = eval("dc_nested.raw", 0, "ymin(i(vd))") else { panic!() };
    assert_eq!(v[0].0, "v(g)=1");
}

#[test]
fn fft_of_sine() {
    // ascii.raw tran: 1 MHz, 1 V sine over 3 us into an RC; v(in) is the pure source.
    let v = eval("ascii.raw", 1, "value(mag(fft(v(in))), 1meg)");
    let Value::S(c) = v else { panic!() };
    close(c.re, 1.0, 0.03);
    let Value::S(t) = eval("ascii.raw", 1, "thd(v(in), 1meg)") else { panic!() };
    assert!(t.re < 1.0, "thd of a pure sine: {}", t.re);
}

#[test]
fn mixed_grids_and_qualifiers() {
    // ac1 and tran1 of multi.raw: qualified names reach other plots.
    let Value::S(c) = eval("multi.raw", 2, "ymax(v(out)) + 0*value(ac1:vdb(out), 1k)") else { panic!() };
    close(c.re, 1.0, 1e-2);
    let Value::W(w) = eval("rc_step.raw", 0, "v(out) - shift(v(out), 1u)") else { panic!() };
    assert!(w.len() > 2000);
}

fn err(file: &str, plot: usize, src: &str) -> String {
    let d = Dataset::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(file)).unwrap();
    let data = [d];
    let defs = HashMap::new();
    let r = Ctx { data: &data, file: 0, plot, defs: &defs }.eval_str(src);
    match r {
        Ok(v) => panic!("{src}: expected an error, got {v}"),
        Err(e) => format!("{e:#}"),
    }
}

#[test]
fn descending_sweep() {
    // .dc V1 5 0 -0.5 into a 1:2 divider; ngspice FIND AT gives 1.25 and 0.6.
    let f = "desc_dc.raw";
    close(num(f, "value(v(out), 2.5)"), 1.25, 1e-9);
    close(num(f, "value(v(out), 1.2)"), 0.6, 1e-9);
    close(num(f, "avg(clip(v(out), 1, 3))"), 1.0, 1e-9);
}

#[test]
fn edges_and_settling_with_overshoot() {
    // Ringing RLC step, 73% overshoot: ngspice TRIG 0.1 / TARG 0.9 = 110.422 ns.
    let f = "ring_step.raw";
    close(num(f, "riseTime(v(out))"), 1.10422e-07, 1e-3);
    close(num(f, "overshoot(v(out))"), 72.925, 1e-3);
    // Settling is measured from the step at 1 us, inside the 20 us window.
    let ts = num(f, "settlingTime(v(out), 2, 1u)");
    assert!(ts > 1e-6 && ts < 15e-6, "{ts}");
    assert!(err(f, 0, "fallTime(v(out), 90, 10)").contains("lo% < hi%"));
}

#[test]
fn bandwidth_types() {
    // Peaking low-pass: corner where the gain falls 3.0103 dB below DC (ngspice: 7.68232 kHz).
    close(num("peak_lp.raw", "bandwidth(v(out))"), 7.68232e+03, 1e-3);
    // Band-pass: the default 'low' refuses rather than measuring the wrong thing.
    assert!(err("rlc_ac.raw", 0, "bandwidth(v(out))").contains("'band'"));
    assert!(num("rlc_ac.raw", "bandwidth(v(out), 3, 'band')") > 0.0);
    assert!(err("rc_step.raw", 0, "bandwidth(v(out))").contains("AC waveform"));
}

#[test]
fn thd_non_integer_periods() {
    // 10.3 periods of a distorted sine; ngspice .four gives 4.96805 %.
    close(num("thd.raw", "thd(v(out), 1k)"), 4.96805, 1e-3);
}

#[test]
fn refuses_silent_wrong_answers() {
    // Outside the data, instead of the last sample.
    assert!(err("rc_step.raw", 0, "value(v(out), 5)").contains("outside"));
    // Inverted loop gain would give a nonsense margin.
    assert!(err("opamp_ac.raw", 0, "phaseMargin(-v(out))").contains("inverted"));
    assert!(err("opamp_ac.raw", 0, "gainMargin(-v(out))").contains("inverted"));
    // Real-only measures on complex AC data.
    assert!(err("rlc_ac.raw", 0, "avg(v(out))").contains("complex"));
    assert!(err("rlc_ac.raw", 0, "max(v(out), 0)").contains("real"));
    // Time and frequency waves are not interpolated together.
    assert!(err("multi.raw", 2, "v(out) + ac1:vdb(out)").contains("cannot combine"));
}

#[test]
fn complex_value_matches_magnitude() {
    let f = "opamp_ac.raw";
    let Value::S(c) = eval(f, 0, "value(v(out), 123456)") else { panic!() };
    close(c.norm(), num(f, "value(mag(v(out)), 123456)"), 1e-12);
}

#[test]
fn family_member_failure_is_nan() {
    // dc_nested: v(g)=1 barely conducts; a level only the higher-Vg curves reach
    // fails for some members without losing the others.
    let Value::F(v) = eval("dc_nested.raw", 0, "cross(-i(vd), 200u)") else { panic!() };
    let vals: Vec<f64> = v.iter().map(|(_, x)| if let Value::S(c) = x { c.re } else { panic!() }).collect();
    assert!(vals.iter().any(|v| v.is_nan()) && vals.iter().any(|v| v.is_finite()), "{vals:?}");
}

#[test]
fn definitions_are_memoized() {
    // Each level uses the previous one twice: 2^25 evaluations without a memo.
    let d = Dataset::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/rc_step.raw")).unwrap();
    let data = [d];
    let mut defs = HashMap::from([("d0".to_string(), "v(out)".to_string())]);
    for k in 1..=25 {
        defs.insert(format!("d{k}"), format!("(d{} + d{})/2", k - 1, k - 1));
    }
    let t = std::time::Instant::now();
    Ctx { data: &data, file: 0, plot: 0, defs: &defs }.eval_str("ymax(d25)").unwrap();
    assert!(t.elapsed().as_secs_f64() < 2.0);
}

#[test]
fn adc_spectrum_metrics() {
    // thd.cir: fundamental 1.0375, 2nd 0.05, 3rd 0.0125 (see the deck).
    let f = "thd.raw";
    let thd = 0.05f64.hypot(0.0125) / 1.0375;
    close(num(f, "sinad(v(out), 1k)"), -20.0 * thd.log10(), 1e-3);
    close(num(f, "enob(v(out), 1k)"), (-20.0 * thd.log10() - 1.76) / 6.02, 1e-3);
    close(num(f, "sfdr(v(out), 1k)"), 20.0 * (1.0375f64 / 0.05).log10(), 1e-3);
    assert!(num(f, "snr(v(in), 1k)") > 90.0, "a clean sine has no noise floor to speak of");
}

#[test]
fn eye_and_jitter() {
    let f = "rc_step.raw";
    let Value::F(ui) = eval(f, 0, "eye(v(out), 10u)") else { panic!() };
    assert_eq!(ui.len(), 2);
    // v(in) is a clean 100 kHz square: every edge sits at the same phase of a 5 us clock.
    close(num(f, "eyeWidth(v(in), 5u) + jitter(v(in), 5u)"), 5e-6, 1e-9);
    assert!(num(f, "jitter(v(in), 5u)") < 20e-9);
    close(num(f, "eyeHeight(v(in), 5u, 1u)"), 1.0, 1e-6);
}

#[test]
fn digital_bus_and_checks() {
    let f = "rc_step.raw";
    assert_eq!(num(f, "value(digital(v(in)), 3u)"), 1.0);
    assert_eq!(num(f, "value(bus(v(in), v(in)), 3u)"), 3.0);
    assert_eq!(num(f, "value(bus(v(in), v(in)), 8u)"), 0.0);
    assert_eq!(num(f, "monotonic(v(out))"), 0.0);
    assert_eq!(num(f, "monotonic(clip(v(out), 1.1u, 5.9u))"), 1.0);
    assert_eq!(num(f, "inBounds(v(out), 0, 1)"), 1.0);
    assert_eq!(num(f, "inBounds(v(out), 0, 0.5)"), 0.0);
    assert_eq!(num(f, "inBounds(v(out), v(out) - 1m, v(out) + 1m)"), 1.0);
    assert_eq!(num(f, "maxDev(v(out), v(out))"), 0.0);
    let Value::W(w) = eval(f, 0, "xy(v(in), v(out))") else { panic!() };
    assert!(w.x.iter().all(|v| (-1e-9..=1.0 + 1e-9).contains(v)), "x of xy() is v(in)");
}

#[test]
fn statistics_across_runs() {
    let f = "family.raw";
    let Value::F(r) = eval(f, 0, "ymax(v(out))") else { panic!() };
    let v: Vec<f64> = r.iter().map(|(_, v)| if let Value::S(c) = v { c.re } else { panic!() }).collect();
    let mean = v.iter().sum::<f64>() / 3.0;
    close(num(f, "mean(ymax(v(out)))"), mean, 1e-12);
    let sd = (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / 2.0).sqrt();
    close(num(f, "stddev(ymax(v(out)))"), sd, 1e-12);
    close(num(f, "yield(ymax(v(out)), 0.95, 2)"), 200.0 / 3.0, 1e-12);
    // A DC sweep family is plotted against its swept source.
    let Value::W(w) = eval("dc_nested.raw", 0, "sweep(ymin(i(vd)))") else { panic!() };
    assert_eq!((w.xname.as_str(), w.x.len()), ("v(g)", 5));
    let Value::W(h) = eval(f, 0, "histogram(ymax(v(out)), 2)") else { panic!() };
    assert_eq!(h.y.real_view().iter().fold(0.0f64, |a, &b| a.max(b)), 2.0);
}

#[test]
fn infile_compares_two_runs() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let data = [Dataset::load(&dir.join("rc_step.raw")).unwrap(), Dataset::load(&dir.join("family.raw")).unwrap()];
    let defs = HashMap::new();
    let ctx = Ctx { data: &data, file: 0, plot: 0, defs: &defs };
    let Value::S(c) = ctx.eval_str("ymax(abs(v(out) - infile('rc_step.raw', v(out))))").unwrap() else { panic!() };
    assert_eq!(c.re, 0.0);
    assert!(ctx.eval_str("infile(3, v(out))").is_err());
}

#[test]
fn min_max_exact_and_suffix_chars() {
    assert_eq!(num("rc_step.raw", "min(1, 1e-17)"), 1e-17);
    assert_eq!(num("rc_step.raw", "max(1e308, 1e308)"), 1e308);
    assert_eq!(num("rc_step.raw", "1µ*2"), 2e-6); // µ is one character, not two bytes
    close(num("rc_step.raw", "3µ-1"), -0.999997, 1e-12);
}

#[test]
fn margins_refuse_magnitude_or_db() {
    let d = Dataset::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/opamp_ac.raw")).unwrap();
    let data = [d];
    let defs = HashMap::new();
    let ctx = Ctx { data: &data, file: 0, plot: 0, defs: &defs };
    for e in ["phaseMargin(mag(v(out)))", "gainMargin(db20(v(out)))", "unityGainFreq(db20(v(out)))", "bandwidth(db20(v(out)))"] {
        assert!(ctx.eval_str(e).is_err(), "{e} should be refused");
    }
    close(num("opamp_ac.raw", "phaseMargin(v(out))"), 14.4764, 1e-4);
}

#[test]
fn deep_definitions_are_refused_not_overflowed() {
    let d = Dataset::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/rc_step.raw")).unwrap();
    let data = [d];
    // Each definition is a 100-term sum of the previous: 3000 nodes deep in all.
    let mut defs = HashMap::from([("e0".to_string(), "v(out)".to_string())]);
    for k in 1..=30 {
        defs.insert(format!("e{k}"), vec![format!("e{}", k - 1); 100].join("+"));
    }
    defs.insert("loop".into(), "loop + 1".into());
    let ctx = Ctx { data: &data, file: 0, plot: 0, defs: &defs };
    for src in ["ymax(e30)", "loop"] {
        let e = ctx.eval_str(src).unwrap_err().to_string();
        assert!(e.contains("nests too deeply"), "{src}: {e}");
    }
    ctx.eval_str("ymax(e2)").unwrap();
}

#[test]
fn deepest_allowed_fits_a_test_thread() {
    let d = Dataset::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/rc_step.raw")).unwrap();
    let data = [d];
    let defs = HashMap::new();
    let ctx = Ctx { data: &data, file: 0, plot: 0, defs: &defs };
    // Right at the cap, on a 2 MB test-thread stack (the GUI thread has 8 MB).
    let src = format!("ymax({})", vec!["v(out)"; 395].join("+"));
    ctx.eval_str(&src).unwrap();
    let src = format!("ymax({})", vec!["v(out)"; 420].join("+"));
    assert!(ctx.eval_str(&src).unwrap_err().to_string().contains("nests too deeply"));
}
