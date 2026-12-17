//! Render the viewer offscreen-free and save one frame as PNG, for checking the
//! GUI without touching the rest of the desktop:
//!     cargo run --release --example shot -- out.png [ngmog args...]
//! `out.png --glyphs` instead shows candidate icon glyphs of the bundled fonts.
//! Options before the ngmog args set the view up (see `App::shot_option`):
//!     --light  --measures  --stats  --svg=plot.svg
use std::sync::mpsc::{Receiver, channel};

use eframe::egui;

struct Shot {
    inner: Option<ngmog::app::App>,
    out: std::path::PathBuf,
    frame: u32,
    done: Receiver<()>,
    done_tx: std::sync::mpsc::Sender<()>,
}

const GLYPHS: &str = "🗁 📂 📁 🔃 🔄 ⟳ ⏵ ▶ ⏹ ⏸ 🔍 🔎 ⛶ ➕ ✚ ✖ ❌ 🗑 💾 📷 🖩 ⚙ ❓ ↔ ↕ ⬌ ⬍ ✏ 📋 🗠 📈 📉 ⊞ ⊟ ◀ ⏴ ⏶ ⏷ ⬅ ➡ ⬆ ⬇ ⮨ ↩ ↶ ⟲ ⊕ ⊖ ┃ ━ ✛ ✜ ⌖ ◎ ⚑ 🏁 📌 📍 🖹 🗒 🗐 🗋 🗗 ☰ ⋮ ≡ ∑ ƒ ⏱ 🕓 ℹ ⚡ 🔧 🛠 🗖 🗕 ⧉ ⊡ ▣ ▤ ▥ ▦ 🖼 🔲 🔳 ⬜ ⬛ ◫ ◧ ◨ ⏏ ⇔ ⇕ ⤢ ⤡ ⛁ 📊 🔢 🧮 ∿ ⏚ ⊗ ⊘ ✔ ☐ ☑ 🔒 🔓 👁 🗙 ⨯ ⟷ ⭾ ⎘ ⇤ ⇥";

impl eframe::App for Shot {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        match &mut self.inner {
            Some(app) => app.ui(ui, frame),
            None => {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.style_mut().override_text_style = Some(egui::TextStyle::Heading);
                    for (i, c) in GLYPHS.split(' ').collect::<Vec<_>>().chunks(12).enumerate() {
                        ui.label(format!("{:>3}: {}", i * 12, c.join("  ")));
                    }
                });
            }
        }
        let ctx = ui.ctx().clone();
        self.frame += 1;
        if self.frame == 40 {
            let (out, tx, c2) = (self.out.clone(), self.done_tx.clone(), ctx.clone());
            ctx.request_screenshot(move |img| {
                ngmog::app::write_png(&out, &img).unwrap();
                let _ = tx.send(());
                c2.request_repaint();
            });
        }
        if self.done.try_recv().is_ok() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint();
    }
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let out = std::path::PathBuf::from(args.remove(0));
    let glyphs = args.first().is_some_and(|a| a == "--glyphs");
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1400.0, 900.0]),
        ..Default::default()
    };
    eframe::run_native(
        "ngmog-shot",
        opts,
        Box::new(move |cc| {
            let (done_tx, done) = channel();
            let (opts, args): (Vec<String>, Vec<String>) = args.into_iter().partition(|a| a.starts_with("--"));
            let inner = (!glyphs).then(|| {
                let mut app = ngmog::app::App::new(cc, args);
                opts.iter().for_each(|o| app.shot_option(o));
                app
            });
            Ok(Box::new(Shot { inner, out, frame: 0, done, done_tx }))
        }),
    )
    .unwrap();
}
