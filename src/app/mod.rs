//! The viewer: signal browser, stacked strips, markers, calculator, ngspice runner.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Key, PointerButton, Pos2, Rect, RichText, Sense, Stroke, TextEdit, TextStyle, Ui, pos2,
    vec2,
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
use crate::run::{self, RunMsg};
use egui_phosphor::regular as icon;

mod files;
mod markers;
mod pages;
mod panels;
mod plot_view;
mod settings;
mod toolbar;
mod traces;
mod undo;
mod view;

use settings::Settings;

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

/// What the statistics rows depend on: trace, x view, hidden runs, and the data arrays.
type StatsKey = (u64, f64, f64, Vec<usize>, Vec<usize>);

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
    /// Last statistics rows and what they were computed for (trace, view, shown runs, data).
    stats_cache: Option<(StatsKey, (String, Vec<[String; 7]>))>,
    cfg: Settings,
    /// What is on disk; `cfg` is written when it differs and no button is held.
    cfg_saved: Settings,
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
            stats_cache: None,
            cfg: Settings::load(),
            cfg_saved: Settings::load(),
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
        let mut raws = vec![];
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
                raws.push(p);
            }
        }
        app.open_many(&raws);
        if let Some(p) = run_now {
            app.start_run(p, &ctx);
        }
        app
    }

    /// Set the view up for the screenshot example: --light, --measures, --settings, --marker, --delta (last two markers), --stats
    /// (of the first trace), --svg=path.
    pub fn shot_option(&mut self, o: &str) {
        match o {
            "--light" => {
                // For this window only: not written to the user's settings.
                self.cfg.light = true;
                self.cfg_saved.light = true;
            }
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
}

/// One number per run of a sweep: can be plotted against the sweep or as a histogram.
fn per_run(v: &Value) -> bool {
    matches!(v, Value::F(ms) if ms.len() > 1 && ms.iter().all(|(_, v)| matches!(v, Value::S(_))))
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
    (
        "right-click in plot",
        "markers here, zoom out / back, fit; on a trace or legend: statistics, FFT, SNR/SINAD/SFDR/ENOB, runs shown, compare with another file, remove",
    ),
    ("ctrl-click legend", "statistics of that trace over the visible range (avg, rms, min, max, pp, integral)"),
    ("click a run in the legend", "hide / show that run of a sweep"),
    ("ctrl-Z  /  ctrl-shift-Z, ctrl-Y", "undo / redo: traces, strips, markers, runs shown, differences"),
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
            } else {
                ctx.set_zoom_factor(self.cfg.scale);
            }
        }
        self.scale_applied = true;
        if self.cfg != self.cfg_saved && !ctx.input(|i| i.pointer.any_down()) {
            match self.cfg.save() {
                Ok(()) => self.cfg_saved = self.cfg.clone(),
                Err(e) => {
                    self.status = format!("Settings not saved: {e:#}");
                    self.cfg_saved = self.cfg.clone(); // don't retry every frame
                }
            }
        }
        // Drop references to markers that are gone (deleted, their trace removed, undone).
        let alive = |id: u64| self.markers.iter().any(|m| m.id == id);
        self.delta = self.delta.filter(|&(a, b)| alive(a) && alive(b));
        self.sel_marker = self.sel_marker.filter(|&id| alive(id));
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

const TOOL: egui::Vec2 = egui::vec2(32.0, 28.0);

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
        let new =
            Session { files: s.files, pages: vec![page], page: 0, defs: vec![], netlist: String::new(), next_id: 3, ..Default::default() };
        let text = serde_json::to_string(&new).unwrap();
        assert!(!text.contains("trace_files") && text.contains("\"file\":0"));
        let back: Session = serde_json::from_str(&text).unwrap();
        assert_eq!((back.pages.len(), back.pages[0].strips[0].traces[0].file, back.pages[0].markers.len()), (1, 0, 1));
    }
}
