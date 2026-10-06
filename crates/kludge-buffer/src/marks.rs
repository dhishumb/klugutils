//! Marks: `m{a-z}` is buffer-local and lives here; `m{A-Z}` is global
//! (file + position) and the host keeps it — the buffer only reports
//! [`MarkRequest`]s for those. `'x` jumps to the mark's line (first
//! non-blank), `` `x `` to its exact position; `''` / ``` `` ``` go back
//! to where the last jump started.

use std::collections::BTreeMap;

use edtui::Index2;

/// What a global-mark key asks the host to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkRequest {
    /// `m{A-Z}`: remember this buffer's path at `(row, col)`.
    Set { mark: char, row: usize, col: usize },
    /// `'X` (`exact = false`) / `` `X ``: jump to the mark, opening its
    /// file.
    Jump { mark: char, exact: bool },
}

/// A buffer's local marks.
#[derive(Clone, Debug, Default)]
pub struct Marks {
    map: BTreeMap<char, Index2>,
}

impl Marks {
    /// Set local mark `c` at `p`.
    pub fn set(&mut self, c: char, p: Index2) {
        self.map.insert(c, p);
    }

    /// Local mark `c`.
    #[must_use]
    pub fn get(&self, c: char) -> Option<Index2> {
        self.map.get(&c).copied()
    }

    /// True when no local mark is set (the edit hook skips its diff).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Follow an edit that changed rows `first..=last_old` of the old text
    /// and moved everything after by `delta` rows: marks below shift, a
    /// mark on a deleted row lands on the first changed row.
    pub fn shift(&mut self, first: usize, last_old: usize, delta: isize) {
        for p in self.map.values_mut() {
            if p.row > last_old {
                p.row = (p.row as isize + delta).max(0) as usize;
            } else if p.row > first && delta < 0 {
                let new_last = (last_old as isize + delta).max(first as isize) as usize;
                if p.row > new_last {
                    p.row = first;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_follow_inserted_and_deleted_lines() {
        let mut m = Marks::default();
        m.set('a', Index2::new(10, 2));
        m.set('b', Index2::new(3, 0));
        m.shift(5, 5, 2);
        assert_eq!(m.get('a'), Some(Index2::new(12, 2)));
        assert_eq!(m.get('b'), Some(Index2::new(3, 0)));
        m.shift(0, 4, -3);
        assert_eq!(m.get('a'), Some(Index2::new(9, 2)));
    }
}
