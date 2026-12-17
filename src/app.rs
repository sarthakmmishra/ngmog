//! The viewer: signal browser, stacked strips, markers, calculator, ngspice runner.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Key, PointerButton, Pos2, Rect, RichText, Sense, Stroke, TextEdit,
    TextStyle, Ui, pos2, vec2,
};
use notify::Watcher;
use serde::{Deserialize, Serialize};

use crate::data::Dataset;
use crate::expr::parse::{Expr, parse, parse_number, split_def};
use crate::expr::{Ctx, Value, funcs, units};
use crate::fmt::eng;
use crate::meas;
use crate::measures::{self, Measure, Outcome};
use crate::plot::{self, Curve, PALETTE, XView, YView};
use egui_phosphor::regular as icon;
use crate::run::{self, RunMsg};

const BG: Color32 = Color32::from_rgb(16, 18, 22);
const GRID: Color32 = Color32::from_gray(44);
const AXIS_TEXT: Color32 = Color32::from_gray(165);
const MARKER: Color32 = Color32::from_rgb(235, 235, 235);
const SEL_STRIP: Color32 = Color32::from_rgb(70, 110, 170);

#[derive(Clone, Serialize, Deserialize)]
pub struct Trace {
    pub id: u64,
    pub expr: String,
    /// Index into the open files (the session's `files` list when saved).
    #[serde(default)]
    pub file: usize,
    pub plot: String,
    pub color: usize,
    #[serde(skip)]
    pub curves: Vec<Curve>,
    #[serde(skip)]
    pub error: Option<String>,
    #[serde(skip)]
    pub xname: String,
    /// Unit of the values (V, A, dB, ° ...), "" when unknown.
    #[serde(skip)]
    pub unit: String,
    /// Family members (runs) not drawn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<usize>,
    #[serde(skip)]
    pub style: Style,
    /// The curves before the last reload, drawn faintly for comparison.
    #[serde(skip)]
    pub ghost: Vec<Curve>,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Style {
    #[default]
    Line,
    /// eye(): every unit interval in one translucent colour.
    Eye,
    /// digital() / bus(): a lane in a logic strip.
    Digital,
    Bus,
}

fn style_of(expr: &str) -> Style {
    match parse(expr, &funcs::is_func) {
        Ok(Expr::Call(f, _)) => match funcs::canonical(&f) {
            "eye" => Style::Eye,
            "digital" => Style::Digital,
            "bus" => Style::Bus,
            _ => Style::Line,
        },
        _ => Style::Line,
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Strip {
    pub traces: Vec<Trace>,
    #[serde(skip)]
    pub y_manual: Option<(f64, f64)>,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum MKind {
    /// Vertical: reads every trace in every strip at x.
    V {
        x: f64,
        #[serde(default)]
        dom: String,
    },
    /// Horizontal in one strip: reads every crossing of y.
    H { strip: usize, y: f64 },
    /// Point on one curve of one trace.
    P { trace: u64, member: usize, x: f64 },
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Marker {
    pub id: u64,
    pub name: String,
    pub kind: MKind,
    /// Own colour; None follows the theme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
}

/// One viewer tab: its own strips, markers and zoom.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Page {
    name: String,
    strips: Vec<Strip>,
    #[serde(default)]
    cur_strip: usize,
    markers: Vec<Marker>,
    #[serde(default)]
    xv: HashMap<String, XView>,
    /// Marker difference shown: (from, to) marker ids.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delta: Option<(u64, u64)>,
}

/// One undo step of the active tab: its strips, markers and marker difference.
type Snap = (Vec<Strip>, Vec<Marker>, Option<(u64, u64)>);

#[derive(Serialize, Deserialize, Default)]
struct Session {
    files: Vec<PathBuf>,
    #[serde(default)]
    pages: Vec<Page>,
    #[serde(default)]
    page: usize,
    defs: Vec<(String, String)>,
    netlist: String,
    next_id: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    measures: Vec<Measure>,
    // Sessions written before tabs existed: one page, trace files kept apart.
    #[serde(default, skip_serializing)]
    trace_files: Vec<Vec<usize>>,
    #[serde(default, skip_serializing)]
    strips: Vec<Strip>,
    #[serde(default, skip_serializing)]
    markers: Vec<Marker>,
    #[serde(default, skip_serializing)]
    xv: HashMap<String, XView>,
}

/// Tabs of the bottom drawer.
#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Calc,
    Measures,
    Markers,
    Log,
}

/// Marker kinds that can be placed from the toolbar, keys or context menu.
#[derive(Clone, Copy, PartialEq)]
enum Tool {
    V,
    H,
    P,
}

impl Tool {
    fn what(self) -> &'static str {
        match self {
            Tool::V => "a vertical marker",
            Tool::H => "a horizontal marker",
            Tool::P => "a point marker",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum PlotMode {
    Here,
    NewStrip,
    EvalOnly,
}

enum Drag {
    Marker(u64),
    Pan,
}

/// Where the pointer was over the plot last frame (for hotkeys).
#[derive(Clone, Copy)]
struct Hover {
    pos: Pos2,
    strip: usize,
    x: f64,
    y: f64,
}

/// Preferences kept between sessions in ~/.config/ngmog/settings.json.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    light: bool,
    /// UI zoom: text, icons and panels together (ctrl +/- also changes it).
    scale: f32,
    /// Trace line width in points.
    line: f32,
    /// Keep the curves from before a reload, faintly, for comparison.
    ghosts: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { light: false, scale: 1.0, line: 1.4, ghosts: true }
    }
}

impl Settings {
    fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("ngmog").join("settings.json"))
    }

    fn load() -> Settings {
        Settings::path().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn save(&self) -> anyhow::Result<()> {
        let p = Settings::path().ok_or_else(|| anyhow::anyhow!("no HOME"))?;
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(p, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
}

pub struct App {
    data: Vec<Dataset>,
    /// Calculator context: (file, plot).
    sel: (usize, usize),
    defs: HashMap<String, String>,
    def_order: Vec<String>,
    strips: Vec<Strip>,
    cur_strip: usize,
    selected: Option<u64>,
    /// One X view per sweep domain (time, frequency, a DC source ...).
    xv: HashMap<String, XView>,
    markers: Vec<Marker>,
    next_id: u64,
    next_color: usize,

    calc: String,
    history: Vec<String>,
    hist_pos: Option<usize>,
    /// Calculator results: (source, text, is an error, is one number per run).
    results: Vec<(String, String, bool, bool)>,
    tab: Tab,
    filter: String,
    status: String,

    netlist: String,
    run_rx: Option<Receiver<RunMsg>>,
    run_log: Vec<String>,
    watcher: Option<notify::RecommendedWatcher>,
    watched: Vec<PathBuf>,
    watch_rx: Receiver<notify::Result<notify::Event>>,
    watch_tx: Sender<notify::Result<notify::Event>>,
    pending_reload: HashMap<usize, Instant>,
    shot_rx: Receiver<String>,
    shot_tx: Sender<String>,
    egui_ctx: egui::Context,

    drag: Option<Drag>,
    box_start: Option<Pos2>,
    hover: Option<Hover>,
    legend_hits: Vec<(Rect, u64)>,
    plot_rects: Vec<Rect>,
    show_help: bool,
    show_funcs: bool,
    focus_calc: bool,

    /// Viewer tabs. The active one's content lives in `strips`/`markers`/`xv`/
    /// `cur_strip`; its slot here is empty until it is switched away from.
    pages: Vec<Page>,
    page: usize,
    renaming: Option<usize>,
    show_signals: bool,
    /// Bottom drawer (results, marker table, ngspice log).
    drawer: bool,
    /// Marker waiting for a click in the plot.
    place: Option<Tool>,
    /// Pointer position where the plot context menu was opened.
    menu_at: Option<Hover>,
    /// Zoom history for "back": X views and each strip's manual Y range.
    zoom_hist: Vec<(HashMap<String, XView>, Vec<Option<(f64, f64)>>)>,
    zoom_pushed: Instant,
    /// The drawer was opened by a run (to show the log) and closes again if it succeeds.
    run_opened_drawer: bool,
    /// Legend entries of single runs: (rect, trace, member), click to hide/show.
    member_hits: Vec<(Rect, u64, usize)>,
    /// Trace whose statistics window is open.
    stats: Option<u64>,
    cfg: Settings,
    show_settings: bool,
    /// Marker picked by a click: highlighted, edited in its window, moved by arrow keys.
    sel_marker: Option<u64>,
    /// Difference readout between two markers: (from, to).
    delta: Option<(u64, u64)>,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    /// Last small edit (arrow key, colour drag): edits within 0.7 s are one undo step.
    undo_burst: Instant,
    /// The saved UI size was applied once; later differences come from ctrl +/-.
    scale_applied: bool,
    /// Files loading on background threads: (path, is a reload, result).
    loading: Vec<(PathBuf, bool, Receiver<anyhow::Result<Dataset>>)>,
    /// The session file next to the first raw file was looked for already.
    session_tried: bool,
    run_cancel: Option<run::Cancel>,
    /// Measurement list with limits, and the last result of each.
    measures: Vec<Measure>,
    measure_out: Vec<Outcome>,
    /// Write the plot to this SVG file when it is next drawn.
    svg_out: Option<PathBuf>,
    /// xschem/gaw command socket, when listening.
    listen_rx: Option<Receiver<crate::listen::Request>>,
    /// Commands are answered; when off the socket stays bound but refuses them.
    listen_on: bool,
}

struct Theme {
    bg: Color32,
    grid: Color32,
    text: Color32,
    marker: Color32,
    sel: Color32,
}

const PASS: Color32 = Color32::from_rgb(110, 200, 110);
const FAIL: Color32 = Color32::from_rgb(240, 100, 100);

const DARK: Theme = Theme { bg: BG, grid: GRID, text: AXIS_TEXT, marker: MARKER, sel: SEL_STRIP };
const LIGHT: Theme = Theme {
    bg: Color32::WHITE,
    grid: Color32::from_gray(215),
    text: Color32::from_gray(70),
    marker: Color32::from_gray(30),
    sel: Color32::from_rgb(90, 130, 200),
};

fn needs_quotes(name: &str) -> bool {
    parse(name, &funcs::is_func).map_or(true, |e| e != Expr::Name(name.to_string()))
}

pub fn quote(name: &str) -> String {
    if needs_quotes(name) { format!("\"{name}\"") } else { name.to_string() }
}

fn x_unit(xname: &str) -> &'static str {
    match xname.to_ascii_lowercase().as_str() {
        "time" | "time in ui" => "s",
        "frequency" => "Hz",
        n if n.starts_with("v(") => "V",
        n if n.starts_with("i(") => "A",
        _ => "",
    }
}

/// Files this large (16 MiB) load on a background thread.
fn is_big(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.len() > 16 << 20)
}

fn is_netlist(p: &Path) -> bool {
    p.extension().is_some_and(|e| {
        let e = e.to_ascii_lowercase();
        ["cir", "sp", "spi", "spice", "net", "ckt"].iter().any(|x| e == *x)
    })
}

impl App {
    pub fn new(cc: &eframe::CreationContext, args: Vec<String>) -> App {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        let mut fonts = egui::FontDefinitions::default();
        egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
        cc.egui_ctx.set_fonts(fonts);
        let (watch_tx, watch_rx) = channel();
        let (shot_tx, shot_rx) = channel();
        let mut app = App {
            data: vec![],
            sel: (0, 0),
            defs: HashMap::new(),
            def_order: vec![],
            strips: vec![Strip::default()],
            cur_strip: 0,
            selected: None,
            xv: HashMap::new(),
            markers: vec![],
            next_id: 1,
            next_color: 0,
            calc: String::new(),
            history: vec![],
            hist_pos: None,
            results: vec![],
            tab: Tab::Calc,
            filter: String::new(),
            status: "Open a .raw file (File menu, or pass it on the command line) or run a netlist.".into(),
            netlist: String::new(),
            run_rx: None,
            run_log: vec![],
            watcher: None,
            watched: vec![],
            watch_rx,
            watch_tx,
            pending_reload: HashMap::new(),
            shot_rx,
            shot_tx,
            egui_ctx: cc.egui_ctx.clone(),
            drag: None,
            box_start: None,
            hover: None,
            legend_hits: vec![],
            plot_rects: vec![],
            show_help: false,
            show_funcs: false,
            focus_calc: false,
            pages: vec![Page { name: "Page 1".into(), ..Default::default() }],
            page: 0,
            renaming: None,
            show_signals: true,
            drawer: false,
            place: None,
            menu_at: None,
            zoom_hist: vec![],
            zoom_pushed: Instant::now(),
            run_opened_drawer: false,
            member_hits: vec![],
            stats: None,
            cfg: Settings::load(),
            show_settings: false,
            sel_marker: None,
            delta: None,
            undo: vec![],
            redo: vec![],
            undo_burst: Instant::now(),
            scale_applied: false,
            loading: vec![],
            session_tried: false,
            run_cancel: None,
            measures: vec![],
            measure_out: vec![],
            svg_out: None,
            listen_rx: None,
            listen_on: false,
        };
        let ctx = cc.egui_ctx.clone();
        let mut run_now = None;
        for a in args {
            if let Some(port) = a.strip_prefix("--listen") {
                app.listen(port.trim_start_matches('=').parse().unwrap_or(2020));
                continue;
            }
            let p = PathBuf::from(&a);
            if is_netlist(&p) {
                app.netlist = a;
                run_now = Some(p);
            } else {
                app.open(&p);
            }
        }
        if let Some(first) = app.data.first().map(|d| d.path.clone()) {
            app.load_session(&first);
            app.auto_plot();
        }
        if let Some(p) = run_now {
            app.start_run(p, &ctx);
        }
        app
    }

    fn listen(&mut self, port: u16) {
        self.listen_on = true;
        if self.listen_rx.is_some() {
            self.status = "Listening for xschem again".into();
            return;
        }
        let ctx = self.egui_ctx.clone();
        match crate::listen::start(port, move || ctx.request_repaint()) {
            Ok(rx) => {
                self.listen_rx = Some(rx);
                self.status = format!("Listening for xschem on 127.0.0.1:{port}");
            }
            Err(e) => {
                self.listen_on = false;
                self.status = format!("Cannot listen on port {port}: {e}");
            }
        }
    }

    /// Commands from the socket: one reply each.
    fn poll_listen(&mut self) {
        let Some(rx) = &self.listen_rx else { return };
        let reqs: Vec<_> = rx.try_iter().collect();
        for (line, reply) in reqs {
            use crate::listen::Cmd;
            if !self.listen_on {
                let _ = reply.send("error: ngmog is not listening (View menu)".into());
                continue;
            }
            let r = match crate::listen::parse(&line) {
                Cmd::TableSet(f) | Cmd::Open(f) => match self.find_or_open(f) {
                    Some(i) => {
                        self.sel = (i, self.data[i].plots.len() - 1);
                        "ok".to_string()
                    }
                    None => format!("error: cannot open {f}"),
                },
                Cmd::Plot(e) if !self.data.is_empty() => {
                    let plot = self.data[self.sel.0].plots[self.sel.1].id.clone();
                    if self.add_trace(e, self.sel.0, &plot, PlotMode::Here) { "ok".into() } else { format!("error: {}", self.status.trim_start_matches("Error: ")) }
                }
                Cmd::Plot(_) => "error: no file open (send table_set first)".into(),
                Cmd::Unknown(w) => format!("error: unknown command {w}"),
            };
            let _ = reply.send(r);
        }
    }

    /// An open file by path or name, else open it (small files only: the reply can't wait).
    fn find_or_open(&mut self, f: &str) -> Option<usize> {
        let p = PathBuf::from(f);
        let by_name = |d: &Dataset| same_file(&d.path, &p) || d.file_name() == p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if let Some(i) = self.data.iter().position(by_name) {
            self.reload(i);
            return Some(i);
        }
        if !p.exists() {
            return None;
        }
        self.open_sync(&p);
        self.data.iter().position(|d| same_file(&d.path, &p))
    }

    /// Set the view up for the screenshot example: --light, --measures, --settings, --marker, --delta (last two markers), --stats
    /// (of the first trace), --svg=path.
    pub fn shot_option(&mut self, o: &str) {
        match o {
            "--light" => self.cfg.light = true,
            "--measures" => (self.drawer, self.tab) = (true, Tab::Measures),
            "--settings" => self.show_settings = true,
            "--marker" => self.sel_marker = self.markers.first().map(|m| m.id),
            "--delta" => {
                let ids: Vec<u64> = self.markers.iter().rev().take(2).map(|m| m.id).collect();
                self.delta = (ids.len() == 2).then(|| (ids[1], ids[0]));
            }
            "--stats" => self.stats = self.strips.iter().flat_map(|s| &s.traces).next().map(|t| t.id),
            o if o.starts_with("--svg=") => self.svg_out = Some(PathBuf::from(&o[6..])),
            _ => {}
        }
    }

    // ---- data ----------------------------------------------------------

    /// Open a raw file; one that is already open is reloaded. Big files load on a
    /// background thread so the window stays responsive.
    fn open(&mut self, path: &Path) {
        if let Some(i) = self.data.iter().position(|d| same_file(&d.path, path)) {
            self.reload(i);
        } else if is_big(path) {
            self.load_async(path, None);
        } else {
            self.open_sync(path);
        }
    }

    fn open_sync(&mut self, path: &Path) {
        match Dataset::load(path) {
            Ok(d) => self.add_dataset(d),
            Err(e) => self.status = format!("Error: {e:#}"),
        }
    }

    fn add_dataset(&mut self, d: Dataset) {
        self.status = format!(
            "Opened {}: {}",
            d.file_name(),
            d.plots.iter().map(|p| format!("{} ({})", p.id, p.plotname)).collect::<Vec<_>>().join(", ")
        );
        let path = d.path.clone();
        self.data.push(d);
        // Default context: the last plot of the newest file (usually the main analysis).
        let f = self.data.len() - 1;
        self.sel = (f, self.data[f].plots.len() - 1);
        self.watch(&path);
    }

    fn reload(&mut self, i: usize) {
        let path = self.data[i].path.clone();
        if is_big(&path) {
            return self.load_async(&path, Some(i));
        }
        match Dataset::load(&path) {
            Ok(d) => self.finish_reload(i, d),
            Err(e) => self.status = format!("Reload failed: {e:#}"),
        }
    }

    fn load_async(&mut self, path: &Path, replace: Option<usize>) {
        if self.loading.iter().any(|l| same_file(&l.0, path)) {
            return;
        }
        let (tx, rx) = channel();
        let (p, ctx) = (path.to_path_buf(), self.egui_ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Dataset::load(&p));
            ctx.request_repaint();
        });
        self.loading.push((path.to_path_buf(), replace.is_some(), rx));
        self.status = format!("Loading {} ...", path.display());
    }

