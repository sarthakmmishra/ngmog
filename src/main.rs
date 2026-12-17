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
    let Some(path) = it.next() else { bail!("{USAGE}") };
    let d = Dataset::load(&PathBuf::from(path))?;
    let (mut plot, mut csv, mut exprs) = (0, false, vec![]);
    while let Some(a) = it.next() {
        match a.as_str() {
            "-p" => {
                let id = it.next().map(String::as_str).unwrap_or("");
                plot = d.plot(id).ok_or_else(|| anyhow::anyhow!("no plot '{id}'"))?;
            }
            "--csv" => csv = true,
            e => exprs.push(e),
        }
    }
    let data = [d];
    let defs = HashMap::new();
    let ctx = Ctx { data: &data, file: 0, plot, defs: &defs };
    for e in exprs {
        let v = ctx.eval_str(e)?;
        if csv && v.is_wave() {
            for (label, w) in v.curves() {
                println!("# {e} {label}");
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
            println!("{e} =\n{v}");
        } else {
            println!("{e} = {v}");
        }
    }
    Ok(())
}
