//! Command-level undo / redo, one bounded history per photo.
//!
//! A continuous slider drag collapses into a single step: the state at drag start is held as a
//! pending snapshot and only pushed when the drag ends and something really changed. Buttons,
//! presets, per-group resets, crop edits, liquify strokes and AI applications push directly.
//!
//! Every new edit clears the redo stack.

use std::sync::Arc;

use lumacore::crop::Crop;
use lumacore::cube::CubeLut;
use lumacore::image::ImageF;
use lumacore::liquify::Liquify;
use lumacore::params::Params;
use lumacore::reshape::Anchors;

/// How many undo steps one photo keeps.
pub const MAX_HISTORY: usize = 50;

/// Everything one edit can change on a photo.
#[derive(Clone)]
pub struct EditSnapshot {
    pub label: String,
    pub params: Params,
    pub raw: lumacore::raw::Settings,
    pub metadata:lumacore::xmp::Metadata,
    pub curation:Option<(u8,Option<crate::gui::ColorTag>)>,
    pub crop: Crop,
    pub cube_name: String,
    pub cube_path: Option<std::path::PathBuf>,
    pub cube: Option<Arc<CubeLut>>,
    pub liquify: Liquify,
    pub anchors: Option<Anchors>,
    pub reference_name: String,
    pub reference: Option<Arc<ImageF>>,
}

impl EditSnapshot {
    /// Same edit state? `CubeLut` and `ImageF` have no `PartialEq`, so their handles are
    /// compared by pointer identity, which is what "did the edit change it" means here.
    pub fn same_as(&self, other: &EditSnapshot) -> bool {
        self.metadata==other.metadata && self.raw == other.raw && self.params == other.params
            && self.crop == other.crop
            && self.cube_name == other.cube_name
            && self.cube_path == other.cube_path
            && self.liquify == other.liquify
            && self.anchors == other.anchors
            && self.reference_name == other.reference_name
            && arc_same(&self.cube, &other.cube)
            && arc_same(&self.reference, &other.reference)
    }
}

fn arc_same<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        _ => false,
    }
}

/// Bounded undo / redo stack for one photo.
#[derive(Default)]
pub struct EditHistory {
    undo: Vec<EditSnapshot>,
    redo: Vec<EditSnapshot>,
    /// State captured when a slider drag started; pushed only when the drag really changed it.
    pending: Option<EditSnapshot>,
    dropped: usize,
    pub(crate) versions: Vec<lumacore::project::EditVersion>,
    pub(crate) version_name: String,
    pub(crate) pending_delete: Option<usize>,
}

impl EditHistory {
    pub fn new() -> EditHistory {
        EditHistory::default()
    }

    pub fn len(&self) -> usize {
        self.undo.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.undo.is_empty()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|s| s.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }

    #[cfg(test)]
    pub fn clear(&mut self) {
        self.undo.clear();
        self.dropped = 0;
        self.redo.clear();
        self.pending = None;
    }

    /// Pushes one discrete edit. Clears the redo stack and evicts the oldest step past the cap.
    pub fn push(&mut self, snapshot: EditSnapshot) {
        self.redo.clear();
        self.pending = None;
        self.undo.push(snapshot);
        while self.undo.len() > MAX_HISTORY {
            self.undo.remove(0);
            self.dropped += 1;
        }
    }

    /// Records the state a continuous drag started from.
    pub fn begin_drag(&mut self, snapshot: EditSnapshot) {
        if self.pending.is_none() {
            self.pending = Some(snapshot);
        }
    }

    /// Ends a continuous drag: pushes the start state only when the photo really changed.
    /// Returns whether a step was recorded.
    pub fn end_drag(&mut self, current: &EditSnapshot) -> bool {
        let Some(start) = self.pending.take() else {
            return false;
        };
        if start.same_as(current) {
            return false;
        }
        self.redo.clear();
        self.undo.push(start);
        while self.undo.len() > MAX_HISTORY {
            self.undo.remove(0);
            self.dropped += 1;
        }
        true
    }

    pub fn timeline(&self) -> Vec<(usize, &str)> {
        let first = if self.dropped == 0 { "打开时的状态" } else { "最早保留的状态" };
        std::iter::once(first)
            .chain(self.undo.iter().chain(self.redo.iter().rev()).map(|entry| entry.label.as_str()))
            .enumerate().collect()
    }

    /// Move whole snapshots, including recipe-only versus curation-aware steps.
    /// Apply only the final state to the preview, preserving the redo branch.
    pub fn seek(&mut self, target: usize, mut live: EditSnapshot) -> Option<EditSnapshot> {
        if target > self.undo.len() + self.redo.len() || target == self.undo.len() {
            return None;
        }
        let mut curation = live.curation;
        while self.undo.len() != target {
            let backwards = target < self.undo.len();
            let label = if backwards { self.undo_label()? } else { self.redo_label()? };
            live.label = label.to_owned();
            live = if backwards { self.undo(live)? } else { self.redo(live)? };
            curation = live.curation.or(curation);
            live.curation = curation;
        }
        Some(live)
    }

    /// Steps back. `current` is the live state, which becomes the redo target.
    pub fn undo(&mut self, mut current: EditSnapshot) -> Option<EditSnapshot> {
        self.pending = None;
        let previous = self.undo.pop()?;
        if previous.curation.is_none(){current.curation=None;}
        self.redo.push(current);
        Some(previous)
    }