    /// Background loads that have finished.
    fn poll_loading(&mut self) {
        let mut done = vec![];
        self.loading.retain(|(p, replace, rx)| match rx.try_recv() {
            Ok(r) => {
                done.push((p.clone(), *replace, r));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(_) => false,
        });
        for (path, replace, r) in done {
            let open = self.data.iter().position(|d| same_file(&d.path, &path));
            match (r, open) {
                (Ok(d), Some(i)) if replace => self.finish_reload(i, d),
                (Ok(d), None) => {
                    self.add_dataset(d);
                    if !self.session_tried {
                        let first = self.data[0].path.clone();
                        self.load_session(&first);
                        self.auto_plot();
                    }
                }
                (Ok(_), Some(_)) => {}
                (Err(e), _) => self.status = format!("Error loading {}: {e:#}", path.display()),
            }
        }
    }

    fn finish_reload(&mut self, i: usize, d: Dataset) {
        if self.cfg.ghosts {
            // Keep what the traces showed, faintly, to compare against the new run.
            let pages = self.pages.iter_mut().flat_map(|p| &mut p.strips);
            for t in self.strips.iter_mut().chain(pages).flat_map(|s| &mut s.traces).filter(|t| t.file == i) {
                t.ghost = t
                    .curves
                    .iter()
                    .enumerate()
                    .filter(|(m, _)| !t.hidden.contains(m))
                    .map(|(_, c)| Curve { color: c.color.gamma_multiply(0.3), ..c.clone() })
                    .collect();
            }
        }
        self.data[i] = d;
        if self.sel.0 == i {
            self.sel.1 = self.sel.1.min(self.data[i].plots.len() - 1);
        }
        self.refresh();
        let bad: Vec<String> = self.strips.iter().flat_map(|s| &s.traces).filter(|t| t.error.is_some()).map(|t| t.expr.clone()).collect();
        self.status = if bad.is_empty() {
            format!("Reloaded {}", self.data[i].file_name())
        } else {
            format!("Reloaded {}; not found now: {}", self.data[i].file_name(), bad.join(", "))
        };
        match self.failed_measures() {
            0 if !self.measures.is_empty() => self.status += &format!("; all {} measures pass", self.measures.len()),
            0 => {}
            n => self.status += &format!("; {n} of {} measures FAIL", self.measures.len()),
        }
    }

    fn clear_ghosts(&mut self) {
        let pages = self.pages.iter_mut().flat_map(|p| &mut p.strips);
        for t in self.strips.iter_mut().chain(pages).flat_map(|s| &mut s.traces) {
            t.ghost.clear();
        }
    }

    fn watch(&mut self, path: &Path) {
        let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_path_buf();
        if self.watched.contains(&dir) {
            return;
        }
        if self.watcher.is_none() {
            let tx = self.watch_tx.clone();
            let ctx = self.egui_ctx.clone();
            self.watcher = notify::recommended_watcher(move |r| {
                let _ = tx.send(r);
                ctx.request_repaint();
            })
            .ok();
        }
        if let Some(w) = &mut self.watcher
            && w.watch(&dir, notify::RecursiveMode::NonRecursive).is_ok()
        {
            self.watched.push(dir);
        }
    }

    fn eval_in(&self, file: usize, plot: &str, src: &str) -> anyhow::Result<Value> {
        let d = self.data.get(file).ok_or_else(|| anyhow::anyhow!("file not open"))?;
        let p = d.plot(plot).ok_or_else(|| anyhow::anyhow!("{} has no plot {plot}", d.file_name()))?;
        Ctx { data: &self.data, file, plot: p, defs: &self.defs }.eval_str(src)
    }

    fn unit_in(&self, file: usize, plot: &str, src: &str) -> String {
        let p = self.data.get(file).and_then(|d| d.plot(plot).map(|i| &d.plots[i]));
        p.map(|p| units::unit_of(src, p, &self.defs)).unwrap_or_default()
    }

    /// A strip of logic lanes: every trace is digital() or bus().
    fn th(&self) -> &'static Theme {
        if self.cfg.light { &LIGHT } else { &DARK }
    }

    fn strip_digital(&self, s: usize) -> bool {
        self.strips.get(s).is_some_and(|s| !s.traces.is_empty() && s.traces.iter().all(|t| matches!(t.style, Style::Digital | Style::Bus)))
    }

    fn lanes(&self, s: usize) -> usize {
        self.strips[s].traces.iter().map(|t| (0..t.curves.len()).filter(|m| !t.hidden.contains(m)).count()).sum()
    }

    /// Unit shared by every trace of a strip, "" when mixed or unknown.
    fn strip_unit(&self, s: usize) -> String {
        let mut us = self.strips.get(s).into_iter().flat_map(|s| &s.traces).filter(|t| t.error.is_none()).map(|t| t.unit.as_str());
        let first = us.next().unwrap_or("");
        if us.all(|u| u == first) { first.to_string() } else { String::new() }
    }

    fn eval_trace(&self, t: &mut Trace) {
        t.curves.clear();
        t.error = None;
        t.unit = self.unit_in(t.file, &t.plot, &t.expr);
        t.style = style_of(&t.expr);
        match self.eval_in(t.file, &t.plot, &t.expr) {
            Ok(v) if v.is_wave() => {
                let cs = v.curves();
                let n = cs.len();
                let base = PALETTE[t.color % PALETTE.len()];
                t.xname = cs.first().map(|c| c.1.xname.clone()).unwrap_or_default();
                let eye = t.style == Style::Eye;
                t.curves = cs
                    .into_iter()
                    .enumerate()
                    .map(|(k, (label, w))| {
                        let color = if eye { base.gamma_multiply(0.35) } else { plot::shade(base, k, n) };
                        Curve::new(label, w.x, w.y.real_view(), color, w.log_x)
                    })
                    .collect();
            }
            Ok(v) => t.error = Some(format!("{} is a {}, not a waveform", t.expr, v.kind())),
            Err(e) => t.error = Some(format!("{e:#}")),
        }
    }

    /// Re-evaluate every trace on every page (after a reload or a changed definition).
    fn refresh(&mut self) {
        let mut strips = std::mem::take(&mut self.strips);
        let mut pages = std::mem::take(&mut self.pages);
        for t in strips.iter_mut().chain(pages.iter_mut().flat_map(|p| &mut p.strips)).flat_map(|s| &mut s.traces) {
            self.eval_trace(t);
        }
        self.strips = strips;
        self.pages = pages;
        self.recheck();
    }

    fn recheck(&mut self) {
        self.measure_out = self.measures.iter().map(|m| measures::check(&self.data, m.file, &self.defs, m)).collect();
    }

    fn failed_measures(&self) -> usize {
        self.measure_out.iter().filter(|o| o.pass == Some(false)).count()
    }

    /// A first look at a small result with no saved session: plot its few signals.
    fn auto_plot(&mut self) {
        if self.strips.iter().any(|s| !s.traces.is_empty()) || self.pages.len() > 1 {
            return;
        }
        let Some(d) = self.data.first() else { return };
        let Some(pi) = d.plots.iter().rposition(|p| p.members.iter().all(|m| m.x.len() > 1)) else { return };
        let p = &d.plots[pi];
        if p.vars.len() > 5 {
            return;
        }
        let id = p.id.clone();
        let exprs: Vec<String> = p.vars[1..].iter().map(|v| if p.complex { format!("db20({})", quote(&v.name)) } else { quote(&v.name) }).collect();
        self.sel = (0, pi);
        for e in exprs {
            self.add_trace(&e, 0, &id, PlotMode::Here);
        }
    }

    // ---- pages (viewer tabs) -------------------------------------------

    fn stash_page(&mut self) {
        let p = &mut self.pages[self.page];
        p.strips = std::mem::take(&mut self.strips);
        p.markers = std::mem::take(&mut self.markers);
        p.xv = std::mem::take(&mut self.xv);
        p.delta = self.delta.take();
        p.cur_strip = self.cur_strip;
    }

    /// Make page i active. Its slot must hold its content (stashed or loaded).
    fn show_page(&mut self, i: usize) {
        let p = &mut self.pages[i];
        self.page = i;
        self.strips = std::mem::take(&mut p.strips);
        self.markers = std::mem::take(&mut p.markers);
        self.xv = std::mem::take(&mut p.xv);
        self.delta = p.delta.take();
        if self.strips.is_empty() {
            self.strips.push(Strip::default());
        }
        self.cur_strip = p.cur_strip.min(self.strips.len() - 1);
        self.selected = None;
        self.hover = None;
        self.sel_marker = None;
        self.zoom_hist.clear();
        self.forget_undo();
    }

    fn switch_page(&mut self, i: usize) {
        if i != self.page && i < self.pages.len() {
            self.stash_page();
            self.show_page(i);
        }
    }

    fn new_page(&mut self, copy_of: Option<usize>) {
        self.stash_page();
        let page = match copy_of {
            Some(i) => Page { name: format!("{} copy", self.pages[i].name), ..self.pages[i].clone() },
            None => {
                let n = (1..).find(|k| !self.pages.iter().any(|p| p.name == format!("Page {k}"))).unwrap();
                Page { name: format!("Page {n}"), ..Default::default() }
            }
        };
        let at = copy_of.map_or(self.pages.len(), |i| i + 1);
        self.pages.insert(at, page);
        self.show_page(at);
    }

    fn close_page(&mut self, i: usize) {
        if self.pages.len() == 1 {
            self.checkpoint();
            self.strips = vec![Strip::default()];
            self.markers.clear();
            self.delta = None;
            self.cur_strip = 0;
            return;
        }
        self.stash_page();
        self.pages.remove(i);
        let next = if self.page > i { self.page - 1 } else { self.page.min(self.pages.len() - 1) };
        self.show_page(next);
    }

    fn add_trace(&mut self, expr: &str, file: usize, plot: &str, mode: PlotMode) -> bool {
        let mut t = Trace {
            id: self.next_id,
            expr: expr.to_string(),
            file,
            plot: plot.to_string(),
            color: self.next_color,
            curves: vec![],
            error: None,
            xname: String::new(),
            unit: String::new(),
            hidden: vec![],
            style: Style::Line,
            ghost: vec![],
        };
        self.eval_trace(&mut t);
        if let Some(e) = &t.error {
            self.status = format!("Error: {e}");
            return false;
        }
        self.next_id += 1;
        self.next_color += 1;
        let dom = t.xname.to_ascii_lowercase();
        let other_dom = !self.dom(self.cur_strip).is_empty() && self.dom(self.cur_strip) != dom;
        // V and A (or dB and °) on one Y axis make neither readable: give the new unit its own strip.
        let su = self.strip_unit(self.cur_strip);
        let other_unit = !su.is_empty() && !t.unit.is_empty() && su != t.unit;
        let pre = self.snap();
        if (mode == PlotMode::NewStrip || other_dom || other_unit) && !self.strips[self.cur_strip].traces.is_empty() {
            self.strips.push(Strip::default());
            self.cur_strip = self.strips.len() - 1;
        }
        let log = t.curves.first().is_some_and(|c| c.log_x);
        self.selected = Some(t.id);
        self.status = format!("Plotted {} [{}]", t.expr, t.plot);
        self.push_undo(pre);
        self.strips[self.cur_strip].traces.push(t);
        if self.xv.get(&dom).is_none_or(|x| x.log != log) {
            self.fit_dom(&dom);
        }
        true
    }

    /// Sweep domain of a strip: the x variable of its first trace.
    fn dom(&self, s: usize) -> String {
        self.strips.get(s).and_then(|s| s.traces.iter().find(|t| !t.xname.is_empty())).map(|t| t.xname.to_ascii_lowercase()).unwrap_or_default()
    }

    /// Move the selected marker by pixels: V and H along their axis, a point
    /// marker to the next or previous sample of its curve.
    fn nudge_marker(&mut self, dx: f32, dy: f32) {
        let Some(i) = self.sel_marker.and_then(|id| self.markers.iter().position(|m| m.id == id)) else { return };
        let new = match self.markers[i].kind.clone() {
            MKind::V { x, dom } => {
                let Some((s, r)) = (0..self.strips.len()).find(|&s| self.dom(s) == dom).and_then(|s| Some((s, *self.plot_rects.get(s)?))) else { return };
                let Some(xv) = self.xview(s) else { return };
                MKind::V { x: xv.from_px(xv.to_px(x, r) + dx, r), dom }
            }
            MKind::H { strip, y } => {
                let Some(r) = self.plot_rects.get(strip).copied() else { return };
                let yv = self.yview(strip);
                MKind::H { strip, y: yv.from_px(yv.to_px(y, r) + dy, r) }
            }
            MKind::P { trace, member, x } => {
                let Some((_, _, c)) = self.curve_of(trace, member) else { return };
                let n = dx.abs() as usize;
                let x = if dx > 0.0 {
                    c.x.iter().copied().filter(|&v| v > x * (1.0 + 1e-12) + 1e-300).nth(n.saturating_sub(1)).or(c.x.last().copied())
                } else if dx < 0.0 {
                    c.x.iter().rev().copied().filter(|&v| v < x * (1.0 - 1e-12) - 1e-300).nth(n.saturating_sub(1)).or(c.x.first().copied())
                } else {
                    Some(x)
                };
                let Some(x) = x else { return };
                MKind::P { trace, member, x }
            }
        };
        self.markers[i].kind = new;
    }

    fn xview(&self, s: usize) -> Option<XView> {
        self.xv.get(&self.dom(s)).copied()
    }

    fn fit(&mut self) {
        self.push_zoom(false);
        let doms: Vec<String> = (0..self.strips.len()).map(|s| self.dom(s)).collect();
        for d in doms {
            self.fit_dom(&d);
        }
        for s in &mut self.strips {
            s.y_manual = None;
        }
    }

    fn fit_dom(&mut self, dom: &str) {
        if let Some(v) = self.x_extent(dom) {
            self.xv.insert(dom.to_string(), v);
        }
    }

