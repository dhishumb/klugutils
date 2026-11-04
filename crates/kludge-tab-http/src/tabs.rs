//! The request strip: the open request tabs above the URL bar.
//!
//! Each tab is a slot (`RequestSlot`, swapped with the live fields by
//! `switch_slot`), so the response, its view (folds, search, full
//! size), the sub-tab and the cursors all belong to the tab. `Enter` /
//! `o` / `l` on a request in the sidebar focus the tab that already has
//! it, reuse a blank active tab, or open a new one (at most
//! [`MAX_TABS`]); `gt` / `gT` (and `}` / `{`) switch, `x` closes (asks
//! first when the tab has unsaved edits), `+` marks a dirty tab and `+!`
//! one whose request another window saved since (`S` overwrites it).
//!
//! The strip is per session and saved like the editor's auto-workspace:
//! one `http/tabs` row keyed by the session's directory
//! (`SessionCtx::cwd`) holding each tab's request (by collection, folder
//! and name, so a re-sort or rename elsewhere can't point it at another
//! request), its unsaved working copy when dirty, and its sub-tabs. It is
//! written when a tab opens or closes, 2 s after the last key (edits and
//! tab switches), and when the session ends (`Tab::checkpoint`); a new
//! session in that directory opens with it.

use std::time::Duration;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use serde::{Deserialize, Serialize};

use crate::tree::RefKey;
use crate::{
    HttpTab, METHODS, Prompt, REQUEST_TABS, RESPONSE_TABS, ResponseState, SavedRequest, SidebarRef,
    StatusKind,
};

/// Most request tabs open at once.
pub(crate) const MAX_TABS: usize = 12;
const TREE_TABS: &str = "http/tabs";
/// Unsaved edits reach the saved strip this long after the last key.
const SAVE_AFTER: Duration = Duration::from_secs(2);

#[derive(Serialize, Deserialize, Default)]
struct StripRow {
    active: usize,
    tabs: Vec<StripTab>,
}

#[derive(Serialize, Deserialize)]
struct StripTab {
    /// `(collection, folder, name)` of the request the tab shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    req: Option<(String, String, String)>,
    /// The working copy, when it differs from the saved request (or
    /// there is none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    draft: Option<SavedRequest>,
    #[serde(default)]
    request_tab: usize,
    #[serde(default)]
    response_tab: usize,
}

impl HttpTab {
    fn tab_ref(&self, i: usize) -> Option<SidebarRef> {
        if i == self.active_slot {
            self.current
        } else {
            self.slots.get(i).and_then(|s| s.current)
        }
    }

    fn tab_dirty(&self, i: usize) -> bool {
        if i == self.active_slot {
            self.dirty
        } else {
            self.slots.get(i).is_some_and(|s| s.dirty)
        }
    }

    /// Tab `i` is dirty and its stored request was saved elsewhere since.
    fn tab_elsewhere(&self, i: usize) -> bool {
        if i == self.active_slot {
            self.elsewhere
        } else {
            self.slots.get(i).is_some_and(|s| s.elsewhere)
        }
    }

    /// The tab showing request `(col, req)`, if one does.
    pub(crate) fn find_open_tab(&self, col: usize, req: usize) -> Option<usize> {
        let want = Some(SidebarRef::Request { col, req });
        (0..self.slots.len()).find(|&i| self.tab_ref(i) == want)
    }

    /// Nothing in the active tab: no request, no edits, no URL, no response.
    fn active_is_blank(&self) -> bool {
        self.current.is_none()
            && !self.dirty
            && self.url.is_empty()
            && matches!(self.response, ResponseState::None)
    }

    /// `Enter` / `o` / `l` on a request: its tab if open, else this blank
    /// tab, else a new one.
    pub(crate) fn open_request_tab(&mut self, col: usize, req: usize) {
        if let Some(i) = self.find_open_tab(col, req) {
            self.switch_slot(i);
            self.strip_touched = Some(std::time::Instant::now());
            self.note_tab();
            return;
        }
        if !self.active_is_blank() {
            if self.slots.len() >= MAX_TABS {
                self.set_status(
                    format!("{MAX_TABS} request tabs open: x closes one"),
                    StatusKind::Error,
                );
                return;
            }
            self.new_slot();
        }
        self.load_request(col, req);
        self.save_strip();
    }

