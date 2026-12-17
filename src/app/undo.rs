//! Undo and redo of the active tab: strips, markers and the marker difference.

use super::*;

impl App {
    /// Structure only: curves are evaluated again on restore, so snapshots don't keep
    /// the arrays of old runs alive.
    pub(super) fn snap(&self) -> Snap {
        let mut strips = self.strips.clone();
        for t in strips.iter_mut().flat_map(|s| &mut s.traces) {
            t.curves = vec![];
            t.ghost = vec![];
        }
        (strips, self.markers.clone(), self.delta)
    }

    pub(super) fn push_undo(&mut self, s: Snap) {
        self.undo.push(s);
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Remember the active tab before an edit, so ctrl-Z can bring it back.
    pub(super) fn checkpoint(&mut self) {
        let s = self.snap();
        self.push_undo(s);
    }

    /// One undo step for a burst of small edits.
    pub(super) fn checkpoint_burst(&mut self) {
        if self.undo_burst.elapsed() > Duration::from_millis(700) {
            self.checkpoint();
        }
        self.undo_burst = Instant::now();
    }

    pub(super) fn forget_undo(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    pub(super) fn undo(&mut self) {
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

    pub(super) fn redo(&mut self) {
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
    pub(super) fn restore(&mut self, (mut strips, markers, delta): Snap) {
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
        self.zoom_hist.clear(); // it holds Y ranges by strip position
        if self.selected.is_some_and(|id| self.find_trace(id).is_none()) {
            self.selected = None;
        }
    }
}