    /// The whole x range of the curves in this domain: what "fit" shows and the
    /// limit for zoom and pan.
    fn x_extent(&self, dom: &str) -> Option<XView> {
        let curves: Vec<&Curve> = (0..self.strips.len())
            .filter(|&s| self.dom(s) == dom)
            .flat_map(|s| &self.strips[s].traces)
            .flat_map(|t| &t.curves)
            .collect();
        let log = curves.first().is_some_and(|c| c.log_x);
        let (a, b) = curves.iter().filter_map(|c| c.x_range()).reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))?;
        let (a, b) = if a == b { (a - 0.5_f64.max(a.abs() * 0.1), b + 0.5_f64.max(b.abs() * 0.1)) } else { (a, b) };
        let (a, b) = if log && a <= 0.0 { (b * 1e-3, b) } else { (a, b) };
        Some(XView { x0: a, x1: b, log })
    }

    /// Zoom and pan stay on the data: X within its extent, a manual Y within the
    /// strip's whole data range. Zooming Y out to all of it goes back to auto Y.
    fn clamp_views(&mut self) {
        let doms: Vec<String> = self.xv.keys().cloned().collect();
        for d in doms {
            if let Some(e) = self.x_extent(&d)
                && let Some(v) = self.xv.get_mut(&d)
                && v.log == e.log
            {
                v.clamp(e.x0, e.x1);
            }
        }
        for s in 0..self.strips.len() {
            if let Some((a, b)) = self.strips[s].y_manual {
                let auto = self.y_fit(s, self.x_extent(&self.dom(s)));
                self.strips[s].y_manual = plot::clamp_span(a, b, auto.y0, auto.y1);
            }
        }
    }

    fn find_trace(&self, id: u64) -> Option<(usize, &Trace)> {
        self.strips.iter().enumerate().find_map(|(i, s)| s.traces.iter().find(|t| t.id == id).map(|t| (i, t)))
    }

    // ---- undo ------------------------------------------------------------

    fn snap(&self) -> Snap {
        (self.strips.clone(), self.markers.clone(), self.delta)
    }

    fn push_undo(&mut self, s: Snap) {
        self.undo.push(s);
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Remember the active tab before an edit, so ctrl-Z can bring it back.
    fn checkpoint(&mut self) {
        let s = self.snap();
        self.push_undo(s);
    }

    /// One undo step for a burst of small edits.
    fn checkpoint_burst(&mut self) {
        if self.undo_burst.elapsed() > Duration::from_millis(700) {
            self.checkpoint();
        }
        self.undo_burst = Instant::now();
    }

    fn forget_undo(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    fn undo(&mut self) {
        match self.undo.pop() {
            Some(s) => {
                let now = self.snap();
                self.redo.push(now);
                self.restore(s);
                self.status = "Undone (ctrl-shift-Z redoes)".into();
            }
            None => self.status = "Nothing to undo".into(),
        }
    }

    fn redo(&mut self) {
        match self.redo.pop() {
            Some(s) => {
                let now = self.snap();
                self.undo.push(now);
                self.restore(s);
                self.status = "Redone".into();
            }
            None => self.status = "Nothing to redo".into(),
        }
    }

    /// Put a snapshot back. Traces are evaluated again: the files may have been reloaded since.
    fn restore(&mut self, (mut strips, markers, delta): Snap) {
        for t in strips.iter_mut().flat_map(|s| &mut s.traces) {
            self.eval_trace(t);
        }
        if strips.is_empty() {
            strips.push(Strip::default());
        }
        self.strips = strips;
        self.markers = markers;
        self.delta = delta;
        self.cur_strip = self.cur_strip.min(self.strips.len() - 1);
        if self.selected.is_some_and(|id| self.find_trace(id).is_none()) {
            self.selected = None;
        }
    }

    fn clear_markers(&mut self) {
        if !self.markers.is_empty() {
            self.checkpoint();
            self.markers.clear();
            self.delta = None;
        }
    }

    fn delete_marker(&mut self, id: u64) {
        self.checkpoint();
        self.markers.retain(|m| m.id != id);
    }

    fn remove_trace(&mut self, id: u64) {
        self.checkpoint();
        for s in &mut self.strips {
            s.traces.retain(|t| t.id != id);
        }
        self.markers.retain(|m| !matches!(m.kind, MKind::P { trace, .. } if trace == id));
        if self.selected == Some(id) {
            self.selected = None;
        }
    }

    fn remove_empty_strips(&mut self) {
        self.checkpoint();
        let mut idx = 0;
        let mut map = vec![];
        self.strips.retain(|s| {
            let keep = !s.traces.is_empty();
            map.push(if keep { Some(idx) } else { None });
            idx += keep as usize;
            keep
        });
        self.markers.retain_mut(|m| match &mut m.kind {
            MKind::H { strip, .. } => map.get(*strip).copied().flatten().map(|n| *strip = n).is_some(),
            _ => true,
        });
        if self.strips.is_empty() {
            self.strips.push(Strip::default());
        }
        self.cur_strip = self.cur_strip.min(self.strips.len() - 1);
    }

    // ---- calculator ----------------------------------------------------

    fn submit(&mut self, mode: PlotMode) {
        let src = self.calc.trim().to_string();
        if src.is_empty() || self.data.is_empty() {
            return;
        }
        if self.history.last() != Some(&src) {
            self.history.push(src.clone());
        }
        self.hist_pos = None;
        let (file, plot_id) = (self.sel.0, self.data[self.sel.0].plots[self.sel.1].id.clone());
        let (def, body) = split_def(&src);
        if let Some(name) = def {
            let key = name.to_ascii_lowercase();
            if body.is_empty() {
                self.defs.remove(&key);
                self.def_order.retain(|n| n.to_ascii_lowercase() != key);
                self.results.push((src, "definition removed".into(), false, false));
                self.refresh();
                return;
            }
            let old = self.defs.insert(key.clone(), body.to_string());
            match self.eval_in(file, &plot_id, name) {
                Ok(v) => {
                    if !self.def_order.iter().any(|n| n.to_ascii_lowercase() == key) {
                        self.def_order.push(name.to_string());
                    }
                    let u = self.unit_in(file, &plot_id, name);
                    self.results.push((src.clone(), format!("{name} := {}", v.show(&u)), false, per_run(&v)));
                    self.refresh();
                    if v.is_wave() && mode != PlotMode::EvalOnly {
                        let already = self.strips.iter().flat_map(|s| &s.traces).any(|t| t.expr.eq_ignore_ascii_case(name));
                        if !already {
                            self.add_trace(name, file, &plot_id, mode);
                        }
                    }
                }
                Err(e) => {
                    match old {
                        Some(o) => self.defs.insert(key, o),
                        None => self.defs.remove(&key),
                    };
                    self.results.push((src, format!("{e:#}"), true, false));
                }
            }
            return;
        }
        let u = self.unit_in(file, &plot_id, &src);
        match self.eval_in(file, &plot_id, &src) {
            Ok(v) if v.is_wave() && mode != PlotMode::EvalOnly => {
                self.add_trace(&src, file, &plot_id, mode);
                self.results.push((src, v.show(&u), false, false));
            }
            Ok(v) => {
                let runs = per_run(&v);
                self.results.push((src, v.show(&u), false, runs))
            }
            Err(e) => self.results.push((src, format!("{e:#}"), true, false)),
        }
    }

    fn insert_calc(&mut self, text: &str) {
        self.calc.push_str(text);
        self.tab = Tab::Calc;
        self.focus_calc = true;
    }

    // ---- ngspice ---------------------------------------------------------

    fn start_run(&mut self, netlist: PathBuf, ctx: &egui::Context) {
        if self.run_rx.is_some() {
            return;
        }
        self.run_log.clear();
        self.tab = Tab::Log;
        self.run_opened_drawer = !self.drawer;
        self.drawer = true;
        self.status = format!("Running ngspice on {} ...", netlist.display());
        let ctx = ctx.clone();
        let (rx, cancel) = run::start(netlist, move || ctx.request_repaint());
        self.run_rx = Some(rx);
        self.run_cancel = Some(cancel);
    }

    fn poll(&mut self) {
        let mut done = None;
        if let Some(rx) = &self.run_rx {
            while let Ok(m) = rx.try_recv() {
                match m {
                    RunMsg::Line(l) => self.run_log.push(l),
                    RunMsg::Done { ok, raws } => done = Some((ok, raws)),
                }
            }
        }
        while let Ok(ev) = self.watch_rx.try_recv() {
            let Ok(ev) = ev else { continue };
            if !matches!(ev.kind, notify::EventKind::Modify(_) | notify::EventKind::Create(_)) {
                continue;
            }
            for p in &ev.paths {
                if let Some(i) = self.data.iter().position(|d| same_file(&d.path, p)) {
                    self.pending_reload.insert(i, Instant::now());
                }
            }
        }
        self.poll_loading();
        self.poll_listen();
        if let Some((ok, raws)) = done {
            self.run_rx = None;
            self.run_cancel = None;
            self.pending_reload.clear();
            let was_empty = self.data.is_empty();
            for r in &raws {
                if r.exists() {
                    self.open(r);
                }
            }
            if was_empty && !self.session_tried && let Some(first) = self.data.first().map(|d| d.path.clone()) {
                self.load_session(&first);
                self.auto_plot();
            }
            self.status = if !ok {
                "ngspice FAILED (see the log)".to_string()
            } else if raws.is_empty() {
                let stem = Path::new(self.netlist.trim()).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or("deck".into());
                format!("ngspice finished but wrote no raw file: add  write {stem}.raw  after the analyses in the .control block")
            } else {
                format!("ngspice finished — loaded {} raw file(s)", raws.len())
            };
            if ok && !raws.is_empty() {
                self.tab = Tab::Calc;
                if self.run_opened_drawer {
                    self.drawer = false;
                }
            }
        }
        // Debounce: reload once a file has been quiet for 400 ms, never mid-run.
        if self.run_rx.is_none() {
            let ready: Vec<usize> =
                self.pending_reload.iter().filter(|(_, t)| t.elapsed() > Duration::from_millis(400)).map(|(&i, _)| i).collect();
            for i in ready {
                self.pending_reload.remove(&i);
                if i < self.data.len() {
                    self.reload(i);
                }
            }
        }
        while let Ok(s) = self.shot_rx.try_recv() {
            self.status = s;
        }
    }

    // ---- session -------------------------------------------------------

    fn session_path(&self) -> Option<PathBuf> {
        self.data.first().map(|d| {
            let mut s = d.path.clone().into_os_string();
            s.push(".ngmog.json");
            PathBuf::from(s)
        })
    }

    fn save_session(&self) -> anyhow::Result<PathBuf> {
        let path = self.session_path().ok_or_else(|| anyhow::anyhow!("nothing open"))?;
        let mut pages = self.pages.clone();
        pages[self.page] = Page {
            name: self.pages[self.page].name.clone(),
            strips: self.strips.clone(),
            cur_strip: self.cur_strip,
            markers: self.markers.clone(),
            xv: self.xv.clone(),
            delta: self.delta,
        };
        let s = Session {
            files: self.data.iter().map(|d| d.path.canonicalize().unwrap_or_else(|_| d.path.clone())).collect(),
            pages,
            page: self.page,
            defs: self.def_order.iter().filter_map(|n| self.defs.get(&n.to_ascii_lowercase()).map(|v| (n.clone(), v.clone()))).collect(),
            netlist: self.netlist.clone(),
            next_id: self.next_id,
            measures: self.measures.clone(),
            ..Default::default()
        };
        std::fs::write(&path, serde_json::to_string_pretty(&s)?)?;
        Ok(path)
    }

    fn load_session(&mut self, raw: &Path) {
        self.session_tried = true;
        let mut p = raw.as_os_str().to_owned();
        p.push(".ngmog.json");
        let Ok(text) = std::fs::read_to_string(&p) else { return };
        let s: Session = match serde_json::from_str(&text) {
            Ok(s) => s,
            Err(e) => {
                self.status = format!("Ignoring session {}: {e}", PathBuf::from(&p).display());
                return;
            }
        };
        let mut file_map = vec![];
        // Paths are absolute since tabs; older ones may be relative to the session's folder.
        let dir = PathBuf::from(&p).parent().map(Path::to_path_buf).unwrap_or_default();
        for f in &s.files {
            let f = &if f.is_relative() && !f.exists() { dir.join(f) } else { f.clone() };
            if !self.data.iter().any(|d| same_file(&d.path, f)) && f.exists() {
                self.open_sync(f); // the traces below need the files now
            }
            file_map.push(self.data.iter().position(|d| same_file(&d.path, f)));
        }
        for (n, v) in s.defs {
            if self.defs.insert(n.to_ascii_lowercase(), v).is_none() {
                self.def_order.push(n);
            }
        }
        let mut pages = s.pages;
        if pages.is_empty() {
            // Pre-tabs session: one page; trace files were stored beside the strips.
            let mut strips = s.strips;
            for (si, strip) in strips.iter_mut().enumerate() {
                for (ti, t) in strip.traces.iter_mut().enumerate() {
                    t.file = s.trace_files.get(si).and_then(|v| v.get(ti)).copied().unwrap_or(0);
                }
            }
            pages.push(Page { name: "Page 1".into(), strips, cur_strip: 0, markers: s.markers, xv: s.xv, delta: None });
        }
        // Re-bind trace files by position in the saved list. A file that is gone
        // leaves the trace unbound ("file not open"), never silently bound to
        // another file's vector of the same name.
        for t in pages.iter_mut().flat_map(|p| &mut p.strips).flat_map(|s| &mut s.traces) {
            t.file = file_map.get(t.file).copied().flatten().unwrap_or(usize::MAX);
        }
        for m in &s.measures {
            let file = file_map.get(m.file).copied().flatten().unwrap_or(usize::MAX);
            self.measures.push(Measure { file, ..m.clone() });
        }
        self.next_color = pages.iter().flat_map(|p| &p.strips).flat_map(|s| &s.traces).map(|t| t.color + 1).max().unwrap_or(0);
        self.next_id = s.next_id.max(self.next_id);
        if self.netlist.is_empty() {
            self.netlist = s.netlist;
        }
        self.pages = pages;
        self.show_page(s.page.min(self.pages.len() - 1));
        self.refresh();
        for d in (0..self.strips.len()).map(|i| self.dom(i)).collect::<Vec<_>>() {
            if !self.xv.contains_key(&d) {
                self.fit_dom(&d);
            }
        }
        self.status = format!("Restored session {}", PathBuf::from(&p).display());
        if !self.measures.is_empty() {
            self.status += &format!("; {} of {} measures fail", self.failed_measures(), self.measures.len());
        }
    }

    // ---- export --------------------------------------------------------

    fn export_csv(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("CSV", &["csv"]).set_file_name("traces.csv").save_file() else {
            return;
        };
        let mut out = String::from("trace,member,x,y\n");
        for t in self.strips.iter().flat_map(|s| &s.traces) {
            for c in &t.curves {
                for (x, y) in c.x.iter().zip(c.y.iter()) {
                    out.push_str(&format!("\"{}\",\"{}\",{x:e},{y:e}\n", t.expr.replace('"', "'"), c.label));
                }
            }
        }
        self.status = match std::fs::write(&path, out) {
            Ok(()) => format!("Wrote {}", path.display()),
            Err(e) => format!("Error writing {}: {e}", path.display()),
        };
    }

    fn export_png(&mut self, ctx: &egui::Context) {
        let Some(path) = rfd::FileDialog::new().add_filter("PNG", &["png"]).set_file_name("plot.png").save_file() else {
            return;
        };
        let tx = self.shot_tx.clone();
        let c2 = ctx.clone();
        ctx.request_screenshot(move |img| {
            let msg = match write_png(&path, &img) {
                Ok(()) => format!("Saved {}", path.display()),
                Err(e) => format!("PNG export failed: {e}"),
            };
            let _ = tx.send(msg);
            c2.request_repaint();
        });
    }

    // ---- markers -------------------------------------------------------

    fn new_marker(&mut self, prefix: &str, kind: MKind) {
        self.checkpoint();
        let n = (1..).find(|k| !self.markers.iter().any(|m| m.name == format!("{prefix}{k}"))).unwrap();
        self.markers.push(Marker { id: self.next_id, name: format!("{prefix}{n}"), kind, color: None });
        self.sel_marker = Some(self.next_id);
        self.next_id += 1;
        self.tab = Tab::Markers;
    }


    /// Nearest curve to a screen point within a strip: (trace id, member, distance px).
    fn nearest_curve(&self, strip: usize, p: Pos2, r: Rect, yv: &YView) -> Option<(u64, usize, f32)> {
        let xv = self.xview(strip)?;
        let x = xv.from_px(p.x, r);
        let mut best: Option<(u64, usize, f32)> = None;
        for t in &self.strips.get(strip)?.traces {
            for (k, c) in t.curves.iter().enumerate() {
                if t.hidden.contains(&k) || c.x.is_empty() || x < c.x[0] || x > c.x[c.x.len() - 1] {
                    continue;
                }
                let y = c.y_at(x);
                if !y.is_finite() {
                    continue;
                }
                let d = (yv.to_px(y, r) - p.y).abs();
                if best.is_none_or(|b| d < b.2) {
                    best = Some((t.id, k, d));
                }
            }
        }
        best
    }

    fn curve_of(&self, trace: u64, member: usize) -> Option<(usize, &Trace, &Curve)> {
        let (s, t) = self.find_trace(trace)?;
        Some((s, t, t.curves.get(member).or(t.curves.first())?))
    }

    fn yview(&self, strip: usize) -> YView {
        match self.strips[strip].y_manual {
            Some((a, b)) => YView { y0: a, y1: b },
            None => self.y_auto(strip),
        }
    }

    /// Y range that fits the visible data of a strip.
    fn y_auto(&self, strip: usize) -> YView {
        self.y_fit(strip, self.xview(strip))
    }

    /// Y range that fits a strip's shown runs over the x range `xv`.
    fn y_fit(&self, strip: usize, xv: Option<XView>) -> YView {
        let s = &self.strips[strip];
        let Some(xv) = xv else { return YView { y0: -1.0, y1: 1.0 } };
        let (x0, x1) = (xv.x0.min(xv.x1), xv.x0.max(xv.x1));
        let mut r: Option<(f64, f64)> = None;
        let visible = s.traces.iter().flat_map(|t| t.curves.iter().enumerate().filter(|(m, _)| !t.hidden.contains(m)).map(|(_, c)| c));
        for c in visible {
            if let Some((a, b)) = c.y_range(x0, x1) {
                r = Some(r.map_or((a, b), |(lo, hi)| (lo.min(a), hi.max(b))));
            }
        }
        r.map_or(YView { y0: -1.0, y1: 1.0 }, |(a, b)| YView::fit(a, b))
    }

    /// Screen-space hit test for markers: returns marker id.
    fn hit_marker(&self, p: Pos2, rects: &[Rect], yvs: &[YView]) -> Option<u64> {
        let mut best: Option<(u64, f32)> = None;
        let mut consider = |id: u64, d: f32| {
            if d < 7.0 && best.is_none_or(|b| d < b.1) {
                best = Some((id, d));
            }
        };
        for m in &self.markers {
            match m.kind {
                MKind::V { x, ref dom } => {
                    for (s, r) in rects.iter().enumerate() {
                        if self.dom(s) == *dom && r.y_range().contains(p.y)
                            && let Some(xv) = self.xview(s)
                        {
                            consider(m.id, (xv.to_px(x, *r) - p.x).abs());
                        }
                    }
                }
                MKind::H { strip, y } => {
                    if let (Some(r), Some(yv)) = (rects.get(strip), yvs.get(strip))
                        && r.y_range().contains(p.y)
                    {
                        consider(m.id, (yv.to_px(y, *r) - p.y).abs());
                    }
                }
                MKind::P { trace, member, x } => {
                    if let Some((s, _, c)) = self.curve_of(trace, member)
                        && let Some(xv) = self.xview(s)
                    {
                        let q = pos2(xv.to_px(x, rects[s]), yvs[s].to_px(c.y_at(x), rects[s]));
                        consider(m.id, q.distance(p) - 2.0);
                    }
                }
            }
        }
        best.map(|b| b.0)
    }

    /// Rows for the marker table: [marker, trace, x, y].
    fn marker_rows(&self) -> Vec<(u64, [String; 4])> {
        let mut rows = vec![];
        for m in &self.markers {
            match m.kind {
                MKind::V { x, ref dom } => {
                    let unit = x_unit(dom);
                    let ts = (0..self.strips.len()).filter(|&s| self.dom(s) == *dom).flat_map(|s| &self.strips[s].traces);
                    for t in ts {
                        for c in &t.curves {
                            rows.push((m.id, [m.name.clone(), trace_label(t, c), eng(x, unit), eng(c.y_at(x), &t.unit)]));
                        }
                    }
                }
                MKind::H { strip, y } => {
                    let unit = x_unit(&self.dom(strip));
                    for t in self.strips.get(strip).map_or(&[][..], |s| &s.traces[..]) {
                        for c in &t.curves {
                            for xc in crate::meas::crossings(&c.x, &c.y, y, crate::meas::Edge::Either) {
                                rows.push((m.id, [m.name.clone(), trace_label(t, c), eng(xc, unit), eng(y, &t.unit)]));
                            }
                        }
                    }
                }
                MKind::P { trace, member, x } => {
                    if let Some((_, t, c)) = self.curve_of(trace, member) {
                        rows.push((m.id, [m.name.clone(), trace_label(t, c), eng(x, x_unit(&t.xname)), eng(c.y_at(x), &t.unit)]));
                    }
                }
            }
        }
        if let Some((name, dx, dy)) = self.delta_text() {
            rows.push((0, [name, String::new(), dx, dy]));
        }
        rows
    }

    /// (dx text, dy/slope text) between point markers A and B.
    /// Where a marker sits: (x, y, x domain, y unit, strip). V has no y, H no x.
    fn marker_pos(&self, id: u64) -> Option<(Option<f64>, Option<f64>, String, String, usize)> {
        let m = self.markers.iter().find(|m| m.id == id)?;
        Some(match &m.kind {
            MKind::V { x, dom } => {
                let s = (0..self.strips.len()).find(|&s| self.dom(s) == *dom).unwrap_or(0);
                (Some(*x), None, dom.clone(), String::new(), s)
            }
            MKind::H { strip, y } => (None, Some(*y), self.dom(*strip), self.strip_unit(*strip), *strip),
            MKind::P { trace, member, x } => {
                let (s, t, c) = self.curve_of(*trace, *member)?;
                (Some(*x), Some(c.y_at(*x)), self.dom(s), t.unit.clone(), s)
            }
        })
    }

    /// The difference readout: ("M1→M2", x text, y text). Only axes both markers have.
    fn delta_text(&self) -> Option<(String, String, String)> {
        let (from, to) = self.delta?;
        let name = |id| self.markers.iter().find(|m| m.id == id).map(|m| m.name.clone());
        let (a, b) = (self.marker_pos(from)?, self.marker_pos(to)?);
        let unit = x_unit(&a.2);
        let same_dom = a.2 == b.2;
        let dx = a.0.zip(b.0).filter(|_| same_dom).map(|(xa, xb)| (xa, xb, xb - xa));
        let yu = if a.3 == b.3 { a.3.as_str() } else { "" };
        let dy = a.1.zip(b.1).map(|(ya, yb)| yb - ya);
        let xt = match dx {
            Some((_, _, d)) if unit == "s" => format!("Δx={}  1/Δx={}", eng(d, unit), eng(1.0 / d, "Hz")),
            Some((_, _, d)) => format!("Δx={}", eng(d, unit)),
            None => String::new(),
        };
        let yt = match (dy, dx) {
            (Some(d), Some((xa, xb, ddx))) => {
                let log = self.xview(a.4).is_some_and(|v| v.log);
                let slope = if log && xa > 0.0 && xb > 0.0 {
                    format!("{}/dec", eng(d / (xb / xa).log10(), yu))
                } else {
                    format!("{}/{}", eng(d / ddx, yu), if unit.is_empty() { "x" } else { unit })
                };
                format!("Δy={}  slope={slope}", eng(d, yu))
            }
            (Some(d), None) => format!("Δy={}", eng(d, yu)),
            (None, _) => String::new(),
        };
        if xt.is_empty() && yt.is_empty() {
            return None; // e.g. a vertical and a horizontal marker: no common axis
        }
        Some((format!("{}→{}", name(from)?, name(to)?), xt, yt))
    }
}

/// One number per run of a sweep: can be plotted against the sweep or as a histogram.
fn per_run(v: &Value) -> bool {
    matches!(v, Value::F(ms) if ms.len() > 1 && ms.iter().all(|(_, v)| matches!(v, Value::S(_))))
}

#[derive(Clone, Copy)]
enum TAct {
    Stats,
    Fft,
    Adc,
    Overlay(usize),
    Diff(usize),
}

/// The samples of `c` between a and b, with the ends interpolated; all of it if x is not sorted.
fn visible(c: &Curve, a: f64, b: f64) -> (Vec<f64>, Vec<f64>) {
    let (x, y) = (&c.x[..], &c.y[..]);
    if !c.sorted || x.is_empty() {
        return (x.to_vec(), y.to_vec());
    }
    let (a, b) = (a.max(x[0]), b.min(x[x.len() - 1]));
    if a >= b {
        return (vec![], vec![]);
    }
    let (i, j) = (x.partition_point(|&v| v <= a), x.partition_point(|&v| v < b));
    let mut xs = Vec::with_capacity(j.saturating_sub(i) + 2);
    let mut ys = Vec::with_capacity(xs.capacity());
    xs.push(a);
    ys.push(meas::value_at(x, y, a));
    xs.extend_from_slice(&x[i..j]);
    ys.extend_from_slice(&y[i..j]);
    xs.push(b);
    ys.push(meas::value_at(x, y, b));
    (xs, ys)
}

/// A text argument for the calculator ('name').
fn quote_str(s: &str) -> String {
    format!("'{}'", s.replace('\'', ""))
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

fn trace_label(t: &Trace, c: &Curve) -> String {
    if c.label.is_empty() { t.expr.clone() } else { format!("{} [{}]", t.expr, c.label) }
}

pub fn write_png(path: &Path, img: &egui::ColorImage) -> anyhow::Result<()> {
    let f = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(f, img.resolution()[0] as u32, img.resolution()[1] as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header()?;
    let bytes: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
    w.write_image_data(&bytes)?;
    Ok(())
}

const KEYS: &[(&str, &str)] = &[
    ("click signal", "plot in the current strip (AC signals as dB20)"),
    ("shift-click signal", "plot in a new strip"),
    ("ctrl-click signal", "insert its name into the calculator"),
    ("right-click signal", "dB / phase / mag / real / imag ..."),
    ("click in a strip", "make it current; click a trace or legend to select it"),
    ("wheel", "zoom X about the pointer"),
    ("shift-wheel / wheel on Y labels", "zoom Y of that strip"),
    ("left- or middle-drag", "pan (Y too once the strip's Y is zoomed)"),
    ("right-drag", "box zoom"),
    ("right-click in plot", "markers here, zoom out / back, fit; on a trace or legend: statistics, FFT, SNR/SINAD/SFDR/ENOB, runs shown, compare with another file, remove"),
    ("ctrl-click legend", "statistics of that trace over the visible range (avg, rms, min, max, pp, integral)"),
    ("click a run in the legend", "hide / show that run of a sweep"),
    ("ctrl-Z  /  ctrl-shift-Z", "undo / redo: traces, strips, markers, runs shown, differences"),
    ("Backspace", "zoom back"),
    ("F", "fit all"),
    ("V", "vertical marker at pointer (reads every trace)"),
    ("H", "horizontal marker at pointer (reads every crossing)"),
    ("M  /  shift-M", "point marker on nearest trace  /  at its visible peak"),
    ("click a marker", "select it: edit window, arrow keys move it, Del deletes"),
    ("ctrl-click a marker", "difference from the selected one (Δx, Δy, slope)"),
    ("drag a marker", "move it"),
    ("D  /  shift-D", "delete marker under pointer  /  all markers"),
    ("Del", "remove selected trace"),
    ("toolbar marker buttons", "arm a marker; click in the plot to place it (shift-click: keep placing)"),
    ("N", "new empty strip"),
    ("ctrl-T / ctrl-W", "new / close viewer tab;  ctrl-PgUp/PgDn: switch"),
    ("ctrl-B / ctrl-J", "show/hide signals panel / bottom drawer (results, marker table, log)"),
    ("ctrl-O", "open raw file (or drop files on the window)"),
    ("E", "focus calculator (Enter plot, shift-Enter new strip, ctrl-Enter value only, ↑↓ history)"),
    ("ctrl-R", "reload all files"),
    ("F5", "run the netlist"),
    ("F1", "this help"),
];

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.global_style().visuals.dark_mode == self.cfg.light {
            ctx.set_visuals(if self.cfg.light { egui::Visuals::light() } else { egui::Visuals::dark() });
            plot::LIGHT.store(self.cfg.light, std::sync::atomic::Ordering::Relaxed);
        }
        // ctrl +/- zooms the UI too; keep it as the saved size.
        if (ctx.zoom_factor() - self.cfg.scale).abs() > 1e-3 {
            if self.scale_applied {
                self.cfg.scale = ctx.zoom_factor();
                let _ = self.cfg.save();
            } else {
                ctx.set_zoom_factor(self.cfg.scale);
            }
        }
        self.scale_applied = true;
        self.poll();
        if self.run_rx.is_some() || !self.pending_reload.is_empty() || !self.loading.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        self.dropped_files(&ctx);
        self.top_bar(ui, &ctx);
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                if self.run_rx.is_some() || !self.loading.is_empty() {
                    ui.spinner();
                }
                let text = match self.place {
                    Some(t) => format!("Click in the plot to place {} (Esc cancels)", t.what()),
                    None => self.status.clone(),
                };
                ui.add(egui::Label::new(RichText::new(text).small()).truncate());
                if let Some(h) = self.hover {
                    let txt = format!("x={}  y={}", eng(h.x, x_unit(&self.dom(h.strip))), eng(h.y, &self.strip_unit(h.strip)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(txt).monospace().small());
                    });
                }
            });
        });
        if self.show_signals {
            egui::Panel::left("signals").resizable(true).default_size(210.0).min_size(140.0).show(ui, |ui| self.browser(ui));
        }
        egui::Panel::bottom("calc").show(ui, |ui| self.calc_bar(ui));
        if self.drawer {
            egui::Panel::bottom("drawer").resizable(true).default_size(170.0).min_size(60.0).show(ui, |ui| self.drawer_ui(ui));
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(self.th().bg)).show(ui, |ui| {
            if self.pages.len() > 1 {
                self.page_tabs(ui);
            }
            self.plot_ui(ui)
        });
        self.windows(&ctx);
        self.hotkeys(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if !self.data.is_empty() {
            let _ = self.save_session();
        }
    }
}

