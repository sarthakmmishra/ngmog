use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Result, bail};
use ngmog::data::Dataset;
use ngmog::expr::{Ctx, Value};

const USAGE: &str = "\
usage:
  ngmog [file.raw | netlist.cir ...]          open the viewer
  ngmog info <file.raw>                       list plots and vectors
  ngmog calc <file.raw> [-p plot] [--csv] <expr>...
                                              evaluate expressions (e.g. 'bandwidth(v(out))')";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("-h" | "--help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some("info") => info(&args[1..]),
        Some("calc") => calc(&args[1..]),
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
