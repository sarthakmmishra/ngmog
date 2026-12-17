use ngmog::data::{Dataset, Y};
use std::path::Path;

fn load(name: &str) -> Dataset {
    Dataset::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)).unwrap()
}

#[test]
fn tran_binary() {
    let d = load("rc_step.raw");
    assert_eq!(d.plots.len(), 1);
    let p = &d.plots[0];
    assert_eq!(p.id, "tran1");
    assert_eq!(p.xname(), "time");
    assert!(!p.complex && !p.log_x);
    assert_eq!(p.members.len(), 1);
    assert_eq!(p.members[0].x.len(), 2036);
    assert!(p.var_index("V(OUT)").is_some());
}

#[test]
fn ac_binary_complex_log() {
    let d = load("rlc_ac.raw");
    let p = &d.plots[0];
    assert_eq!(p.id, "ac1");
    assert!(p.complex && p.log_x);
    assert_eq!(p.members[0].x.len(), 401);
    assert_eq!(p.members[0].x[0], 100.0);
    let w = p.wave(0, p.var_index("v(in)").unwrap());
    assert!((w.y.get(0).re - 1.0).abs() < 1e-12);
}

#[test]
fn multi_plot() {
    let d = load("multi.raw");
    let ids: Vec<_> = d.plots.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["op1", "ac1", "tran1"]);
    assert_eq!(d.plots[0].members[0].x.len(), 1);
}

#[test]
fn foreach_family() {
    let d = load("family.raw");
    assert_eq!(d.plots.len(), 1);
    let labels: Vec<_> = d.plots[0].members.iter().map(|m| m.label.as_str()).collect();
    assert_eq!(labels, ["run 1", "run 2", "run 3"]);
}

#[test]
fn nested_dc() {
    let d = load("dc_nested.raw");
    let p = &d.plots[0];
    assert_eq!(p.members.len(), 5);
    assert_eq!(p.members[0].x.len(), 61);
    assert_eq!(p.members[0].label, "v(g)=1");
    assert_eq!(p.members[4].label, "v(g)=3");
}

#[test]
fn ascii_matches_shape() {
    let d = load("ascii.raw");
    assert_eq!(d.plots.len(), 2);
    assert!(d.plots[0].complex && d.plots[0].log_x);
    assert_eq!(d.plots[0].members[0].x.len(), 51);
    let Y::Cx(v) = &d.plots[0].members[0].cols[2] else { panic!() };
    assert!((v[0].im - -6.283182826678431e-04).abs() < 1e-15);
    assert_eq!(d.plots[1].members[0].x.len(), 308);
}

#[test]
fn truncated_binary() {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/rc_step.raw");
    let b = std::fs::read(p).unwrap();
    let plots = ngmog::raw::parse(&b[..b.len() - 1000]).unwrap();
    assert!(plots[0].n_points() < 2036 && plots[0].n_points() > 2000);
}

#[test]
fn extra_points_beyond_header_count() {
    // ngspice with `.options interp` writes more points than "No. Points" claims.
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/rc_step.raw");
    let mut b = std::fs::read(p).unwrap();
    let extra: Vec<u8> = b[b.len() - 2 * 32..].to_vec(); // two more 4-var points
    b.extend(extra);
    let plots = ngmog::raw::parse(&b).unwrap();
    assert_eq!(plots.len(), 1);
    assert_eq!(plots[0].n_points(), 2038);
}

#[test]
fn hostile_headers_do_not_crash() {
    let ascii = |points: &str| {
        format!(
            "Title: t\nDate: d\nPlotname: Transient Analysis\nFlags: real\nNo. Variables: 2\nNo. Points: {points}\nVariables:\n\t0\ttime\ttime\n\t1\tv(out)\tvoltage\nValues:\n0\t0\n\t1\n"
        )
    };
    for n in ["1000000000000", "18446744073709551615"] {
        let p = ngmog::raw::parse(ascii(n).as_bytes()).unwrap();
        assert_eq!(p[0].n_points(), 1);
    }
    // A later plot whose header is still being written: keep the complete ones.
    let bytes = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/multi.raw")).unwrap();
    let cut = bytes.windows(9).rposition(|w| w == b"Plotname:").unwrap() + 20;
    let p = ngmog::raw::parse(&bytes[..cut]).unwrap();
    assert_eq!(p.len(), 2);
}

#[test]
fn descending_sweep_stored_ascending() {
    let d = load("desc_dc.raw");
    let x = &d.plots[0].members[0].x;
    assert_eq!((x[0], x[x.len() - 1]), (0.0, 5.0));
}

/// While ngspice runs, the last plot's header says "No. Points: 0" and the file grows.
fn running(name: &str, cut: usize) -> Vec<u8> {
    let b = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)).unwrap();
    let s = String::from_utf8_lossy(&b);
    let at = s.rfind("No. Points: ").unwrap() + "No. Points: ".len();
    let end = at + s[at..].find('\n').unwrap();
    let mut out = b[..at].to_vec();
    out.push(b'0');
    out.extend_from_slice(&b[end..b.len() - cut]);
    out
}

#[test]
fn running_binary_reads_what_is_there() {
    let plots = ngmog::raw::parse(&running("rc_step.raw", 13)).unwrap();
    assert_eq!(plots[0].n_points(), 2035); // the last point is cut: whole points only
}

#[test]
fn running_ascii_reads_what_is_there() {
    let last = |b: &[u8]| ngmog::raw::parse(b).unwrap().last().unwrap().n_points();
    let full = last(&running("ascii.raw", 0));
    assert_eq!(full, 308);
    // Cut in the middle of the last number: that point is left out, not misread or an error.
    assert_eq!(last(&running("ascii.raw", 5)), 307);
}