    /// `x`: close the active tab (asks when it has unsaved edits).
    pub(crate) fn close_tab_key(&mut self) {
        if self.dirty {
            self.prompt = Some(Prompt::CloseTab);
            return;
        }
        self.close_tab_now();
    }

    /// Close the active tab without asking.
    pub(crate) fn close_tab_now(&mut self) {
        self.close_active_slot();
        self.save_strip();
        self.note_tab();
    }

    /// `gt` / `gT` / `}` / `{`.
    pub(crate) fn cycle_tab(&mut self, delta: i32) {
        if self.slots.len() <= 1 {
            self.set_status(
                "one request tab (Enter / o in the sidebar opens more)".into(),
                StatusKind::Info,
            );
            return;
        }
        self.cycle_slot(delta);
        // Which tab is active is worth a write, but not one per key: the
        // quiet-save in `poll` picks it up.
        self.strip_touched = Some(std::time::Instant::now());
        self.note_tab();
    }

    fn note_tab(&mut self) {
        let (_, label, _) = self.tab_label(self.active_slot);
        self.set_status(
            format!("tab {}/{}: {label}", self.active_slot + 1, self.slots.len()),
            StatusKind::Info,
        );
    }

    /// `(method, label, dirty)` for tab `i`: the request's name, else the
    /// URL's path, else `(new)`.
    fn tab_label(&self, i: usize) -> (&'static str, String, bool) {
        let (method_idx, url) = if i == self.active_slot {
            (self.method_idx, self.url.as_str())
        } else {
            let s = &self.slots[i];
            (s.method_idx, s.url.as_str())
        };
        let method = METHODS.get(method_idx).copied().unwrap_or("GET");
        let named = match self.tab_ref(i) {
            Some(SidebarRef::Request { col, req }) => self
                .collections
                .get(col)
                .and_then(|c| c.requests.get(req))
                .map(|r| r.name.clone()),
            _ => None,
        };
        let label = named.unwrap_or_else(|| {
            if url.trim().is_empty() {
                "(new)".to_string()
            } else {
                let t = url.trim();
                let after = t.split_once("://").map_or(t, |x| x.1);
                after
                    .split_once('/')
                    .map_or_else(|| after.to_string(), |x| format!("/{}", x.1))
            }
        });
        let label: String = if label.chars().count() > 24 {
            label.chars().take(21).chain("...".chars()).collect()
        } else {
            label
        };
        (method, label, self.tab_dirty(i))
    }