    /// Steps forward again. `current` is the live state, which becomes the undo target.
    pub fn redo(&mut self, mut current: EditSnapshot) -> Option<EditSnapshot> {
        self.pending = None;
        let next = self.redo.pop()?;
        if next.curation.is_none(){current.curation=None;}
        self.undo.push(current);
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(label: &str, exposure: f32) -> EditSnapshot {
        let mut params = Params::default();
        params.exposure_c = exposure;
        EditSnapshot {
            label: label.to_string(),
            params,
            raw: Default::default(),
            metadata:Default::default(),curation:None,
            crop: Crop::FULL,
            cube_name: String::new(),
            cube_path: None,
            cube: None,
            liquify: Liquify::default(),
            anchors: None,
            reference_name: String::new(),
            reference: None,
        }
    }

    #[test]
    fn push_undo_and_redo_round_trip() {
        let mut h = EditHistory::new();
        let s0 = snap("初始", 0.0);
        let s1 = snap("曝光", 20.0);
        h.push(s0.clone());
        assert!(h.can_undo());
        assert!(!h.can_redo());
        assert_eq!(h.undo_label(), Some("初始"));

        // Undo from the live state s1 gives back s0 and leaves s1 redoable.
        let back = h.undo(s1.clone()).expect("undo");
        assert!(back.same_as(&s0));
        assert!(h.can_redo());
        assert_eq!(h.redo_label(), Some("曝光"));

        let forward = h.redo(back).expect("redo");
        assert!(forward.same_as(&s1));
        assert!(!h.can_redo());
    }

    #[test]
    fn capacity_evicts_the_oldest_step() {
        let mut h = EditHistory::new();
        for i in 0..(MAX_HISTORY + 10) {
            h.push(snap(&format!("步骤{i}"), i as f32));
        }
        assert_eq!(h.len(), MAX_HISTORY, "history must stay capped");
        assert_eq!(h.undo_label().map(str::to_string), Some(format!("步骤{}", MAX_HISTORY + 9)));
        // Walking all the way back must never run past the oldest kept step.
        let mut cur = snap("live", 999.0);
        let mut steps = 0;
        while let Some(prev) = h.undo(cur.clone()) {
            cur = prev;
            steps += 1;
            assert!(steps <= MAX_HISTORY, "undo walked past the cap");
        }
        assert_eq!(steps, MAX_HISTORY);
    }

    #[test]
    fn a_new_edit_clears_the_redo_stack() {
        let mut h = EditHistory::new();
        h.push(snap("a", 1.0));
        let live = snap("b", 2.0);
        let back = h.undo(live).expect("undo");
        assert!(h.can_redo());
        h.push(back);
        assert!(!h.can_redo(), "a fresh edit must drop the redo stack");
        assert_eq!(h.len(), 1);
    }

    #[test]
    fn drag_collapses_into_one_step_and_ignores_no_op_drags() {
        let mut h = EditHistory::new();
        let start = snap("拖动前", 0.0);
        h.begin_drag(start.clone());
        // A drag that changed nothing must not record a step.
        assert!(!h.end_drag(&start));
        assert!(h.is_empty());

        h.begin_drag(start.clone());
        let moved = snap("拖动后", 35.0);
        assert!(h.end_drag(&moved));
        assert_eq!(h.len(), 1, "a whole drag is one step");
        let back = h.undo(moved).expect("undo");
        assert!(back.same_as(&start));
    }

    #[test]
    fn undo_detects_a_crop_change() {
        let mut h = EditHistory::new();
        let before = snap("裁切前", 0.0);
        let mut after = snap("裁切后", 0.0);
        after.crop = Crop { x: 0.1, y: 0.1, w: 0.8, h: 0.8, ..Crop::FULL };
        assert!(!before.same_as(&after), "a crop change must be detected");
        h.push(before.clone());
        let back = h.undo(after).expect("undo");
        assert_eq!(back.crop, Crop::FULL);
    }

    #[test]
    fn prop_b24_randomized_history_ops_preserve_bounds_and_drag_atomicity() {
        let mut h = EditHistory::new();
        let mut state: u64 = 0x5EED_B24;
        let mut cur = snap("init", 0.0);
        for step in 0..300 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            match state % 6 {
                0 => {
                    h.push(cur.clone());
                    cur = snap("edit", (step % 100) as f32);
                }
                1 => {
                    h.begin_drag(cur.clone());
                    cur = snap("drag", ((step * 3) % 100) as f32);
                }
                2 => {
                    let _ = h.end_drag(&cur);
                }
                3 => {
                    if let Some(prev) = h.undo(cur.clone()) {
                        cur = prev;
                        // B24 invariant: after undo, a stale end_drag must NOT push!
                        let len_before = h.len();
                        assert!(!h.end_drag(&snap("after_undo", 99.0)), "step {step}: stale pending drag survived undo!");
                        assert_eq!(h.len(), len_before);
                    }
                }
                4 => {
                    if let Some(next) = h.redo(cur.clone()) {
                        cur = next;
                        let len_before = h.len();
                        assert!(!h.end_drag(&snap("after_redo", 99.0)), "step {step}: stale pending drag survived redo!");
                        assert_eq!(h.len(), len_before);
                    }
                }
                _ => {
                    h.clear();
                }
            }
            assert!(h.len() <= MAX_HISTORY, "step {step}: undo stack exceeded cap");
        }
    }
}
