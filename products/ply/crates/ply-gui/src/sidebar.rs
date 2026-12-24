//! The tab sidebar, and plyterm's one session picker. With `[window]
//! tab_bar = "sidebar"` the ⌘t / ⌘s groups open a sessions ▸ tabs tree
//! in a panel at the top left, in place of the hidden bar's bottom card and the
//! group's which-key sheet: the card lists the tabs on one line, which is
//! no help for finding one among many, and says nothing about other
//! sessions. The `sessions` action (Cmd+o) opens it on the sessions
//! group with the search already started, whatever `tab_bar` says; it
//! replaced a second, centred picker that listed the same tree.
//!
//! Letters act, `/` searches. The group's own bindings keep working
//! (⌘t n, ⌘t 3, ⌘s m); on top of them j / k and the
//! arrows move a highlight and Enter jumps to it. `/` starts a search:
//! typed keys filter the tree (fuzzy, forgiving two letters swapped),
//! Enter jumps to the highlighted match, Esc leaves the search and a
//! second Esc the group. Opened by Cmd+o, one Esc closes it, as the old
//! picker's did.
//! A key the group binds keeps its binding — the zellij preset's `tab`
//! mode moves the active tab with j / k and the arrows, and the highlight
//! follows it there.
//!
//! While it is up, the tab actions act on the highlighted row, not on
//! the tab the window is in: `close tab`, `rename tab` and the two
//! `move tab` actions, whichever key the keymap gave them. A user closed
//! a running session from here when `x` on a highlighted tab closed the
//! tab they were standing in. ⌘t opens with the highlight on the current
//! tab, so ⌘t `x` at speed still closes that one.
//!
//! `x` and Backspace (or forward Delete) close the highlighted row. On a
//! tab row that closes the tab, at once when nothing runs in it, and
//! after `y` answers a question when a program does. On a session's row
//! it deletes the session, as `ply delete` does, once `y` answers the
//! question it puts at the foot. Every other key, Enter included (it is
//! the jump key, pressed by reflex), says no. It refuses the window's own
//! session, and one another window is on: plyd kills the shells under an
//! attached window and leaves it on a session that no longer exists, and
//! it is not the sidebar's place to decide where that window goes
//! instead. Another session's only tab is refused too: closing it would
//! delete the session by the back door.
//!
//! The sidebar stays up after a tab closes, whichever key closed it, the
//! highlight on the tab that took its place (the one before it, when it
//! was the last), so `x x x` closes three; Esc leaves. A user closing
//! several tabs had to open it again for each when ⌘t `x` left the group.
//! This window's only tab is replaced rather than closed, and the group
//! leaves after it as before.
//!
//! `r` (or `rename tab`) renames the highlighted row in place, any
//! session or tab, running or only saved: the row becomes an edit field,
//! Enter saves, Esc cancels, and a refusal leaves the field open.
//!
//! This is only the list and its state machine; the app feeds it the
//! session list and the live layout, and the renderer draws what it says.

use ply_finder::{Finder, RankedMatch};

use crate::app::{SessionRowKind, session_matches, tab_label};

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
    /// The session's shells (its panes), for the delete question.
    pub shells: u32,
    /// The session is running in plyd; `false` when it is only a layout
    /// on disk, which deleting removes and nothing more.
    pub running: bool,
    /// GUI windows attached to the session, this one included.
    pub clients: u32,
    /// The row is this window's session or one of its tabs: the only
    /// tabs a move reaches.
    pub mine: bool,
    /// A tab's program (its focused pane's, else a busy pane's), shown
    /// dim at the row's right; empty on a session row and when unknown.
    pub process: String,
    /// A tab with a pane that is not its shell at a prompt: what runs
    /// there, for the close question. `None` when every pane is idle.
    pub busy: Option<String>,
    /// The list `process` and `busy` came from has as many tabs as the
    /// row's session has here. The attached session's tabs come from the
    /// live layout and their programs from the list, by position, so for
    /// a moment after a tab closes each row has its right-hand
    /// neighbour's programs.
    pub synced: bool,
    /// What happened while nobody looked (`marks`): a tab's one mark, a
    /// session's count. Empty for none; filled by `mark_rows`.
    pub marks: Vec<(String, ply_protocol::Mark)>,
    /// A row of another computer's (`remote_rows`): not this plyd's, so
    /// nothing here closes, renames, moves or marks it; Enter opens a
    /// new window on it.
    pub remote: Option<RemoteRef>,
}

/// What a remote row stands for: a `[remote] hosts` entry, or one of its
/// sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteRef {
    pub host: String,
    /// The remote session; `None` on the host's own row.
    pub session: Option<String>,
    /// The host's row when it answered within the bound that it can't
    /// be reached: why.
    pub unreachable: Option<String>,
}

/// What ⌘o has heard from one `[remote] hosts` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// Nothing yet, or nothing within the bound: no rows.
    Nothing,
    /// Its sessions' names, in its plyd's order.
    Sessions(Vec<String>),
    /// It said, within the bound, why it can't be reached.
    Unreachable(String),
}

/// The most `[remote] hosts` entries one ⌘o asks (one ssh each), and the
/// most sessions kept of each one's answer: a picker, not a mirror.
pub const REMOTE_HOSTS_ASKED: usize = 16;
pub const REMOTE_SESSIONS_KEPT: usize = 200;

impl Heard {
    /// What a host's answer comes to in the picker: its sessions' names
    /// (at most [`REMOTE_SESSIONS_KEPT`]), why it can't be reached, or
    /// nothing at all for silence.
    pub fn of(listing: crate::client::Listing) -> Self {
        use crate::client::Listing;
        match listing {
            Listing::Sessions(list) => Heard::Sessions(
                list.into_iter()
                    .take(REMOTE_SESSIONS_KEPT)
                    .map(|s| s.name)
                    .collect(),
            ),
            Listing::Unreachable(why) => {
                Heard::Unreachable(crate::render::truncate_chars(why.trim(), 200).into_owned())
            }
            Listing::Silent => Heard::Nothing,
        }
    }
}

/// ⌘o's remote rows for one opening: each `[remote] hosts` entry asked
/// (in the config's order) and what it has said. The app holds one only
/// while that sidebar is up; an answer to another opening is dropped.
#[derive(Debug)]
pub struct RemoteListing {
    opening: u64,
    hosts: Vec<(String, Heard)>,
}

impl RemoteListing {
    /// Opening number `opening`, asking `names` (the first
    /// [`REMOTE_HOSTS_ASKED`]).
    pub fn new(opening: u64, names: impl IntoIterator<Item = String>) -> Self {
        Self {
            opening,
            hosts: names
                .into_iter()
                .take(REMOTE_HOSTS_ASKED)
                .map(|n| (n, Heard::Nothing))
                .collect(),
        }
    }

    /// The hosts asked, in order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.hosts.iter().map(|(n, _)| n.as_str())
    }

    /// `host` answered opening `opening`: kept if that is this one and
    /// it asked that host. Whether anything changed.
    pub fn heard(&mut self, opening: u64, host: &str, heard: Heard) -> bool {
        if opening != self.opening {
            return false;
        }
        match self.hosts.iter_mut().find(|(n, _)| n == host) {
            Some((_, h)) if *h != heard => {
                *h = heard;
                true
            }
            _ => false,
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        remote_rows(&self.hosts)
    }
}

/// The rows ⌘o puts under the local tree for the `[remote] hosts`
/// entries, in the order given: each host that answered, its sessions
/// under it; one dim row for a host that said it can't be reached; none
/// for one that hasn't answered.
pub fn remote_rows(hosts: &[(String, Heard)]) -> Vec<Row> {
    let row = |host: &str, tab: Option<usize>, name: String, remote: RemoteRef| Row {
        session: host.to_string(),
        tab,
        name,
        current: false,
        shells: 0,
        running: remote.unreachable.is_none(),
        clients: 0,
        mine: false,
        process: String::new(),
        busy: None,
        synced: true,
        marks: Vec::new(),
        remote: Some(remote),
    };
    let mut rows = Vec::new();
    for (host, heard) in hosts {
        match heard {
            Heard::Nothing => {}
            Heard::Unreachable(why) => rows.push(row(
                host,
                None,
                format!("{host} · not reachable"),
                RemoteRef {
                    host: host.clone(),
                    session: None,
                    unreachable: Some(why.clone()),
                },
            )),
            Heard::Sessions(names) => {
                let at = |session: Option<String>| RemoteRef {
                    host: host.clone(),
                    session,
                    unreachable: None,
                };
                rows.push(row(host, None, host.clone(), at(None)));
                for (i, s) in names.iter().enumerate() {
                    rows.push(row(host, Some(i), s.clone(), at(Some(s.clone()))));
                }
            }
        }
    }
    rows
}

/// A tab of some session, for the actions that reach it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabRef {
    pub session: String,
    /// 0-based.
    pub index: usize,
    /// This window's session: the plain indexed messages reach it; any
    /// other goes through `RenameWindowIn` / `CloseWindowIn`.
    pub mine: bool,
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
    /// Forward Delete (Fn+Backspace on a Mac).
    Delete,
    Char(char),
    /// Any other key, a ⌘ or Ctrl chord included: it only answers the
    /// delete question (no), and otherwise is never the sidebar's.
    Other,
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
    /// `y` to the delete question: delete this session (`DeleteSession`,
    /// what `ply delete` sends). The sidebar stays up.
    Delete(String),
    /// Close this tab: an idle one at once, a busy one after `y`.
    Close(TabRef),
    /// Enter in a tab row's edit field: give the tab this name.
    RenameTab(TabRef, String),
    /// Enter in a session row's edit field.
    RenameSession { old: String, new: String },
    /// Move this window's tab `index` by `delta` places.
    Move { index: usize, delta: isize },
    /// Enter on a remote row: a new window on `host`, on `session` if
    /// it was a session's row (`ply attach --host`).
    OpenRemote {
        host: String,
        session: Option<String>,
    },
}

/// What a sidebar action is waiting on from plyd: a refusal (an `Error`
/// reply) comes back to it rather than to the title strip's notice.
#[derive(Debug, Clone)]
enum Pending {
    /// The rename sent from this field; a refusal reopens it.
    Rename(Edit),
    Close,
}

