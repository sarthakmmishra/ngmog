//! ngspice / Berkeley SPICE raw-file reader: binary and ASCII, real and
//! complex, and every plot in the file (ngspice appends one header + data
//! block per `write` when `appendwrite` is set).

use anyhow::{Context, Result, bail};
use num_complex::Complex64;

#[derive(Debug, Clone)]
pub struct RawVar {
    pub name: String,
    /// `voltage`, `current`, `time`, `frequency`, ...
    pub kind: String,
}

#[derive(Debug, Clone)]
pub enum Column {
    Real(Vec<f64>),
    Complex(Vec<Complex64>),
}

impl Column {
    pub fn len(&self) -> usize {
        match self {
            Column::Real(v) => v.len(),
            Column::Complex(v) => v.len(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RawPlot {
    pub title: String,
    pub date: String,
    pub plotname: String,
    pub vars: Vec<RawVar>,
    /// One column per variable, same order as `vars`. Column 0 is the sweep.
    pub cols: Vec<Column>,
    /// ngspice marks a log sweep with `grid=2` (loglog) or `grid=3` (xlog).
    pub log_x: bool,
}

impl RawPlot {
    pub fn n_points(&self) -> usize {
        self.cols.first().map_or(0, Column::len)
    }
}

pub fn read_file(path: &std::path::Path) -> Result<Vec<RawPlot>> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    parse(&bytes).with_context(|| format!("parsing {}", path.display()))
}

/// Parse every plot in a raw file. A data block cut short (simulation still
/// writing) yields the whole points that are present, and a header cut short
/// after complete plots is ignored.
pub fn parse(bytes: &[u8]) -> Result<Vec<RawPlot>> {
    let mut plots = Vec::new();
    let mut pos = 0;
    let mut title = String::new();
    let mut date = String::new();
    while pos < bytes.len() {
        // Skip blank lines between blocks.
        while pos < bytes.len() && (bytes[pos] == b'\n' || bytes[pos] == b'\r') {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let (plot, next) = match parse_one(bytes, pos, &mut title, &mut date) {
            // The next header is still being written.
            Err(_) if !plots.is_empty() && !has_data_marker(&bytes[pos..]) => break,
            r => r?,
        };
        let done = plot.1;
        plots.push(plot.0);
        pos = next;
        if done {
            break;
        }
    }
    if plots.is_empty() {
        bail!("no plots in file");
    }
    Ok(plots)
}

fn has_data_marker(b: &[u8]) -> bool {
    b.split(|&c| c == b'\n').any(|l| l.starts_with(b"Binary:") || l.starts_with(b"Values:"))
}

fn looks_like_header(b: &[u8]) -> bool {
    let b = &b[b.iter().position(|&c| c != b'\n' && c != b'\r').unwrap_or(b.len())..];
    ["Title:", "Date:", "Plotname:", "Command:", "Flags:"].iter().any(|h| b.starts_with(h.as_bytes()))
}

fn line_at(bytes: &[u8], pos: usize) -> (&str, usize) {
    let end = bytes[pos..].iter().position(|&b| b == b'\n').map_or(bytes.len(), |i| pos + i);
    let line = std::str::from_utf8(&bytes[pos..end]).unwrap_or("");
    (line.trim_end_matches('\r'), (end + 1).min(bytes.len()))
}

/// Returns the plot, whether the data ran out (truncated file), and the offset after it.
fn parse_one(bytes: &[u8], mut pos: usize, title: &mut String, date: &mut String) -> Result<((RawPlot, bool), usize)> {
    let mut plotname = String::new();
    let mut complex = false;
    let mut n_vars = 0usize;
    let mut n_points = 0usize;
    let mut vars: Vec<RawVar> = Vec::new();
    let mut log_x = false;
    let mut in_vars = false;
    let binary;
    loop {
        if pos >= bytes.len() {
            bail!("header without 'Binary:' or 'Values:'");
        }
        let (line, next) = line_at(bytes, pos);
        pos = next;
        let (key, val) = match line.split_once(':') {
            Some((k, v)) if !line.starts_with('\t') && !line.starts_with(' ') => (k.trim(), v.trim()),
            _ => ("", line),
        };
        match key.to_ascii_lowercase().as_str() {
            "title" => *title = val.to_string(),
            "date" => *date = val.to_string(),
            "plotname" => plotname = val.to_string(),
            "flags" => complex = val.to_ascii_lowercase().contains("complex"),
            "no. variables" => n_vars = val.parse().context("No. Variables")?,
            "no. points" => n_points = val.parse().context("No. Points")?,
            "variables" => in_vars = true,
            "binary" => {
                binary = true;
                break;
            }
            "values" => {
                binary = false;
                break;
            }
            "" if in_vars => {
                // "\t<idx>\t<name>\t<type>[ grid=3]..."
                let mut f = val.split_whitespace();
                let _idx = f.next();
                let (Some(name), Some(kind)) = (f.next(), f.next()) else {
                    bail!("bad variable line: {val:?}");
                };
                if vars.is_empty() && f.any(|p| p == "grid=2" || p == "grid=3") {
                    log_x = true;
                }
                vars.push(RawVar { name: name.to_string(), kind: kind.to_string() });
            }
            _ => in_vars = false, // Command:, Option:, dimensions:, ...
        }
    }
    if vars.len() != n_vars || n_vars == 0 {
        bail!("plot '{plotname}': {} variables listed, header says {n_vars}", vars.len());
    }
    let mut truncated = false;
    // ngspice writes "No. Points: 0" while the run is going and fixes it at the end:
    // then the count is unknown and the data runs to the next plot or the end of file.
    let running = n_points == 0;
    let cols;
    if binary {
        let stride = n_vars * if complex { 16 } else { 8 };
        let mut avail = (bytes.len() - pos) / stride;
        if running {
            // Stop at another plot's header, should one follow.
            let next = bytes[pos..].windows(7).position(|w| w == b"Title: ").unwrap_or(bytes.len() - pos);
            avail = avail.min(next / stride);
        }
        if avail < n_points || running {
            truncated = true;
        }
        let mut np = if running { avail } else { n_points.min(avail) };
        // ngspice can write more points than "No. Points" says (seen with
        // `.options interp`): whole trailing points that are not another plot's
        // header belong to this plot.
        let rest = &bytes[pos + np * stride..];
        if !truncated && !rest.is_empty() && rest.len().is_multiple_of(stride) && !looks_like_header(rest) {
            np = avail;
        }
        let f = |i: usize| f64::from_le_bytes(bytes[pos + i * 8..pos + i * 8 + 8].try_into().unwrap());
        cols = (0..n_vars)
            .map(|v| {
                if complex {
                    Column::Complex(
                        (0..np)
                            .map(|p| {
                                let i = (p * n_vars + v) * 2;
                                Complex64::new(f(i), f(i + 1))
                            })
                            .collect(),
                    )
                } else {
                    Column::Real((0..np).map(|p| f(p * n_vars + v)).collect())
                }
            })
            .collect();
        pos += np * stride;
    } else {
        // "<idx>\t<v0>\n\t<v1>\n..." ; complex values are "re,im".
        // "No. Points" is untrusted: never reserve more than the bytes left could hold.
        let cap = if running { 0 } else { n_points.min((bytes.len() - pos) / (2 * n_vars)) };
        let mut re: Vec<Vec<f64>> = vec![Vec::with_capacity(cap); n_vars];
        let mut im: Vec<Vec<f64>> = if complex { vec![Vec::with_capacity(cap); n_vars] } else { vec![] };
        let mut tokens_read = 0usize;
        let total = if running { usize::MAX } else { n_points.saturating_mul(n_vars) };
        while tokens_read < total && pos < bytes.len() {
            let (line, next) = line_at(bytes, pos);
            // A last line without its newline is still being written: "3.4" of "3.4567e-09".
            if next == bytes.len() && !bytes.ends_with(b"\n") {
                break;
            }
            let t = line.trim();
            if t.is_empty() {
                pos = next;
                continue;
            }
            // A new header means the file ended this block early.
            if !line.starts_with(|c: char| c.is_whitespace() || c.is_ascii_digit()) {
                break;
            }
            pos = next;
            let mut f = t.split_whitespace();
            if tokens_read.is_multiple_of(n_vars) && line.starts_with(|c: char| c == ' ' || c.is_ascii_digit()) {
                f.next(); // point index
            }
            for tok in f {
                let v = tokens_read % n_vars;
                if complex {
                    let (a, b) = tok.split_once(',').unwrap_or((tok, "0"));
                    re[v].push(a.parse().with_context(|| format!("bad number {a:?}"))?);
                    im[v].push(b.parse().with_context(|| format!("bad number {b:?}"))?);
                } else {
                    re[v].push(tok.parse().with_context(|| format!("bad number {tok:?}"))?);
                }
                tokens_read += 1;
            }
        }
        let np = tokens_read / n_vars;
        truncated = running || np < n_points;
        cols = (0..n_vars)
            .map(|v| {
                re[v].truncate(np);
                if complex {
                    Column::Complex(re[v].iter().zip(&im[v]).map(|(&a, &b)| Complex64::new(a, b)).collect())
                } else {
                    Column::Real(std::mem::take(&mut re[v]))
                }
            })
            .collect();
    }
    let plot = RawPlot { title: title.clone(), date: date.clone(), plotname, vars, cols, log_x };
    Ok(((plot, truncated), pos))
}
