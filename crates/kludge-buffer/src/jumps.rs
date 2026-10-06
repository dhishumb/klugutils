//! The jump list: where `G`, `gg`, searches, `%`, `]d`, go-to-definition,
//! a references jump and `:N` came from, walked back and forth with
//! `<leader> [` / `<leader> ]` (vim's Ctrl-O / Ctrl-I, which kludge
//! can't bind).
//!
//! Generic over the location so the Editor tab can keep `(path, row,
//! col)` across files while a buffer reports plain positions.

/// A bounded back / forward list of locations.
#[derive(Clone, Debug)]
pub struct JumpList<L> {
    entries: Vec<L>,
    /// Index of the entry the walk is on; `entries.len()` = not walking.
    pos: usize,
    cap: usize,
}

impl<L> Default for JumpList<L> {
    fn default() -> Self {
        Self::new(100)
    }
}

impl<L> JumpList<L> {
    /// An empty list holding at most `cap` entries.
    #[must_use]
    pub fn new(cap: usize) -> Self {
        Self {
            entries: Vec::new(),
            pos: 0,
            cap: cap.max(1),
        }
    }

    /// Entries held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when nothing has been pushed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entries, oldest first (tests, `:jumps`).
    #[must_use]
    pub fn entries(&self) -> &[L] {
        &self.entries
    }
}

impl<L: Clone> JumpList<L> {
    /// Record a jump's origin. `same` says two locations are the same
    /// line (that older entry is dropped, so the list holds each line
    /// once). A push while walking drops the forward entries.
    pub fn push(&mut self, loc: L, same: impl Fn(&L, &L) -> bool) {
        self.entries.truncate(self.pos);
        self.entries.retain(|e| !same(e, &loc));
        self.entries.push(loc);
        if self.entries.len() > self.cap {
            let over = self.entries.len() - self.cap;
            self.entries.drain(..over);
        }
        self.pos = self.entries.len();
    }

    /// Step back from `here`. On the first step back, `here` is recorded
    /// so a step forward can return to it. `None` at the oldest entry.
    pub fn back(&mut self, here: L, same: impl Fn(&L, &L) -> bool) -> Option<L> {
        if self.pos == self.entries.len() {
            if self.entries.last().is_some_and(|l| same(l, &here)) {
                // Already on the newest entry: step past it.
                self.pos = self.entries.len() - 1;
            } else {
                self.entries.push(here);
                if self.entries.len() > self.cap {
                    self.entries.remove(0);
                }
                self.pos = self.entries.len() - 1;
            }
        }
        if self.pos == 0 {
            return None;
        }
        self.pos -= 1;
        self.entries.get(self.pos).cloned()
    }

    /// Step forward again; `None` at the newest entry.
    pub fn forward(&mut self) -> Option<L> {
        if self.pos + 1 >= self.entries.len() {
            return None;
        }
        self.pos += 1;
        self.entries.get(self.pos).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: &usize, b: &usize) -> bool {
        a == b
    }

    #[test]
    fn push_walk_back_and_forward() {
        let mut j = JumpList::new(100);
        j.push(1, same);
        j.push(5, same);
        j.push(9, same);
        // Now at line 20 after the last jump.
        assert_eq!(j.back(20, same), Some(9));
        assert_eq!(j.back(9, same), Some(5));
        assert_eq!(j.back(5, same), Some(1));
        assert_eq!(j.back(1, same), None);
        assert_eq!(j.forward(), Some(5));
        assert_eq!(j.forward(), Some(9));
        assert_eq!(j.forward(), Some(20), "back to where the walk started");
        assert_eq!(j.forward(), None);
    }

    #[test]
    fn duplicates_collapse_and_the_cap_holds() {
        let mut j = JumpList::new(3);
        for l in [1, 2, 1, 3, 4] {
            j.push(l, same);
        }
        assert_eq!(j.entries(), &[1, 3, 4]);
        // A push mid-walk drops what was ahead.
        let mut j = JumpList::new(10);
        j.push(1, same);
        j.push(2, same);
        j.back(3, same);
        j.push(7, same);
        assert_eq!(j.entries(), &[1, 7]);
    }
}
