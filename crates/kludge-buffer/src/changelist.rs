//! vim's changelist (`g;` / `g,`): where the text changed, newest last,
//! 100 entries; one entry per line (a change on the line the newest
//! entry is on replaces it). Pure; the buffer pushes the cursor after
//! every real text change and shifts the entries with the edit, as it
//! does marks.

use edtui::Index2;

/// The changelist of one buffer.
#[derive(Clone, Debug)]
pub struct ChangeList {
    entries: Vec<Index2>,
    /// Where `g;` / `g,` stand: `None` until walked (then the next `g;`
    /// goes to the newest entry).
    pos: Option<usize>,
    cap: usize,
}

impl Default for ChangeList {
    fn default() -> Self {
        Self::new(100)
    }
}

impl ChangeList {
    /// An empty list keeping at most `cap` entries.
    #[must_use]
    pub fn new(cap: usize) -> Self {
        Self {
            entries: Vec::new(),
            pos: None,
            cap: cap.max(1),
        }
    }

    /// Record a change at `at`. Resets the walk.
    pub fn push(&mut self, at: Index2) {
        self.pos = None;
        if let Some(last) = self.entries.last_mut()
            && last.row == at.row
        {
            *last = at;
            return;
        }
        self.entries.push(at);
        if self.entries.len() > self.cap {
            self.entries.remove(0);
        }
    }

    /// `g;` `count` times: an older change. `None` at the oldest.
    pub fn older(&mut self, count: usize) -> Option<Index2> {
        if self.entries.is_empty() {
            return None;
        }
        let n = count.max(1);
        let pos = match self.pos {
            None => self.entries.len().checked_sub(n)?,
            Some(p) => p.checked_sub(n)?,
        };
        self.pos = Some(pos);
        self.entries.get(pos).copied()
    }

    /// `g,` `count` times: a newer change. `None` at the newest.
    pub fn newer(&mut self, count: usize) -> Option<Index2> {
        let p = self.pos?;
        let pos = p + count.max(1);
        if pos >= self.entries.len() {
            return None;
        }
        self.pos = Some(pos);
        self.entries.get(pos).copied()
    }

    /// Follow an edit: rows `first..=last_old` changed and the document
    /// grew by `delta` lines. Entries below move; entries inside a
    /// deletion collapse onto its first row.
    pub fn shift(&mut self, first: usize, last_old: usize, delta: isize) {
        for e in &mut self.entries {
            if e.row > last_old {
                e.row = (e.row as isize + delta).max(first as isize) as usize;
            } else if delta < 0 && e.row > first {
                let end_new = (last_old as isize + delta).max(first as isize) as usize;
                e.row = e.row.min(end_new);
            }
        }
    }

    /// The entries, oldest first (tests).
    #[must_use]
    pub fn entries(&self) -> &[Index2] {
        &self.entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(r: usize, c: usize) -> Index2 {
        Index2::new(r, c)
    }

    #[test]
    fn walks_back_and_forward() {
        let mut c = ChangeList::default();
        c.push(at(1, 0));
        c.push(at(5, 2));
        c.push(at(9, 1));
        assert_eq!(c.older(1), Some(at(9, 1)), "first g; is the newest");
        assert_eq!(c.older(1), Some(at(5, 2)));
        assert_eq!(c.older(1), Some(at(1, 0)));
        assert_eq!(c.older(1), None, "at the oldest");
        assert_eq!(c.newer(1), Some(at(5, 2)));
        assert_eq!(c.newer(2), None);
        assert_eq!(c.newer(1), Some(at(9, 1)));
    }

    #[test]
    fn one_entry_per_line_and_a_cap() {
        let mut c = ChangeList::new(3);
        c.push(at(1, 0));
        c.push(at(1, 4));
        assert_eq!(c.entries(), &[at(1, 4)]);
        for r in 2..6 {
            c.push(at(r, 0));
        }
        assert_eq!(c.entries().len(), 3);
        assert_eq!(c.entries()[0], at(3, 0));
    }

    #[test]
    fn counts_jump_several() {
        let mut c = ChangeList::default();
        for r in 0..5 {
            c.push(at(r, 0));
        }
        assert_eq!(c.older(3), Some(at(2, 0)));
    }

    #[test]
    fn entries_follow_inserted_and_deleted_lines() {
        let mut c = ChangeList::default();
        c.push(at(2, 0));
        c.push(at(10, 0));
        c.shift(4, 4, 3);
        assert_eq!(c.entries(), &[at(2, 0), at(13, 0)]);
        c.shift(1, 5, -4);
        assert_eq!(c.entries()[0].row, 1);
        assert_eq!(c.entries()[1].row, 9);
    }
}