/// The question at the foot, waiting on `y`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ask {
    /// Delete this session.
    Delete(String),
    /// Close this tab, a program running in it; `name` is the tab's name
    /// when asked, so a tab that moved under the question isn't the one
    /// that goes.
    Close { tab: TabRef, name: String },
}

/// A row's name being edited in place.
#[derive(Debug, Clone)]
struct Edit {
    session: String,
    tab: Option<usize>,
    mine: bool,
    /// The name it had: Enter on it unchanged sends nothing.
    old: String,
    text: String,
    /// Byte offset into `text`.
    cursor: usize,
    /// Why the last Enter was refused, until the text changes.
    error: Option<String>,
}

/// The keys the foot names, as this group's keymap binds them (`x`,
/// `H L`): the app resolves them so a rebound key reads right.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FootKeys {
    /// Closes the highlighted row: the key bound to `close tab`, else
    /// the sidebar's own `x`, else Backspace.
    pub close: String,
    /// Renames it: the key bound to `rename tab`, else `r` where the
    /// group leaves it free.
    pub rename: Option<String>,
    /// The `move tab left` and `move tab right` keys, `H L`.
    pub moves: Option<String>,
    pub new_tab: Option<String>,
    /// `1-9` when the digits go to tabs.
    pub go_tab: Option<String>,
    /// `/` starts a search (the group leaves it free).
    pub search: bool,
}