    /// The strip: ` 1 GET users+ ` chips, the active one highlighted,
    /// scrolled so it is always in view.
    pub(crate) fn render_strip(&self, frame: &mut Frame, area: Rect) {
        let chips: Vec<(String, bool)> = (0..self.slots.len())
            .map(|i| {
                let (m, label, dirty) = self.tab_label(i);
                // `+!`: unsaved here, and saved in another window since.
                let mark = if self.tab_elsewhere(i) {
                    "+!"
                } else if dirty {
                    "+"
                } else {
                    ""
                };
                (
                    format!(" {} {m} {label}{mark} ", i + 1),
                    i == self.active_slot,
                )
            })
            .collect();
        let width = area.width as usize;
        let len = |c: &(String, bool)| c.0.chars().count() + 1;
        // First chip shown: move right until the active one fits.
        let mut first = 0;
        while first < self.active_slot
            && chips[first..=self.active_slot]
                .iter()
                .map(len)
                .sum::<usize>()
                + 2
                > width
        {
            first += 1;
        }
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut used = 0;
        if first > 0 {
            spans.push(Span::styled("<", Style::default().fg(Color::DarkGray)));
            used += 1;
        }
        let mut last = first;
        for (i, c) in chips.iter().enumerate().skip(first) {
            if used + len(c) + 1 > width && i > self.active_slot {
                break;
            }
            let style = if c.1 {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightCyan)
                    .bold()
            } else {
                Style::default().fg(Color::Gray)
            };
            spans.push(Span::styled(c.0.clone(), style));
            spans.push(Span::raw(" "));
            used += len(c);
            last = i;
        }
        if last + 1 < chips.len() {
            spans.push(Span::styled(">", Style::default().fg(Color::DarkGray)));
            used += 1;
        }
        let hint = " gt/gT tabs | x close";
        if used + hint.len() <= width {
            spans.push(Span::styled(hint, Style::default().fg(Color::DarkGray)));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    /// The row key: this session's directory.
    fn strip_key(&self) -> Vec<u8> {
        self.ctx.cwd().to_string_lossy().as_bytes().to_vec()
    }

    /// Unsaved edits: write the strip once the keys have been quiet for
    /// [`SAVE_AFTER`]. Returns whether it wrote.
    pub(crate) fn save_strip_if_quiet(&mut self) -> bool {
        match self.strip_touched {
            Some(at) if at.elapsed() >= SAVE_AFTER => {
                self.save_strip();
                true
            }
            _ => false,
        }
    }

    /// Write every tab's request, draft and sub-tabs.
    pub(crate) fn save_strip(&mut self) {
        self.strip_touched = None;
        let mut row = StripRow::default();
        for i in 0..self.slots.len() {
            let req = self.tab_ref(i).and_then(|r| match self.ref_key(r)? {
                RefKey::Request { col, folder, name } => Some((col, folder, name)),
                RefKey::Collection(_) => None,
            });
            let (working, has_url) = if i == self.active_slot {
                (request_of!(self), !self.url.trim().is_empty())
            } else {
                let s = &self.slots[i];
                (request_of!(s), !s.url.trim().is_empty())
            };
            let dirty = self.tab_dirty(i);
            let draft = (dirty || (req.is_none() && has_url)).then_some(working);
            if req.is_none() && draft.is_none() {
                continue;
            }
            if i == self.active_slot {
                row.active = row.tabs.len();
            }
            let (request_tab, response_tab) = if i == self.active_slot {
                (self.request_tab, self.response_tab)
            } else {
                (self.slots[i].request_tab, self.slots[i].response_tab)
            };
            row.tabs.push(StripTab {
                req,
                draft,
                request_tab,
                response_tab,
            });
        }
        let key = self.strip_key();
        let _ = if row.tabs.is_empty() {
            self.kv.delete(TREE_TABS, &key)
        } else {
            match serde_json::to_vec(&row) {
                Ok(bytes) => self.kv.put(TREE_TABS, &key, &bytes),
                Err(_) => return,
            }
        };
    }

    /// Open the strip a session in this directory last saved.
    pub(crate) fn restore_strip(&mut self) {
        let Ok(Some(bytes)) = self.kv.get(TREE_TABS, &self.strip_key()) else {
            return;
        };
        let Ok(row) = serde_json::from_slice::<StripRow>(&bytes) else {
            return;
        };
        let mut opened = 0usize;
        let mut active = 0usize;
        for (i, t) in row.tabs.iter().enumerate() {
            if opened >= MAX_TABS {
                break;
            }
            let found = t.req.as_ref().and_then(|(c, f, n)| {
                self.resolve_key(&RefKey::Request {
                    col: c.clone(),
                    folder: f.clone(),
                    name: n.clone(),
                })
            });
            if found.is_none() && t.draft.is_none() {
                continue;
            }
            if opened > 0 {
                self.new_slot();
            }
            opened += 1;
            if let Some(SidebarRef::Request { col, req }) = found {
                self.load_request(col, req);
            }
            if let Some(d) = &t.draft {
                fill_from_request!(self, d);
                self.dirty = true;
            }
            self.request_tab = t.request_tab.min(REQUEST_TABS.len() - 1);
            self.response_tab = t.response_tab.min(RESPONSE_TABS.len() - 1);
            if i == row.active {
                active = opened - 1;
            }
        }
        self.switch_slot(active);
        self.status = None;
        // The active tab's preset (a draft's own, or a slot other than
        // the last loaded). At construction the profile has not arrived
        // yet, so this is a no-op then (no store read) and `poll` fills
        // it on the poll that merges the profile.
        self.fill_preset_memo();
    }
}

/// Plan test 5: the request strip.
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use kludge_storage::KvStore;
    use kludge_tab_api::Tab;

