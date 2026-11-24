//! The tab sidebar, and plyterm's one session picker. With `[window]
//! tab_bar = "sidebar"` the ⌘t / ⌘s groups open a sessions ▸ tabs tree
//! down the left edge, in place of the hidden bar's bottom card and the
//! group's which-key sheet: the card lists the tabs on one line, which is
//! no help for finding one among many, and says nothing about other
//! sessions. The `sessions` action (Cmd+o) opens it on the sessions
//! group with the search already started, whatever `tab_bar` says; it
//! replaced a second, centred picker that listed the same tree.
//!
//! Letters act, `/` searches. The group's own bindings keep working
//! exactly as they did (⌘t n, ⌘t 3, ⌘s m); on top of them j / k and the
//! arrows move a highlight and Enter jumps to it. `/` starts a search:
//! typed keys filter the tree (fuzzy, forgiving two letters swapped),
//! Enter jumps to the highlighted match, Esc leaves the search and a
//! second Esc the group. Opened by Cmd+o, one Esc closes it, as the old
//! picker's did.
//! A key the group binds keeps its binding — the zellij preset's `tab`
//! mode moves the active tab with j / k and the arrows, and the highlight
//! follows it there.
//!
//! This is only the list and its state machine; the app feeds it the
//! session list and the live layout, and the renderer draws what it says.

use ply_finder::{Finder, RankedMatch};

use crate::app::{SessionRowKind, session_matches, tab_label};
use crate::keymap::WhichKeyEntry;

/// Which group opened the sidebar: it decides where the highlight starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// ⌘t (ply) / Ctrl+t (zellij): on the current tab.
    Tabs,
    /// ⌘s (ply) / Ctrl+o (zellij): on the current session.
    Sessions,
}

impl Group {
    /// The group a key mode is, if it is one of the two. Same set as
    /// `tabflash::is_tab_group`.
    pub fn of(mode: &str) -> Option<Group> {
        match mode {
            "tabs" | "tab" => Some(Group::Tabs),
            "sessions" | "session" => Some(Group::Sessions),
            _ => None,
        }
    }
}

/// One line of the tree: a session, or one of its tabs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub session: String,
    /// `None` for the session's own row, else the tab's 0-based index.
    pub tab: Option<usize>,
    /// The session's name, or the tab's own name — empty for an unnamed
    /// tab, which the number already names.
    pub name: String,
    /// This window's session, or its active tab: marked with the accent.
    pub current: bool,
}

/// Where Enter goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub session: String,
    /// `None`: the session as it is; `Some(i)`: its tab `i` (0-based).
    pub tab: Option<usize>,
}

/// A key as the sidebar sees it. j, k and `/` arrive as `Char`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
    Esc,
    Backspace,
    Char(char),
}

/// What a key did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Not ours: the keymap gets it (a group letter, Esc out of the group).
    Pass,
    /// Taken; the sidebar changed (or deliberately didn't).
    Handled,
    /// Enter on a row: go there, and leave the group.
    Jump(Target),
}

/// The tree for this moment. Sessions in the daemon's order, each with
/// its tabs; the attached session's tabs come from the live layout
/// (`live_tabs`, `active`) rather than the last session list, which a
/// tab opened or renamed a moment ago may not have reached yet. A
/// session the list doesn't know yet (just created) goes first.
pub fn build_rows(
    sessions: &[ply_protocol::SessionInfo],
    current: Option<&str>,
    live_tabs: &[String],
    active: usize,
) -> Vec<Row> {
    // `(name, this window's active tab)` for each tab of a session.
    fn push(rows: &mut Vec<Row>, name: &str, mine: bool, tabs: Vec<(&str, bool)>) {
        rows.push(Row {
            session: name.to_string(),
            tab: None,
            name: name.to_string(),
            current: mine,
        });
        for (i, (tab, on)) in tabs.into_iter().enumerate() {
            let unnamed = tab.is_empty() || tab == (i + 1).to_string();
            rows.push(Row {
                session: name.to_string(),
                tab: Some(i),
                name: if unnamed {
                    String::new()
                } else {
                    tab.to_string()
                },
                current: mine && on,
            });
        }
    }
    let live: Vec<(&str, bool)> = live_tabs
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i == active))
        .collect();
    let mut rows = Vec::new();
    if let Some(cur) = current
        && !sessions.iter().any(|s| s.name == cur)
    {
        push(&mut rows, cur, true, live.clone());
    }
    for s in sessions {
        if Some(s.name.as_str()) == current {
            push(&mut rows, &s.name, true, live.clone());
        } else {
            let tabs = s.windows.iter().map(|w| (w.name.as_str(), false)).collect();
            push(&mut rows, &s.name, false, tabs);
        }
    }
    rows
}

