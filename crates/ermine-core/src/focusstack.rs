//! The tab focus stack behind `tab-focus stack-prev` / `stack-next`, a port of
//! qutebrowser's `TabDeque` (`mainwindow/tabbedbrowser.py`).
//!
//! Every tab switch pushes the tab that lost the focus (`on_switch`). `prev` pops the most
//! recent one that still exists and keeps the tab it leaves on a second stack, so `next`
//! walks forward again, like a browser's back and forward. Closed tabs are not removed
//! when they close: `alive` skips them when they come up. The stack holds at most
//! `tabs.focus_stack_size` entries (negative: unbounded), dropping the oldest.

use std::collections::VecDeque;

#[derive(Debug, Clone)]
pub struct FocusStack<T> {
    stack: VecDeque<T>,
    /// Tabs `prev` stepped back from, for `next`.
    deleted: Vec<T>,
    max: Option<usize>,
    /// The switch `prev` or `next` asked for is not a new entry.
    ignore_next: bool,
    /// The switch `next` asked for keeps the forward stack.
    keep_deleted_next: bool,
}

impl<T: Copy + PartialEq> FocusStack<T> {
    /// A stack of at most `size` entries (`tabs.focus_stack_size`; negative: no limit).
    pub fn new(size: i64) -> Self {
        Self {
            stack: VecDeque::new(),
            deleted: Vec::new(),
            max: usize::try_from(size).ok(),
            ignore_next: false,
            keep_deleted_next: false,
        }
    }

    /// `tabs.focus_stack_size` changed: keep the newest entries.
    pub fn set_size(&mut self, size: i64) {
        self.max = usize::try_from(size).ok();
        self.trim();
    }

    fn trim(&mut self) {
        if let Some(max) = self.max {
            while self.stack.len() > max {
                self.stack.pop_front();
            }
        }
    }

    /// The focus moved away from tab `old`.
    pub fn on_switch(&mut self, old: T) {
        if std::mem::take(&mut self.ignore_next) {
            self.keep_deleted_next = false;
            return;
        }
        if !std::mem::take(&mut self.keep_deleted_next) {
            self.deleted.clear();
        }
        self.stack.push_back(old);
        self.trim();
    }

    /// The tab before `cur` that still exists, for `stack-prev`; the caller switches to it.
    pub fn prev(&mut self, cur: T, alive: impl Fn(T) -> bool) -> Option<T> {
        loop {
            let tab = self.stack.pop_back()?;
            if tab != cur && alive(tab) {
                self.deleted.push(cur);
                self.ignore_next = true;
                return Some(tab);
            }
        }
    }

    /// The tab `prev` stepped back from, for `stack-next`; the caller switches to it.
    pub fn next(&mut self, cur: T, alive: impl Fn(T) -> bool) -> Option<T> {
        loop {
            let tab = self.deleted.pop()?;
            if tab != cur && alive(tab) {
                // The switch pushes `cur` on the stack as usual, but keeps the way forward.
                self.keep_deleted_next = true;
                return Some(tab);
            }
        }
    }

    /// A switch that `prev`/`next` announced did not happen after all.
    pub fn cancel(&mut self) {
        self.ignore_next = false;
        self.keep_deleted_next = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tabs 1..=n, switching like the shell does: `on_switch(old)` on every change.
    struct Browser {
        stack: FocusStack<u32>,
        cur: u32,
        open: Vec<u32>,
    }

    impl Browser {
        fn new(size: i64, tabs: u32) -> Self {
            Self {
                stack: FocusStack::new(size),
                cur: 1,
                open: (1..=tabs).collect(),
            }
        }
        fn switch(&mut self, to: u32) {
            if to != self.cur {
                self.stack.on_switch(self.cur);
                self.cur = to;
            }
        }
        fn prev(&mut self) -> Option<u32> {
            let open = self.open.clone();
            let t = self.stack.prev(self.cur, |t| open.contains(&t))?;
            self.switch(t);
            Some(t)
        }
        fn next(&mut self) -> Option<u32> {
            let open = self.open.clone();
            let t = self.stack.next(self.cur, |t| open.contains(&t))?;
            self.switch(t);
            Some(t)
        }
    }

    #[test]
    fn back_and_forth_through_the_visits() {
        let mut b = Browser::new(10, 4);
        for t in [2, 3, 4] {
            b.switch(t);
        }
        assert_eq!(b.prev(), Some(3));
        assert_eq!(b.prev(), Some(2));
        assert_eq!(b.prev(), Some(1));
        assert_eq!(b.prev(), None);
        assert_eq!(b.next(), Some(2));
        assert_eq!(b.next(), Some(3));
        assert_eq!(b.next(), Some(4));
        assert_eq!(b.next(), None);
        // And back again: the forward steps were pushed as ordinary switches.
        assert_eq!(b.prev(), Some(3));
    }

    #[test]
    fn a_new_switch_drops_the_way_forward() {
        let mut b = Browser::new(10, 4);
        for t in [2, 3] {
            b.switch(t);
        }
        assert_eq!(b.prev(), Some(2));
        b.switch(4);
        assert_eq!(b.next(), None);
        assert_eq!(b.prev(), Some(2));
    }

    #[test]
    fn closed_tabs_are_skipped() {
        let mut b = Browser::new(10, 4);
        for t in [2, 3, 4] {
            b.switch(t);
        }
        b.open.retain(|&t| t != 3);
        assert_eq!(b.prev(), Some(2));
        b.open.retain(|&t| t != 4);
        assert_eq!(b.next(), None);
    }

    #[test]
    fn size_limits_the_history() {
        let mut b = Browser::new(2, 5);
        for t in [2, 3, 4, 5] {
            b.switch(t);
        }
        assert_eq!(b.prev(), Some(4));
        assert_eq!(b.prev(), Some(3));
        assert_eq!(b.prev(), None);
        let mut none = Browser::new(0, 3);
        none.switch(2);
        assert_eq!(none.prev(), None);
        let mut unbounded = Browser::new(-1, 30);
        for t in 2..=30 {
            unbounded.switch(t);
        }
        for want in (1..30).rev() {
            assert_eq!(unbounded.prev(), Some(want));
        }
        let mut s = FocusStack::new(-1);
        for t in 0..5 {
            s.on_switch(t);
        }
        s.set_size(2);
        assert_eq!(s.prev(9, |_| true), Some(4));
        assert_eq!(s.prev(4, |_| true), Some(3));
        assert_eq!(s.prev(3, |_| true), None);
    }

    #[test]
    fn revisits_stay_in_order() {
        let mut b = Browser::new(10, 3);
        b.switch(2);
        b.switch(1);
        b.switch(2);
        // Visits 1, 2, 1, 2: stepping back walks them in reverse.
        assert_eq!(b.prev(), Some(1));
        assert_eq!(b.prev(), Some(2));
        assert_eq!(b.prev(), Some(1));
        assert_eq!(b.prev(), None);
        assert_eq!(b.next(), Some(2));
    }
}