    use super::*;
    use crate::test_support::{MemKv, keys, screen, tab_with_requests};

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    fn open_name(t: &HttpTab) -> Option<String> {
        match t.current {
            Some(SidebarRef::Request { col, req }) => {
                Some(t.collections[col].requests[req].name.clone())
            }
            _ => None,
        }
    }

    fn body_text(t: &HttpTab) -> Option<String> {
        t.resp_doc().map(|d| d.text.clone())
    }

    #[test]
    fn three_tabs_cycle_close_follow_and_come_back() {
        let rt = rt();
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let mut t = tab_with_requests(&rt, kv.clone(), 3);
        // Rows: api, r1, r2, r3. Each Enter opens a request in its tab
        // (the first reuses the blank one), each with its own response.
        for (i, name) in ["r1", "r2", "r3"].iter().enumerate() {
            keys(&mut t, "j\n");
            assert_eq!(t.slots.len(), i + 1);
            assert_eq!(open_name(&t).as_deref(), Some(*name));
            t.show_response(200, vec![], &format!("body of {name}"));
        }
        assert_eq!(t.active_slot, 2);
        // Enter on an open request focuses its tab.
        keys(&mut t, "k\n");
        assert_eq!((t.slots.len(), t.active_slot), (3, 1));
        let s = screen(&mut t, 140, 30);
        assert!(
            s.contains(" 1 GET r1 ") && s.contains(" 2 GET r2 ") && s.contains(" 3 GET r3 "),
            "{s}"
        );

        // gt / gT cycle, wrapping; the response follows.
        keys(&mut t, "gt");
        assert_eq!(t.active_slot, 2);
        assert_eq!(body_text(&t).as_deref(), Some("body of r3"));
        keys(&mut t, "gt");
        assert_eq!(t.active_slot, 0);
        keys(&mut t, "gT");
        assert_eq!(t.active_slot, 2);

        // x closes the active tab; the one now in front brings its response.
        keys(&mut t, "x");
        assert_eq!(t.slots.len(), 2);
        assert_eq!(open_name(&t).as_deref(), Some("r2"));
        assert_eq!(body_text(&t).as_deref(), Some("body of r2"));
        assert!(screen(&mut t, 140, 30).contains("body of r2"));

        // A dirty tab asks before closing and shows `+`.
        t.url.push_str("?edited=1");
        t.dirty = true;
        assert!(screen(&mut t, 140, 30).contains(" 2 GET r2+ "));
        keys(&mut t, "x");
        assert!(matches!(t.prompt, Some(Prompt::CloseTab)));
        keys(&mut t, "n");
        assert_eq!(t.slots.len(), 2);

        // The strip comes back in a new session in the same directory:
        // the requests, the order, the active tab and the unsaved edit.
        t.checkpoint();
        let mut u = HttpTab::new(
            kv.clone(),
            rt.handle().clone(),
            &kludge_tab_api::SessionCtx::default(),
        );
        assert_eq!(u.slots.len(), 2);
        assert_eq!(u.active_slot, 1);
        assert_eq!(open_name(&u).as_deref(), Some("r2"));
        assert!(u.dirty && u.url.ends_with("?edited=1"), "{}", u.url);
        u.switch_slot(0);
        assert_eq!(open_name(&u).as_deref(), Some("r1"));
        assert!(!u.dirty);
        // A session somewhere else starts blank.
        let other = kludge_tab_api::SessionCtx::new("/elsewhere".into(), "sh".into());
        let w = HttpTab::new(kv, rt.handle().clone(), &other);
        assert_eq!((w.slots.len(), w.current), (1, None));
    }

    #[test]
    fn at_most_twelve_tabs() {
        let rt = rt();
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let mut t = tab_with_requests(&rt, kv, MAX_TABS + 1);
        for _ in 0..=MAX_TABS {
            keys(&mut t, "j\n");
        }
        assert_eq!(t.slots.len(), MAX_TABS);
        assert!(
            t.status
                .as_ref()
                .is_some_and(|(m, _)| m.contains("x closes one"))
        );
        // The strip scrolls so the active tab is always drawn.
        let s = screen(&mut t, 90, 30);
        assert!(s.contains(&format!(" {MAX_TABS} GET r{MAX_TABS} ")), "{s}");
    }
}