/// One line of the foot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FootLine {
    /// What the highlighted row is.
    Text(String),
    /// `(key, what it does)` chips, `·` between them.
    Keys(Vec<(String, String)>),
    /// The one thing the next key answers (a question, the rename field's
    /// keys, a refusal), wrapped to the panel.
    Prompt(String),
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
    // `(name, this window's active tab)` for each tab of a session; the
    // list's entry for it, when it has one.
    fn push(
        rows: &mut Vec<Row>,
        name: &str,
        mine: bool,
        tabs: Vec<(&str, bool)>,
        info: Option<&ply_protocol::SessionInfo>,
    ) {
        // A session too new for the list is running, with this window on it.
        // `attached` is the list's word for loaded in plyd, not for a
        // window being on it (that is `clients`).
        let (shells, running, clients) =
            info.map_or((0, true, 1), |s| (s.pane_count, s.attached, s.clients));
        let synced = info.is_none_or(|s| s.windows.len() == tabs.len());
        rows.push(Row {
            session: name.to_string(),
            tab: None,
            name: name.to_string(),
            current: mine,
            shells,
            running,
            clients,
            mine,
            process: String::new(),
            busy: None,
            synced,
            marks: Vec::new(),
            remote: None,
        });
        for (i, (tab, on)) in tabs.into_iter().enumerate() {
            let unnamed = tab.is_empty() || tab == (i + 1).to_string();
            // By position: the attached session's tabs come from the
            // live layout, its panes from the last list.
            let (process, busy) = if running {
                tab_programs(info.and_then(|s| s.windows.get(i)))
            } else {
                (String::new(), None)
            };
            rows.push(Row {
                session: name.to_string(),
                tab: Some(i),
                name: if unnamed {
                    String::new()
                } else {
                    tab.to_string()
                },
                current: mine && on,
                shells,
                running,
                clients,
                mine,
                process,
                busy,
                synced,
                marks: Vec::new(),
                remote: None,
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
        push(&mut rows, cur, true, live.clone(), None);
    }
    for s in sessions {
        if Some(s.name.as_str()) == current {
            push(&mut rows, &s.name, true, live.clone(), Some(s));
        } else {
            let tabs = s.windows.iter().map(|w| (w.name.as_str(), false)).collect();
            push(&mut rows, &s.name, false, tabs, Some(s));
        }
    }
    rows
}

/// Put the pane marks on the rows `build_rows` made: each tab its most
/// urgent pane's, each session the count of all of its panes'. The
/// attached session's tabs are the live layout's (`live`, one pane list
/// per tab, as `build_rows` took its names); any other session's come
/// from the list.
pub fn mark_rows(
    rows: &mut [Row],
    sessions: &[ply_protocol::SessionInfo],
    current: Option<&str>,
    live: &[Vec<ply_protocol::PaneId>],
    marks: &crate::marks::Marks,
) {
    use crate::marks::{Tally, symbol, worst};
    if marks.is_empty() {
        return;
    }
    let tab_panes = |session: &str, tab: usize| -> Vec<ply_protocol::PaneId> {
        if Some(session) == current {
            return live.get(tab).cloned().unwrap_or_default();
        }
        sessions
            .iter()
            .find(|s| s.name == session)
            .and_then(|s| s.windows.get(tab))
            .map(|w| w.panes.iter().map(|p| p.id).collect())
            .unwrap_or_default()
    };
    let session_panes = |session: &str| -> Vec<ply_protocol::PaneId> {
        if Some(session) == current {
            return live.iter().flatten().copied().collect();
        }
        sessions
            .iter()
            .find(|s| s.name == session)
            .map(|s| s.panes.iter().map(|p| p.id).collect())
            .unwrap_or_default()
    };
    // Another computer's panes are not this plyd's to mark.
    for r in rows.iter_mut().filter(|r| r.remote.is_none()) {
        r.marks = match r.tab {
            Some(t) => worst(&tab_panes(&r.session, t), marks)
                .map(|m| vec![(symbol(m).to_string(), m)])
                .unwrap_or_default(),
            None => Tally::of(&session_panes(&r.session), marks).parts(),
        };
    }
}

/// What a tab's row says runs in it, and what is running if anything:
/// the focused pane's program (the list marks only the active tab's), or
/// else a busy pane's, or else the first pane's. An unnamed tab is a bare
/// number, and that is how one tab gets taken for another.
fn tab_programs(w: Option<&ply_protocol::WindowSummary>) -> (String, Option<String>) {
    let Some(w) = w else {
        return (String::new(), None);
    };
    let busy = w.panes.iter().find(|p| !p.idle);
    let shown = w
        .panes
        .iter()
        .find(|p| p.focused)
        .or(busy)
        .or(w.panes.first());
    (
        shown.map(|p| p.process.clone()).unwrap_or_default(),
        busy.map(|p| p.process.clone()),
    )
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
    /// The question at the foot, waiting on `y`.
    confirm: Option<Ask>,
    /// The highlighted row's name, being edited.
    edit: Option<Edit>,
    /// Sent to plyd from here, until the next key: its refusal is ours.
    pending: Option<Pending>,
    /// Why the last key did nothing (Backspace on this window's session),
    /// until the next one.
    note: Option<String>,
    /// A tab close sent from here, until the rows show it gone: the
    /// session, and how many tabs it had. Until then the highlight is on
    /// a row that no longer is what it says, and a second close would
    /// reach the tab that slid into its place without asking about what
    /// runs there; it waits instead.
    closing: Option<(String, usize)>,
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
            confirm: None,
            edit: None,
            pending: None,
            note: None,
            closing: None,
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

    /// What the foot says in place of the keys: the question while it
    /// waits on its answer, the edit field's keys (or why Enter was
    /// refused), or why the last key did nothing.
    pub fn message(&self) -> Option<String> {
        match &self.confirm {
            Some(Ask::Delete(name)) => {
                let row = self.session_row(name)?;
                let what = if !row.running {
                    "its saved layout will be removed".to_string()
                } else if row.shells == 1 {
                    "1 shell will be killed".to_string()
                } else {
                    format!("{} shells will be killed", row.shells)
                };
                return Some(format!(
                    "Delete {name}? {what} · y delete · any other key cancel"
                ));
            }
            Some(Ask::Close { tab, .. }) => {
                let row = self.tab_row(tab)?;
                let what = match row.busy.as_deref() {
                    Some(p) if !p.is_empty() => format!("{p} is running"),
                    _ => "a program is running".to_string(),
                };
                return Some(format!(
                    "Close {}? {what} · y close · any other key cancels",
                    tab_title(row)
                ));
            }
            None => {}
        }
        if let Some(e) = &self.edit {
            return Some(match &e.error {
                Some(why) => format!("{why} · Esc cancel"),
                None => "Enter save · Esc cancel".to_string(),
            });
        }
        self.note.clone()
    }

    /// A question is up: the next key answers it.
    pub fn confirming(&self) -> bool {
        self.confirm.is_some()
    }

    /// A row's name is being edited: every key is the field's.
    pub fn renaming(&self) -> bool {
        self.edit.is_some()
    }

    /// The edit field's text and its cursor (a byte offset). It is in
    /// the highlighted row: the highlight doesn't move while it is open.
    pub fn edit_field(&self) -> Option<(&str, usize)> {
        self.edit.as_ref().map(|e| (e.text.as_str(), e.cursor))
    }

    /// Hand the edit field to a line editor (the app's `edit_line`, so
    /// the keys match every other one-line field). `f` says whether it
    /// changed the text; a change clears a refusal.
    pub fn edit_with(&mut self, f: impl FnOnce(&mut String, &mut usize) -> bool) {
        if let Some(e) = self.edit.as_mut()
            && f(&mut e.text, &mut e.cursor)
        {
            e.error = None;
        }
    }

    /// The sidebar wants to stay up for its next key: a question or an
    /// edit field is open, a refusal is showing, or a tab was just closed
    /// (the next `x` closes the next one: a user closing several tabs had
    /// to open the sidebar again for each). The rest of a binding that
    /// would leave the group (`["close tab", "normal"]`) waits.
    pub fn holds(&self) -> bool {
        self.confirm.is_some()
            || self.edit.is_some()
            || self.note.is_some()
            || self.closing.is_some()
    }

    /// plyd refused what this sidebar last sent. A rename reopens its
    /// field with the reason; a close shows it. `false`: nothing of ours
    /// was waiting, and the refusal is someone else's.
    pub fn refused(&mut self, why: &str) -> bool {
        // Whatever it was, a refused close never shows as gone: stop
        // waiting for it rather than ignore every close after it.
        self.closing = None;
        match self.pending.take() {
            Some(Pending::Rename(mut e)) => {
                e.error = Some(why.to_string());
                self.edit = Some(e);
                true
            }
            Some(Pending::Close) => {
                self.note = Some(why.to_string());
                true
            }
            None => false,
        }
    }

    /// plyd said yes (`Ack`, `SessionRenamed`): nothing is waiting.
    pub fn settled(&mut self) {
        self.pending = None;
    }

    /// The foot: at most three lines about the highlighted row (what it
    /// is, what works on it, the keys that don't depend on it), or the
    /// one prompt while a question, an edit field or a refusal is up.
    pub fn foot(&self, k: &FootKeys) -> Vec<FootLine> {
        let chip = |key: &str, what: &str| (key.to_string(), what.to_string());
        if let Some(m) = self.message() {
            return vec![FootLine::Prompt(m)];
        }
        let row = self.selected_row();
        let mut out = Vec::new();
        if let Some(r) = row {
            out.push(FootLine::Text(describe(r)));
        }
        // Another computer's row: Enter is all that works on it.
        let enter = match row.and_then(|r| r.remote.as_ref()) {
            Some(r) if r.unreachable.is_some() => chip("Enter", "why"),
            Some(_) => chip("Enter", "new window"),
            None => chip("Enter", "go"),
        };
        if self.query.is_none()
            && let Some(r) = row
            && r.remote.is_some()
        {
            out.push(FootLine::Keys(vec![enter]));
            return out;
        }
        if self.query.is_some() {
            out.push(FootLine::Keys(vec![
                enter,
                chip("Up Down", "move"),
                chip("Esc", "stop search"),
            ]));
            return out;
        }
        if let Some(r) = row {
            let mut keys = vec![chip("Enter", "go")];
            if let Some(rn) = &k.rename {
                keys.push(chip(rn, "rename"));
            }
            match r.tab {
                None => keys.push(chip(&k.close, "delete")),
                Some(_) => {
                    keys.push(chip(&k.close, "close"));
                    if r.mine
                        && let Some(m) = &k.moves
                    {
                        keys.push(chip(m, "move"));
                    }
                }
            }
            out.push(FootLine::Keys(keys));
        }
        let mut rest = Vec::new();
        if k.search {
            rest.push(chip("/", "search"));
        }
        if let Some(n) = &k.new_tab {
            rest.push(chip(n, "new tab"));
        }
        if let Some(g) = &k.go_tab {
            rest.push(chip(g, "go to tab"));
        }
        if !rest.is_empty() {
            out.push(FootLine::Keys(rest));
        }
        out
    }

    /// New data (a session list arrived, the layout changed). The
    /// highlight stays on the same session or tab; one that sat on the
    /// current tab follows it, so a tab switched under the open sidebar
    /// (zellij's `tab` mode, ⌘] from a binding) carries the highlight.
    /// A row that went (its session was deleted) hands the highlight to
    /// the next row of its kind still here, else the one before it.
    pub fn set_rows(&mut self, rows: Vec<Row>, finder: &mut Finder) {
        if rows == self.rows {
            return;
        }
        let mut prev = self.selected_row().cloned();
        let at = self.selected;
        let old: Vec<Row> = self.shown().cloned().collect();
        self.load(rows);
        self.refilter(finder);
        // The tab closed from here is gone, and the rows' programs are
        // the list's for the tabs that are left: the next close may go.
        if let Some((session, had)) = &self.closing
            && self.tab_count(session) < *had
            && self.rows.iter().all(|r| r.session != *session || r.synced)
        {
            self.closing = None;
        }
        // A question about a row that went (or a tab that moved under
        // it) is dropped, and so is an edit field on a row that went.
        let stale = match &self.confirm {
            Some(Ask::Delete(name)) => self.session_row(name).is_none(),
            Some(Ask::Close { tab, name }) => self.tab_row(tab).is_none_or(|r| r.name != *name),
            None => false,
        };
        if stale {
            self.confirm = None;
        }
        if let Some(e) = &self.edit
            && !self
                .rows
                .iter()
                .any(|r| r.session == e.session && r.tab == e.tab)
        {
            self.edit = None;
        }
        // A session renamed from here keeps the highlight under its new
        // name.
        if let (Some(p), Some(Pending::Rename(e))) = (prev.as_mut(), &self.pending)
            && e.tab.is_none()
            && p.session == e.session
        {
            p.session = e.text.trim().to_string();
        }
        if let Some(prev) = prev {
            let found = if prev.current {
                self.position(|r| r.current && r.tab.is_some() == prev.tab.is_some())
            } else {
                None
            };
            let near = |keep: &dyn Fn(&Row) -> bool| {
                let after = old.iter().skip(at + 1).filter(|o| keep(o));
                let before = old.iter().take(at).rev().filter(|o| keep(o));
                after.chain(before).find_map(|o| self.position_of(o))
            };
            let kind = |o: &Row| o.tab.is_some() == prev.tab.is_some();
            // A session's last tab that went hands the highlight back to
            // the tab before it, not on to the next session's first.
            let neighbour = || {
                near(&|o| kind(o) && (prev.tab.is_none() || o.session == prev.session))
                    .or_else(|| near(&kind))
            };
            if let Some(i) = found.or_else(|| self.position_of(&prev)).or_else(neighbour) {
                self.selected = i;
            }
        }
    }

    /// One key. `bound` says whether the group's keymap binds it, in
    /// which case j / k / the arrows / `/` / Backspace leave it to the
    /// binding. Enter is always ours: `[modes."*"]` binds it to leave the
    /// group, which is what it does when there is nothing to jump to.
    /// While a question is up, every key is its answer; while an edit
    /// field is, every key is the field's.
    pub fn key(&mut self, key: Key, bound: bool, finder: &mut Finder) -> Outcome {
        self.note = None;
        self.pending = None;
        if self.edit.is_some() {
            return self.edit_key(key);
        }
        if let Some(ask) = self.confirm.take() {
            // Only `y`: Enter is the jump key, and pressed by reflex.
            if key != Key::Char('y') {
                return Outcome::Handled;
            }
            return match ask {
                // Asked again: a window may have come onto it meanwhile.
                Ask::Delete(name) => match self.session_row(&name).map(refusal) {
                    Some(None) => Outcome::Delete(name),
                    Some(Some(why)) => {
                        self.note = Some(why);
                        Outcome::Handled
                    }
                    None => Outcome::Handled,
                },
                Ask::Close { tab, .. } => self.send_close(tab),
            };
        }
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
                Key::Enter => return self.enter().unwrap_or(Outcome::Handled),
                Key::Esc if self.esc_closes => return Outcome::Pass,
                Key::Esc => self.stop_search(finder),
                // Never the search's: they went past it before there was
                // a delete key, and still do.
                Key::Delete | Key::Other => return Outcome::Pass,
            }
            return Outcome::Handled;
        }
        match key {
            Key::Down | Key::Char('j') if !bound => self.step(1),
            Key::Up | Key::Char('k') if !bound => self.step(-1),
            Key::Char('/') if !bound => self.query = Some(String::new()),
            Key::Backspace | Key::Delete | Key::Char('x') if !bound => return self.close(),
            Key::Char('r') if !bound => return self.rename(),
            Key::Enter => return self.enter().unwrap_or(Outcome::Pass),
            _ => return Outcome::Pass,
        }
        Outcome::Handled
    }

    /// A key in the edit field. Enter saves, Esc cancels, the rest edit;
    /// nothing reaches the tree or the keymap. The app hands the field's
    /// own keys to `edit_line` through `edit_with` instead of here, so
    /// this is the plain set: text, Backspace and forward Delete.
    fn edit_key(&mut self, key: Key) -> Outcome {
        let Some(e) = self.edit.as_mut() else {
            return Outcome::Pass;
        };
        let at = e.cursor.min(e.text.len());
        let changed = match key {
            Key::Enter => return self.commit(),
            Key::Esc => {
                self.edit = None;
                return Outcome::Handled;
            }
            Key::Char(c) => {
                e.text.insert(at, c);
                e.cursor = at + c.len_utf8();
                true
            }
            Key::Backspace => match e.text[..at].chars().next_back() {
                Some(c) => {
                    e.text.replace_range(at - c.len_utf8()..at, "");
                    e.cursor = at - c.len_utf8();
                    true
                }
                None => false,
            },
            Key::Delete => match e.text[at..].chars().next() {
                Some(c) => {
                    e.text.replace_range(at..at + c.len_utf8(), "");
                    true
                }
                None => false,
            },
            Key::Up | Key::Down | Key::Other => false,
        };
        if changed {
            e.error = None;
        }
        Outcome::Handled
    }

    /// Enter in the edit field: the rename to send, or why not (the
    /// field stays open). The name unchanged sends nothing.
    fn commit(&mut self) -> Outcome {
        let Some(mut e) = self.edit.take() else {
            return Outcome::Pass;
        };
        let name = e.text.trim().to_string();
        if name == e.old.trim() {
            return Outcome::Handled;
        }
        let why = match e.tab {
            _ if name.is_empty() => Some(if e.tab.is_some() {
                "a tab name cannot be empty".to_string()
            } else {
                "a session name cannot be empty".to_string()
            }),
            None if self.session_row(&name).is_some() => {
                Some(format!("there is already a session named {name}"))
            }
            _ => None,
        };
        if let Some(why) = why {
            e.error = Some(why);
            self.edit = Some(e);
            return Outcome::Handled;
        }
        let out = match e.tab {
            Some(index) => Outcome::RenameTab(
                TabRef {
                    session: e.session.clone(),
                    index,
                    mine: e.mine,
                },
                name,
            ),
            None => Outcome::RenameSession {
                old: e.session.clone(),
                new: name,
            },
        };
        self.pending = Some(Pending::Rename(e));
        out
    }

    /// Close the highlighted row: a tab at once, or after a question
    /// when a program runs in it; a session after the delete question.
    /// Or say why not. Bound to `x` and Backspace in the sidebar, and to
    /// whatever key the keymap gives `close tab` while it is up. A close
    /// still on its way (`closing`) takes the key and does nothing more;
    /// `x` held down or typed ahead never closes a tab unseen.
    pub fn close(&mut self) -> Outcome {
        if self.closing.is_some() {
            return Outcome::Handled;
        }
        self.note = None;
        self.pending = None;
        if self.refuse_remote() {
            return Outcome::Handled;
        }
        let Some(row) = self.selected_row().cloned() else {
            return Outcome::Pass;
        };
        let Some(index) = row.tab else {
            match refusal(&row) {
                Some(why) => self.note = Some(why),
                None => self.confirm = Some(Ask::Delete(row.session)),
            }
            return Outcome::Handled;
        };
        // This window's last tab closes as it always did (and the window
        // with it); another session's is refused, as plyd would refuse it.
        if !row.mine && self.tab_count(&row.session) <= 1 {
            self.note = Some("that is its only tab; delete the session instead".to_string());
            return Outcome::Handled;
        }
        let tab = TabRef {
            session: row.session.clone(),
            index,
            mine: row.mine,
        };
        if row.busy.is_some() {
            self.confirm = Some(Ask::Close {
                tab,
                name: row.name,
            });
            return Outcome::Handled;
        }
        self.send_close(tab)
    }

    /// The close goes to plyd, and the sidebar waits to see it gone
    /// (`closing`), holding the group up for the next one. Not for this
    /// window's only tab: plyd puts a fresh one in its place, so there is
    /// nothing to wait for, and the group leaves as it always did.
    fn send_close(&mut self, tab: TabRef) -> Outcome {
        self.pending = Some(Pending::Close);
        let had = self.tab_count(&tab.session);
        if had > 1 {
            self.closing = Some((tab.session.clone(), had));
        }
        Outcome::Close(tab)
    }

    /// Open the edit field on the highlighted row, seeded with its name.
    /// `r` in the sidebar, and `rename tab` while it is up.
    pub fn rename(&mut self) -> Outcome {
        self.note = None;
        self.pending = None;
        if self.refuse_remote() {
            return Outcome::Handled;
        }
        let Some(row) = self.selected_row().cloned() else {
            return Outcome::Pass;
        };
        self.confirm = None;
        self.edit = Some(Edit {
            session: row.session.clone(),
            tab: row.tab,
            mine: row.mine,
            old: row.name.clone(),
            cursor: row.name.len(),
            text: row.name,
            error: None,
        });
        Outcome::Handled
    }

    /// Move the highlighted tab `delta` places, when it is one of this
    /// window's: another session's tabs and session rows don't move
    /// from here. The highlight goes with it.
    pub fn move_tab(&mut self, delta: isize) -> Outcome {
        self.note = None;
        self.pending = None;
        let Some((session, index)) = self
            .selected_row()
            .filter(|r| r.mine)
            .and_then(|r| Some((r.session.clone(), r.tab?)))
        else {
            return Outcome::Handled;
        };
        let to = index
            .saturating_add_signed(delta)
            .min(self.tab_count(&session).saturating_sub(1));
        if let Some(i) = self.position(|r| r.session == session && r.tab == Some(to)) {
            self.selected = i;
        }
        Outcome::Move { index, delta }
    }

    /// The session's own row.
    /// This plyd's rows: a host may share a name with a session here.
    fn local(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|r| r.remote.is_none())
    }

    fn session_row(&self, name: &str) -> Option<&Row> {
        self.local().find(|r| r.tab.is_none() && r.session == name)
    }

    fn tab_row(&self, t: &TabRef) -> Option<&Row> {
        self.local()
            .find(|r| r.session == t.session && r.tab == Some(t.index))
    }

    fn tab_count(&self, session: &str) -> usize {
        self.local()
            .filter(|r| r.session == session && r.tab.is_some())
            .count()
    }

    /// Enter on the highlighted row: go there, or for another computer's
    /// row open a window on it; on a host that can't be reached, say why.
    fn enter(&mut self) -> Option<Outcome> {
        let r = self.selected_row()?;
        let Some(remote) = &r.remote else {
            return Some(Outcome::Jump(Target {
                session: r.session.clone(),
                tab: r.tab,
            }));
        };
        if let Some(why) = &remote.unreachable {
            self.note = Some(format!("{}: {why}", remote.host));
            return Some(Outcome::Handled);
        }
        Some(Outcome::OpenRemote {
            host: remote.host.clone(),
            session: remote.session.clone(),
        })
    }

    /// The highlighted row is another computer's: nothing but Enter works
    /// on it from here. Says so, and `true`.
    fn refuse_remote(&mut self) -> bool {
        let Some(host) = self
            .selected_row()
            .and_then(|r| r.remote.as_ref())
            .map(|r| r.host.clone())
        else {
            return false;
        };
        self.note = Some(format!(
            "that is {host}'s: close or rename it in a window on {host} (Enter opens one)"
        ));
        true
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

    /// Where `row`'s session or tab is shown now, whatever else changed.
    fn position_of(&self, row: &Row) -> Option<usize> {
        self.position(|r| r.session == row.session && r.tab == row.tab && r.remote == row.remote)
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
                    // A remote session is found by its name; it has no
                    // number here.
                    self.keys.push(match r.remote {
                        Some(_) => r.name.clone(),
                        None => tab_label(wi, &r.name),
                    });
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

/// Why a session's row can't be deleted from here, if it can't. plyd
/// kills the shells under any window on the session and leaves that
/// window where it was, on a session that no longer exists: no shells,
/// no keys going anywhere, until it is closed. So not this window's
/// session, and not one another window is on.
fn refusal(row: &Row) -> Option<String> {
    if row.current {
        Some("that is this window's session; switch away first".to_string())
    } else if row.clients > 0 {
        Some(format!(
            "{} is open in another window; switch that window away first",
            row.session
        ))
    } else {
        None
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

/// The foot's first line: `tab 3 klugutils · claude`, `work tab 2 ·
/// ssh` for another session's tab, `session editor · saved`.
fn describe(r: &Row) -> String {
    if let Some(remote) = &r.remote {
        return match (&remote.session, &remote.unreachable) {
            (_, Some(why)) => format!("{} · {why}", remote.host),
            (Some(s), None) => format!("session {s} on {} · over ssh", remote.host),
            (None, None) => format!("{} · over ssh", remote.host),
        };
    }
    match r.tab {
        None => {
            let state = if !r.running {
                "saved".to_string()
            } else if r.shells == 1 {
                "1 shell".to_string()
            } else {
                format!("{} shells", r.shells)
            };
            format!("session {} · {state}", r.session)
        }
        Some(_) if r.process.is_empty() => tab_title(r),
        Some(_) => format!("{} · {}", tab_title(r), r.process),
    }
}

/// `tab 3 klugutils`, or `work tab 2` for another session's tab.
fn tab_title(r: &Row) -> String {
    let n = r.tab.map_or(0, |t| t + 1);
    let mut s = if r.mine {
        format!("tab {n}")
    } else {
        format!("{} tab {n}", r.session)
    };
    if !r.name.is_empty() {
        s.push(' ');
        s.push_str(&r.name);
    }
    s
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
            focused_at: 0,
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
            for chord in ["j", "k", "up", "down", "/", "backspace"] {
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
        assert!(!binds(&zellij, "tab", "backspace"));
    }

    #[test]
    fn the_list_scrolls_to_keep_the_highlight_in_view() {
        assert_eq!(scroll_start(5, 4, 10), 0, "fits");
        assert_eq!(scroll_start(30, 0, 10), 0);
        assert_eq!(scroll_start(30, 12, 10), 7, "centred");
        assert_eq!(scroll_start(30, 29, 10), 20, "never past the end");
        assert_eq!(scroll_start(30, 3, 0), 0);
    }

    /// A session plyd is running, with `shells` panes and `clients`
    /// windows on it.
    fn running(name: &str, tabs: &[&str], shells: u32, clients: u32) -> SessionInfo {
        SessionInfo {
            pane_count: shells,
            attached: true,
            clients,
            ..session(name, tabs)
        }
    }

    /// `main` (this window's), `idle` (running, no window: two shells),
    /// `shown` (running, open in another window), `saved` (on disk only).
    fn delete_rows() -> Vec<Row> {
        let list = [
            running("main", &["1"], 1, 1),
            running("idle", &["1", "logs"], 2, 0),
            running("shown", &["1"], 1, 1),
            session("saved", &["1"]),
        ];
        build_rows(&list, Some("main"), &names(&["1"]), 0)
    }

    /// Put the highlight on `session`'s own row.
    fn highlight(sb: &mut Sidebar, session: &str, f: &mut Finder) {
        while sb.selected() > 0 {
            sb.key(Key::Up, false, f);
        }
        for _ in 0..20 {
            let r = sb.selected_row().unwrap();
            if r.session == session && r.tab.is_none() {
                return;
            }
            sb.key(Key::Down, false, f);
        }
        panic!("no row for {session}");
    }

    #[test]
    fn backspace_asks_about_the_highlighted_session_and_only_y_deletes() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Sessions, delete_rows(), &mut f);
        highlight(&mut sb, "idle", &mut f);
        assert_eq!(sb.key(Key::Backspace, false, &mut f), Outcome::Handled);
        assert!(sb.confirming());
        assert_eq!(
            sb.message().as_deref(),
            Some("Delete idle? 2 shells will be killed · y delete · any other key cancel")
        );
        assert_eq!(
            sb.key(Key::Char('y'), true, &mut f),
            Outcome::Delete("idle".into()),
            "y deletes even where the group binds it"
        );
        assert!(!sb.confirming());
        assert_eq!(sb.message(), None);
        // Forward Delete asks the same question.
        assert_eq!(sb.key(Key::Delete, false, &mut f), Outcome::Handled);
        assert!(sb.confirming());
        assert_eq!(
            sb.key(Key::Char('y'), false, &mut f),
            Outcome::Delete("idle".into())
        );
    }

    #[test]
    fn enter_esc_and_any_other_key_cancel_the_question() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Sessions, delete_rows(), &mut f);
        highlight(&mut sb, "idle", &mut f);
        let at = sb.selected();
        for key in [
            Key::Enter,
            Key::Esc,
            Key::Char('n'),
            Key::Char('Y'),
            Key::Char('j'),
            Key::Down,
            Key::Backspace,
            Key::Delete,
            Key::Other,
        ] {
            sb.key(Key::Backspace, false, &mut f);
            assert!(sb.confirming(), "{key:?}");
            // Taken, so Enter neither jumps nor leaves the group, and Esc
            // doesn't leave it either.
            assert_eq!(sb.key(key, false, &mut f), Outcome::Handled, "{key:?}");
            assert!(!sb.confirming(), "{key:?}");
            assert_eq!(sb.message(), None, "{key:?}");
            assert_eq!(sb.selected(), at, "{key:?} moved nothing");
            assert_eq!(sb.query(), None, "{key:?}");
            // And a `y` after it is only a `y` again: the group's.
            assert_eq!(sb.key(Key::Char('y'), true, &mut f), Outcome::Pass);
        }
    }

    #[test]
    fn the_question_names_what_goes() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Sessions, delete_rows(), &mut f);
        highlight(&mut sb, "saved", &mut f);
        sb.key(Key::Backspace, false, &mut f);
        assert_eq!(
            sb.message().as_deref(),
            Some(
                "Delete saved? its saved layout will be removed · y delete · any other key cancel"
            ),
            "on disk only: no shells to kill"
        );
        assert_eq!(
            sb.key(Key::Char('y'), false, &mut f),
            Outcome::Delete("saved".into())
        );
        let list = [running("main", &["1"], 1, 1), running("one", &["1"], 1, 0)];
        let mut sb = Sidebar::new(
            Group::Sessions,
            build_rows(&list, Some("main"), &names(&["1"]), 0),
            &mut f,
        );
        highlight(&mut sb, "one", &mut f);
        sb.key(Key::Backspace, false, &mut f);
        assert_eq!(
            sb.message().as_deref(),
            Some("Delete one? 1 shell will be killed · y delete · any other key cancel")
        );
    }

    #[test]
    fn backspace_while_searching_still_edits_the_query() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Sessions, delete_rows(), &mut f);
        sb.key(Key::Char('/'), false, &mut f);
        for c in "idle".chars() {
            sb.key(Key::Char(c), true, &mut f);
        }
        assert_eq!(sb.key(Key::Backspace, false, &mut f), Outcome::Handled);
        assert_eq!(sb.query(), Some("idl"));
        assert!(!sb.confirming());
        // Forward Delete was never the search's, and still isn't.
        assert_eq!(sb.key(Key::Delete, false, &mut f), Outcome::Pass);
        assert_eq!(sb.query(), Some("idl"));
        assert!(!sb.confirming());
        // Opened by Cmd+o, the same.
        let mut sb = Sidebar::new(Group::Sessions, delete_rows(), &mut f);
        sb.search(&mut f);
        assert_eq!(sb.key(Key::Backspace, false, &mut f), Outcome::Handled);
        assert_eq!(sb.query(), None, "an empty query leaves the search");
        assert!(!sb.confirming());
    }

    fn pane(process: &str, idle: bool, focused: bool) -> ply_protocol::PaneSummary {
        ply_protocol::PaneSummary {
            id: ply_protocol::PaneId(0),
            title: String::new(),
            index: 1,
            cwd: String::new(),
            process: process.to_string(),
            idle,
            focused,
            name: String::new(),
            floating: false,
            started: 0,
        }
    }

    /// `main` (this window's): tab 1 `zsh` idle and current, tab 2
    /// `signals` idle (`ssh` at a prompt), tab 3 `klugutils` running
    /// `claude`. `work` (running, no window): tab 1 `zsh`, tab 2 `logs`
    /// running `tail`. `one` (running): a single tab. `saved` (on disk
    /// only): two tabs.
    fn tab_rows() -> Vec<Row> {
        let mut main = running("main", &["1", "signals", "klugutils"], 3, 1);
        main.windows[0].panes = vec![pane("zsh", true, true)];
        main.windows[1].panes = vec![pane("ssh", true, false)];
        main.windows[2].panes = vec![pane("zsh", true, false), pane("claude", false, false)];
        let mut work = running("work", &["1", "logs"], 2, 0);
        work.windows[0].panes = vec![pane("zsh", true, false)];
        work.windows[1].panes = vec![pane("tail", false, false)];
        let list = [
            main,
            work,
            running("one", &["1"], 1, 0),
            session("saved", &["1", "notes"]),
        ];
        build_rows(
            &list,
            Some("main"),
            &names(&["1", "signals", "klugutils"]),
            0,
        )
    }

    /// Put the highlight on `session`'s tab `n` (1-based).
    fn highlight_tab(sb: &mut Sidebar, session: &str, n: usize, f: &mut Finder) {
        highlight(sb, session, f);
        for _ in 0..n {
            sb.key(Key::Down, false, f);
        }
        let r = sb.selected_row().unwrap();
        assert_eq!((r.session.as_str(), r.tab), (session, Some(n - 1)));
    }

    fn keys() -> FootKeys {
        FootKeys {
            close: "x".into(),
            rename: Some("r".into()),
            moves: Some("H L".into()),
            new_tab: Some("n".into()),
            go_tab: Some("1-9".into()),
            search: true,
        }
    }

    fn tab(session: &str, index: usize, mine: bool) -> TabRef {
        TabRef {
            session: session.into(),
            index,
            mine,
        }
    }

    #[test]
    fn rows_say_what_runs_in_each_tab() {
        let r = tab_rows();
        let at = |s: &str, t: Option<usize>| {
            r.iter()
                .find(|r| r.session == s && r.tab == t)
                .unwrap()
                .clone()
        };
        assert_eq!(at("main", Some(0)).process, "zsh", "the focused pane's");
        assert_eq!(at("main", Some(0)).busy, None);
        assert_eq!(at("main", Some(2)).process, "claude", "else a busy one");
        assert_eq!(at("main", Some(2)).busy.as_deref(), Some("claude"));
        assert_eq!(at("main", Some(1)).process, "ssh", "else the first");
        assert!(at("main", Some(1)).mine && !at("work", Some(1)).mine);
        assert_eq!(at("saved", Some(1)).process, "", "nothing runs");
        assert_eq!(at("saved", Some(1)).busy, None);
        assert_eq!(at("main", None).process, "");
    }

    /// The accident: ⌘t, highlight another tab, `x`. It closes the
    /// highlighted tab, not the one the window is in.
    #[test]
    fn close_acts_on_the_highlighted_tab_not_the_current_one() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Tabs, tab_rows(), &mut f);
        assert_eq!(
            sb.selected_row().unwrap().tab,
            Some(0),
            "on the current tab"
        );
        sb.key(Key::Down, false, &mut f);
        assert_eq!(sb.close(), Outcome::Close(tab("main", 1, true)));
        assert!(!sb.confirming(), "idle: no question");
        // Backspace, and `x` where the group leaves it free, the same.
        for key in [Key::Backspace, Key::Char('x')] {
            let mut sb = Sidebar::new(Group::Tabs, tab_rows(), &mut f);
            sb.key(Key::Down, false, &mut f);
            assert_eq!(
                sb.key(key, false, &mut f),
                Outcome::Close(tab("main", 1, true)),
                "{key:?}"
            );
        }
        // ⌘t then `x` at speed: the current tab, as ever.
        let mut sb = Sidebar::new(Group::Tabs, tab_rows(), &mut f);
        assert_eq!(sb.close(), Outcome::Close(tab("main", 0, true)));
    }

    #[test]
    fn a_busy_tab_asks_first_and_only_y_closes_it() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Tabs, tab_rows(), &mut f);
        highlight_tab(&mut sb, "main", 3, &mut f);
        assert_eq!(sb.close(), Outcome::Handled);
        assert!(sb.confirming() && sb.holds());
        assert_eq!(
            sb.message().as_deref(),
            Some("Close tab 3 klugutils? claude is running · y close · any other key cancels")
        );
        assert_eq!(
            sb.foot(&keys()),
            [FootLine::Prompt(sb.message().unwrap())],
            "one prompt"
        );
        assert_eq!(
            sb.key(Key::Char('y'), true, &mut f),
            Outcome::Close(tab("main", 2, true))
        );
        assert!(!sb.confirming());
        // Any other key says no (a fresh sidebar: this one waits to see
        // tab 3 go before it closes another).
        let mut sb = Sidebar::new(Group::Tabs, tab_rows(), &mut f);
        highlight_tab(&mut sb, "main", 3, &mut f);
        let at = sb.selected();
        for key in [
            Key::Enter,
            Key::Esc,
            Key::Char('n'),
            Key::Char('x'),
            Key::Char('j'),
            Key::Char('/'),
            Key::Backspace,
            Key::Other,
        ] {
            sb.key(Key::Char('x'), false, &mut f);
            assert!(sb.confirming(), "{key:?}");
            assert_eq!(sb.key(key, false, &mut f), Outcome::Handled, "{key:?}");
            assert!(!sb.confirming(), "{key:?}");
            assert_eq!(sb.selected(), at, "{key:?} moved nothing");
            assert_eq!(sb.query(), None, "{key:?}");
        }
        // Another session's busy tab names its session.
        highlight_tab(&mut sb, "work", 2, &mut f);
        sb.key(Key::Backspace, false, &mut f);
        assert_eq!(
            sb.message().as_deref(),
            Some("Close work tab 2 logs? tail is running · y close · any other key cancels")
        );
    }

    #[test]
    fn a_question_about_a_tab_that_moved_is_dropped() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Tabs, tab_rows(), &mut f);
        highlight_tab(&mut sb, "work", 2, &mut f);
        sb.close();
        assert!(sb.confirming());
        // `logs` went; tab 2 is another tab now.
        let mut work = running("work", &["1", "other"], 2, 0);
        work.windows[1].panes = vec![pane("tail", false, false)];
        let list = [running("main", &["1"], 1, 1), work];
        sb.set_rows(build_rows(&list, Some("main"), &names(&["1"]), 0), &mut f);
        assert!(!sb.confirming());
        assert_eq!(sb.key(Key::Char('y'), true, &mut f), Outcome::Pass);
    }

    /// `main` (this window's, tab `active` current) with its tabs as the
    /// live layout has them and as the last session list said, each
    /// `(name, program, idle)`; then `work`, its tabs idle.
    fn closing_rows(
        live: &[(&str, &str, bool)],
        listed: &[(&str, &str, bool)],
        active: usize,
        work: &[&str],
    ) -> Vec<Row> {
        let tabs: Vec<&str> = listed.iter().map(|t| t.0).collect();
        let mut main = running("main", &tabs, listed.len() as u32, 1);
        for (w, (_, p, idle)) in main.windows.iter_mut().zip(listed) {
            w.panes = vec![pane(p, *idle, true)];
        }
        let mut other = running("work", work, work.len() as u32, 0);
        for w in other.windows.iter_mut() {
            w.panes = vec![pane("zsh", true, false)];
        }
        let live: Vec<String> = live.iter().map(|t| t.0.to_string()).collect();
        build_rows(&[main, other], Some("main"), &live, active)
    }

    /// The complaint: ⌘t `x` closed the tab and the sidebar with it, so
    /// closing several tabs meant ⌘t again for each. It stays up now, the
    /// highlight on the tab that took the closed one's place, and `x x x`
    /// closes three: each once the last is seen gone, a busy one after
    /// `y`. This window's only tab is replaced, and the group leaves.
    #[test]
    fn x_x_x_closes_three_tabs_and_the_sidebar_stays() {
        let mut f = Finder::new();
        let (a, b, c, d) = (
            ("a", "zsh", true),
            ("b", "zsh", true),
            ("c", "claude", false),
            ("d", "zsh", true),
        );
        let work = ["1", "logs"];
        let mut sb = Sidebar::new(
            Group::Tabs,
            closing_rows(&[a, b, c, d], &[a, b, c, d], 0, &work),
            &mut f,
        );
        assert_eq!(sb.selected_row().unwrap().name, "a", "on the current tab");
        assert_eq!(sb.close(), Outcome::Close(tab("main", 0, true)));
        assert!(sb.holds() && !sb.confirming(), "the group stays up");
        // Typed ahead of plyd: the highlighted row is still `a`, and a
        // second close would reach `b` unseen. It waits.
        assert_eq!(sb.close(), Outcome::Handled);
        assert_eq!(sb.key(Key::Backspace, false, &mut f), Outcome::Handled);
        assert!(!sb.confirming() && sb.holds());
        // The layout comes first: `b` is tab 1 and current, but its
        // programs are still `a`'s by position until the list catches up.
        sb.set_rows(closing_rows(&[b, c, d], &[a, b, c, d], 0, &work), &mut f);
        assert_eq!(sb.selected_row().unwrap().name, "b", "the one in its place");
        assert_eq!(sb.close(), Outcome::Handled, "still waiting on the list");
        sb.set_rows(closing_rows(&[b, c, d], &[b, c, d], 0, &work), &mut f);
        assert_eq!(sb.close(), Outcome::Close(tab("main", 0, true)), "x 2");
        assert!(sb.holds());
        // `c` runs claude: it asks, `y` closes it, and the group stays.
        sb.set_rows(closing_rows(&[c, d], &[c, d], 0, &work), &mut f);
        assert_eq!(sb.selected_row().unwrap().name, "c");
        assert_eq!(sb.close(), Outcome::Handled);
        assert!(sb.confirming() && sb.holds());
        assert_eq!(
            sb.key(Key::Char('y'), true, &mut f),
            Outcome::Close(tab("main", 0, true)),
            "x 3, after y"
        );
        assert!(!sb.confirming() && sb.holds(), "still up after y");
        // The window's last tab closes as it always did: plyd puts a
        // fresh tab in its place, and the group leaves.
        sb.set_rows(closing_rows(&[d], &[d], 0, &work), &mut f);
        assert_eq!(sb.selected_row().unwrap().name, "d");
        assert_eq!(sb.close(), Outcome::Close(tab("main", 0, true)));
        assert!(!sb.holds(), "the group leaves after the only tab");
        // Esc leaves at any point, a close on its way or not.
        let mut sb = Sidebar::new(
            Group::Tabs,
            closing_rows(&[a, b], &[a, b], 0, &work),
            &mut f,
        );
        sb.close();
        assert_eq!(sb.key(Key::Esc, true, &mut f), Outcome::Pass, "Esc leaves");
    }

    #[test]
    fn a_closed_last_tab_hands_the_highlight_back_within_its_session() {
        let mut f = Finder::new();
        let (a, b, c) = (("a", "zsh", true), ("b", "zsh", true), ("c", "zsh", true));
        let work = ["1", "logs"];
        // This window's tab 3, not the current one: the highlight goes
        // back to tab 2, not on to work's first tab below it.
        let mut sb = Sidebar::new(
            Group::Tabs,
            closing_rows(&[a, b, c], &[a, b, c], 0, &work),
            &mut f,
        );
        highlight_tab(&mut sb, "main", 3, &mut f);
        assert_eq!(sb.close(), Outcome::Close(tab("main", 2, true)));
        sb.set_rows(closing_rows(&[a, b], &[a, b], 0, &work), &mut f);
        let r = sb.selected_row().unwrap();
        assert_eq!((r.session.as_str(), r.tab), ("main", Some(1)));
        // The current tab, last: plyd makes the one before it current,
        // and the highlight follows.
        let mut sb = Sidebar::new(
            Group::Tabs,
            closing_rows(&[a, b, c], &[a, b, c], 2, &work),
            &mut f,
        );
        assert_eq!(sb.close(), Outcome::Close(tab("main", 2, true)));
        sb.set_rows(closing_rows(&[a, b], &[a, b], 1, &work), &mut f);
        assert_eq!(sb.selected_row().unwrap().name, "b");
        // Another session's: its tab 1 takes the highlight back, and the
        // next close may go once the list has it gone.
        let mut sb = Sidebar::new(Group::Tabs, closing_rows(&[a], &[a], 0, &work), &mut f);
        highlight_tab(&mut sb, "work", 2, &mut f);
        assert_eq!(sb.close(), Outcome::Close(tab("work", 1, false)));
        assert!(sb.holds());
        sb.set_rows(closing_rows(&[a], &[a], 0, &["1"]), &mut f);
        let r = sb.selected_row().unwrap();
        assert_eq!((r.session.as_str(), r.tab), ("work", Some(0)));
        assert_eq!(
            sb.message(),
            None,
            "nothing waits; its only tab is refused as ever"
        );
        assert_eq!(sb.close(), Outcome::Handled);
        assert_eq!(
            sb.message().as_deref(),
            Some("that is its only tab; delete the session instead")
        );
    }

    /// plyd refused the close: the tab never goes, so the sidebar stops
    /// waiting for it rather than take every close after it.
    #[test]
    fn a_refused_close_stops_the_wait() {
        let mut f = Finder::new();
        let (a, b) = (("a", "zsh", true), ("b", "zsh", true));
        let mut sb = Sidebar::new(Group::Tabs, closing_rows(&[a, b], &[a, b], 0, &[]), &mut f);
        assert_eq!(sb.close(), Outcome::Close(tab("main", 0, true)));
        assert!(sb.refused("close window failed: no window 0"));
        assert_eq!(sb.close(), Outcome::Close(tab("main", 0, true)));
    }

    #[test]
    fn another_sessions_tab_closes_and_renames_by_name_but_does_not_move() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Tabs, tab_rows(), &mut f);
        highlight_tab(&mut sb, "work", 1, &mut f);
        assert_eq!(sb.close(), Outcome::Close(tab("work", 0, false)));
        assert_eq!(sb.move_tab(-1), Outcome::Handled, "moves nothing");
        assert_eq!(sb.move_tab(1), Outcome::Handled);
        assert_eq!(sb.selected_row().unwrap().tab, Some(0), "nor the highlight");
        assert_eq!(sb.rename(), Outcome::Handled);
        for c in "web".chars() {
            sb.key(Key::Char(c), true, &mut f);
        }
        assert_eq!(
            sb.key(Key::Enter, true, &mut f),
            Outcome::RenameTab(tab("work", 0, false), "web".into())
        );
        // A saved session's tab too. (Fresh sidebars: each waits to see
        // the tab it closed go before it closes another.)
        let mut sb = Sidebar::new(Group::Tabs, tab_rows(), &mut f);
        highlight_tab(&mut sb, "saved", 2, &mut f);
        assert_eq!(sb.close(), Outcome::Close(tab("saved", 1, false)));
        // Its only tab: refused, as plyd would.
        let mut sb = Sidebar::new(Group::Tabs, tab_rows(), &mut f);
        highlight_tab(&mut sb, "one", 1, &mut f);
        assert_eq!(sb.close(), Outcome::Handled);
        assert!(!sb.confirming() && sb.holds());
        assert_eq!(
            sb.message().as_deref(),
            Some("that is its only tab; delete the session instead")
        );
        // The foot doesn't offer the move there.
        highlight_tab(&mut sb, "work", 2, &mut f);
        let foot = sb.foot(&keys());
        assert_eq!(
            foot,
            [
                FootLine::Text("work tab 2 logs · tail".into()),
                FootLine::Keys(vec![
                    ("Enter".into(), "go".into()),
                    ("r".into(), "rename".into()),
                    ("x".into(), "close".into()),
                ]),
                FootLine::Keys(vec![
                    ("/".into(), "search".into()),
                    ("n".into(), "new tab".into()),
                    ("1-9".into(), "go to tab".into()),
                ]),
            ]
        );
    }

    #[test]
    fn this_windows_tab_moves_and_the_highlight_goes_with_it() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Tabs, tab_rows(), &mut f);
        highlight_tab(&mut sb, "main", 2, &mut f);
        assert_eq!(sb.move_tab(1), Outcome::Move { index: 1, delta: 1 });
        assert_eq!(sb.selected_row().unwrap().tab, Some(2));
        assert_eq!(
            sb.move_tab(-1),
            Outcome::Move {
                index: 2,
                delta: -1
            }
        );
        assert_eq!(sb.selected_row().unwrap().tab, Some(1));
        // A session row moves nothing.
        highlight(&mut sb, "main", &mut f);
        assert_eq!(sb.move_tab(1), Outcome::Handled);
    }

    #[test]
    fn the_foot_names_the_row_and_what_works_on_it() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Tabs, tab_rows(), &mut f);
        highlight_tab(&mut sb, "main", 3, &mut f);
        let chips = |v: &[(&str, &str)]| {
            FootLine::Keys(
                v.iter()
                    .map(|(k, d)| (k.to_string(), d.to_string()))
                    .collect(),
            )
        };
        let rest = chips(&[("/", "search"), ("n", "new tab"), ("1-9", "go to tab")]);
        assert_eq!(
            sb.foot(&keys()),
            [
                FootLine::Text("tab 3 klugutils · claude".into()),
                chips(&[
                    ("Enter", "go"),
                    ("r", "rename"),
                    ("x", "close"),
                    ("H L", "move")
                ]),
                rest.clone(),
            ]
        );
        highlight(&mut sb, "saved", &mut f);
        assert_eq!(
            sb.foot(&keys()),
            [
                FootLine::Text("session saved · saved".into()),
                chips(&[("Enter", "go"), ("r", "rename"), ("x", "delete")]),
                rest,
            ]
        );
        highlight(&mut sb, "work", &mut f);
        assert_eq!(
            sb.foot(&keys())[0],
            FootLine::Text("session work · 2 shells".into())
        );
        // The sessions group binds no tab keys: what is left.
        let bare = FootKeys {
            close: "x".into(),
            rename: Some("r".into()),
            search: true,
            ..FootKeys::default()
        };
        assert_eq!(sb.foot(&bare)[2], chips(&[("/", "search")]));
        // Searching: how to finish.
        sb.key(Key::Char('/'), false, &mut f);
        assert_eq!(
            sb.foot(&keys())[1],
            chips(&[("Enter", "go"), ("Up Down", "move"), ("Esc", "stop search")])
        );
        // A session's question: the one prompt.
        let mut sb = Sidebar::new(Group::Sessions, delete_rows(), &mut f);
        highlight(&mut sb, "idle", &mut f);
        sb.key(Key::Backspace, false, &mut f);
        assert_eq!(
            sb.foot(&keys()),
            [FootLine::Prompt(
                "Delete idle? 2 shells will be killed · y delete · any other key cancel".into()
            )]
        );
    }

    #[test]
    fn rename_edits_a_tab_row_in_place() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Tabs, tab_rows(), &mut f);
        highlight_tab(&mut sb, "main", 2, &mut f);
        assert_eq!(sb.rename(), Outcome::Handled);
        assert!(sb.renaming() && sb.holds());
        assert_eq!(
            sb.edit_field(),
            Some(("signals", 7)),
            "seeded, caret at the end"
        );
        assert_eq!(
            sb.foot(&keys()),
            [FootLine::Prompt("Enter save · Esc cancel".into())]
        );
        // Every key is the field's: j, k, `/`, the group's letters.
        for c in ['j', 'k', '/', 'x', 'r', 'n'] {
            assert_eq!(sb.key(Key::Char(c), true, &mut f), Outcome::Handled, "{c}");
        }
        assert_eq!(sb.edit_field(), Some(("signalsjk/xrn", 13)));
        for _ in 0..6 {
            sb.key(Key::Backspace, true, &mut f);
        }
        sb.key(Key::Char('2'), true, &mut f);
        assert_eq!(sb.key(Key::Down, true, &mut f), Outcome::Handled);
        assert_eq!(
            sb.selected_row().unwrap().tab,
            Some(1),
            "the highlight stays"
        );
        assert_eq!(
            sb.key(Key::Enter, true, &mut f),
            Outcome::RenameTab(tab("main", 1, true), "signals2".into())
        );
        assert!(!sb.renaming());
        // Esc: nothing sent, the old name kept.
        sb.rename();
        sb.key(Key::Char('z'), true, &mut f);
        assert_eq!(sb.key(Key::Esc, true, &mut f), Outcome::Handled);
        assert!(!sb.renaming());
        assert_eq!(sb.selected_row().unwrap().name, "signals");
        // An unnamed tab starts empty; Enter on nothing sends nothing.
        let mut sb = Sidebar::new(Group::Tabs, tab_rows(), &mut f);
        sb.rename();
        assert_eq!(sb.edit_field(), Some(("", 0)));
        assert_eq!(sb.key(Key::Enter, true, &mut f), Outcome::Handled);
        assert!(!sb.renaming());
    }

    #[test]
    fn rename_on_a_session_row_names_old_and_new() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Sessions, tab_rows(), &mut f);
        highlight(&mut sb, "work", &mut f);
        // `r` where the group leaves it free.
        assert_eq!(sb.key(Key::Char('r'), false, &mut f), Outcome::Handled);
        assert_eq!(sb.edit_field(), Some(("work", 4)));
        sb.key(Key::Char('2'), false, &mut f);
        assert_eq!(
            sb.key(Key::Enter, false, &mut f),
            Outcome::RenameSession {
                old: "work".into(),
                new: "work2".into()
            }
        );
        // The list comes back with the new name: the highlight follows it.
        let mut work = running("work2", &["1", "logs"], 2, 0);
        work.windows[0].panes = vec![pane("zsh", true, false)];
        let list = [running("main", &["1"], 1, 1), work];
        sb.set_rows(build_rows(&list, Some("main"), &names(&["1"]), 0), &mut f);
        assert_eq!(sb.selected_row().unwrap().session, "work2");
    }

    #[test]
    fn a_refused_rename_keeps_the_field_open_with_the_reason() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Sessions, tab_rows(), &mut f);
        highlight(&mut sb, "work", &mut f);
        sb.rename();
        // Taken, or empty: refused here, the field still open.
        sb.edit_with(|t, c| {
            *t = "main".into();
            *c = 4;
            true
        });
        assert_eq!(sb.key(Key::Enter, false, &mut f), Outcome::Handled);
        assert!(sb.renaming());
        assert_eq!(
            sb.message().as_deref(),
            Some("there is already a session named main · Esc cancel")
        );
        sb.edit_with(|t, c| {
            t.clear();
            *c = 0;
            true
        });
        assert_eq!(
            sb.message().as_deref(),
            Some("Enter save · Esc cancel"),
            "an edit clears it"
        );
        assert_eq!(sb.key(Key::Enter, false, &mut f), Outcome::Handled);
        assert!(
            sb.message()
                .unwrap()
                .starts_with("a session name cannot be empty")
        );
        // plyd's refusal: the field comes back with it.
        sb.key(Key::Char('w'), false, &mut f);
        assert!(matches!(
            sb.key(Key::Enter, false, &mut f),
            Outcome::RenameSession { .. }
        ));
        assert!(!sb.renaming());
        assert!(sb.refused("rename: invalid name"));
        assert!(sb.renaming());
        assert_eq!(sb.edit_field(), Some(("w", 1)));
        assert_eq!(
            sb.message().as_deref(),
            Some("rename: invalid name · Esc cancel")
        );
        // Nothing of ours waiting: not ours.
        sb.key(Key::Esc, false, &mut f);
        assert!(!sb.refused("something else"));
        // A close plyd refuses shows why.
        highlight_tab(&mut sb, "work", 1, &mut f);
        assert!(matches!(sb.close(), Outcome::Close(_)));
        assert!(sb.refused("that is its only tab; delete the session instead"));
        assert!(sb.holds());
        // And a yes leaves nothing waiting.
        highlight_tab(&mut sb, "work", 1, &mut f);
        sb.close();
        sb.settled();
        assert!(!sb.refused("late"));
    }

    /// plyd would kill the shells under the window and leave it on a
    /// session that is gone: the sidebar refuses, for this window and for
    /// another one.
    #[test]
    fn a_session_a_window_is_on_is_refused() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Sessions, delete_rows(), &mut f);
        assert_eq!(sb.selected_row().unwrap().session, "main");
        assert_eq!(sb.key(Key::Backspace, false, &mut f), Outcome::Handled);
        assert!(!sb.confirming());
        assert_eq!(
            sb.message().as_deref(),
            Some("that is this window's session; switch away first")
        );
        assert_eq!(sb.key(Key::Char('y'), true, &mut f), Outcome::Pass);
        highlight(&mut sb, "shown", &mut f);
        sb.key(Key::Backspace, false, &mut f);
        assert!(!sb.confirming());
        assert_eq!(
            sb.message().as_deref(),
            Some("shown is open in another window; switch that window away first")
        );
        // A window that comes onto it while the question is up: `y` is
        // refused too.
        highlight(&mut sb, "idle", &mut f);
        sb.key(Key::Backspace, false, &mut f);
        let list = [
            running("main", &["1"], 1, 1),
            running("idle", &["1", "logs"], 2, 1),
            running("shown", &["1"], 1, 1),
            session("saved", &["1"]),
        ];
        sb.set_rows(build_rows(&list, Some("main"), &names(&["1"]), 0), &mut f);
        assert_eq!(sb.key(Key::Char('y'), false, &mut f), Outcome::Handled);
        assert!(sb.message().unwrap().starts_with("idle is open"));
    }

    #[test]
    fn a_group_that_binds_backspace_keeps_it() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Sessions, delete_rows(), &mut f);
        highlight(&mut sb, "idle", &mut f);
        assert_eq!(sb.key(Key::Backspace, true, &mut f), Outcome::Pass);
        assert!(!sb.confirming());
        // Nothing on show: nothing to ask about.
        let mut empty = Sidebar::new(Group::Sessions, Vec::new(), &mut f);
        assert_eq!(empty.key(Key::Backspace, false, &mut f), Outcome::Pass);
    }

    #[test]
    fn after_a_delete_the_highlight_lands_on_a_neighbour() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Sessions, delete_rows(), &mut f);
        highlight(&mut sb, "idle", &mut f);
        sb.key(Key::Backspace, false, &mut f);
        assert_eq!(
            sb.key(Key::Char('y'), false, &mut f),
            Outcome::Delete("idle".into())
        );
        // The list without it: the next session takes the highlight.
        let list = [
            running("main", &["1"], 1, 1),
            running("shown", &["1"], 1, 1),
            session("saved", &["1"]),
        ];
        sb.set_rows(build_rows(&list, Some("main"), &names(&["1"]), 0), &mut f);
        assert_eq!(
            view(&sb),
            ["main", "main/1", "[shown]", "shown/1", "saved", "saved/1"]
        );
        // The last one: the one before it does.
        highlight(&mut sb, "saved", &mut f);
        let list = [
            running("main", &["1"], 1, 1),
            running("shown", &["1"], 1, 1),
        ];
        sb.set_rows(build_rows(&list, Some("main"), &names(&["1"]), 0), &mut f);
        assert_eq!(view(&sb), ["main", "main/1", "[shown]", "shown/1"]);
    }

    #[test]
    fn a_question_about_a_session_that_went_is_dropped() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Sessions, delete_rows(), &mut f);
        highlight(&mut sb, "saved", &mut f);
        sb.key(Key::Backspace, false, &mut f);
        assert!(sb.confirming());
        // `ply delete saved` from a shell, meanwhile.
        let list = [running("main", &["1"], 1, 1), running("idle", &["1"], 2, 0)];
        sb.set_rows(build_rows(&list, Some("main"), &names(&["1"]), 0), &mut f);
        assert!(!sb.confirming());
        assert_eq!(sb.message(), None);
        assert_eq!(sb.key(Key::Char('y'), true, &mut f), Outcome::Pass);
    }

    /// Marks reach the rows: the attached session's tabs by the live
    /// layout's panes, any other's by the list; a tab gets its most
    /// urgent mark, a session the count; unmarked rows nothing.
    #[test]
    fn rows_carry_the_marks_of_their_panes() {
        use ply_protocol::{Mark, PaneId};
        let with_id = |id: u64| ply_protocol::PaneSummary {
            id: PaneId(id),
            ..pane("zsh", true, false)
        };
        let mut work = session("work", &["1", "logs"]);
        work.windows[0].panes = vec![with_id(10)];
        work.windows[1].panes = vec![with_id(11), with_id(12)];
        work.panes = vec![with_id(10), with_id(11), with_id(12)];
        let list = [session("main", &["1"]), work];
        let mut rows = build_rows(&list, Some("main"), &names(&["1", "vim"]), 0);
        // main's live tabs: tab 1 has pane 1, tab 2 panes 2 and 3.
        let live = vec![vec![PaneId(1)], vec![PaneId(2), PaneId(3)]];
        let marks: crate::marks::Marks = [
            (PaneId(3), Mark::Done),
            (PaneId(11), Mark::Done),
            (PaneId(12), Mark::Failed),
            (PaneId(10), Mark::Attention),
        ]
        .into_iter()
        .collect();
        mark_rows(&mut rows, &list, Some("main"), &live, &marks);
        let shown: Vec<(String, Vec<String>)> = rows
            .iter()
            .map(|r| {
                let at = match r.tab {
                    None => r.session.clone(),
                    Some(t) => format!("{}/{}", r.session, t + 1),
                };
                (at, r.marks.iter().map(|(s, _)| s.clone()).collect())
            })
            .collect();
        let want = |v: &[(&str, &[&str])]| -> Vec<(String, Vec<String>)> {
            v.iter()
                .map(|(a, m)| (a.to_string(), m.iter().map(|s| s.to_string()).collect()))
                .collect()
        };
        assert_eq!(
            shown,
            want(&[
                ("main", &["✓"]),
                ("main/1", &[]),
                ("main/2", &["✓"]),
                ("work", &["✗", "•", "✓"]),
                ("work/1", &["•"]),
                ("work/2", &["✗"]),
            ])
        );
        // No marks at all: nothing changes.
        let mut plain = build_rows(&list, Some("main"), &names(&["1", "vim"]), 0);
        mark_rows(&mut plain, &list, Some("main"), &live, &Default::default());
        assert!(plain.iter().all(|r| r.marks.is_empty()));
    }

    /// ⌘o with three `[remote] hosts`: `megabox` answered with two
    /// sessions, `pi` said it can't be reached, `slow` said nothing yet.
    fn with_remotes() -> Vec<Row> {
        let mut l = RemoteListing::new(1, names(&["megabox", "pi", "slow"]));
        assert!(l.heard(1, "megabox", Heard::Sessions(names(&["work", "build"]))));
        assert!(l.heard(1, "pi", Heard::Unreachable("ssh: no route to host".into())));
        let mut r = rows();
        r.extend(l.rows());
        r
    }

    /// Move the highlight down to the first shown row `f` takes.
    fn down_to(sb: &mut Sidebar, f: &mut Finder, want: impl Fn(&Row) -> bool) {
        for _ in 0..sb.shown().count() {
            if sb.selected_row().is_some_and(&want) {
                return;
            }
            sb.key(Key::Down, false, f);
        }
        panic!("no such row: {:?}", view(sb));
    }

    /// The hosts' rows come after this plyd's tree: each host that
    /// answered with its sessions under it, one dim row for the host that
    /// can't be reached, nothing for the one that hasn't answered.
    #[test]
    fn remote_hosts_and_their_sessions_follow_the_local_tree() {
        let mut f = Finder::new();
        let sb = Sidebar::new(Group::Sessions, with_remotes(), &mut f);
        assert_eq!(
            view(&sb)[7..],
            ["megabox", "megabox/1", "megabox/2", "pi"],
            "{:?}",
            view(&sb)
        );
        let shown: Vec<&Row> = sb.shown().skip(7).collect();
        assert_eq!(shown[1].name, "work");
        assert_eq!(shown[2].name, "build");
        assert_eq!(shown[3].name, "pi · not reachable");
        assert!(!shown[3].running, "drawn dim");
        assert!(shown.iter().all(|r| r.remote.is_some() && !r.mine));
        assert_eq!(
            view(&sb)[0],
            "[main]",
            "the highlight starts here, not there"
        );
    }

    /// Enter on a host opens a window on it; on one of its sessions, a
    /// window on that session — the same `ply attach --host` the palette's
    /// `remote` starts. Searching finds a remote session by its name.
    #[test]
    fn enter_on_a_remote_row_opens_a_window_there() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Sessions, with_remotes(), &mut f);
        down_to(&mut sb, &mut f, |r| r.remote.is_some());
        assert_eq!(
            sb.key(Key::Enter, false, &mut f),
            Outcome::OpenRemote {
                host: "megabox".into(),
                session: None
            }
        );
        sb.search(&mut f);
        for c in "build".chars() {
            sb.key(Key::Char(c), true, &mut f);
        }
        assert_eq!(sb.selected_row().unwrap().name, "build");
        let Outcome::OpenRemote { host, session } = sb.key(Key::Enter, true, &mut f) else {
            panic!("not opened");
        };
        assert_eq!(
            (host.as_str(), session.as_deref()),
            ("megabox", Some("build"))
        );
        let none = ply_config::Remote::default();
        let (_, args) = crate::remote::window_args(&host, session.as_deref(), &none).unwrap();
        assert_eq!(args, ["attach", "--host", "megabox", "build"]);
    }

    /// Enter on the host that can't be reached says why and opens
    /// nothing; close and rename refuse every remote row, and leave this
    /// plyd's session of the same name alone.
    #[test]
    fn a_remote_row_is_only_opened_from_here() {
        let mut f = Finder::new();
        let mut sb = Sidebar::new(Group::Sessions, with_remotes(), &mut f);
        down_to(&mut sb, &mut f, |r| r.name == "pi · not reachable");
        assert_eq!(sb.key(Key::Enter, false, &mut f), Outcome::Handled);
        assert_eq!(sb.message().as_deref(), Some("pi: ssh: no route to host"));
        let mut sb = Sidebar::new(Group::Sessions, with_remotes(), &mut f);
        down_to(&mut sb, &mut f, |r| r.name == "work" && r.remote.is_some());
        for out in [
            sb.close(),
            sb.rename(),
            sb.key(Key::Char('x'), false, &mut f),
        ] {
            assert_eq!(out, Outcome::Handled);
            assert!(
                sb.message().unwrap().starts_with("that is megabox's"),
                "{:?}",
                sb.message()
            );
            assert!(!sb.renaming() && !sb.confirming());
        }
        assert_eq!(sb.move_tab(1), Outcome::Handled);
        // A host may be named as a session here is: the local one's
        // delete question is about the local one.
        let mut l = RemoteListing::new(2, names(&["work"]));
        l.heard(2, "work", Heard::Sessions(names(&["a"])));
        let mut r = rows();
        r.extend(l.rows());
        let mut sb = Sidebar::new(Group::Sessions, r, &mut f);
        down_to(&mut sb, &mut f, |r| {
            r.session == "work" && r.remote.is_none()
        });
        assert_eq!(sb.key(Key::Char('x'), false, &mut f), Outcome::Handled);
        assert!(sb.confirming(), "{:?}", sb.message());
        assert_eq!(
            sb.key(Key::Char('y'), false, &mut f),
            Outcome::Delete("work".into())
        );
    }

    /// What a ⌘o keeps: only its own opening's answers, from the hosts
    /// it asked, at most so many hosts and so many sessions each.
    #[test]
    fn a_listing_keeps_only_its_openings_answers_within_bounds() {
        let many: Vec<String> = (0..40).map(|i| format!("h{i}")).collect();
        let mut l = RemoteListing::new(7, many);
        assert_eq!(l.names().count(), REMOTE_HOSTS_ASKED);
        let said = || Heard::Sessions(names(&["s"]));
        assert!(!l.heard(6, "h0", said()), "another opening's answer kept");
        assert!(!l.heard(7, "h39", said()), "a host not asked kept");
        assert!(l.heard(7, "h0", said()));
        assert!(!l.heard(7, "h0", said()), "the same answer is no change");
        assert_eq!(l.rows().len(), 2);
        let list: Vec<ply_protocol::SessionInfo> =
            (0..500).map(|i| session(&format!("s{i}"), &[])).collect();
        let Heard::Sessions(kept) = Heard::of(crate::client::Listing::Sessions(list)) else {
            panic!()
        };
        assert_eq!(kept.len(), REMOTE_SESSIONS_KEPT);
        assert_eq!(Heard::of(crate::client::Listing::Silent), Heard::Nothing);
    }
}
