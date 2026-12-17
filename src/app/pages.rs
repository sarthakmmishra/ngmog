//! Viewer tabs.

use super::*;

impl App {
    pub(super) fn stash_page(&mut self) {
        let p = &mut self.pages[self.page];
        p.strips = std::mem::take(&mut self.strips);
        p.markers = std::mem::take(&mut self.markers);
        p.xv = std::mem::take(&mut self.xv);
        p.delta = self.delta.take();
        p.cur_strip = self.cur_strip;
    }

    /// Make page i active. Its slot must hold its content (stashed or loaded).
    pub(super) fn show_page(&mut self, i: usize) {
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

    pub(super) fn switch_page(&mut self, i: usize) {
        if i != self.page && i < self.pages.len() {
            self.stash_page();
            self.show_page(i);
        }
    }

    pub(super) fn new_page(&mut self, copy_of: Option<usize>) {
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

    pub(super) fn close_page(&mut self, i: usize) {
        if self.pages.len() == 1 {
            self.clear_page();
            return;
        }
        if i != self.page {
            // A tab in the background: the active one, and its undo history, stay.
            self.pages.remove(i);
            if self.page > i {
                self.page -= 1;
            }
            return;
        }
        self.stash_page();
        self.pages.remove(i);
        let next = if self.page > i { self.page - 1 } else { self.page.min(self.pages.len() - 1) };
        self.show_page(next);
    }
}
