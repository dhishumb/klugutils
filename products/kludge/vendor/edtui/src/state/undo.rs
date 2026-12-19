//! This module contains a "brute-force" implementation of undo and redo.
//! It stores the entire editor state at each action.
//!
//! This approach works for basic undo/redo needs, but its not the most efficient.
//! In the long run, this should be replaced with an action-based mechanism.
use crate::{EditorState, Index2, Lines};

// KLUDGE-PATCH: memory — a stack holds at most `MAX_BYTES` of snapshots
// as well as `max_size` of them: a snapshot is the whole text (4 bytes a
// char), so 100 of a 3 MB file were 1.2 GB per stack. The oldest go first;
// the most recent is always kept, however big.
/// Bytes of snapshots one undo (or redo) stack keeps.
pub(crate) const MAX_BYTES: usize = 64 << 20;

#[derive(Debug, Clone)]
pub(crate) struct Stack {
    inner: Vec<UndoState>,
    max_size: usize,
    // KLUDGE-PATCH: memory
    max_bytes: usize,
    bytes: usize,
    /// On the redo stack: a hash of the text right after the last undo /
    /// redo, so a change since (and only a change) ends the redo history.
    mark: Option<u64>,
}

impl Stack {
    pub(crate) fn new() -> Self {
        Self {
            inner: Vec::new(),
            max_size: 100,
            max_bytes: MAX_BYTES,
            bytes: 0,
            mark: None,
        }
    }

    pub(crate) fn pop(&mut self) -> Option<UndoState> {
        let v = self.inner.pop()?;
        self.bytes -= v.bytes();
        Some(v)
    }

    pub(crate) fn push(&mut self, value: UndoState) {
        self.bytes += value.bytes();
        self.inner.push(value);
        // KLUDGE-PATCH: memory — the count and the byte budget, oldest
        // first, never the one just pushed.
        while self.len() > 1 && (self.len() > self.max_size || self.bytes > self.max_bytes) {
            self.remove(0);
        }
    }

    // KLUDGE-PATCH: memory — a new change drops the redo history (vim's
    // rule; it was kept, so `U` after a new edit restored a replaced branch).
    pub(crate) fn clear(&mut self) {
        self.inner.clear();
        self.bytes = 0;
        self.mark = None;
    }

    // KLUDGE-PATCH: memory — bytes held, for the tests.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    // KLUDGE-PATCH: motions — read-only depth for undo-group tests.
    pub(crate) fn depth(&self) -> usize {
        self.inner.len()
    }

    fn len(&mut self) -> usize {
        self.inner.len()
    }

    fn remove(&mut self, index: usize) {
        let v = self.inner.remove(index);
        self.bytes -= v.bytes();
    }
}

#[derive(Debug, Clone)]
pub(crate) struct UndoState {
    // KLUDGE-PATCH: undo-snapshot — the text is kept flat (all chars in one
    // allocation, row lengths in another) instead of a `Lines` clone: a
    // snapshot is taken on every insert-mode Backspace, and cloning a
    // 50,000-row `Lines` is 50,000 allocations (and as many frees when it
    // falls off the stack). Same text back on undo / redo.
    lines: Flat,
    cursor: Index2,
}

// KLUDGE-PATCH: memory — the text's fingerprint for the redo rule.
fn text_hash(lines: &Lines) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for r in lines.iter_row() {
        r.hash(&mut h);
    }
    h.finish()
}

impl UndoState {
    // KLUDGE-PATCH: memory — what the snapshot holds on the heap.
    fn bytes(&self) -> usize {
        self.lines.chars.capacity() * std::mem::size_of::<char>()
            + self.lines.lens.capacity() * std::mem::size_of::<usize>()
    }
}

/// KLUDGE-PATCH: undo-snapshot — a `Lines` in two allocations.
#[derive(Debug, Clone)]
struct Flat {
    chars: Vec<char>,
    lens: Vec<usize>,
}

impl Flat {
    fn of(lines: &Lines) -> Self {
        let rows = lines.iter_row();
        let mut lens = Vec::with_capacity(lines.len());
        let mut total = 0;
        for r in rows {
            lens.push(r.len());
            total += r.len();
        }
        let mut chars = Vec::with_capacity(total);
        for r in lines.iter_row() {
            chars.extend_from_slice(r);
        }
        Self { chars, lens }
    }

    fn into_lines(self) -> Lines {
        let mut rows = Vec::with_capacity(self.lens.len());
        let mut at = 0;
        for n in self.lens {
            rows.push(self.chars[at..at + n].to_vec());
            at += n;
        }
        Lines::new(rows)
    }
}

impl EditorState {
    pub(crate) fn capture(&mut self) {
        // KLUDGE-PATCH: motions — one snapshot per undo group.
        match self.undo_group {
            Some(true) => return,
            Some(false) => self.undo_group = Some(true),
            None => {}
        }
        let editor_state = UndoState {
            lines: Flat::of(&self.lines),
            cursor: self.cursor,
        };
        self.undo.push(editor_state);
        // KLUDGE-PATCH: memory — a change since the last undo ends the
        // redo history (entering insert mode captures with no change yet:
        // `u i Esc U` still redoes, as in vim).
        self.drop_stale_redo();
    }