/// The sidebar's state while a ⌘t / ⌘s group is open.
#[derive(Debug)]
pub struct Sidebar {
    group: Group,
    rows: Vec<Row>,
    /// Parallel to `rows`: the shape and the text a query matches, as
    /// `session_matches` (shared with the move-pane picker) takes them.
    kinds: Vec<SessionRowKind>,
    keys: Vec<String>,
    /// `Some` while searching (empty right after `/`).
    query: Option<String>,
    /// The rows on show, in tree order.
    matches: Vec<RankedMatch>,
    /// Index into `matches`.
    selected: usize,
    /// Opened searching (Cmd+o): Esc closes it rather than going back to
    /// the tree.
    esc_closes: bool,
}

impl Sidebar {
    /// Open on `rows`, the highlight on where you are: the current tab
    /// for ⌘t, the current session for ⌘s.
    pub fn new(group: Group, rows: Vec<Row>, finder: &mut Finder) -> Self {
        let mut sb = Sidebar {
            group,
            rows: Vec::new(),
            kinds: Vec::new(),
            keys: Vec::new(),
            query: None,
            matches: Vec::new(),
            selected: 0,
            esc_closes: false,
        };
        sb.load(rows);
        sb.refilter(finder);
        sb.home();
        sb
    }

    pub fn group(&self) -> Group {
        self.group
    }

    /// Start a search, as if `/` had been pressed, for the `sessions`
    /// action (Cmd+o): the picker you type into at once. Esc from it
    /// closes the sidebar.
    pub fn search(&mut self, finder: &mut Finder) {
        self.query = Some(String::new());
        self.esc_closes = true;
        self.refilter(finder);
        self.home();
    }

    /// The search text, while searching.
    pub fn query(&self) -> Option<&str> {
        self.query.as_deref()
    }

    /// The rows on show, in order.
    pub fn shown(&self) -> impl Iterator<Item = &Row> {
        self.matches.iter().map(|m| &self.rows[m.index])
    }

    /// Position of the highlight among `shown`.
    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn selected_row(&self) -> Option<&Row> {
        self.matches.get(self.selected).map(|m| &self.rows[m.index])
    }

    /// New data (a session list arrived, the layout changed). The
    /// highlight stays on the same session or tab; one that sat on the
    /// current tab follows it, so a tab switched under the open sidebar
    /// (zellij's `tab` mode, ⌘] from a binding) carries the highlight.
    pub fn set_rows(&mut self, rows: Vec<Row>, finder: &mut Finder) {
        if rows == self.rows {
            return;
        }
        let prev = self.selected_row().cloned();
        self.load(rows);
        self.refilter(finder);
        if let Some(prev) = prev {
            let found = if prev.current {
                self.position(|r| r.current && r.tab.is_some() == prev.tab.is_some())
            } else {
                None
            };
            if let Some(i) =
                found.or_else(|| self.position(|r| r.session == prev.session && r.tab == prev.tab))
            {
                self.selected = i;
            }
        }
    }

    /// One key. `bound` says whether the group's keymap binds it, in
    /// which case j / k / the arrows / `/` leave it to the binding.
    /// Enter is always ours: `[modes."*"]` binds it to leave the group,
    /// which is what it does when there is nothing to jump to.
    pub fn key(&mut self, key: Key, bound: bool, finder: &mut Finder) -> Outcome {
        if let Some(q) = self.query.as_mut() {
            match key {
                Key::Char(c) => {
                    q.push(c);
                    self.refilter(finder);
                }
                Key::Backspace => {
                    if q.pop().is_none() {
                        self.stop_search(finder);
                    } else {
                        self.refilter(finder);
                    }
                }
                Key::Up => self.step(-1),
                Key::Down => self.step(1),
                Key::Enter => {
                    return self.target().map_or(Outcome::Handled, Outcome::Jump);
                }
                Key::Esc if self.esc_closes => return Outcome::Pass,
                Key::Esc => self.stop_search(finder),
            }
            return Outcome::Handled;
        }
        match key {
            Key::Down | Key::Char('j') if !bound => self.step(1),
            Key::Up | Key::Char('k') if !bound => self.step(-1),
            Key::Char('/') if !bound => self.query = Some(String::new()),
            Key::Enter => return self.target().map_or(Outcome::Pass, Outcome::Jump),
            _ => return Outcome::Pass,
        }
        Outcome::Handled
    }

