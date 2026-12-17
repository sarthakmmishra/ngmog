//! Files and processes: open, reload and watch raw files, run ngspice, sessions, export, the xschem socket.

use super::*;

impl App {
    pub(super) fn listen(&mut self, port: u16) {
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
    pub(super) fn poll_listen(&mut self) {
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
                    if self.add_trace(e, self.sel.0, &plot, PlotMode::Here) {
                        "ok".into()
                    } else {
                        format!("error: {}", self.status.trim_start_matches("Error: "))
                    }
                }
                Cmd::Plot(_) => "error: no file open (send table_set first)".into(),
                Cmd::Unknown(w) => format!("error: unknown command {w}"),
            };
            let _ = reply.send(r);
        }
    }

    /// An open file by path or name, else open it (small files only: the reply can't wait).
    pub(super) fn find_or_open(&mut self, f: &str) -> Option<usize> {
        let p = PathBuf::from(f);
        // A bare name matches an open file of that name; a path must be that file.
        let bare = p.parent().is_none_or(|d| d.as_os_str().is_empty());
        let by_name = |d: &Dataset| same_file(&d.path, &p) || (bare && d.file_name() == f);
        if let Some(i) = self.data.iter().position(by_name) {
            self.reload(i);
            return Some(i);
        }
        // Socket clients may name anything: only regular files, and not ones that would stall the UI.
        if !std::fs::metadata(&p).is_ok_and(|m| m.is_file()) || is_big(&p) {
            return None;
        }
        self.open_sync(&p);
        self.data.iter().position(|d| same_file(&d.path, &p))
    }

    /// Open a raw file; one that is already open is reloaded. Big files load on a
    /// background thread so the window stays responsive.
    pub(super) fn open(&mut self, path: &Path) {
        if let Some(i) = self.data.iter().position(|d| same_file(&d.path, path)) {
            self.reload(i);
        } else if is_big(path) {
            self.load_async(path, None);
        } else {
            self.open_sync(path);
        }
    }

    pub(super) fn open_sync(&mut self, path: &Path) {
        match Dataset::load(path) {
            Ok(d) => self.add_dataset(d),
            Err(e) => self.status = format!("Error: {e:#}"),
        }
    }

    pub(super) fn add_dataset(&mut self, d: Dataset) {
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
        self.try_session();
    }

    /// The first file's saved session, once: on the first open however the file came
    /// (command line, menu, drop, a run, the socket, a background load).
    pub(super) fn try_session(&mut self) {
        if !self.session_tried
            && let Some(first) = self.data.first().map(|d| d.path.clone())
        {
            self.load_session(&first);
            self.auto_plot();
        }
    }

    /// Open several files; the session is looked for once all of them are in.
    pub(super) fn open_many(&mut self, paths: &[PathBuf]) {
        let tried = std::mem::replace(&mut self.session_tried, true);
        for p in paths {
            self.open(p);
        }
        self.session_tried = tried;
        self.try_session();
    }

    pub(super) fn reload(&mut self, i: usize) {
        let path = self.data[i].path.clone();
        if is_big(&path) {
            return self.load_async(&path, Some(i));
        }
        match Dataset::load(&path) {
            Ok(d) => self.finish_reload(i, d),
            Err(e) => self.status = format!("Reload failed: {e:#}"),
        }
    }

    pub(super) fn load_async(&mut self, path: &Path, replace: Option<usize>) {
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
    pub(super) fn poll_loading(&mut self) {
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
                (Ok(d), None) => self.add_dataset(d),
                (Ok(_), Some(_)) => {}
                (Err(e), _) => self.status = format!("Error loading {}: {e:#}", path.display()),
            }
        }
    }

    pub(super) fn finish_reload(&mut self, i: usize, d: Dataset) {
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

    pub(super) fn clear_ghosts(&mut self) {
        let pages = self.pages.iter_mut().flat_map(|p| &mut p.strips);
        for t in self.strips.iter_mut().chain(pages).flat_map(|s| &mut s.traces) {
            t.ghost.clear();
        }
    }

    pub(super) fn watch(&mut self, path: &Path) {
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

    pub(super) fn start_run(&mut self, netlist: PathBuf, ctx: &egui::Context) {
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

    pub(super) fn poll(&mut self) {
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
            let found: Vec<PathBuf> = raws.iter().filter(|r| r.exists()).cloned().collect();
            self.open_many(&found);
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

    pub(super) fn session_path(&self) -> Option<PathBuf> {
        self.data.first().map(|d| {
            let mut s = d.path.clone().into_os_string();
            s.push(".ngmog.json");
            PathBuf::from(s)
        })
    }

    pub(super) fn save_session(&self) -> anyhow::Result<PathBuf> {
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

    pub(super) fn load_session(&mut self, raw: &Path) {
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

    pub(super) fn export_csv(&mut self) {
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

    pub(super) fn export_png(&mut self, ctx: &egui::Context) {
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

    pub(super) fn open_dialog(&mut self) {
        let picked = rfd::FileDialog::new().add_filter("ngspice raw", &["raw"]).add_filter("all", &["*"]).pick_files().unwrap_or_default();
        self.open_many(&picked);
    }

    pub(super) fn pick_netlist(&mut self) {
        if let Some(p) = rfd::FileDialog::new().add_filter("netlist", &["cir", "sp", "spi", "net", "ckt", "spice"]).pick_file() {
            self.netlist = p.display().to_string();
        }
    }

    /// Raw files dropped on the window open; a dropped netlist is selected and run.
    pub(super) fn dropped_files(&mut self, ctx: &egui::Context) {
        let paths: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        let (nets, raws): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| is_netlist(p));
        self.open_many(&raws);
        for p in nets {
            self.netlist = p.display().to_string();
            self.start_run(p, ctx);
        }
    }

    pub(super) fn close_file(&mut self, i: usize) {
        self.forget_undo(); // snapshots name files by index
        self.data.remove(i);
        if self.data.is_empty() {
            self.session_tried = false;
        }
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
}