    // KLUDGE-PATCH: memory — the redo history is kept only while the text
    // is what the last undo / redo left.
    fn drop_stale_redo(&mut self) {
        if self.redo.depth() > 0 && self.redo.mark != Some(text_hash(&self.lines)) {
            self.redo.clear();
        }
    }

    // KLUDGE-PATCH: daily-driver — kludge-side edits (comment toggle,
    // surround, `:s`, block mode, LSP edits) take one undo snapshot the
    // same way edtui's own actions do; honours an open undo group.
    /// Take an undo snapshot of the current text and cursor.
    pub fn capture_undo(&mut self) {
        self.capture();
    }

    pub fn undo(&mut self) {
        if let Some(prev) = self.undo.pop() {
            let current = UndoState {
                lines: Flat::of(&self.lines),
                cursor: self.cursor,
            };
            self.lines = prev.lines.into_lines();
            self.cursor = prev.cursor;
            self.redo.push(current);
            self.redo.mark = Some(text_hash(&self.lines)); // KLUDGE-PATCH: memory
        }
    }

    pub fn redo(&mut self) {
        self.drop_stale_redo(); // KLUDGE-PATCH: memory
        if let Some(prev) = self.redo.pop() {
            let current = UndoState {
                lines: Flat::of(&self.lines),
                cursor: self.cursor,
            };
            self.lines = prev.lines.into_lines();
            self.cursor = prev.cursor;
            self.undo.push(current);
            self.redo.mark = Some(text_hash(&self.lines)); // KLUDGE-PATCH: memory
        }
    }
}

// KLUDGE-PATCH: undo-snapshot — the flat snapshot gives the same text back.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_snapshots_undo_and_redo_to_the_same_text() {
        for text in ["", "one", "a\n\nb\n", "\u{1f980}\u{e9}\n\tx\n\n"] {
            let mut st = EditorState::new(Lines::from(text));
            let before = st.lines.clone();
            st.capture();
            st.lines.push(vec!['z']);
            let after = st.lines.clone();
            st.undo();
            assert_eq!(st.lines, before, "{text:?}");
            st.redo();
            assert_eq!(st.lines, after, "{text:?}");
        }
    }

    // KLUDGE-PATCH: memory — the count and the byte budget hold, the
    // newest snapshot is kept, and a new change ends the redo history.
    #[test]
    fn the_stack_holds_its_count_and_byte_budget_and_keeps_the_newest() {
        let mut st = EditorState::new(Lines::from("x"));
        for i in 0..300 {
            st.lines = Lines::from(format!("{i}").as_str());
            st.capture();
        }
        assert_eq!(st.undo.depth(), 100);
        // 2M chars: 8 MB a snapshot, 8 fit in 64 MiB.
        let big = "a".repeat(2_000_000);
        for i in 0..20 {
            st.lines = Lines::from(format!("{i}{big}").as_str());
            st.capture();
        }
        assert!(st.undo.bytes() <= MAX_BYTES, "{}", st.undo.bytes());
        assert!(st.undo.depth() >= 1 && st.undo.depth() < 20);
        st.lines = Lines::from("now");
        st.undo();
        let first: String = st.lines.iter_row().next().unwrap().iter().take(2).collect();
        assert_eq!(first, "19", "the most recent snapshot is the one undone");
        // One snapshot larger than the whole budget is still kept.
        let huge = "b".repeat(MAX_BYTES / 4 + 10);
        st.lines = Lines::from(huge.as_str());
        st.capture();
        assert!(st.undo.depth() >= 1);
        assert!(st.undo.bytes() > MAX_BYTES);
        st.lines = Lines::from("y");
        st.capture();
        assert_eq!(st.undo.depth(), 1, "the oversized one went first");
    }

    #[test]
    fn a_new_change_ends_the_redo_history() {
        let mut st = EditorState::new(Lines::from("a"));
        st.capture();
        st.lines = Lines::from("b");
        st.undo();
        assert_eq!(st.redo.depth(), 1);
        // A capture with no change (entering insert mode) keeps it.
        st.capture();
        assert_eq!(st.redo.depth(), 1);
        st.redo();
        assert_eq!(st.lines, Lines::from("b"), "u i Esc U still redoes");
        st.undo();
        st.undo();
        st.capture();
        st.lines = Lines::from("c");
        st.redo();
        assert_eq!(
            st.lines,
            Lines::from("c"),
            "a change since: nothing to redo"
        );
        assert_eq!(st.redo.depth(), 0);
        // A change by a path that takes no snapshot ends it too.
        st.capture();
        st.lines = Lines::from("d");
        st.undo();
        st.lines = Lines::from("e");
        st.redo();
        assert_eq!(st.lines, Lines::from("e"));
    }
}