    fn target(&self) -> Option<Target> {
        self.selected_row().map(|r| Target {
            session: r.session.clone(),
            tab: r.tab,
        })
    }

    fn step(&mut self, delta: isize) {
        let last = self.matches.len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(delta).min(last);
    }

    /// Back to the whole tree, the highlight where the search left it.
    fn stop_search(&mut self, finder: &mut Finder) {
        let prev = self.selected_row().cloned();
        self.query = None;
        self.refilter(finder);
        if let Some(i) = prev.and_then(|p| self.position(|r| *r == p)) {
            self.selected = i;
        }
    }

    /// Highlight where you are for this group.
    fn home(&mut self) {
        let tab_first = self.group == Group::Tabs;
        let at = tab_first
            .then(|| self.position(|r| r.current && r.tab.is_some()))
            .flatten()
            .or_else(|| self.position(|r| r.current && r.tab.is_none()));
        self.selected = at.unwrap_or(0);
    }

    fn position(&self, f: impl Fn(&Row) -> bool) -> Option<usize> {
        self.matches.iter().position(|m| f(&self.rows[m.index]))
    }

    fn load(&mut self, rows: Vec<Row>) {
        self.kinds.clear();
        self.keys.clear();
        let mut si = 0;
        for (i, r) in rows.iter().enumerate() {
            match r.tab {
                None => {
                    if i > 0 {
                        si += 1;
                    }
                    self.kinds.push(SessionRowKind::Session(si));
                    self.keys.push(r.name.clone());
                }
                Some(wi) => {
                    self.kinds.push(SessionRowKind::Tab(si, wi));
                    self.keys.push(tab_label(wi, &r.name));
                }
            }
        }
        self.rows = rows;
    }

    /// Re-run the query; the best hit gets the highlight.
    fn refilter(&mut self, finder: &mut Finder) {
        let q = self.query.as_deref().unwrap_or("");
        (self.matches, self.selected) = session_matches(&self.kinds, &self.keys, q, finder);
    }
}

/// The first row of `len` to show in `cap` lines so `selected` is on
/// screen, centred where the list allows.
pub fn scroll_start(len: usize, selected: usize, cap: usize) -> usize {
    if cap == 0 || len <= cap {
        return 0;
    }
    selected.saturating_sub(cap / 2).min(len - cap)
}