impl App {
    fn top_bar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        egui::Panel::top("menu").show(ui, |ui| {
            ui.spacing_mut().interact_size.y = TOOL.y; // row as tall as the toolbar icons
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("Open raw file…   ctrl-O").clicked() {
                        self.open_dialog();
                        ui.close();
                    }
                    if ui.button("Choose netlist…").clicked() {
                        self.pick_netlist();
                        ui.close();
                    }
                    if ui.button("Reload all   ctrl-R").clicked() {
                        (0..self.data.len()).for_each(|i| self.reload(i));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Export traces as CSV…").clicked() {
                        self.export_csv();
                        ui.close();
                    }
                    if ui.button("Save plot as SVG…").clicked() {
                        self.svg_out = rfd::FileDialog::new().add_filter("SVG", &["svg"]).set_file_name("plot.svg").save_file();
                        ui.close();
                    }
                    if ui.button("Save window as PNG…").clicked() {
                        self.export_png(ctx);
                        ui.close();
                    }
                    if ui.button("Save session").clicked() {
                        self.status = match self.save_session() {
                            Ok(p) => format!("Saved {}", p.display()),
                            Err(e) => format!("Error: {e:#}"),
                        };
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Quit").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                ui.menu_button("Edit", |ui| {
                    if ui.add_enabled(!self.undo.is_empty(), egui::Button::new("Undo   ctrl-Z")).clicked() {
                        self.undo();
                        ui.close();
                    }
                    if ui.add_enabled(!self.redo.is_empty(), egui::Button::new("Redo   ctrl-shift-Z")).clicked() {
                        self.redo();
                        ui.close();
                    }
                });
                ui.menu_button("View", |ui| {
                    if ui.button(format!("{}  Settings…", icon::GEAR)).clicked() {
                        self.show_settings = true;
                        ui.close();
                    }
                    ui.separator();
                    ui.checkbox(&mut self.show_signals, "Signals panel   ctrl-B");
                    ui.checkbox(&mut self.drawer, "Results / markers / log drawer   ctrl-J");
                    let mut on = self.listen_on;
                    if ui.checkbox(&mut on, "Listen for xschem (127.0.0.1:2020)").changed() {
                        if on {
                            self.listen(2020);
                        } else {
                            self.listen_on = false;
                        }
                    }
                    if ui.button("Clear previous run").clicked() {
                        self.clear_ghosts();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Fit   F").clicked() {
                        self.fit();
                        ui.close();
                    }
                    if ui.button("Zoom back   Backspace").clicked() {
                        self.zoom_back();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("New strip   N").clicked() {
                        self.new_strip();
                        ui.close();
                    }
                    if ui.button("Remove empty strips").clicked() {
                        self.remove_empty_strips();
                        ui.close();
                    }
                    if ui.button("Clear all traces").clicked() {
                        self.checkpoint();
                        self.strips = vec![Strip::default()];
                        self.cur_strip = 0;
                        self.markers.clear();
                        self.delta = None;
                        ui.close();
                    }
                    if ui.button("Clear markers").clicked() {
                        self.clear_markers();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("New tab   ctrl-T").clicked() {
                        self.new_page(None);
                        ui.close();
                    }
                    if ui.button("Duplicate tab").clicked() {
                        self.new_page(Some(self.page));
                        ui.close();
                    }
                    if ui.add_enabled(self.pages.len() > 1, egui::Button::new("Close tab   ctrl-W")).clicked() {
                        self.close_page(self.page);
                        ui.close();
                    }
                });
                ui.menu_button("Help", |ui| {
                    if ui.button("Keys and mouse   F1").clicked() {
                        self.show_help = true;
                        ui.close();
                    }
                    if ui.button("Calculator functions").clicked() {
                        self.show_funcs = true;
                        ui.close();
                    }
                });
                ui.separator();
                self.toolbar(ui, ctx);
            });
        });
    }

    /// The icon row: the things used every few seconds, so they are one click away.
    fn toolbar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        ui.spacing_mut().item_spacing.x = 3.0;
        let gap = |ui: &mut Ui| {
            ui.add_space(3.0);
            ui.separator();
            ui.add_space(3.0);
        };
        if tool_btn(ui, icon::FOLDER_OPEN, "Open raw file (ctrl-O)", false, true, None).clicked() {
            self.open_dialog();
        }
        if tool_btn(ui, icon::ARROW_CLOCKWISE, "Reload all files (ctrl-R)", false, !self.data.is_empty(), None).clicked() {
            (0..self.data.len()).for_each(|i| self.reload(i));
        }
        gap(ui);
        ui.add(TextEdit::singleline(&mut self.netlist).desired_width(160.0).min_size(egui::vec2(0.0, TOOL.y)).align(Align2::LEFT_CENTER).hint_text("netlist.cir"))
            .on_hover_text(if self.netlist.is_empty() { "Netlist to run with ngspice" } else { &self.netlist });
        if tool_btn(ui, icon::DOTS_THREE, "Choose netlist…", false, true, None).clicked() {
            self.pick_netlist();
        }
        if self.run_rx.is_some() {
            if tool_btn(ui, icon::STOP, "Stop ngspice", false, true, Some(Color32::from_rgb(235, 110, 110))).clicked()
                && let Some(c) = &self.run_cancel
            {
                c.cancel();
            }
        } else if tool_btn(ui, icon::PLAY, "Run ngspice (F5)", false, !self.netlist.trim().is_empty(), Some(Color32::from_rgb(110, 200, 110))).clicked() {
            self.start_run(PathBuf::from(self.netlist.trim()), ctx);
        }
        gap(ui);
        if tool_btn(ui, icon::SIDEBAR_SIMPLE, "Signals panel (ctrl-B)", self.show_signals, true, None).clicked() {
            self.show_signals = !self.show_signals;
        }
        if tool_btn(ui, icon::SQUARE_HALF_BOTTOM, "Results / markers / log drawer (ctrl-J)", self.drawer, true, None).clicked() {
            self.drawer = !self.drawer;
        }
        gap(ui);
        if tool_btn(ui, icon::CORNERS_OUT, "Fit all (F)", false, true, None).clicked() {
            self.fit();
        }
        if tool_btn(ui, icon::ARROW_U_UP_LEFT, "Zoom back (Backspace)", false, !self.zoom_hist.is_empty(), None).clicked() {
            self.zoom_back();
        }
        gap(ui);
        for (tool, glyph, tip) in [
            (Tool::V, icon::LINE_VERTICAL, "Vertical marker (V): reads every trace at x"),
            (Tool::H, icon::LINE_SEGMENT, "Horizontal marker (H): reads every crossing"),
            (Tool::P, icon::CROSSHAIR, "Point marker on a trace (M)"),
        ] {
            if tool_btn(ui, glyph, tip, self.place == Some(tool), true, None).clicked() {
                self.place = if self.place == Some(tool) { None } else { Some(tool) };
            }
        }
        if tool_btn(ui, icon::BROOM, "Clear markers (shift-D)", false, !self.markers.is_empty(), None).clicked() {
            self.clear_markers();
        }
        gap(ui);
        if tool_btn(ui, icon::GEAR, "Settings", self.show_settings, true, None).clicked() {
            self.show_settings = !self.show_settings;
        }
        if tool_btn(ui, icon::QUESTION, "Keys and mouse (F1)", self.show_help, true, None).clicked() {
            self.show_help = !self.show_help;
        }
    }

    fn open_dialog(&mut self) {
        for p in rfd::FileDialog::new().add_filter("ngspice raw", &["raw"]).add_filter("all", &["*"]).pick_files().unwrap_or_default() {
            self.open(&p);
        }
    }

    fn pick_netlist(&mut self) {
        if let Some(p) = rfd::FileDialog::new().add_filter("netlist", &["cir", "sp", "spi", "net", "ckt", "spice"]).pick_file() {
            self.netlist = p.display().to_string();
        }
    }

    /// Raw files dropped on the window open; a dropped netlist is selected and run.
    fn dropped_files(&mut self, ctx: &egui::Context) {
        let paths: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        for p in paths {
            if is_netlist(&p) {
                self.netlist = p.display().to_string();
                self.start_run(p, ctx);
            } else {
                self.open(&p);
            }
        }
    }

    fn new_strip(&mut self) {
        self.strips.push(Strip::default());
        self.cur_strip = self.strips.len() - 1;
    }

    fn page_tabs(&mut self, ui: &mut Ui) {
        let mut action: Option<(usize, u8)> = None; // 0 switch, 1 close, 2 duplicate, 3 rename
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.x = 2.0;
            for i in 0..self.pages.len() {
                if self.renaming == Some(i) {
                    let r = ui.add(TextEdit::singleline(&mut self.pages[i].name).desired_width(110.0));
                    r.request_focus();
                    if r.lost_focus() || ui.input(|i| i.key_pressed(Key::Enter)) {
                        self.renaming = None;
                        if self.pages[i].name.trim().is_empty() {
                            self.pages[i].name = format!("Page {}", i + 1);
                        }
                    }
                    continue;
                }
                let r = ui.add(egui::Button::selectable(i == self.page, &self.pages[i].name));
                if r.clicked() {
                    action = Some((i, 0));
                }
                if r.middle_clicked() {
                    action = Some((i, 1));
                }
                if r.double_clicked() {
                    action = Some((i, 3));
                }
                r.context_menu(|ui| {
                    if ui.button("Rename").clicked() {
                        action = Some((i, 3));
                        ui.close();
                    }
                    if ui.button("Duplicate").clicked() {
                        action = Some((i, 2));
                        ui.close();
                    }
                    if ui.button("Close").clicked() {
                        action = Some((i, 1));
                        ui.close();
                    }
                });
                if i == self.page && ui.small_button(icon::X).on_hover_text("Close tab (ctrl-W)").clicked() {
                    action = Some((i, 1));
                }
            }
            if ui.small_button(icon::PLUS).on_hover_text("New tab (ctrl-T)").clicked() {
                action = Some((self.pages.len(), 4));
            }
        });
        match action {
            Some((i, 0)) => self.switch_page(i),
            Some((i, 1)) => self.close_page(i),
            Some((i, 2)) => self.new_page(Some(i)),
            Some((i, 3)) => self.renaming = Some(i),
            Some((_, 4)) => self.new_page(None),
            _ => {}
        }
    }

    fn browser(&mut self, ui: &mut Ui) {
        ui.add_space(2.0);
        ui.add(TextEdit::singleline(&mut self.filter).hint_text(format!("{}  filter signals", icon::MAGNIFYING_GLASS)).desired_width(f32::INFINITY));
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.spacing_mut().indent = 12.0;
        let mut action: Option<(String, usize, String, PlotMode)> = None;
        let mut insert: Option<String> = None;
        let mut reload = None;
        let mut close = None;
        let filter = self.filter.to_ascii_lowercase();
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            if !self.def_order.is_empty() && !self.data.is_empty() {
                egui::CollapsingHeader::new(RichText::new("Definitions").strong()).default_open(true).show(ui, |ui| {
                    let mut del = None;
                    for n in &self.def_order {
                        let body = self.defs.get(&n.to_ascii_lowercase()).cloned().unwrap_or_default();
                        let r = ui.selectable_label(false, n.as_str()).on_hover_text(format!("{n} = {body}"));
                        let (f, p) = (self.sel.0, self.data[self.sel.0].plots[self.sel.1].id.clone());
                        if r.clicked() {
                            if ui.input(|i| i.modifiers.command) {
                                insert = Some(n.clone());
                            } else {
                                let mode = if ui.input(|i| i.modifiers.shift) { PlotMode::NewStrip } else { PlotMode::Here };
                                action = Some((n.clone(), f, p.clone(), mode));
                            }
                        }
                        r.context_menu(|ui| {
                            if ui.button("Edit in calculator").clicked() {
                                insert = Some(format!("{n} = {body}"));
                                ui.close();
                            }
                            if ui.button("Delete").clicked() {
                                del = Some(n.clone());
                                ui.close();
                            }
                        });
                    }
                    if let Some(n) = del {
                        self.defs.remove(&n.to_ascii_lowercase());
                        self.def_order.retain(|x| *x != n);
                        self.refresh();
                    }
                });
            }
            for (fi, d) in self.data.iter().enumerate() {
                let h = egui::CollapsingHeader::new(RichText::new(d.file_name()).strong())
                    .id_salt(("file", fi))
                    .default_open(true)
                    .show(ui, |ui| {
                        let nplots = d.plots.len();
                        for (pi, p) in d.plots.iter().enumerate() {
                            let title = format!(
                                "{} · {}{}",
                                p.id,
                                p.plotname,
                                if p.members.len() > 1 { format!(" ({} runs)", p.members.len()) } else { String::new() }
                            );
                            let is_sel = self.sel == (fi, pi);
                            let title = if is_sel { RichText::new(title).color(Color32::from_rgb(140, 190, 255)) } else { RichText::new(title) };
                            egui::CollapsingHeader::new(title)
                                .id_salt(("plot", fi, pi))
                                .default_open(pi + 1 == nplots || !filter.is_empty())
                                .show(ui, |ui| {
                                    let mut tree = Node::default();
                                    let skip_x = p.members.iter().all(|m| m.x.len() > 1);
                                    for (vi, v) in p.vars.iter().enumerate() {
                                        if (vi == 0 && skip_x) || (!filter.is_empty() && !v.name.to_ascii_lowercase().contains(&filter)) {
                                            continue;
                                        }
                                        tree.insert(&v.name, vi);
                                    }
                                    tree.show(ui, &format!("{fi}/{pi}"), &mut |ui, vi| {
                                        let name = &p.vars[vi].name;
                                        let q = quote(name);
                                        let leaf = leaf_name(name);
                                        // An operating point has one value per signal: show it instead of a plot.
                                        let text = if skip_x {
                                            leaf
                                        } else {
                                            let c = p.members[0].cols[vi].get(0);
                                            let u = units::kind_unit(&p.vars[vi].kind);
                                            let v = if c.im == 0.0 { eng(c.re, u) } else { format!("{} @ {:.1}°", eng(c.norm(), u), c.arg().to_degrees()) };
                                            format!("{leaf}   {v}")
                                        };
                                        let r = ui.selectable_label(false, text).on_hover_text(format!("{name} ({})", p.vars[vi].kind));
                                        let def = if p.complex { format!("db20({q})") } else { q.clone() };
                                        if r.clicked() {
                                            let m = ui.input(|i| i.modifiers);
                                            if m.command {
                                                insert = Some(q.clone());
                                            } else {
                                                let mode = if m.shift { PlotMode::NewStrip } else { PlotMode::Here };
                                                action = Some((def.clone(), fi, p.id.clone(), mode));
                                            }
                                        }
                                        r.context_menu(|ui| {
                                            let opts: &[(&str, String)] = if p.complex {
                                                &[
                                                    ("dB20", format!("db20({q})")),
                                                    ("phase (deg)", format!("phase({q})")),
                                                    ("phase unwrapped", format!("phaseUnwrap({q})")),
                                                    ("magnitude", format!("mag({q})")),
                                                    ("real", format!("real({q})")),
                                                    ("imaginary", format!("imag({q})")),
                                                ]
                                            } else {
                                                &[("plot", q.clone()), ("derivative", format!("deriv({q})")), ("integral", format!("integ({q})"))]
                                            };
                                            for (label, e) in opts {
                                                if ui.button(*label).clicked() {
                                                    action = Some((e.clone(), fi, p.id.clone(), PlotMode::Here));
                                                    ui.close();
                                                }
                                            }
                                            if p.complex && ui.button("dB + phase (Bode, new strips)").clicked() {
                                                action = Some((format!("db20({q})"), fi, p.id.clone(), PlotMode::NewStrip));
                                                insert = Some(format!("\u{0}{}", q)); // marker: also add phase strip
                                                ui.close();
                                            }
                                            if ui.button("plot in new strip").clicked() {
                                                action = Some((def.clone(), fi, p.id.clone(), PlotMode::NewStrip));
                                                ui.close();
                                            }
                                            if ui.button("insert name in calculator").clicked() {
                                                insert = Some(q.clone());
                                                ui.close();
                                            }
                                        });
                                    });
                                });
                        }
                    });
                h.header_response.context_menu(|ui| {
                    if ui.button("Reload").clicked() {
                        reload = Some(fi);
                        ui.close();
                    }
                    if ui.button("Close").clicked() {
                        close = Some(fi);
                        ui.close();
                    }
                });
            }
        });
        if let Some(i) = reload {
            self.reload(i);
        }
        if let Some(i) = close {
            self.close_file(i);
        }
        let bode = insert.as_ref().is_some_and(|s| s.starts_with('\u{0}'));
        if let Some((expr, f, p, mode)) = action {
            if let Some(pi) = self.data.get(f).and_then(|d| d.plot(&p)) {
                self.sel = (f, pi);
            }
            if self.add_trace(&expr, f, &p, mode) && bode {
                let q = insert.as_ref().unwrap()[1..].to_string();
                self.add_trace(&format!("phaseUnwrap({q})"), f, &p, PlotMode::NewStrip);
            }
        }
        if let Some(s) = insert.filter(|_| !bode) {
            self.insert_calc(&s);
        }
    }

    fn close_file(&mut self, i: usize) {
        self.forget_undo(); // snapshots name files by index
        self.data.remove(i);
        let fix = |strips: &mut Vec<Strip>, markers: &mut Vec<Marker>| {
            for s in strips.iter_mut() {
                s.traces.retain(|t| t.file != i);
                for t in &mut s.traces {
                    if t.file > i && t.file != usize::MAX {
                        t.file -= 1;
                    }
                }
            }
            let live: Vec<u64> = strips.iter().flat_map(|s| &s.traces).map(|t| t.id).collect();
            markers.retain(|m| !matches!(m.kind, MKind::P { trace, .. } if !live.contains(&trace)));
        };
        fix(&mut self.strips, &mut self.markers);
        for p in &mut self.pages {
            fix(&mut p.strips, &mut p.markers);
        }
        // Measures keep their limits; one of the closed file reports "file not open".
        for m in &mut self.measures {
            m.file = match m.file {
                f if f == i => usize::MAX,
                f if f > i && f != usize::MAX => f - 1,
                f => f,
            };
        }
        self.pending_reload.clear();
        self.sel = if self.data.is_empty() { (0, 0) } else { (0, self.data[0].plots.len() - 1) };
        self.refresh();
    }

    /// Bottom drawer: calculator history, marker table, ngspice log.
    fn drawer_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Calc, format!("{} Results", icon::FUNCTION));
            let fails = self.failed_measures();
            let ml = format!("{} Measures ({}{})", icon::CHECK_SQUARE, self.measures.len(), if fails > 0 { format!(", {fails} fail") } else { String::new() });
            ui.selectable_value(&mut self.tab, Tab::Measures, if fails > 0 { RichText::new(ml).color(FAIL) } else { RichText::new(ml) });
            ui.selectable_value(&mut self.tab, Tab::Markers, format!("{} Markers ({})", icon::MAP_PIN, self.markers.len()));
            ui.selectable_value(
                &mut self.tab,
                Tab::Log,
                format!("{} ngspice log{}", icon::TERMINAL_WINDOW, if self.run_rx.is_some() { " (running)" } else { "" }),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button(icon::X).on_hover_text("Hide drawer (ctrl-J)").clicked() {
                    self.drawer = false;
                }
            });
        });
        ui.separator();
        match self.tab {
            Tab::Calc => self.results_ui(ui),
            Tab::Measures => self.measures_ui(ui),
            Tab::Markers => self.markers_ui(ui),
            Tab::Log => {
                egui::ScrollArea::both().stick_to_bottom(true).auto_shrink([false; 2]).show(ui, |ui| {
                    for l in &self.run_log {
                        ui.label(RichText::new(l).monospace().small());
                    }
                });
            }
        }
    }

    /// One line under the plot: context, expression, last result.
    fn calc_bar(&mut self, ui: &mut Ui) {
        let mut mode = None;
        let mut input = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon::CALCULATOR).size(16.0)).on_hover_text("Calculator (E)");
            if self.data.is_empty() {
                ui.add_enabled(false, TextEdit::singleline(&mut String::new()).hint_text("open a raw file to use the calculator").desired_width(f32::INFINITY));
                return;
            }
            let d = &self.data[self.sel.0];
            let p = &d.plots[self.sel.1];
            let many = self.data.len() > 1;
            let cur = if many { format!("{}:{}", d.file_name(), p.id) } else { p.id.clone() };
            egui::ComboBox::from_id_salt("ctx")
                .selected_text(RichText::new(cur).small())
                .width(70.0)
                .show_ui(ui, |ui| {
                    for (fi, d) in self.data.iter().enumerate() {
                        for (pi, p) in d.plots.iter().enumerate() {
                            ui.selectable_value(&mut self.sel, (fi, pi), format!("{} : {} · {}", d.file_name(), p.id, p.plotname));
                        }
                    }
                })
                .response
                .on_hover_text("Plot the expression's names refer to");
            let last = self.results.last().cloned();
            let res_w = last.as_ref().map_or(0.0, |(_, r, ..)| (r.chars().count().min(48) as f32 * 7.5 + 20.0).min(ui.available_width() * 0.4));
            let w = (ui.available_width() - res_w - 70.0).max(120.0);
            let r = ui.add(
                TextEdit::singleline(&mut self.calc)
                    .id_salt("calc_input")
                    .font(TextStyle::Monospace)
                    .desired_width(w)
                    .hint_text("db20(v(out)/v(in))  ·  gain = v(out)/v(in)  ·  phaseMargin(v(out))  ·  cross(v(out), 0.5, 1, 'rise')"),
            );
            if ui.button(icon::ARROW_RIGHT).on_hover_text("Plot (Enter) · shift-Enter: new strip · ctrl-Enter: value only").clicked() {
                mode = Some(PlotMode::Here);
            }
            if let Some((src, res, err, _)) = last {
                let color = if err { Color32::from_rgb(255, 120, 120) } else { Color32::from_gray(220) };
                let shown: String = if res.chars().count() > 48 { res.chars().take(47).collect::<String>() + "…" } else { res.clone() };
                let l = ui
                    .add(egui::Label::new(RichText::new(shown).monospace().color(color)).sense(Sense::click()))
                    .on_hover_text(format!("{src}\n= {res}\n\nclick: copy · all results in the drawer (ctrl-J)"));
                if l.clicked() {
                    ui.ctx().copy_text(res);
                }
            }
            input = Some(r);
        });
        let Some(r) = input else { return };
        if self.focus_calc {
            r.request_focus();
            self.focus_calc = false;
        }
        if r.has_focus() || r.lost_focus() {
            let (enter, up, down, esc, m) = ui.input(|i| {
                (i.key_pressed(Key::Enter), i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown), i.key_pressed(Key::Escape), i.modifiers)
            });
            if enter {
                mode = Some(if m.command { PlotMode::EvalOnly } else if m.shift { PlotMode::NewStrip } else { PlotMode::Here });
                r.request_focus();
            }
            if esc {
                r.surrender_focus();
            }
            if (up || down) && !self.history.is_empty() {
                let n = self.history.len();
                let p = match (self.hist_pos, up) {
                    (None, true) => Some(n - 1),
                    (None, false) => None,
                    (Some(p), true) => Some(p.saturating_sub(1)),
                    (Some(p), false) => Some((p + 1).min(n - 1)),
                };
                if let Some(p) = p {
                    self.hist_pos = Some(p);
                    self.calc = self.history[p].clone();
                }
            }
        }
        // Completion of the identifier being typed, in a popup above the input.
        let prefix: String = self.calc.chars().rev().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<Vec<_>>().into_iter().rev().collect();
        if prefix.len() >= 2 && r.has_focus() {
            let pl = prefix.to_ascii_lowercase();
            let p = &self.data[self.sel.0].plots[self.sel.1];
            let mut sugg: Vec<(String, String)> = funcs::FUNCS
                .iter()
                .filter(|f| f.0.starts_with(&pl))
                .map(|f| (f.1.to_string(), format!("{}(", f.1.split('(').next().unwrap())))
                .collect();
            sugg.extend(
                p.vars
                    .iter()
                    .map(|v| leaf_inner(&v.name))
                    .filter(|n| n.to_ascii_lowercase().starts_with(&pl))
                    .map(|n| (n.to_string(), n.to_string())),
            );
            sugg.extend(self.def_order.iter().filter(|n| n.to_ascii_lowercase().starts_with(&pl)).map(|n| (n.clone(), n.clone())));
            sugg.truncate(10);
            if !sugg.is_empty() {
                egui::Area::new(egui::Id::unique("calc_sugg"))
                    .order(egui::Order::Foreground)
                    .pivot(Align2::LEFT_BOTTOM)
                    .fixed_pos(r.rect.left_top() - vec2(0.0, 2.0))
                    .show(ui.ctx(), |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            for (label, ins) in sugg {
                                if ui.selectable_label(false, RichText::new(label).monospace()).clicked() {
                                    let keep = self.calc.len() - prefix.len();
                                    self.calc.truncate(keep);
                                    self.calc.push_str(&ins);
                                    self.focus_calc = true;
                                }
                            }
                        });
                    });
            }
        }
        if let Some(m) = mode {
            self.submit(m);
        }
    }

    fn results_ui(&mut self, ui: &mut Ui) {
        let mut edit = None;
        let mut act: Option<(u8, String)> = None;
        if self.results.is_empty() {
            ui.label(RichText::new("Results of the calculator appear here. Scalars (bandwidth, cross, phaseMargin ...) print; waveforms plot.").small());
        }
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            for (src, res, err, runs) in self.results.iter().rev() {
                if *runs {
                    ui.horizontal(|ui| {
                        for (k, label, tip) in [
                            (0, "plot vs sweep", "sweep(): the value of each run against the swept parameter"),
                            (1, "histogram", "histogram(): distribution over the runs"),
                            (2, "mean, σ", "mean() and stddev() over the runs"),
                        ] {
                            if ui.small_button(label).on_hover_text(tip).clicked() {
                                act = Some((k, src.clone()));
                            }
                        }
                    });
                }
                let color = if *err { Color32::from_rgb(255, 120, 120) } else { ui.visuals().text_color() };
                let r = ui.add(egui::Label::new(RichText::new(format!("{src}\n    = {res}")).monospace().color(color)).sense(Sense::click()));
                let r = r.on_hover_text("click: copy result · right-click: edit expression");
                if r.clicked() {
                    ui.ctx().copy_text(res.clone());
                }
                if r.secondary_clicked() {
                    edit = Some(src.clone());
                }
            }
        });
        if let Some(e) = edit {
            self.calc = e;
            self.focus_calc = true;
        }
        if let Some((k, src)) = act {
            // A definition's source is "name = expr": its name stands for it.
            let e = match split_def(&src) {
                (Some(n), _) => n.to_string(),
                (None, e) => e.to_string(),
            };
            let (file, plot) = (self.sel.0, self.data[self.sel.0].plots[self.sel.1].id.clone());
            match k {
                0 => _ = self.add_trace(&format!("sweep({e})"), file, &plot, PlotMode::NewStrip),
                1 => _ = self.add_trace(&format!("histogram({e})"), file, &plot, PlotMode::NewStrip),
                _ => {
                    self.calc_result(file, &plot, &format!("mean({e})"));
                    self.calc_result(file, &plot, &format!("stddev({e})"));
                }
            }
        }
    }

    fn measures_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let src = self.calc.trim().to_string();
            if ui
                .add_enabled(!src.is_empty() && !self.data.is_empty(), egui::Button::new(format!("{} Add the calculator expression", icon::PLUS)))
                .on_hover_text("Measured in the calculator's file and plot, again after every reload or run")
                .clicked()
            {
                let plot = self.data[self.sel.0].plots[self.sel.1].id.clone();
                self.measures.push(Measure { expr: src, file: self.sel.0, plot, ..Default::default() });
                self.recheck();
            }
            ui.label(RichText::new("Limits take SPICE suffixes (1meg, 2.5u); leave empty for none. Saved with the session; `ngmog check` runs them.").small());
        });
        let mut changed = false;
        let mut del = None;
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            egui::Grid::new("measures").striped(true).num_columns(6).show(ui, |ui| {
                for h in ["Expression", "min", "max", "Result", "", ""] {
                    ui.label(RichText::new(h).strong());
                }
                ui.end_row();
                for (i, m) in self.measures.iter_mut().enumerate() {
                    for (f, w) in [(&mut m.expr, 280.0), (&mut m.lo, 70.0), (&mut m.hi, 70.0)] {
                        let r = ui.add_sized([w, 20.0], egui::TextEdit::singleline(f).font(egui::TextStyle::Monospace));
                        changed |= r.lost_focus();
                    }
                    let o = self.measure_out.get(i);
                    let text = o.map_or("", |o| o.text.as_str());
                    let (word, color) = match o.and_then(|o| o.pass) {
                        Some(true) => ("PASS", PASS),
                        Some(false) => ("FAIL", FAIL),
                        None => ("", Color32::GRAY),
                    };
                    ui.label(RichText::new(text).monospace()).on_hover_text(text);
                    ui.label(RichText::new(word).strong().color(color));
                    if ui.small_button(icon::TRASH).on_hover_text("Delete").clicked() {
                        del = Some(i);
                    }
                    ui.end_row();
                }
            });
        });
        if let Some(i) = del {
            self.measures.remove(i);
            changed = true;
        }
        if changed {
            self.recheck();
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        let before = self.cfg.clone();
        let mut open = self.show_settings;
        egui::Window::new("Settings").open(&mut open).resizable(false).show(ctx, |ui| {
            egui::Grid::new("settings").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                ui.label("Theme");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.cfg.light, false, format!("{} Dark", icon::MOON));
                    ui.selectable_value(&mut self.cfg.light, true, format!("{} Light", icon::SUN));
                });
                ui.end_row();
                ui.label("Interface size");
                ui.add(egui::Slider::new(&mut self.cfg.scale, 0.75..=2.0).step_by(0.05).custom_formatter(|v, _| format!("{:.0} %", v * 100.0)))
                    .on_hover_text("Text, icons and panels. ctrl + / ctrl - also change it.");
                ui.end_row();
                ui.label("Trace width");
                ui.add(egui::Slider::new(&mut self.cfg.line, 0.5..=4.0).step_by(0.1).suffix(" px"));
                ui.end_row();
                ui.label("After a reload");
                ui.checkbox(&mut self.cfg.ghosts, "keep the previous run, faintly");
                ui.end_row();
            });
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Defaults").clicked() {
                    self.cfg = Settings::default();
                }
                ui.label(RichText::new("Saved in ~/.config/ngmog").small().weak());
            });
        });
        self.show_settings = open;
        if self.cfg != before {
            if self.cfg.scale != before.scale {
                ctx.set_zoom_factor(self.cfg.scale);
            }
            if before.ghosts && !self.cfg.ghosts {
                self.clear_ghosts();
            }
            if let Err(e) = self.cfg.save() {
                self.status = format!("Settings not saved: {e:#}");
            }
        }
    }

    /// The selected marker: name, exact position, colour.
    fn marker_window(&mut self, ctx: &egui::Context) {
        let Some(i) = self.sel_marker.and_then(|id| self.markers.iter().position(|m| m.id == id)) else {
            self.sel_marker = None;
            return;
        };
        // What the position means, its unit, a drag speed and (point markers) the y read there.
        let (what, unit, span, info) = match &self.markers[i].kind {
            MKind::V { dom, .. } => {
                let s = (0..self.strips.len()).find(|&s| self.dom(s) == *dom);
                ("x", x_unit(dom).to_string(), s.and_then(|s| self.xview(s)).map_or(1.0, |v| v.x1 - v.x0), String::new())
            }
            MKind::H { strip, .. } => {
                let yv = self.yview(*strip);
                ("y", self.strip_unit(*strip), yv.y1 - yv.y0, String::new())
            }
            MKind::P { trace, member, x } => match self.curve_of(*trace, *member) {
                Some((s, t, c)) => (
                    "x",
                    x_unit(&t.xname).to_string(),
                    self.xview(s).map_or(1.0, |v| v.x1 - v.x0),
                    format!("{}   y = {}", trace_label(t, c), eng(c.y_at(*x), &t.unit)),
                ),
                None => ("x", String::new(), 1.0, String::new()),
            },
        };
        let default = self.th().marker;
        let id = self.markers[i].id;
        let others: Vec<(u64, String)> = self.markers.iter().filter(|m| m.id != id).map(|m| (m.id, m.name.clone())).collect();
        let mut delta_to = self.delta.filter(|d| d.0 == id).map(|d| d.1);
        let delta_was = delta_to;
        let pos = self.plot_rects.first().map(|r| r.right_top() + vec2(-250.0, 8.0));
        let mut open = true;
        let mut delete = false;
        let pre = self.snap();
        let mut edited = false;
        let m = &mut self.markers[i];
        let mut w = egui::Window::new(format!("Marker {}", m.name)).id(egui::Id::unique("marker_edit")).open(&mut open).resizable(false).collapsible(false);
        if let Some(p) = pos {
            w = w.default_pos(p);
        }
        w.show(ctx, |ui| {
            egui::Grid::new("marker_edit_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Name");
                edited |= ui.add(TextEdit::singleline(&mut m.name).desired_width(120.0)).gained_focus();
                ui.end_row();
                ui.label(what);
                let v = match &mut m.kind {
                    MKind::V { x, .. } | MKind::P { x, .. } => x,
                    MKind::H { y, .. } => y,
                };
                let u = unit.clone();
                let r = ui.add(
                    egui::DragValue::new(v)
                        .speed((span.abs() / 400.0).max(f64::MIN_POSITIVE))
                        .custom_formatter(move |v, _| eng(v, &u))
                        .custom_parser(|t| {
                            let t = t.trim().trim_end_matches(unit.as_str()).trim().replace('µ', "u");
                            parse_number(&t)
                        }),
                )
                .on_hover_text("Drag, or click and type a value such as 1.5u");
                edited |= r.drag_started() || r.gained_focus();
                ui.end_row();
                if !info.is_empty() {
                    ui.label("on");
                    ui.label(RichText::new(&info).monospace());
                    ui.end_row();
                }
                ui.label("Colour");
                ui.horizontal(|ui| {
                    let mut c = m.color.map_or(default, |[r, g, b]| Color32::from_rgb(r, g, b));
                    if ui.color_edit_button_srgba(&mut c).changed() {
                        m.color = Some([c.r(), c.g(), c.b()]);
                        edited = true;
                    }
                    if m.color.is_some() && ui.small_button("theme").clicked() {
                        m.color = None;
                        edited = true;
                    }
                });
                ui.end_row();
                if !others.is_empty() {
                    ui.label("Difference to");
                    let shown = delta_to.and_then(|d| others.iter().find(|o| o.0 == d)).map_or("none", |o| o.1.as_str());
                    egui::ComboBox::from_id_salt("delta_to").selected_text(shown).show_ui(ui, |ui| {
                        ui.selectable_value(&mut delta_to, None, "none");
                        for (oid, n) in &others {
                            ui.selectable_value(&mut delta_to, Some(*oid), n);
                        }
                    });
                    ui.end_row();
                }
            });
            ui.label(RichText::new("arrows move · ctrl-click another: difference").small().weak());
            if ui.button(format!("{}  Delete", icon::TRASH)).clicked() {
                delete = true;
            }
        });
        if edited || delete || delta_to != delta_was {
            // A colour drag is many changes: one undo step.
            if self.undo_burst.elapsed() > Duration::from_millis(700) {
                self.push_undo(pre);
            }
            self.undo_burst = Instant::now();
        }
        if delta_to != delta_was {
            self.delta = delta_to.map(|t| (id, t));
        }
        if delete {
            self.markers.retain(|m| m.id != id);
        }
        if delete || !open {
            self.sel_marker = None;
        }
    }

    fn markers_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("V vertical · H horizontal · M point · click selects · ctrl-click another: difference · drag or arrows move · Del deletes").small());
            if ui.button("Copy table").clicked() {
                let t: String = self.marker_rows().iter().map(|r| r.1.join("\t") + "\n").collect();
                ui.ctx().copy_text(format!("marker\ttrace\tx\ty\n{t}"));
            }
            if ui.button("Clear markers").clicked() {
                self.clear_markers();
            }
        });
        let rows = self.marker_rows();
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            egui::Grid::new("markers").striped(true).num_columns(4).min_col_width(80.0).show(ui, |ui| {
                for h in ["Marker", "Trace", "X", "Y"] {
                    ui.label(RichText::new(h).strong());
                }
                ui.end_row();
                for (id, r) in rows {
                    let [name, rest @ ..] = r;
                    if ui.selectable_label(id != 0 && self.sel_marker == Some(id), RichText::new(name).monospace()).clicked() && id != 0 {
                        self.sel_marker = Some(id);
                    }
                    for c in rest {
                        ui.label(RichText::new(c).monospace());
                    }
                    ui.end_row();
                }
            });
        });
    }

    fn windows(&mut self, ctx: &egui::Context) {
        self.settings_window(ctx);
        self.marker_window(ctx);
        egui::Window::new("Keys and mouse").open(&mut self.show_help).resizable(false).show(ctx, |ui| {
            egui::Grid::new("keys").striped(true).show(ui, |ui| {
                for (k, v) in KEYS {
                    ui.label(RichText::new(*k).monospace().strong());
                    ui.label(*v);
                    ui.end_row();
                }
            });
        });
        let mut ins = None;
        egui::Window::new("Calculator functions").open(&mut self.show_funcs).default_size([560.0, 480.0]).show(ctx, |ui| {
            ui.label(RichText::new(
                "Names: v(out), i(vdd), v(a,b), bare node names, \"odd names\", plot:v(x), \"file.raw:plot:v(x)\".  \
                 Numbers take SPICE suffixes (2.2u, 10meg). Phase is in degrees. On a sweep family every function \
                 applies per run. Define with  name = expr ;  delete with  name = .",
            ).small());
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::Grid::new("funcs").striped(true).show(ui, |ui| {
                    for (name, sig, desc) in funcs::FUNCS {
                        if ui.link(RichText::new(*sig).monospace()).on_hover_text("insert").clicked() {
                            let n = sig.split('(').next().unwrap_or(name);
                            ins = Some(format!("{n}("));
                        }
                        ui.label(*desc);
                        ui.end_row();
                    }
                });
            });
        });
        if let Some(s) = ins {
            self.insert_calc(&s);
        }
        if let Some(id) = self.stats {
            let Some((title, rows)) = self.stats_rows(id) else {
                self.stats = None;
                return;
            };
            let mut open = true;
            egui::Window::new("Statistics").id(egui::Id::unique("stats")).open(&mut open).default_width(620.0).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&title).small());
                    if ui.small_button(format!("{} Copy", icon::COPY)).clicked() {
                        let t: String = rows.iter().map(|r| r.join("\t") + "\n").collect();
                        ui.ctx().copy_text(format!("trace\tavg\trms\tmin\tmax\tpp\tintegral\n{t}"));
                    }
                });
                egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                    egui::Grid::new("stats_grid").striped(true).num_columns(7).show(ui, |ui| {
                        for h in ["", "avg", "rms", "min", "max", "pp", "integral"] {
                            ui.label(RichText::new(h).strong());
                        }
                        ui.end_row();
                        for r in &rows {
                            for c in r {
                                ui.label(RichText::new(c).monospace());
                            }
                            ui.end_row();
                        }
                    });
                });
                ui.label(RichText::new("Follows zoom and pan. avg and rms are weighted by x.").small().weak());
            });
            if !open {
                self.stats = None;
            }
        }
    }

    fn hotkeys(&mut self, ctx: &egui::Context) {
        // Window-level shortcuts work even while typing in the calculator.
        let (o, b, j, t, w, pgup, pgdn) = ctx.input_mut(|i| {
            use egui::{KeyboardShortcut as K, Modifiers as M};
            (
                i.consume_shortcut(&K::new(M::COMMAND, Key::O)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::B)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::J)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::T)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::W)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::PageUp)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::PageDown)),
            )
        });
        if o {
            self.open_dialog();
        }
        if b {
            self.show_signals = !self.show_signals;
        }
        if j {
            self.drawer = !self.drawer;
        }
        if t {
            self.new_page(None);
        }
        if w && self.pages.len() > 1 {
            self.close_page(self.page);
        }
        if pgup && self.page > 0 {
            self.switch_page(self.page - 1);
        }
        if pgdn {
            self.switch_page(self.page + 1);
        }
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let (keys, m) = ctx.input(|i| {
            let k: Vec<Key> = [
                Key::V, Key::H, Key::M, Key::D, Key::F, Key::N, Key::E, Key::R, Key::Delete, Key::Backspace, Key::F1, Key::F5,
                Key::Escape, Key::Z, Key::Y, Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown,
            ]
            .into_iter()
            .filter(|k| i.key_pressed(*k))
            .collect();
            (k, i.modifiers)
        });
        let hover = self.hover;
        for k in keys {
            match k {
                Key::F1 => self.show_help = !self.show_help,
                Key::Z if m.command && m.shift => self.redo(),
                Key::Z if m.command => self.undo(),
                Key::Y if m.command => self.redo(),
                Key::F5 if !self.netlist.trim().is_empty() => self.start_run(PathBuf::from(self.netlist.trim()), ctx),
                Key::R if m.command => (0..self.data.len()).for_each(|i| self.reload(i)),
                Key::F => self.fit(),
                Key::Backspace => self.zoom_back(),
                Key::N => self.new_strip(),
                Key::E => self.focus_calc = true,
                Key::Escape => {
                    self.box_start = None;
                    self.selected = None;
                    self.sel_marker = None;
                    self.place = None;
                }
                Key::Delete => {
                    if let Some(id) = self.sel_marker.take() {
                        self.delete_marker(id);
                    } else if let Some(id) = self.selected {
                        self.remove_trace(id);
                    }
                }
                Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown => {
                    let step = if m.shift { 10.0 } else { 1.0 };
                    let (dx, dy) = match k {
                        Key::ArrowLeft => (-step, 0.0),
                        Key::ArrowRight => (step, 0.0),
                        Key::ArrowUp => (0.0, -step),
                        _ => (0.0, step),
                    };
                    if self.sel_marker.is_some() {
                        self.checkpoint_burst();
                    }
                    self.nudge_marker(dx, dy);
                }
                Key::D if m.shift => self.clear_markers(),
                Key::D => {
                    if let Some(id) = hover.and_then(|h| self.marker_at(h.pos)) {
                        self.delete_marker(id);
                    }
                }
                Key::V | Key::H | Key::M => {
                    let tool = match k {
                        Key::V => Tool::V,
                        Key::H => Tool::H,
                        _ => Tool::P,
                    };
                    if let Some(h) = hover {
                        self.place_marker(tool, h, k == Key::M && m.shift);
                    }
                }
                _ => {}
            }
        }
    }

    fn marker_at(&self, p: Pos2) -> Option<u64> {
        let yvs: Vec<YView> = (0..self.strips.len()).map(|i| self.yview(i)).collect();
        self.hit_marker(p, &self.plot_rects, &yvs)
    }

    /// Put a marker at the pointer. Point markers snap to the selected trace if it
    /// is in this strip, else the nearest one; `peak` moves it to the visible maximum.
    fn place_marker(&mut self, tool: Tool, h: Hover, peak: bool) {
        match tool {
            Tool::V => return self.new_marker("M", MKind::V { x: h.x, dom: self.dom(h.strip) }),
            Tool::H => return self.new_marker("H", MKind::H { strip: h.strip, y: h.y }),
            _ => {}
        }
        let Some(r) = self.plot_rects.get(h.strip).copied() else { return };
        let yv = self.yview(h.strip);
        let sel = self.selected.and_then(|id| self.find_trace(id)).filter(|(s, _)| *s == h.strip).map(|(_, t)| (t.id, 0));
        let near = self.nearest_curve(h.strip, h.pos, r, &yv).map(|(id, k, _)| (id, k));
        let Some((trace, member)) = near.filter(|n| sel.is_none_or(|s| s.0 == n.0)).or(sel) else {
            self.status = "No trace under the pointer".into();
            return;
        };
        let mut x = h.x;
        if peak
            && let Some((s, _, c)) = self.curve_of(trace, member)
            && let Some(xv) = self.xview(s)
        {
            let (a, b) = (xv.x0.min(xv.x1), xv.x0.max(xv.x1));
            let mut best = (f64::NEG_INFINITY, x);
            for (xi, yi) in c.x.iter().zip(c.y.iter()) {
                if *xi >= a && *xi <= b && *yi > best.0 {
                    best = (*yi, *xi);
                }
            }
            x = best.1;
        }
        let kind = MKind::P { trace, member, x };
        self.new_marker("P", kind);
    }

    /// Remember the zoom before a change, so "back" can restore it. Bursts (wheel,
    /// drag) are one step: nothing is pushed within 0.7 s of the last push.
    fn push_zoom(&mut self, burst: bool) {
        if burst && self.zoom_pushed.elapsed() < Duration::from_millis(700) {
            self.zoom_pushed = Instant::now();
            return;
        }
        self.zoom_pushed = Instant::now();
        self.zoom_hist.push((self.xv.clone(), self.strips.iter().map(|s| s.y_manual).collect()));
        if self.zoom_hist.len() > 50 {
            self.zoom_hist.remove(0);
        }
    }

    fn zoom_back(&mut self) {
        if let Some((xv, ys)) = self.zoom_hist.pop() {
            self.xv = xv;
            for (s, y) in self.strips.iter_mut().zip(ys) {
                s.y_manual = y;
            }
        }
    }

    fn plot_ui(&mut self, ui: &mut Ui) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let area = resp.rect;
        // Traces that failed still get a strip, so their legend shows the error.
        let has_traces = self.strips.iter().any(|s| !s.traces.is_empty());
        if !has_traces {
            painter.text(
                area.center(),
                Align2::CENTER_CENTER,
                if self.data.is_empty() { "Open a raw file or run a netlist" } else { "Click a signal on the left to plot it" },
                FontId::proportional(16.0),
                self.th().text,
            );
            self.hover = None;
            self.plot_rects.clear();
            return;
        }
        let ns = self.strips.len();
        let doms: Vec<String> = (0..ns).map(|s| self.dom(s)).collect();
        let mut views = self.xv.clone();
        for d in &doms {
            if !views.contains_key(d) {
                self.fit_dom(d);
                views = self.xv.clone();
            }
        }
        let fallback = XView { x0: 0.0, x1: 1.0, log: false };
        let view = |views: &HashMap<String, XView>, s: usize| views.get(&doms[s]).copied().unwrap_or(fallback);
        // X labels under the last strip of each run of strips sharing a domain.
        let labels: Vec<bool> = (0..ns).map(|s| s + 1 == ns || doms[s + 1] != doms[s]).collect();
        let plot = Rect::from_min_max(area.min + vec2(64.0, 6.0), area.max - vec2(14.0, 22.0));
        if plot.width() < 20.0 || plot.height() < 20.0 {
            return;
        }
        let gaps: Vec<f32> = (0..ns.saturating_sub(1)).map(|s| if labels[s] { 26.0 } else { 8.0 }).collect();
        // Logic strips get a fixed lane height; analog strips share the rest.
        let avail = plot.height() - gaps.iter().sum::<f32>();
        let lanes: Vec<usize> = (0..ns).map(|s| if self.strip_digital(s) { self.lanes(s).max(1) } else { 0 }).collect();
        let n_an = lanes.iter().filter(|&&l| l == 0).count();
        let total_lanes = lanes.iter().sum::<usize>().max(1) as f32;
        let lane_h = 22f32.min(avail * if n_an > 0 { 0.6 } else { 1.0 } / total_lanes).max(8.0);
        let fixed: f32 = lanes.iter().filter(|&&l| l > 0).map(|&l| l as f32 * lane_h + 6.0).sum();
        let ha = if n_an > 0 { ((avail - fixed) / n_an as f32).max(30.0) } else { 0.0 };
        let mut rects = vec![];
        let mut top = plot.top();
        for s in 0..ns {
            let h = if lanes[s] > 0 { lanes[s] as f32 * lane_h + 6.0 } else { ha };
            rects.push(Rect::from_min_size(pos2(plot.left(), top), vec2(plot.width(), h)));
            top += h + gaps.get(s).copied().unwrap_or(0.0);
        }
        self.plot_rects = rects.clone();
        let mut yvs: Vec<YView> = (0..ns).map(|i| self.yview(i)).collect();
        let strip_at = |p: Pos2| {
            rects.iter().enumerate().position(|(s, r)| {
                let below = gaps.get(s).copied().unwrap_or(30.0);
                p.y >= r.top() - 4.0 && p.y <= r.bottom() + below
            })
        };

        // ---- interaction ----
        let pointer = resp.hover_pos();
        self.hover = pointer.and_then(|p| {
            let s = strip_at(p)?;
            Some(Hover { pos: p, strip: s, x: view(&views, s).from_px(p.x, rects[s]), y: yvs[s].from_px(p.y, rects[s]) })
        });
        if let Some(p) = pointer
            && let Some(s) = strip_at(p)
        {
            let (scroll, shift) = ui.input(|i| (i.smooth_scroll_delta, i.modifiers.shift));
            let d = scroll.y + scroll.x;
            if d != 0.0 {
                self.push_zoom(true);
                let f = (-d as f64 * 0.003).exp();
                if shift || p.x < plot.left() {
                    let yv = yvs[s];
                    let c = yv.from_px(p.y, rects[s]);
                    let ny = (c + (yv.y0 - c) * f, c + (yv.y1 - c) * f);
                    self.strips[s].y_manual = Some(ny);
                    yvs[s] = YView { y0: ny.0, y1: ny.1 };
                } else if let Some(v) = views.get_mut(&doms[s]) {
                    let at = v.from_px(p.x, rects[s]);
                    v.zoom(f, at);
                }
            }
        }
        if resp.drag_started_by(PointerButton::Primary) || resp.drag_started_by(PointerButton::Middle) {
            let p = resp.interact_pointer_pos().unwrap_or_default();
            let start = p - resp.drag_delta();
            self.drag = match self.hit_marker(start, &rects, &yvs) {
                Some(id) if resp.drag_started_by(PointerButton::Primary) => {
                    self.checkpoint();
                    self.sel_marker = Some(id);
                    Some(Drag::Marker(id))
                }
                _ => Some(Drag::Pan),
            };
            if matches!(self.drag, Some(Drag::Pan)) {
                self.push_zoom(false);
            }
            if let Some(s) = strip_at(start) {
                self.set_cur_strip(s);
            }
        }
        if resp.dragged_by(PointerButton::Primary) || resp.dragged_by(PointerButton::Middle) {
            let delta = resp.drag_delta();
            let p = resp.interact_pointer_pos().unwrap_or_default();
            match self.drag {
                Some(Drag::Marker(id)) => {
                    let kind = self.markers.iter().find(|m| m.id == id).map(|m| m.kind.clone());
                    let new_kind = match kind {
                        Some(MKind::V { dom, .. }) => {
                            let s = doms.iter().position(|d| *d == dom).unwrap_or(0);
                            Some(MKind::V { x: view(&views, s).from_px(p.x, rects[s]), dom })
                        }
                        Some(MKind::H { strip, .. }) if strip < ns => Some(MKind::H { strip, y: yvs[strip].from_px(p.y, rects[strip]) }),
                        Some(MKind::P { trace, member, .. }) => self.curve_of(trace, member).filter(|c| !c.2.x.is_empty()).map(|(s, _, c)| {
                            let (a, b) = (c.x[0], c.x[c.x.len() - 1]);
                            let x = view(&views, s).from_px(p.x, rects[s]).max(a.min(b)).min(a.max(b));
                            MKind::P { trace, member, x }
                        }),
                        _ => None,
                    };
                    if let (Some(k), Some(m)) = (new_kind, self.markers.iter_mut().find(|m| m.id == id)) {
                        m.kind = k;
                    }
                }
                _ => {
                    let s = self.cur_strip.min(ns - 1);
                    if let Some(v) = views.get_mut(&doms[s]) {
                        v.pan_px(delta.x, plot);
                    }
                    if let Some((a, b)) = self.strips[s].y_manual {
                        let dy = (b - a) * (delta.y / rects[s].height()) as f64;
                        self.strips[s].y_manual = Some((a + dy, b + dy));
                        yvs[s] = YView { y0: a + dy, y1: b + dy };
                    }
                }
            }
        }
        if resp.drag_stopped() {
            self.drag = None;
        }
        // Right-drag box zoom; right-click opens the context menu.
        if resp.drag_started_by(PointerButton::Secondary) {
            self.box_start = resp.interact_pointer_pos().map(|p| p - resp.drag_delta());
        }
        if resp.drag_stopped_by(PointerButton::Secondary)
            && let (Some(a), Some(b)) = (self.box_start.take(), resp.interact_pointer_pos())
            && let Some(s) = strip_at(a)
        {
            let r = rects[s];
            self.push_zoom(false);
            if (b.x - a.x).abs() > 6.0 && a.x >= plot.left()
                && let Some(v) = views.get_mut(&doms[s])
            {
                let (x0, x1) = (v.from_px(a.x.min(b.x), r), v.from_px(a.x.max(b.x), r));
                (v.x0, v.x1) = (x0, x1);
            }
            if (b.y - a.y).abs() > 6.0 && a.y <= r.bottom() {
                let (y0, y1) = (yvs[s].from_px(a.y.max(b.y), r), yvs[s].from_px(a.y.min(b.y), r));
                self.strips[s].y_manual = Some((y0, y1));
                yvs[s] = YView { y0, y1 };
            }
        }
        if resp.secondary_clicked() {
            self.menu_at = self.hover;
            if let Some(h) = self.hover {
                self.set_cur_strip(h.strip);
            }
        }
        if resp.clicked()
            && let Some(p) = pointer
        {
            if let (Some(tool), Some(h)) = (self.place, self.hover) {
                self.set_cur_strip(h.strip);
                self.place_marker(tool, h, false);
                if !ui.input(|i| i.modifiers.shift) {
                    self.place = None; // shift-click keeps placing
                }
            } else if let Some(id) = self.hit_marker(p, &rects, &yvs) {
                if ui.input(|i| i.modifiers.command)
                    && let Some(from) = self.sel_marker.filter(|&f| f != id)
                {
                    self.checkpoint();
                    self.delta = Some((from, id));
                }
                self.sel_marker = Some(id);
                self.selected = None;
            } else if let Some(&(_, id, m)) = self.member_hits.iter().find(|(r, ..)| r.contains(p)) {
                // Click a run in the legend to hide or show it.
                self.checkpoint();
                if let Some(t) = self.strips.iter_mut().flat_map(|s| &mut s.traces).find(|t| t.id == id) {
                    if let Some(i) = t.hidden.iter().position(|&h| h == m) {
                        t.hidden.remove(i);
                    } else {
                        t.hidden.push(m);
                    }
                }
            } else if let Some((_, id)) = self.legend_hits.iter().find(|(r, _)| r.contains(p)) {
                self.selected = Some(*id);
                if ui.input(|i| i.modifiers.command) {
                    self.stats = Some(*id); // ctrl-click: statistics over the visible range, as in LTspice
                }
            } else if let Some(s) = strip_at(p) {
                self.set_cur_strip(s);
                self.sel_marker = None;
                self.selected = self.nearest_curve(s, p, rects[s], &yvs[s]).filter(|c| c.2 < 8.0).map(|c| c.0);
            }
        }
        if self.place.is_some() && pointer.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        } else if matches!(self.drag, Some(Drag::Marker(_))) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if pointer.is_some_and(|p| self.hit_marker(p, &rects, &yvs).is_some()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        // Reject degenerate views (zoomed past float precision, log through zero).
        for (k, v) in views.iter_mut() {
            if !v.x0.is_finite() || !v.x1.is_finite() || v.x1 <= v.x0 || (v.log && v.x0 <= 0.0) {
                if let Some(old) = self.xv.get(k) {
                    *v = *old;
                }
            }
        }
        self.xv = views;
        self.plot_menu(&resp, &rects, &yvs);
        self.clamp_views();
        let yvs: Vec<YView> = (0..ns).map(|i| self.yview(i)).collect();
        let xvs: Vec<XView> = (0..ns).map(|s| view(&self.xv, s)).collect();

        // ---- drawing ----
        self.legend_hits.clear();
        self.member_hits.clear();
        let th = self.th();
        for (s, r) in rects.iter().enumerate() {
            let clip = painter.with_clip_rect(*r);
            if lanes[s] > 0 {
                plot::draw_x_axis(&painter, *r, &xvs[s], labels[s], x_unit(&doms[s]), th.grid, th.text);
                painter.rect_stroke(*r, 0.0, Stroke::new(1.0, th.grid.gamma_multiply(1.6)), egui::StrokeKind::Inside);
                let mut k = 0;
                for t in &self.strips[s].traces {
                    let w = if Some(t.id) == self.selected { self.cfg.line + 0.8 } else { self.cfg.line };
                    for (m, c) in t.curves.iter().enumerate() {
                        if t.hidden.contains(&m) {
                            continue;
                        }
                        let lane = Rect::from_min_size(pos2(r.left(), r.top() + 3.0 + k as f32 * lane_h), vec2(r.width(), lane_h));
                        k += 1;
                        let name = if t.curves.len() > 1 { format!("{} {}", t.expr, c.label) } else { t.expr.clone() };
                        let short: String = if name.chars().count() > 9 { name.chars().take(8).collect::<String>() + "…" } else { name.clone() };
                        let rr = painter.text(pos2(r.left() - 4.0, lane.center().y), Align2::RIGHT_CENTER, short, FontId::monospace(10.0), c.color);
                        self.legend_hits.push((rr, t.id));
                        if t.style == Style::Bus {
                            plot::draw_bus(&clip, c, &xvs[s], lane, c.color);
                        } else {
                            plot::draw_curve(&clip, c, &xvs[s], &YView { y0: -0.25, y1: 1.25 }, lane, w);
                        }
                    }
                }
                continue;
            }
            plot::draw_axes(&painter, *r, &xvs[s], &yvs[s], labels[s], x_unit(&doms[s]), &self.strip_unit(s), th.grid, th.text);
            if s == self.cur_strip && ns > 1 {
                painter.rect_stroke(*r, 0.0, Stroke::new(1.5, th.sel), egui::StrokeKind::Outside);
            }
            for t in &self.strips[s].traces {
                for c in &t.ghost {
                    plot::draw_curve(&clip, c, &xvs[s], &yvs[s], *r, 1.0);
                }
            }
            for t in &self.strips[s].traces {
                let w = if Some(t.id) == self.selected { self.cfg.line + 1.2 } else if t.style == Style::Eye { (self.cfg.line * 0.7).max(0.5) } else { self.cfg.line };
                for (m, c) in t.curves.iter().enumerate() {
                    if !t.hidden.contains(&m) {
                        plot::draw_curve(&clip, c, &xvs[s], &yvs[s], *r, w);
                    }
                }
            }
            // Legend.
            let mut y = r.top() + 4.0;
            for t in &self.strips[s].traces {
                let color = PALETTE[t.color % PALETTE.len()];
                let mut text = t.expr.clone();
                if t.curves.len() > 1 {
                    let shown = t.curves.len() - t.hidden.iter().filter(|&&m| m < t.curves.len()).count();
                    text += &if shown == t.curves.len() { format!("  ({} runs)", t.curves.len()) } else { format!("  ({shown} of {} runs)", t.curves.len()) };
                }
                if !t.ghost.is_empty() {
                    text += "  (faint: previous run)";
                }
                if t.xname != doms[s] && !t.xname.is_empty() {
                    text += &format!("  [x = {}]", t.xname);
                }
                if let Some(e) = &t.error {
                    text += &format!("  [error: {e}]");
                }
                let rr = plot::text_bg(&painter, pos2(r.left() + 6.0, y), Align2::LEFT_TOP, &text, color);
                if Some(t.id) == self.selected {
                    painter.rect_stroke(rr, CornerRadius::same(2), Stroke::new(1.0, color), egui::StrokeKind::Outside);
                }
                self.legend_hits.push((rr, t.id));
                y = rr.bottom() + 2.0;
                if t.curves.len() > 1 && t.curves.len() <= 8 && t.style != Style::Eye {
                    for (m, c) in t.curves.iter().enumerate() {
                        let col = if t.hidden.contains(&m) { c.color.gamma_multiply(0.35) } else { c.color };
                        let rr = plot::text_bg(&painter, pos2(r.left() + 18.0, y), Align2::LEFT_TOP, &c.label, col);
                        self.member_hits.push((rr, t.id, m));
                        y = rr.bottom() + 1.0;
                    }
                }
            }
        }
        self.draw_markers(&painter, &rects, &yvs, &xvs, &doms);
        if let Some(path) = self.svg_out.take() {
            // Everything above is on the painter's layer now: write it out as vectors.
            let shapes: Vec<egui::Shape> = ui.ctx().graphics(|g| g.get(painter.layer_id()).map(|l| l.all_entries().map(|c| c.shape.clone()).collect()).unwrap_or_default());
            let svg = crate::svg::from_shapes(shapes.iter(), area, self.th().bg);
            self.status = match std::fs::write(&path, svg) {
                Ok(()) => format!("Saved {}", path.display()),
                Err(e) => format!("SVG export failed: {e}"),
            };
        }
        if let Some(a) = self.box_start
            && let Some(b) = pointer
        {
            painter.rect_stroke(Rect::from_two_pos(a, b), 0.0, Stroke::new(1.0, Color32::from_rgb(200, 200, 90)), egui::StrokeKind::Inside);
        }
        if let Some(hv) = self.hover
            && self.drag.is_none()
            && plot.x_range().contains(hv.pos.x)
        {
            let r = rects[hv.strip];
            painter.line_segment([pos2(hv.pos.x, r.top()), pos2(hv.pos.x, r.bottom())], Stroke::new(1.0, Color32::from_white_alpha(70)));
            let shown = self.strips[hv.strip].traces.iter().flat_map(|t| t.curves.iter().enumerate().filter(|(m, _)| !t.hidden.contains(m)).map(|(_, c)| c));
            for c in shown {
                if c.x.is_empty() || hv.x < c.x[0] || hv.x > c.x[c.x.len() - 1] {
                    continue;
                }
                let py = yvs[hv.strip].to_px(c.y_at(hv.x), r);
                if r.y_range().contains(py) {
                    painter.circle_filled(pos2(hv.pos.x, py), 3.0, c.color);
                }
            }
        }
    }

    /// Make strip s current; the calculator follows it to the plot its traces come from.
    fn set_cur_strip(&mut self, s: usize) {
        self.cur_strip = s;
        if let Some(t) = self.strips.get(s).and_then(|s| s.traces.first())
            && let Some(pi) = self.data.get(t.file).and_then(|d| d.plot(&t.plot))
        {
            self.sel = (t.file, pi);
        }
    }

    fn plot_menu(&mut self, resp: &egui::Response, rects: &[Rect], yvs: &[YView]) {
        let Some(h) = self.menu_at else { return };
        let pre = self.snap(); // for edits made inside the menu (runs shown)
        let mut runs_changed = false;
        let marker = self.hit_marker(h.pos, rects, yvs);
        let near = rects.get(h.strip).and_then(|r| self.nearest_curve(h.strip, h.pos, *r, &yvs[h.strip])).filter(|c| c.2 < 12.0).map(|c| c.0);
        // A legend entry, else the curve under the pointer.
        let near = self.legend_hits.iter().find(|(r, _)| r.contains(h.pos)).map(|(_, id)| *id).or(near);
        let near = near.and_then(|id| self.find_trace(id)).map(|(_, t)| (t.id, t.expr.clone(), t.file, t.plot.clone(), t.xname.eq_ignore_ascii_case("time"), t.curves.len()));
        let mut tool = None;
        let mut act = 0u8;
        let mut tact = None;
        resp.context_menu(|ui| {
            for (t, glyph, label) in [
                (Tool::V, icon::LINE_VERTICAL, "Vertical marker here"),
                (Tool::H, icon::LINE_SEGMENT, "Horizontal marker here"),
                (Tool::P, icon::CROSSHAIR, "Point marker on nearest trace"),
            ] {
                if ui.button(format!("{glyph}  {label}")).clicked() {
                    tool = Some(t);
                    ui.close();
                }
            }
            if marker.is_some() && ui.button(format!("{}  Edit this marker…", icon::PENCIL_SIMPLE)).clicked() {
                self.sel_marker = marker;
                ui.close();
            }
            if let (Some(m), Some(r)) = (marker, self.sel_marker)
                && m != r
                && ui.button(format!("{}  Difference from the selected marker   ctrl-click", icon::ARROWS_LEFT_RIGHT)).clicked()
            {
                self.checkpoint();
                self.delta = Some((r, m));
                ui.close();
            }
            if marker.is_some() && ui.button(format!("{}  Delete this marker", icon::TRASH)).clicked() {
                act = 1;
                ui.close();
            }
            ui.separator();
            if let Some((id, e, file, _, time, n)) = &near {
                ui.label(RichText::new(if e.len() > 40 { "trace" } else { e }).strong());
                if ui.button(format!("{}  Statistics of the visible range   ctrl-click", icon::SIGMA)).clicked() {
                    tact = Some(TAct::Stats);
                    ui.close();
                }
                if *time {
                    if ui.button(format!("{}  Spectrum (FFT, dB)", icon::WAVE_SINE)).clicked() {
                        tact = Some(TAct::Fft);
                        ui.close();
                    }
                    if ui.button(format!("{}  SNR / SINAD / SFDR / ENOB / THD", icon::FUNCTION)).clicked() {
                        tact = Some(TAct::Adc);
                        ui.close();
                    }
                }
                if *n > 1 {
                    ui.menu_button(format!("{}  Runs shown", icon::STACK), |ui| {
                        let Some(t) = self.strips.iter_mut().flat_map(|s| &mut s.traces).find(|t| t.id == *id) else { return };
                        ui.horizontal(|ui| {
                            if ui.button("All").clicked() {
                                t.hidden.clear();
                                runs_changed = true;
                            }
                            if ui.button("None").clicked() {
                                t.hidden = (0..t.curves.len()).collect();
                                runs_changed = true;
                            }
                        });
                        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                            for (m, c) in t.curves.iter().enumerate() {
                                let mut on = !t.hidden.contains(&m);
                                if ui.checkbox(&mut on, &c.label).changed() {
                                    runs_changed = true;
                                    if on {
                                        t.hidden.retain(|&k| k != m);
                                    } else {
                                        t.hidden.push(m);
                                    }
                                }
                            }
                        });
                    });
                }
                if self.data.len() > 1 {
                    ui.menu_button(format!("{}  Compare with file", icon::GIT_DIFF), |ui| {
                        for (j, d) in self.data.iter().enumerate().filter(|(j, _)| j != file) {
                            if ui.button(format!("Overlay from {}", d.file_name())).clicked() {
                                tact = Some(TAct::Overlay(j));
                                ui.close();
                            }
                            if ui.button(format!("Difference to {}", d.file_name())).clicked() {
                                tact = Some(TAct::Diff(j));
                                ui.close();
                            }
                        }
                    });
                }
                if ui.button(format!("{}  Remove", icon::X)).clicked() {
                    act = 2;
                    ui.close();
                }
                ui.separator();
            }
            if ui.button(format!("{}  Zoom out", icon::MAGNIFYING_GLASS_MINUS)).clicked() {
                act = 3;
                ui.close();
            }
            if ui.add_enabled(!self.zoom_hist.is_empty(), egui::Button::new(format!("{}  Zoom back", icon::ARROW_U_UP_LEFT))).clicked() {
                act = 4;
                ui.close();
            }
            if ui.button(format!("{}  Fit all", icon::CORNERS_OUT)).clicked() {
                act = 5;
                ui.close();
            }
            if self.strips[h.strip].y_manual.is_some() && ui.button(format!("{}  Auto Y for this strip", icon::ARROWS_OUT_LINE_VERTICAL)).clicked() {
                act = 6;
                ui.close();
            }
        });
        if runs_changed {
            self.push_undo(pre);
        }
        if let Some(t) = tool {
            self.place_marker(t, h, false);
        }
        match act {
            1 => {
                if let Some(id) = marker {
                    self.delete_marker(id);
                }
            }
            2 => {
                if let Some((id, ..)) = near {
                    self.remove_trace(id);
                }
            }
            3 => {
                self.push_zoom(false);
                let d = self.dom(h.strip);
                if let Some(v) = self.xv.get_mut(&d) {
                    v.zoom(2.0, h.x);
                }
            }
            4 => self.zoom_back(),
            5 => self.fit(),
            6 => {
                self.push_zoom(false);
                self.strips[h.strip].y_manual = None;
            }
            _ => {}
        }
        if let (Some(a), Some((id, e, file, plot, ..))) = (tact, near) {
            let names: Vec<String> = self.data.iter().map(|d| quote_str(&d.file_name())).collect();
            let f = |j: usize| names[j].clone();
            match a {
                TAct::Stats => self.stats = Some(id),
                TAct::Fft => {
                    self.add_trace(&format!("db20(fft({e}))"), file, &plot, PlotMode::NewStrip);
                }
                TAct::Adc => {
                    for m in ["snr", "sinad", "sfdr", "enob", "thd"] {
                        self.calc_result(file, &plot, &format!("{m}({e}, frequency({e}))"));
                    }
                    (self.drawer, self.tab) = (true, Tab::Calc);
                }
                TAct::Overlay(j) => {
                    let src = format!("infile({}, {e})", f(j));
                    self.add_trace(&src, file, &plot, PlotMode::Here);
                }
                TAct::Diff(j) => {
                    let src = format!("({e}) - infile({}, {e})", f(j));
                    self.add_trace(&src, file, &plot, PlotMode::NewStrip);
                }
            }
        }
    }

    /// Evaluate `src` and list it with the results, as the calculator does.
    fn calc_result(&mut self, file: usize, plot: &str, src: &str) {
        let u = self.unit_in(file, plot, src);
        let r = match self.eval_in(file, plot, src) {
            Ok(v) => (src.to_string(), v.show(&u), false, per_run(&v)),
            Err(e) => (src.to_string(), format!("{e:#}"), true, false),
        };
        self.results.push(r);
    }

    /// avg, rms, min, max, peak-peak and integral of each shown run over the visible x range.
    fn stats_rows(&self, id: u64) -> Option<(String, Vec<[String; 7]>)> {
        let (s, t) = self.find_trace(id)?;
        let xv = self.xview(s)?;
        let (u, xu) = (t.unit.as_str(), x_unit(&t.xname));
        let iu = if u.is_empty() || xu.is_empty() { format!("{u}{xu}") } else { format!("{u}·{xu}") };
        let rows = t
            .curves
            .iter()
            .enumerate()
            .filter(|(m, _)| !t.hidden.contains(m))
            .map(|(_, c)| {
                let (x, y) = visible(c, xv.x0, xv.x1);
                let (lo, hi) = y.iter().filter(|v| v.is_finite()).fold((f64::INFINITY, f64::NEG_INFINITY), |a, &v| (a.0.min(v), a.1.max(v)));
                let ok = x.len() > 1;
                let e = |v: f64, u: &str| if ok && v.is_finite() { eng(v, u) } else { "-".into() };
                [
                    trace_label(t, c),
                    e(meas::avg(&x, &y), u),
                    e(meas::rms(&x, &y), u),
                    e(lo, u),
                    e(hi, u),
                    e(hi - lo, u),
                    e(meas::integral(&x, &y), &iu),
                ]
            })
            .collect();
        Some((format!("{} from {} to {}", t.expr, eng(xv.x0, xu), eng(xv.x1, xu)), rows))
    }

    fn draw_markers(&self, painter: &egui::Painter, rects: &[Rect], yvs: &[YView], xvs: &[XView], doms: &[String]) {
        let mk = self.th().marker;
        let ab = if self.cfg.light { Color32::from_rgb(190, 120, 0) } else { Color32::from_rgb(255, 230, 90) };
        for m in &self.markers {
            let own = m.color.map(|[r, g, b]| Color32::from_rgb(r, g, b));
            let mk = own.unwrap_or(mk);
            let sel = self.sel_marker == Some(m.id);
            match &m.kind {
                MKind::V { x, dom } => {
                    let x = *x;
                    let mut first = true;
                    for (s, r) in rects.iter().enumerate() {
                        if doms[s] != *dom {
                            continue;
                        }
                        let px = xvs[s].to_px(x, *r);
                        if !r.x_range().contains(px) {
                            // Off screen: a tag at the edge it lies beyond.
                            if first {
                                let (at, anchor, txt) = if px < r.left() {
                                    (pos2(r.left() + 2.0, r.bottom() - 2.0), Align2::LEFT_BOTTOM, format!("< {}", m.name))
                                } else {
                                    (pos2(r.right() - 2.0, r.bottom() - 2.0), Align2::RIGHT_BOTTOM, format!("{} >", m.name))
                                };
                                plot::text_bg(painter, at, anchor, &txt, mk.gamma_multiply(0.7));
                                first = false;
                            }
                            continue;
                        }
                        if sel {
                            painter.vline(px, r.y_range(), Stroke::new(2.0, mk));
                        } else {
                            plot::dashed_v(painter, px, *r, mk);
                        }
                        if first {
                            plot::text_bg(painter, pos2(px + 3.0, r.top() + 2.0), Align2::LEFT_TOP, &format!("{} {}", m.name, eng(x, x_unit(dom))), mk);
                            first = false;
                        }
                        if self.strip_digital(s) {
                            continue; // logic lanes have no y axis to read a value against
                        }
                        let mut placed: Vec<Rect> = vec![];
                        for t in &self.strips[s].traces {
                            for (_, c) in t.curves.iter().enumerate().filter(|(m, _)| !t.hidden.contains(m)) {
                                if c.x.is_empty() || x < c.x[0] || x > c.x[c.x.len() - 1] {
                                    continue;
                                }
                                let y = c.y_at(x);
                                let py = yvs[s].to_px(y, *r);
                                if !r.y_range().contains(py) {
                                    continue;
                                }
                                painter.circle_stroke(pos2(px, py), 3.5, Stroke::new(1.5, c.color));
                                let mut at = pos2(px + 6.0, py);
                                // Nudge labels so they don't stack on top of each other.
                                while placed.iter().any(|q| (q.center().y - at.y).abs() < 13.0) {
                                    at.y += 13.0;
                                }
                                placed.push(plot::text_bg(painter, at, Align2::LEFT_CENTER, &eng(y, &t.unit), c.color));
                            }
                        }
                    }
                }
                MKind::H { strip, y } => {
                    let (strip, y) = (*strip, *y);
                    let (Some(r), Some(yv)) = (rects.get(strip), yvs.get(strip)) else { continue };
                    let py = yv.to_px(y, *r);
                    if !r.y_range().contains(py) {
                        continue;
                    }
                    let unit = x_unit(&doms[strip]);
                    if sel {
                        painter.hline(r.x_range(), py, Stroke::new(2.0, mk));
                    } else {
                        plot::dashed_h(painter, py, *r, mk);
                    }
                    plot::text_bg(painter, pos2(r.right() - 3.0, py - 3.0), Align2::RIGHT_BOTTOM, &format!("{} {}", m.name, eng(y, &self.strip_unit(strip))), mk);
                    for t in &self.strips[strip].traces {
                        for c in &t.curves {
                            for xc in crate::meas::crossings(&c.x, &c.y, y, crate::meas::Edge::Either).into_iter().take(12) {
                                let px = xvs[strip].to_px(xc, *r);
                                if !r.x_range().contains(px) {
                                    continue;
                                }
                                painter.circle_stroke(pos2(px, py), 3.5, Stroke::new(1.5, c.color));
                                plot::text_bg(painter, pos2(px + 4.0, py + 4.0), Align2::LEFT_TOP, &eng(xc, unit), c.color);
                            }
                        }
                    }
                }
                MKind::P { trace, member, x } => {
                    let Some((s, t, c)) = self.curve_of(*trace, *member) else { continue };
                    let r = rects[s];
                    let y = c.y_at(*x);
                    let p = pos2(xvs[s].to_px(*x, r), yvs[s].to_px(y, r));
                    if !r.contains(p) {
                        continue;
                    }
                    let col = mk;
                    painter.circle_filled(p, 4.0, c.color);
                    painter.circle_stroke(p, if sel { 7.5 } else { 6.0 }, Stroke::new(if sel { 2.5 } else { 1.5 }, col));
                    let txt = format!("{} ({}, {})", m.name, eng(*x, x_unit(&t.xname)), eng(y, &t.unit));
                    plot::text_bg(painter, p + vec2(8.0, -8.0), Align2::LEFT_BOTTOM, &txt, col);
                }
            }
        }
        if let (Some((name, dx, dy)), Some(r0)) = (self.delta_text(), rects.first()) {
            let txt = [dx, dy].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
            plot::text_bg(painter, pos2(r0.right() - 4.0, r0.bottom() - 4.0), Align2::RIGHT_BOTTOM, &format!("{name}\n{txt}"), ab);
        }
    }
}

