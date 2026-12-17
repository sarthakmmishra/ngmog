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
