//! Run ngspice in batch mode on a background thread and stream its output.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::SystemTime;

pub enum RunMsg {
    Line(String),
    /// Finished; raw files written (or rewritten) by this run.
    Done { ok: bool, raws: Vec<PathBuf> },
}

/// Netlists with a `.control` block decide their own output (`write`), and
/// ngspice ignores `-r` for them; plain decks get `-r <stem>.raw`.
pub fn command_for(netlist: &Path) -> std::io::Result<(Command, Option<PathBuf>)> {
    let text = std::fs::read_to_string(netlist)?;
    let has_control = text.lines().any(|l| l.trim_start().to_ascii_lowercase().starts_with(".control"));
    let dir = netlist.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_path_buf();
    let mut cmd = Command::new("ngspice");
    cmd.current_dir(&dir).arg("-b");
    let raw = if has_control {
        None
    } else {
        let raw = netlist.with_extension("raw");
        cmd.arg("-r").arg(raw.file_name().unwrap());
        Some(dir.join(raw.file_name().unwrap()))
    };
    cmd.arg(netlist.file_name().unwrap());
    Ok((cmd, raw))
}

pub fn start(netlist: PathBuf, repaint: impl Fn() + Send + Clone + 'static) -> Receiver<RunMsg> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let send = |tx: &Sender<RunMsg>, m: RunMsg| {
            let _ = tx.send(m);
            repaint();
        };
        let started = SystemTime::now();
        let (mut cmd, raw) = match command_for(&netlist) {
            Ok(c) => c,
            Err(e) => {
                send(&tx, RunMsg::Line(format!("cannot read {}: {e}", netlist.display())));
                send(&tx, RunMsg::Done { ok: false, raws: vec![] });
                return;
            }
        };
        send(&tx, RunMsg::Line(format!("$ {cmd:?}")));
        let child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                send(&tx, RunMsg::Line(format!("cannot start ngspice: {e}")));
                send(&tx, RunMsg::Done { ok: false, raws: vec![] });
                return;
            }
        };
        let err = child.stderr.take().unwrap();
        let (tx2, r2) = (tx.clone(), repaint.clone());
        let t = std::thread::spawn(move || {
            for l in BufReader::new(err).lines().map_while(Result::ok) {
                let _ = tx2.send(RunMsg::Line(l));
                r2();
            }
        });
        for l in BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
            send(&tx, RunMsg::Line(l));
        }
        let _ = t.join();
        let ok = child.wait().map(|s| s.success()).unwrap_or(false);
        let mut raws: Vec<PathBuf> = raw.into_iter().collect();
        if raws.is_empty() {
            let dir = netlist.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
            if let Ok(rd) = std::fs::read_dir(dir) {
                for e in rd.flatten() {
                    let p = e.path();
                    let fresh = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t >= started);
                    if fresh && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("raw")) {
                        raws.push(p);
                    }
                }
            }
            raws.sort();
        }
        send(&tx, RunMsg::Done { ok, raws });
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_rawfile_only_without_control() {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
        let (c, raw) = command_for(&d.join("rc_step.cir")).unwrap();
        assert_eq!(raw, Some(d.join("rc_step.raw")));
        assert_eq!(c.get_args().collect::<Vec<_>>(), ["-b", "-r", "rc_step.raw", "rc_step.cir"]);
        let (c, raw) = command_for(&d.join("multi.cir")).unwrap();
        assert_eq!(raw, None);
        assert_eq!(c.get_args().collect::<Vec<_>>(), ["-b", "multi.cir"]);
    }
}
