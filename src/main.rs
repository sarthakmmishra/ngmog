use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Result, bail};
use ngmog::data::Dataset;
use ngmog::expr::{Ctx, Value};

const USAGE: &str = "\
usage:
  ngmog [file.raw | netlist.cir ...]          open the viewer
        [--listen[=PORT]]                     and take xschem commands on 127.0.0.1:2020
  ngmog info <file.raw>                       list plots and vectors
  ngmog calc <file.raw> [-p plot] [--csv] <expr>...
                                              evaluate expressions (e.g. 'bandwidth(v(out))')
  ngmog check <file.raw | session.ngmog.json> check the measures saved in the session
                                              (exit status 1 if any fails)";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("-h" | "--help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some("info") => info(&args[1..]),
        Some("calc") => calc(&args[1..]),
        Some("check") => check(&args[1..]),
        _ => ngmog_gui(args),
    };
    if let Err(e) = r {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn ngmog_gui(args: Vec<String>) -> Result<()> {
    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_inner_size([1400.0, 900.0]).with_title("ngmog"),
        ..Default::default()
    };
    eframe::run_native("ngmog", opts, Box::new(|cc| Ok(Box::new(ngmog::app::App::new(cc, args)))))
        .map_err(|e| anyhow::anyhow!("{e}"))
}

fn info(args: &[String]) -> Result<()> {
    let [path] = args else { bail!("{USAGE}") };
    let d = Dataset::load(&PathBuf::from(path))?;
    for p in &d.plots {
        println!(
            "{}: {} ({} member{}, {} points{}{})",
            p.id,
            p.plotname,
            p.members.len(),
            if p.members.len() == 1 { "" } else { "s" },
            p.n_points(),
            if p.complex { ", complex" } else { "" },
            if p.log_x { ", log x" } else { "" }
        );
        if p.members.len() > 1 {
            println!("  members: {}", p.members.iter().map(|m| m.label.as_str()).collect::<Vec<_>>().join(", "));
        }
        for v in &p.vars {
            println!("  {:<30} {}", v.name, v.kind);
        }
    }
    Ok(())
}

fn calc(args: &[String]) -> Result<()> {
    let mut it = args.iter();
    let (mut path, mut plot_id, mut csv, mut exprs) = (None, None, false, vec![]);
    while let Some(a) = it.next() {
        match a.as_str() {
            "-p" => plot_id = Some(it.next().map(String::as_str).unwrap_or("")),
            "--csv" => csv = true,
            p if path.is_none() => path = Some(p),
            e => exprs.push(e),
        }
    }
    let Some(path) = path else { bail!("{USAGE}") };
    let d = Dataset::load(&PathBuf::from(path))?;
    let plot = match plot_id {
        None => 0,
        Some(id) => d.plot(id).ok_or_else(|| {
            let ids: Vec<&str> = d.plots.iter().map(|p| p.id.as_str()).collect();
            anyhow::anyhow!("no plot '{id}'; this file has {}", ids.join(", "))
        })?,
    };
    if exprs.is_empty() {
        bail!("no expressions given\n{USAGE}");
    }
    let data = [d];
    let mut defs = HashMap::new();
    let mut failed = 0;
    // Each expression is reported on its own; `name = expr` defines a name for the ones after it.
    for src in exprs {
        let (name, e) = ngmog::expr::parse::split_def(src);
        let r = Ctx { data: &data, file: 0, plot, defs: &defs }.eval_str(e);
        let v = match r {
            Ok(v) => v,
            Err(err) => {
                let shown: String = src.chars().take(80).collect();
                eprintln!("{shown}{}: error: {err:#}", if shown.len() < src.len() { "..." } else { "" });
                failed += 1;
                continue;
            }
        };
        if let Some(n) = name {
            defs.insert(n.to_ascii_lowercase(), e.to_string());
        }
        let unit = ngmog::expr::units::unit_of(e, &data[0].plots[plot], &defs);
        if csv && v.is_wave() {
            for (label, w) in v.curves() {
                println!("# {src} {label}");
                for i in 0..w.len() {
                    let y = w.y.get(i);
                    if w.y.is_complex() {
                        println!("{:e},{:e},{:e}", w.x[i], y.re, y.im);
                    } else {
                        println!("{:e},{:e}", w.x[i], y.re);
                    }
                }
            }
        } else if let Value::F(_) = v {
            println!("{src} =\n{}", v.show(&unit));
        } else {
            println!("{src} = {}", v.show(&unit));
        }
    }
    if failed > 0 {
        bail!("{failed} expression{} failed", if failed == 1 { "" } else { "s" });
    }
    Ok(())
}

/// The parts of a viewer session that `check` needs.
#[derive(serde::Deserialize)]
struct Session {
    files: Vec<PathBuf>,
    #[serde(default)]
    defs: Vec<(String, String)>,
    #[serde(default)]
    measures: Vec<ngmog::measures::Measure>,
}

fn check(args: &[String]) -> Result<()> {
    let [path] = args else { bail!("{USAGE}") };
    let session = if path.ends_with(".ngmog.json") { PathBuf::from(path) } else { PathBuf::from(format!("{path}.ngmog.json")) };
    let text = std::fs::read_to_string(&session).map_err(|e| anyhow::anyhow!("{}: {e}", session.display()))?;
    let s: Session = serde_json::from_str(&text)?;
    if s.measures.is_empty() {
        bail!("{} has no measures (add them in the viewer's Measures tab)", session.display());
    }
    let dir = session.parent().map(PathBuf::from).unwrap_or_default();
    let data = s
        .files
        .iter()
        .map(|f| Dataset::load(&if f.is_relative() && !f.exists() { dir.join(f) } else { f.clone() }))
        .collect::<Result<Vec<_>>>()?;
    let defs: HashMap<String, String> = s.defs.into_iter().map(|(n, v)| (n.to_ascii_lowercase(), v)).collect();
    let mut failed = 0;
    for m in &s.measures {
        let o = ngmog::measures::check(&data, m.file, &defs, m);
        let word = match o.pass {
            Some(true) => "PASS",
            Some(false) => {
                failed += 1;
                "FAIL"
            }
            None => "    ",
        };
        let lim = format!("[{} .. {}]", if m.lo.is_empty() { "" } else { &m.lo }, if m.hi.is_empty() { "" } else { &m.hi });
        println!("{word}  {}  = {}  {}", m.expr, o.text, if o.pass.is_some() { lim } else { String::new() });
    }
    if failed > 0 {
        bail!("{failed} of {} measures failed", s.measures.len());
    }
    Ok(())
}