/// Hierarchical signal tree: `v(x1.x2.out)` sits under x1 ▸ x2.
#[derive(Default)]
struct Node {
    children: BTreeMap<String, Node>,
    leaves: Vec<usize>,
}

/// Inner name of `v(...)` / `i(...)`, or the name itself.
fn leaf_inner(name: &str) -> &str {
    let l = name.len();
    if l > 3 && name.ends_with(')') && (name[..2].eq_ignore_ascii_case("v(") || name[..2].eq_ignore_ascii_case("i(")) {
        &name[2..l - 1]
    } else {
        name
    }
}

fn leaf_name(name: &str) -> String {
    let inner = leaf_inner(name);
    let last = inner.rsplit('.').next().unwrap_or(inner);
    if inner.len() == name.len() { last.to_string() } else { format!("{}({last})", &name[..1]) }
}

impl Node {
    fn insert(&mut self, name: &str, idx: usize) {
        let inner = leaf_inner(name);
        let parts: Vec<&str> = inner.split('.').collect();
        let mut n = self;
        for p in &parts[..parts.len() - 1] {
            n = n.children.entry(p.to_string()).or_default();
        }
        n.leaves.push(idx);
    }

    fn show(&self, ui: &mut Ui, path: &str, leaf: &mut dyn FnMut(&mut Ui, usize)) {
        for (k, c) in &self.children {
            let p = format!("{path}.{k}");
            egui::CollapsingHeader::new(RichText::new(format!("{k}.")).italics()).id_salt(&p).show(ui, |ui| c.show(ui, &p, leaf));
        }
        for &i in &self.leaves {
            leaf(ui, i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_before_tabs_still_load() {
        let old = r#"{"files":["a.raw"],"trace_files":[[0]],"strips":[{"traces":[{"id":1,"expr":"v(out)","plot":"tran1","color":0}]}],
            "defs":[],"markers":[{"id":2,"name":"M1","kind":{"V":{"x":1e-6,"dom":"time"}}}],"xv":{},"netlist":"","next_id":3}"#;
        let s: Session = serde_json::from_str(old).unwrap();
        assert!(s.pages.is_empty());
        assert_eq!((s.strips.len(), s.markers.len(), s.trace_files[0][0]), (1, 1, 0));
        // New sessions keep pages and per-trace files, and drop the legacy fields.
        let page = Page { name: "P".into(), strips: s.strips.clone(), markers: s.markers.clone(), ..Default::default() };
        let new = Session { files: s.files, pages: vec![page], page: 0, defs: vec![], netlist: String::new(), next_id: 3, ..Default::default() };
        let text = serde_json::to_string(&new).unwrap();
        assert!(!text.contains("trace_files") && text.contains("\"file\":0"));
        let back: Session = serde_json::from_str(&text).unwrap();
        assert_eq!((back.pages.len(), back.pages[0].strips[0].traces[0].file, back.pages[0].markers.len()), (1, 0, 1));
    }
}

/// Toolbar button size; the glyph is drawn at `TOOL_ICON` px.
const TOOL: egui::Vec2 = egui::vec2(32.0, 28.0);
const TOOL_ICON: f32 = 20.0;

/// One toolbar icon: a fixed-size button, highlighted while `on`, greyed when not `enabled`.
fn tool_btn(ui: &mut Ui, glyph: &str, tip: &str, on: bool, enabled: bool, color: Option<Color32>) -> egui::Response {
    let mut text = RichText::new(glyph).size(TOOL_ICON);
    if let Some(c) = color {
        text = text.color(c);
    }
    ui.add_enabled(enabled, egui::Button::selectable(on, text).min_size(TOOL)).on_hover_text(tip)
}