/// The keys listed at the sidebar's foot. Searching: how to finish.
/// Otherwise `/`, the highlight's keys where the group leaves them free,
/// Enter, then the group's own letters (its which-key sheet, which the
/// sidebar replaces).
pub fn footer(
    searching: bool,
    letters: Vec<WhichKeyEntry>,
    jk_free: bool,
    arrows_free: bool,
    slash_free: bool,
) -> Vec<WhichKeyEntry> {
    let e = |k: &str, d: &str| WhichKeyEntry {
        key: k.to_string(),
        desc: d.to_string(),
        prefix: false,
    };
    if searching {
        return vec![e("Enter", "jump"), e("↑↓", "move"), e("Esc", "stop search")];
    }
    let mut out = Vec::new();
    if slash_free {
        out.push(e("/", "search"));
    }
    match (jk_free, arrows_free) {
        (true, _) => out.push(e("J K", "move")),
        (false, true) => out.push(e("↑↓", "move")),
        (false, false) => {}
    }
    out.push(e("Enter", "jump"));
    out.extend(letters);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ply_protocol::{SessionInfo, WindowSummary};

    fn session(name: &str, tabs: &[&str]) -> SessionInfo {
        SessionInfo {
            name: name.to_string(),
            pane_count: 1,
            attached: false,
            panes: Vec::new(),
            windows: tabs
                .iter()
                .enumerate()
                .map(|(i, t)| WindowSummary {
                    index: i as u32,
                    name: t.to_string(),
                    active: i == 0,
                    panes: Vec::new(),
                })
                .collect(),
            clients: 0,
            last_used: 0,
            cols: 0,
            rows: 0,
        }
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// `main` (attached; tabs 1, vim, 3 with vim active) and `work`.
    fn rows() -> Vec<Row> {
        let list = [
            session("main", &["1", "stale"]),
            session("work", &["1", "logs"]),
        ];
        build_rows(&list, Some("main"), &names(&["1", "vim", "3"]), 1)
    }

    /// The shown rows as `session/tab` (`main`, `main/1`, …), with the
    /// highlighted one in brackets.
    fn view(sb: &Sidebar) -> Vec<String> {
        sb.shown()
            .enumerate()
            .map(|(i, r)| {
                let s = match r.tab {
                    None => r.session.clone(),
                    Some(t) => format!("{}/{}", r.session, t + 1),
                };
                if i == sb.selected() {
                    format!("[{s}]")
                } else {
                    s
                }
            })
            .collect()
    }

    #[test]
    fn the_tree_takes_the_attached_sessions_tabs_from_the_layout() {
        let r = rows();
        assert_eq!(r.len(), 7);
        // The live layout's three tabs, not the list's two stale ones.
        assert_eq!(r[2].name, "vim");
        assert!(r[2].current, "the active tab is marked");
        assert_eq!(r[1].name, "", "an unnamed tab is its number");
        assert!(r[0].current && !r[1].current && !r[3].current);
        // Another session: nothing current, even its active tab.
        assert_eq!(r[4].name, "work");
        assert!(r[4..].iter().all(|r| !r.current));
        assert_eq!(r[6].name, "logs");
        // A session too new for the list still shows, first.
        let r = build_rows(&[session("work", &["1"])], Some("new"), &names(&["1"]), 0);
        assert_eq!((r[0].session.as_str(), r[0].current), ("new", true));
        assert!(r[1].current);
        assert_eq!(r[2].session, "work");
    }

    #[test]
    fn the_highlight_starts_where_you_are() {
        let mut f = Finder::new();
        let tabs = Sidebar::new(Group::Tabs, rows(), &mut f);
        assert_eq!(
            view(&tabs),
            [
                "main", "main/1", "[main/2]", "main/3", "work", "work/1", "work/2"
            ]
        );
        let sessions = Sidebar::new(Group::Sessions, rows(), &mut f);
        assert_eq!(sessions.selected_row().unwrap().tab, None);
        assert_eq!(sessions.selected(), 0);
        assert_eq!(Group::of("tabs"), Some(Group::Tabs));
        assert_eq!(Group::of("session"), Some(Group::Sessions));
        for m in ["tabs", "tab", "sessions", "session", "panes", "go", "pane"] {
            assert_eq!(
                Group::of(m).is_some(),
                crate::tabflash::is_tab_group(m),
                "{m}"
            );
        }
    }

    #[test]
    fn j_k_and_the_arrows_move_unless_the_group_binds_them() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Tabs, rows(), &mut f);
        assert_eq!(sb.key(Key::Char('j'), false, &mut f), Outcome::Handled);
        assert_eq!(sb.key(Key::Down, false, &mut f), Outcome::Handled);
        assert_eq!(sb.selected(), 4);
        assert_eq!(sb.key(Key::Char('k'), false, &mut f), Outcome::Handled);
        assert_eq!(sb.key(Key::Up, false, &mut f), Outcome::Handled);
        assert_eq!(sb.selected(), 2);
        for _ in 0..10 {
            sb.key(Key::Down, false, &mut f);
        }
        assert_eq!(sb.selected(), 6, "stops at the end");
        // zellij's `tab` mode binds j / k / ↑ / ↓ to switch tabs: theirs.
        assert_eq!(sb.key(Key::Char('j'), true, &mut f), Outcome::Pass);
        assert_eq!(sb.key(Key::Up, true, &mut f), Outcome::Pass);
        assert_eq!(sb.selected(), 6);
        // The group's letters are never the sidebar's.
        for c in ['n', 'x', 'r', 'h', 'l', '3'] {
            assert_eq!(sb.key(Key::Char(c), true, &mut f), Outcome::Pass, "{c}");
        }
        assert_eq!(sb.key(Key::Esc, true, &mut f), Outcome::Pass, "Esc leaves");
    }

    #[test]
    fn enter_jumps_to_the_highlighted_tab_or_session() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Tabs, rows(), &mut f);
        sb.key(Key::Down, false, &mut f);
        assert_eq!(
            sb.key(Key::Enter, true, &mut f),
            Outcome::Jump(Target {
                session: "main".into(),
                tab: Some(2),
            }),
            "bound by [modes.\"*\"] and still ours"
        );
        let mut sb = Sidebar::new(Group::Sessions, rows(), &mut f);
        sb.key(Key::Down, false, &mut f);
        sb.key(Key::Down, false, &mut f);
        sb.key(Key::Down, false, &mut f);
        sb.key(Key::Down, false, &mut f);
        assert_eq!(
            sb.key(Key::Enter, true, &mut f),
            Outcome::Jump(Target {
                session: "work".into(),
                tab: None,
            })
        );
        // Nothing to jump to: Enter does what it always did.
        let mut empty = Sidebar::new(Group::Tabs, Vec::new(), &mut f);
        assert_eq!(empty.key(Key::Enter, true, &mut f), Outcome::Pass);
    }

    #[test]
    fn slash_searches_and_esc_backs_out_one_level_at_a_time() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Tabs, rows(), &mut f);
        assert_eq!(sb.key(Key::Char('/'), false, &mut f), Outcome::Handled);
        assert_eq!(sb.query(), Some(""));
        // Searching, the group's letters are text.
        for c in "logs".chars() {
            assert_eq!(sb.key(Key::Char(c), true, &mut f), Outcome::Handled);
        }
        assert_eq!(sb.query(), Some("logs"));
        // The hit, under its session; the best hit is highlighted.
        assert_eq!(view(&sb), ["work", "[work/2]"]);
        assert_eq!(
            sb.key(Key::Enter, true, &mut f),
            Outcome::Jump(Target {
                session: "work".into(),
                tab: Some(1),
            })
        );
        // Backspace edits; a typo nothing matches shows nothing, and
        // Enter on nothing stays put.
        sb.key(Key::Backspace, true, &mut f);
        assert_eq!(sb.query(), Some("log"));
        sb.key(Key::Char('q'), true, &mut f);
        sb.key(Key::Char('q'), true, &mut f);
        assert_eq!(sb.shown().count(), 0);
        assert_eq!(sb.key(Key::Enter, true, &mut f), Outcome::Handled);
        for _ in 0..2 {
            sb.key(Key::Backspace, true, &mut f);
        }
        assert_eq!(view(&sb), ["work", "[work/2]"]);
        // Esc leaves the search, the highlight kept on the hit…
        assert_eq!(sb.key(Key::Esc, true, &mut f), Outcome::Handled);
        assert_eq!(sb.query(), None);
        assert_eq!(sb.shown().count(), 7);
        assert_eq!(sb.selected_row().unwrap().name, "logs");
        // …and a second Esc is the group's: back to normal.
        assert_eq!(sb.key(Key::Esc, true, &mut f), Outcome::Pass);
        // Backspace on an empty query leaves the search too.
        sb.key(Key::Char('/'), false, &mut f);
        assert_eq!(sb.key(Key::Backspace, true, &mut f), Outcome::Handled);
        assert_eq!(sb.query(), None);
        // A group that binds `/` keeps it.
        assert_eq!(sb.key(Key::Char('/'), true, &mut f), Outcome::Pass);
    }

    /// Cmd+o: the sidebar opens on the sessions group already searching,
    /// on the session you are in; typing filters, Enter goes, and one Esc
    /// closes it (the keymap's Esc, so the group goes too).
    #[test]
    fn opened_by_the_sessions_action_it_is_already_searching() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Sessions, rows(), &mut f);
        sb.search(&mut f);
        assert_eq!(sb.query(), Some(""));
        assert_eq!(sb.shown().count(), 7, "the whole tree to start");
        assert_eq!(view(&sb)[0], "[main]", "on the current session");
        // Letters the group binds (`m`) are text now.
        for c in "work".chars() {
            assert_eq!(sb.key(Key::Char(c), true, &mut f), Outcome::Handled);
        }
        assert_eq!(view(&sb), ["[work]", "work/1", "work/2"]);
        assert_eq!(
            sb.key(Key::Enter, true, &mut f),
            Outcome::Jump(Target {
                session: "work".into(),
                tab: None,
            })
        );
        assert_eq!(sb.key(Key::Esc, true, &mut f), Outcome::Pass, "Esc closes");
        assert_eq!(sb.query(), Some("work"), "nothing reset on the way out");
        // Opened by ⌘s and searched with `/`, Esc still backs out a level.
        let mut sb = Sidebar::new(Group::Sessions, rows(), &mut f);
        sb.key(Key::Char('/'), false, &mut f);
        assert_eq!(sb.key(Key::Esc, true, &mut f), Outcome::Handled);
        assert_eq!(sb.query(), None);
    }

    #[test]
    fn arrows_move_through_the_matches_while_searching() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Tabs, rows(), &mut f);
        sb.key(Key::Char('/'), false, &mut f);
        sb.key(Key::Char('m'), true, &mut f);
        let first = sb.selected();
        // The arrows move even where the group binds them: searching,
        // every key is the search's.
        sb.key(Key::Down, true, &mut f);
        assert_eq!(sb.selected(), (first + 1).min(sb.shown().count() - 1));
        sb.key(Key::Up, true, &mut f);
        assert_eq!(sb.selected(), first);
    }

    #[test]
    fn new_data_keeps_the_highlight_and_follows_the_current_tab() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Tabs, rows(), &mut f);
        // The active tab moves 2 → 3 (zellij's `tab` mode, j): so does
        // the highlight that sat on it.
        let list = [
            session("main", &["1", "stale"]),
            session("work", &["1", "logs"]),
        ];
        let live = names(&["1", "vim", "3"]);
        sb.set_rows(build_rows(&list, Some("main"), &live, 2), &mut f);
        assert_eq!(sb.selected(), 3);
        // A highlight moved elsewhere stays there, by name not position:
        // a session listed ahead of it doesn't shift it.
        sb.key(Key::Down, false, &mut f);
        sb.key(Key::Down, false, &mut f);
        sb.key(Key::Down, false, &mut f);
        assert_eq!(sb.selected_row().unwrap().name, "logs");
        let list = [
            session("aaa", &["1"]),
            session("main", &["1"]),
            session("work", &["1", "logs"]),
        ];
        sb.set_rows(build_rows(&list, Some("main"), &live, 0), &mut f);
        assert_eq!(sb.selected_row().unwrap().name, "logs");
        assert_eq!(sb.selected(), 8);
    }

    /// Which of the sidebar's keys each preset's groups leave free. ply's
    /// ⌘t / ⌘s take none of them; zellij's `tab` mode moves the active
    /// tab with j / k / ↑ / ↓ itself, so there only `/` and Enter are
    /// the sidebar's (the highlight follows the tab).
    #[test]
    fn the_presets_leave_the_sidebar_its_keys() {
        use crate::keymap::{KeyChord, Keymap};
        let binds = |km: &Keymap, mode: &str, chord: &str| {
            km.lookup(Some(mode), &KeyChord::parse(chord).unwrap())
                .is_some()
        };
        let ply = Keymap::preset("ply");
        let zellij = Keymap::preset("zellij");
        for (km, mode) in [(&ply, "tabs"), (&ply, "sessions"), (&zellij, "session")] {
            for chord in ["j", "k", "up", "down", "/"] {
                assert!(!binds(km, mode, chord), "{mode} {chord}");
            }
            // `[modes."*"]` binds Enter to leave; the sidebar takes it.
            assert!(binds(km, mode, "enter"), "{mode}");
        }
        // zellij's own `tab` mode inherits ply's `tabs` but is its own.
        assert!(!binds(&zellij, "tabs", "j"));
        for chord in ["j", "k", "up", "down"] {
            assert!(binds(&zellij, "tab", chord), "tab {chord}");
        }
        assert!(!binds(&zellij, "tab", "/"));
    }

    #[test]
    fn the_list_scrolls_to_keep_the_highlight_in_view() {
        assert_eq!(scroll_start(5, 4, 10), 0, "fits");
        assert_eq!(scroll_start(30, 0, 10), 0);
        assert_eq!(scroll_start(30, 12, 10), 7, "centred");
        assert_eq!(scroll_start(30, 29, 10), 20, "never past the end");
        assert_eq!(scroll_start(30, 3, 0), 0);
    }

    #[test]
    fn the_footer_lists_search_the_free_moves_and_the_letters() {
        let letters = vec![WhichKeyEntry {
            key: "n".into(),
            desc: "new tab".into(),
            prefix: false,
        }];
        let keys = |v: Vec<WhichKeyEntry>| v.into_iter().map(|e| e.key).collect::<Vec<_>>();
        assert_eq!(
            keys(footer(false, letters.clone(), true, true, true)),
            ["/", "J K", "Enter", "n"]
        );
        // zellij's tab mode: j / k / arrows are its own.
        assert_eq!(
            keys(footer(false, letters.clone(), false, false, true)),
            ["/", "Enter", "n"]
        );
        assert_eq!(
            keys(footer(false, letters.clone(), false, true, false)),
            ["↑↓", "Enter", "n"]
        );
        // Searching, the letters are text: they aren't listed.
        assert_eq!(
            keys(footer(true, letters, true, true, true)),
            ["Enter", "↑↓", "Esc"]
        );
    }
}
