//! This module contains a "brute-force" implementation of undo and redo.
//! It stores the entire editor state at each action.
//!
//! This approach works for basic undo/redo needs, but its not the most efficient.
//! In the long run, this should be replaced with an action-based mechanism.
use crate::{EditorState, Index2, Lines};

#[derive(Debug, Clone)]
pub(crate) struct Stack {
    inner: Vec<UndoState>,
    max_size: usize,
}

impl Stack {
    pub(crate) fn new() -> Self {
        Self {
            inner: Vec::new(),
            max_size: 100,
        }
    }

    pub(crate) fn pop(&mut self) -> Option<UndoState> {
        self.inner.pop()
    }

    pub(crate) fn push(&mut self, value: UndoState) {
        self.inner.push(value);
        if self.len() > self.max_size {
            self.remove(0);
        }
    }

    // KLUDGE-PATCH: motions — read-only depth for undo-group tests.
    pub(crate) fn depth(&self) -> usize {
        self.inner.len()
    }

    fn len(&mut self) -> usize {
        self.inner.len()
    }

    fn remove(&mut self, index: usize) {
        self.inner.remove(index);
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
        }
    }

    pub fn redo(&mut self) {
        if let Some(prev) = self.redo.pop() {
            let current = UndoState {
                lines: Flat::of(&self.lines),
                cursor: self.cursor,
            };
            self.lines = prev.lines.into_lines();
            self.cursor = prev.cursor;
            self.undo.push(current);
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
}
