//! The window's keys: one table ([`TOPICS`]) that the window runs
//! ([`KeyState`]), the one-row hint shows ([`hint_line`]) and the help and
//! `earwig keys` list ([`help`]), so none of them can drift from the others.
//!
//! The model is Ermine's: normal-mode keys, some of two strokes (`gg`,
//! `gt`, `yy`, `xx`) whose first stroke is a prefix (`g`, `y`, `x`). The
//! help is laid out by task (read a table, switch views, find an app,
//! restart and capture, profile, window), not as a list of bindings; a
//! new key goes into the topic it belongs to, in the place it belongs.
//! Keys never fire while a text box has the keyboard: the window asks
//! egui first.

use std::sync::atomic::{AtomicU64, Ordering};

use klug_help::{Common, Help, Hint, HintLine, join_keys, one_line};

static TICK: AtomicU64 = AtomicU64::new(1);

/// A number that only grows: when something Esc can undo was done (a
/// details pane opened, a filter typed, a window opened), so Esc undoes
/// the newest first.
pub fn tick() -> u64 {
    TICK.fetch_add(1, Ordering::Relaxed)
}

/// What a key does. The window carries it out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// The next row of the table.
    Down,
    /// The previous row.
    Up,
    First,
    Last,
    HalfDown,
    HalfUp,
    /// Open the row's details.
    Open,
    /// Close what was opened last: the details, then the filter.
    Back,
    /// Put the keyboard in the table's search box.
    Filter,
    NextMatch,
    PrevMatch,
    /// Copy the row (an HTTP request as curl).
    CopyRow,
    CopyUrl,
    /// Copy the open Traffic row's response body.
    CopyResponse,
    /// The details' pane to the right / left (Headers, Payload, Preview,
    /// Response, Timing).
    NextPane,
    PrevPane,
    NextView,
    PrevView,
    /// View 1-9 of the session (Overview, Traffic, ...).
    View(u8),
    NextSession,
    PrevSession,
    /// Hide or show the title bar and the tab strips.
    ToggleBars,
    Settings,
    Help,
    /// The `:` command line.
    Command,
    /// The next page of the hint row.
    HintPage,
    /// Profile the next calls, or stop (`:profile on|off`).
    ProfileCalls,
    /// Close the details or Settings when open, else quit earwig.
    Quit,
    /// The Profile pane's call path: every line open, or back to the
    /// default.
    ExpandPath,
    /// The Profile pane's call path: framework frames shown or folded.
    FrameworkFrames,
    /// Open the call's first outbound call (from one: the next).
    OutboundNext,
    /// Back from an outbound call to the call that made it.
    OutboundBack,
    /// Remove the selected Traffic row for good (`dd`).
    RemoveRow,
    /// Remove every Traffic row for good (`dD`).
    RemoveAll,
    /// The Profile pane's next / previous sub-tab (`]` / `[`).
    NextCallTab,
    PrevCallTab,
}

/// What a key did, for the window to say or do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// A line for the hint row (`no filter: / starts one`).
    Say(String),
    /// Text for the clipboard, and what it is (`request as curl`).
    Copy(String, &'static str),
}

/// One stroke of a key sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stroke {
    /// A typed character (`j`, `G`, `?`, `1`).
    Char(char),
    /// Control and a letter.
    Ctrl(char),
    /// Command (⌘) and a key.
    Cmd(char),
    Enter,
    Esc,
    Tab,
}

/// A sequence as the table writes it: `j`, `gg`, `ctrl+d`, `⌘,`,
/// `Enter`. Plain characters are one stroke each.
pub fn strokes(seq: &str) -> Vec<Stroke> {
    match seq {
        "Enter" => return vec![Stroke::Enter],
        "Esc" => return vec![Stroke::Esc],
        "Tab" => return vec![Stroke::Tab],
        _ => {}
    }
    if let Some(k) = seq.strip_prefix("ctrl+")
        && let Some(c) = k.chars().next()
    {
        return vec![Stroke::Ctrl(c)];
    }
    if let Some(k) = seq.strip_prefix('⌘')
        && let Some(c) = k.chars().next()
    {
        return vec![Stroke::Cmd(c)];
    }
    seq.chars().map(Stroke::Char).collect()
}

/// One row of the help: what it shows as keys, the sequences it binds
/// (none for a mouse action or a `:` command), what it does and its word
/// on the hint row.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    /// The keys as the help shows them; empty: [`join_keys`] of `binds`.
    pub label: &'static str,
    /// `(sequence, action, word after its prefix)`: the word the hint row
    /// shows for it once its prefix is pressed (`g` then `t next view`).
    pub binds: &'static [(&'static str, Action, &'static str)],
    pub what: &'static str,
    /// The row's word on the normal-mode hint; empty: not shown there.
    pub word: &'static str,
}

impl Row {
    /// The keys as the help and the hint show them.
    pub fn keys(&self) -> String {
        if !self.label.is_empty() {
            return self.label.to_string();
        }
        let seqs: Vec<&str> = self.binds.iter().map(|b| b.0).collect();
        join_keys(&seqs)
    }
}

/// A topic of the help: a task, and its rows in reading order.
#[derive(Clone, Copy, Debug)]
pub struct Topic {
    pub name: &'static str,
    pub rows: &'static [Row],
}

/// The tables topic (Traffic, Connections, Logs).
/// The settings key: `⌘,` on macOS, `ctrl+,` elsewhere (Linux).
pub const SETTINGS_KEY: &str = if cfg!(target_os = "macos") {
    "⌘,"
} else {
    "ctrl+,"
};

/// How a click selects without opening, in this platform's words.
const SELECT_CLICK: &str = if cfg!(target_os = "macos") {
    // Not ⇧: egui's default fonts have no glyph for it.
    "⌘-click, shift-click"
} else {
    "ctrl+click, shift-click"
};

pub const TOPIC_TABLE: &str = "read a table";
/// A Traffic row's details panes, as developer tools show a request.
pub const TOPIC_REQUEST: &str = "read a request";
/// A call's Profile pane: steps, outbound calls, memory, call path.
pub const TOPIC_READ_PROFILE: &str = "read a profile";
pub const TOPIC_VIEWS: &str = "switch views";
pub const TOPIC_APPS: &str = "find an app";
pub const TOPIC_RESTART: &str = "restart and capture";
pub const TOPIC_PROFILE: &str = "profile";
pub const TOPIC_WINDOW: &str = "window";

const fn row(
    binds: &'static [(&'static str, Action, &'static str)],
    what: &'static str,
    word: &'static str,
) -> Row {
    Row {
        label: "",
        binds,
        what,
        word,
    }
}

/// A row with no key to bind (a click, a `:` command).
const fn said(label: &'static str, what: &'static str) -> Row {
    Row {
        label,
        binds: &[],
        what,
        word: "",
    }
}

use Action as A;

/// The product's topics, by task, most reached-for first. The order of
/// the rows is the help's order.
pub const TOPICS: &[Topic] = &[
    Topic {
        name: TOPIC_TABLE,
        rows: &[
            row(
                &[("j", A::Down, "down"), ("k", A::Up, "up")],
                "down / up a row",
                "move",
            ),
            row(
                &[("gg", A::First, "first row"), ("G", A::Last, "last row")],
                "first / last row",
                "",
            ),
            row(
                &[
                    ("ctrl+d", A::HalfDown, "half page down"),
                    ("ctrl+u", A::HalfUp, "half page up"),
                ],
                "half a page down / up",
                "",
            ),
            row(
                &[("Enter", A::Open, "open"), ("o", A::Open, "open")],
                "open the row's details",
                "open",
            ),
            row(
                &[("Esc", A::Back, "back")],
                "close the details, then clear the filter: one per press, the newest first",
                "",
            ),
            row(
                &[("/", A::Filter, "filter")],
                "filter the table (its search box; Enter keeps the filter)",
                "filter",
            ),
            row(
                &[("n", A::NextMatch, "next"), ("N", A::PrevMatch, "previous")],
                "next / previous match of the filter",
                "match",
            ),
            row(
                &[("yy", A::CopyRow, "row (as curl)")],
                "copy the row (an HTTP request as a curl command)",
                "",
            ),
            row(&[("yu", A::CopyUrl, "URL")], "copy the row's URL", ""),
            row(
                &[
                    ("dd", A::RemoveRow, "remove row"),
                    ("dD", A::RemoveAll, "remove all rows"),
                ],
                "Traffic and AWS: remove the selected row / every row for good (their data is let \
                 go; an export has what is left). Clear only hides rows; Show cleared brings them \
                 back",
                "",
            ),
            said(
                "click a row",
                "select it and open its details; again to close",
            ),
            said("click a header", "sort by it; again to reverse"),
        ],
    },
    Topic {
        name: TOPIC_REQUEST,
        rows: &[
            row(
                &[
                    ("h", A::PrevPane, "previous pane"),
                    ("l", A::NextPane, "next pane"),
                ],
                "the details' pane to the left / right: Headers, Payload, Preview, Response, \
                 Timing, This call (opens the details when closed)",
                "pane",
            ),
            said(
                "click a pane",
                "show it; it stays chosen as you move between rows",
            ),
            said(
                "Headers",
                "General (URL, method, status, addresses), the response's headers, the request's",
            ),
            said(
                "Payload",
                "the query string and the request body (a form or JSON parsed; view source for \
                 the text as sent)",
            ),
            said(
                "Preview",
                "the response rendered: JSON as a tree (click an arrow to fold), text as text",
            ),
            said(
                "Response",
                "the response body as earwig kept it, with its size and whether it was cut",
            ),
            said(
                "Timing",
                "the times earwig saw: waiting for the response, download, total",
            ),
            said(
                "This call",
                "where the call's time went, in sub-tabs: Summary, Call path, Busiest functions, \
                 Flame graph, Memory & GC (with profiling on: Python functions when earwig \
                 started the program, JavaScript when Node's inspector is open; other runtimes \
                 say why not); read a profile, below",
            ),
            row(
                &[("yr", A::CopyResponse, "response body")],
                "copy the response body as earwig kept it (redacted values stay redacted)",
                "",
            ),
        ],
    },
    Topic {
        name: TOPIC_READ_PROFILE,
        rows: &[
            said(
                "This call",
                "a Traffic row's profile: the call, one sentence of what it did (its time, the \
                 steps that took most, its outbound calls, the process's memory change) and the \
                 profiling state on top; sub-tabs below. A call made while profiling was off says \
                 so in one line, with the button and its outbound calls",
            ),
            row(
                &[
                    ("[", A::PrevCallTab, "previous sub-tab"),
                    ("]", A::NextCallTab, "next sub-tab"),
                ],
                "the previous / next sub-tab: Summary, Call path, Busiest functions, Flame graph, \
                 Memory & GC (the one chosen stays for every call; a click chooses one too)",
                "",
            ),
            said(
                "?",
                "beside the sub-tabs: how to read the one shown (stays open or closed)",
            ),
            said(
                "Summary",
                "Slowest in your code (your functions by the time each holds itself, the library \
                 it mostly went to beneath it; a click shows it in Call path), then the steps, \
                 then the outbound calls",
            ),
            said(
                "your code",
                "the project's folder, and packages the project names as its own: path, editable \
                 and workspace dependencies in pyproject.toml / uv.lock, file: and workspace \
                 packages in package.json (profile_own_packages adds more)",
            ),
            said(
                "Steps, from samples",
                "your own functions under the handler in the order they ran, from samples every \
                 few milliseconds (the pane says how often): a time is samples \u{d7} that \
                 interval, and anything shorter can be missed",
            ),
            said(
                "Steps, timed exactly",
                "on Python 3.12+: a function of yours the call ran more than once with a \
                 different node_id, step, task, tool, stage or node each time is a step per \
                 run, named by that value (found from samples, timed exactly from the next call; \
                 profile_step_labels names other arguments), nested ones indented, with its \
                 share, busy / waiting, outbound calls, memory change (\u{2014} when no two \
                 readings bracket it), GC and whether it raised",
            ),
            said(
                "step functions",
                "profile_step_functions (call_node.<locals>.run): those functions' calls are the \
                 steps, timed from the very first; without it a labelled function is found from \
                 samples, and its calls before that read \"timed from samples\"",
            ),
            said(
                "busy / waiting",
                "busy = running or in a call that is not a known wait (a sleep, a blocking read); \
                 waiting = in a known wait (select, a lock, a queue); neither is measured CPU",
            ),
            said(
                "Outbound",
                "what the process sent out while the call ran (purple on the axis): \"made by this \
                 call\" when its own thread wrote it, \"matched by time\" when earwig cannot tell \
                 (another call in flight can mix in)",
            ),
            said(
                "into the app",
                "a call to one of the app's own processes is that process's incoming row; what it \
                 made is folded under it (\"\u{2026} and 2 calls the inner call made\"), and its \
                 pane opens the call that made it on a click",
            ),
            row(
                &[
                    ("go", A::OutboundNext, "outbound"),
                    ("gb", A::OutboundBack, "back"),
                ],
                "open the call's first outbound call, then the next / back to the call that made \
                 it (a click on one opens it too)",
                "",
            ),
            said(
                "Call path",
                "who called whom, busiest first (total = with what it called, self = its own \
                 code); framework frames fold into one dim line; other threads are other work in \
                 the process and start folded",
            ),
            row(
                &[("e", A::ExpandPath, "expand all")],
                "Call path: open every line / back to the default (a click on an arrow opens one)",
                "",
            ),
            row(
                &[("f", A::FrameworkFrames, "framework frames")],
                "Call path: show the framework's and libraries' frames / fold them (mine on a \
                 folded line makes a package yours: profile_own_packages)",
                "",
            ),
            said(
                "Busiest functions",
                "the functions with the most own time in the process during the call, any thread",
            ),
            said(
                "Flame graph",
                "the call's samples, a box per function as wide as its share; click a box to zoom",
            ),
            said(
                "Memory & GC",
                "the whole process's memory and CPU, read about once a second before, during and \
                 after the call, and its garbage collections; other calls in flight share them",
            ),
        ],
    },
    Topic {
        name: TOPIC_VIEWS,
        rows: &[
            row(
                &[
                    ("gt", A::NextView, "next view"),
                    ("gT", A::PrevView, "previous view"),
                ],
                "next / previous view (Overview, Traffic, Connections, Logs, ...)",
                "",
            ),
            row(
                &[
                    ("1", A::View(1), ""),
                    ("2", A::View(2), ""),
                    ("3", A::View(3), ""),
                    ("4", A::View(4), ""),
                    ("5", A::View(5), ""),
                    ("6", A::View(6), ""),
                    ("7", A::View(7), ""),
                    ("8", A::View(8), ""),
                    ("9", A::View(9), ""),
                ],
                "view 1-9, as the strip lists them",
                "",
            ),
            row(
                &[
                    ("J", A::NextSession, "next"),
                    ("K", A::PrevSession, "previous"),
                ],
                "next / previous session (the window's tabs)",
                "",
            ),
            said(
                ":close",
                "close this session's tab, as its x (a program started here stops with it)",
            ),
        ],
    },
    Topic {
        name: TOPIC_APPS,
        rows: &[
            said(
                "click",
                "open the app's session; one started here (or by its launcher, uv run…): its tab",
            ),
            said(SELECT_CLICK, "select without opening (Open N opens them)"),
            said(
                ":attach PID|NAME",
                "watch a running app: its pid, or a name the list shows (started here: its tab)",
            ),
            said(
                "Run a command",
                "start a program in a project folder, set up as a restart would (output, helpers)",
            ),
            said(
                "the folder",
                "typed (~ works) or \u{23F7}: recent ones, your projects; its last command fills in",
            ),
            said(
                "the environment",
                "a terminal's: earwig's own from a terminal, else your login shell's (3 s at most)",
            ),
            said(
                ":run [COMMAND]",
                "the same in this session's folder; alone, its last command, shown: Enter runs it",
            ),
            said(
                "NAME=value COMMAND",
                "set for that run and remembered with it; a secret's name (TOKEN, *_KEY…): never kept",
            ),
            said(
                "earwig open FOLDER",
                "the window with that folder in the run box, its last command in; nothing starts",
            ),
        ],
    },
    Topic {
        name: TOPIC_RESTART,
        rows: &[
            said(
                ":restart",
                "restart the program under earwig in this tab (shows the plan and asks first)",
            ),
            said(":restart decrypt", "the same, with HTTPS decryption"),
            said(
                ":restart inspect",
                "the same, with Node's inspector open on 127.0.0.1 so its JavaScript can be \
                 profiled per call",
            ),
            said(":proxy on|off", "HTTPS proxy for my shells"),
            said(":export [FILE]", "write the session to one JSON file"),
        ],
    },
    Topic {
        name: TOPIC_PROFILE,
        rows: &[
            row(
                &[("p", A::ProfileCalls, "profile calls")],
                "profile the next calls, or stop: sample window after window so each call made \
                 meanwhile has its This call pane (as the pane's button); where it cannot, says why \
                 and what would make it work",
                "",
            ),
            said(":profile on|off", "the same, from the command line"),
            said("click a frame", "zoom the flame graph to it"),
        ],
    },
    Topic {
        name: TOPIC_WINDOW,
        rows: &[
            row(
                &[("xx", A::ToggleBars, "title+tab bars")],
                "show / hide the title bar and the tab strips (hidden at first; remembered)",
                "",
            ),
            row(
                &[(SETTINGS_KEY, A::Settings, "settings")],
                "the settings window (the gear does the same)",
                "settings",
            ),
            said(":settings", "the settings window, from the command line"),
            said(":help", "this help (also ? and the ? button)"),
            row(
                &[("Tab", A::HintPage, "more")],
                "the next page of the hint row, when it says ... 1/2",
                "",
            ),
            row(
                &[("q", A::Quit, "quit")],
                "quit earwig, as closing the window does (an open row's details or Settings \
                 close first; asks again when a program started here would stop with it)",
                "",
            ),
        ],
    },
];

/// The shared keys every klugutils product has, worded by klug-help.
pub const HELP_KEY: (&str, Action) = ("?", Action::Help);
pub const COMMAND_KEY: (&str, Action) = (":", Action::Command);

/// What you can type into (klug-help's Type section).
pub const TYPED: &[(&str, &str)] = &[
    ("Tab", "in the command line: complete the command"),
    ("Enter", "in the command line: run it (Esc leaves it)"),
    (
        "Enter",
        "in a table's search box: back to the keys, the filter stays",
    ),
    ("type", "in a table's filter box: keep the rows that match"),
    ("Enter", "in the filter box: open the only app that matches"),
    (
        "Enter",
        "in the run box: start the command in the folder above it (as Run)",
    ),
    (
        "Esc",
        "in any text box: back to the keys (no key fires while you type)",
    ),
];

/// The prefixes and their names on the hint row (`g +go`).
pub const PREFIXES: &[(char, &str)] =
    &[('g', "go"), ('y', "copy"), ('x', "window"), ('d', "remove")];

/// The normal-mode hint row, in order: rows by their `word`, then the
/// prefixes, then the command line and settings. The table decides the
/// words; this decides only the order.
const NORMAL_HINT: &[Hinted] = &[
    Hinted::Row(TOPIC_TABLE, A::Down),
    Hinted::Row(TOPIC_TABLE, A::Open),
    Hinted::Row(TOPIC_REQUEST, A::NextPane),
    Hinted::Row(TOPIC_TABLE, A::Filter),
    Hinted::Row(TOPIC_TABLE, A::NextMatch),
    Hinted::Prefix('g'),
    Hinted::Prefix('y'),
    Hinted::Prefix('x'),
    Hinted::Command,
    Hinted::Row(TOPIC_WINDOW, A::Settings),
];

enum Hinted {
    Row(&'static str, Action),
    Prefix(char),
    Command,
}

/// Every `(sequence, action)` the window binds.
pub fn bindings() -> Vec<(&'static str, Action)> {
    let mut out = vec![HELP_KEY, COMMAND_KEY];
    for t in TOPICS {
        for r in t.rows {
            out.extend(r.binds.iter().map(|b| (b.0, b.1)));
        }
    }
    out
}

/// The help every klugutils product shows, from this table: what you
/// can type, the shared keys, then earwig's topics by task.
pub fn help() -> Help {
    let mut h = Help::new("earwig", "");
    for (k, what) in TYPED {
        h.typed(k, what);
    }
    h.shared(Common::Help, "", &[HELP_KEY.0]);
    h.shared(Common::Palette, "", &[COMMAND_KEY.0]);
    for t in TOPICS {
        for r in t.rows {
            h.product(t.name, &r.keys(), r.what);
        }
    }
    h
}

/// The `:` commands, as the command line completes them, from the help's
/// rows (`:attach PID|NAME` is `attach `, waiting for its argument;
/// `:proxy on|off` is `proxy on` and `proxy off`; `:export [FILE]` is
/// `export`, whose argument may be left out).
pub fn commands() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in TOPICS {
        for r in t.rows {
            let Some(rest) = r.label.strip_prefix(':') else {
                continue;
            };
            let mut stems = vec![String::new()];
            for (i, tok) in rest.split_whitespace().enumerate() {
                let sep = if i == 0 { "" } else { " " };
                if tok.starts_with('[') {
                    break;
                } else if tok.chars().any(|c| c.is_ascii_uppercase()) {
                    stems = stems.into_iter().map(|s| format!("{s} ")).collect();
                    break;
                } else if tok.contains('|') {
                    stems = stems
                        .iter()
                        .flat_map(|s| tok.split('|').map(move |c| format!("{s}{sep}{c}")))
                        .collect();
                } else {
                    stems = stems
                        .into_iter()
                        .map(|s| format!("{s}{sep}{tok}"))
                        .collect();
                }
            }
            for s in stems {
                if !out.contains(&s) {
                    out.push(s);
                }
            }
        }
    }
    out
}

/// Tab in the command line: the text completed as far as every command
/// that starts with it agrees, and those commands (empty: none).
pub fn complete(typed: &str) -> (String, Vec<String>) {
    let hits: Vec<String> = commands()
        .into_iter()
        .filter(|c| c.starts_with(typed))
        .collect();
    let Some(first) = hits.first() else {
        return (typed.to_string(), hits);
    };
    let mut common = first.clone();
    for h in &hits[1..] {
        let n = common
            .chars()
            .zip(h.chars())
            .take_while(|(a, b)| a == b)
            .count();
        common = common.chars().take(n).collect();
    }
    // Every hit starts with what was typed, so this never shortens it.
    (common, hits)
}

/// The hint row's tail.
pub fn tail() -> Hint {
    Hint::new(HELP_KEY.0, "keys")
}

/// The entries of the hint row: normal mode (`prefix` `None`), or the
/// keys that may follow `prefix`.
pub fn hint_entries(prefix: Option<char>) -> Vec<Hint> {
    match prefix {
        None => NORMAL_HINT
            .iter()
            .filter_map(|h| match h {
                Hinted::Row(topic, a) => TOPICS
                    .iter()
                    .filter(|t| t.name == *topic)
                    .flat_map(|t| t.rows.iter())
                    .find(|r| r.binds.iter().any(|b| b.1 == *a))
                    .map(|r| Hint::new(&r.keys(), r.word)),
                Hinted::Prefix(c) => PREFIXES
                    .iter()
                    .find(|p| p.0 == *c)
                    .map(|p| Hint::new(&c.to_string(), &format!("+{}", p.1))),
                Hinted::Command => Some(Hint::new(COMMAND_KEY.0, "command")),
            })
            .collect(),
        Some(p) => TOPICS
            .iter()
            .flat_map(|t| t.rows.iter())
            .flat_map(|r| r.binds.iter())
            .filter_map(|(seq, _, word)| {
                let mut it = seq.chars();
                (it.next() == Some(p) && seq.chars().count() == 2)
                    .then(|| Hint::new(it.as_str(), word))
            })
            .collect(),
    }
}

/// The hint row at `width` columns, page `page` (it wraps): normal mode
/// ends in `? keys`, after a prefix the keys that follow it and
/// `Esc cancel`.
pub fn hint_line(prefix: Option<char>, width: usize, page: usize) -> HintLine {
    let entries = hint_entries(prefix);
    let tail = match prefix {
        None => tail(),
        Some(_) => Hint::new("Esc", "cancel"),
    };
    one_line(&entries, width, Some(&tail), page)
}

/// The title of a prefix's hint (`g go`).
pub fn prefix_title(p: char) -> Option<String> {
    PREFIXES
        .iter()
        .find(|x| x.0 == p)
        .map(|x| format!("{p} {}:", x.1))
}

/// What feeding a stroke gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fed {
    /// A whole sequence: do this.
    Action(Action),
    /// A prefix: wait for the next stroke.
    Pending,
    /// Not a key (the pending prefix is dropped); says what was typed.
    Unbound(String),
    /// Esc dropped a pending prefix.
    Cancelled,
}

/// The keys typed so far of a sequence (at most a prefix).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyState {
    pending: Vec<Stroke>,
}

fn shown(s: &[Stroke]) -> String {
    s.iter()
        .map(|k| match k {
            Stroke::Char(c) => c.to_string(),
            Stroke::Ctrl(c) => format!("ctrl+{c}"),
            Stroke::Cmd(c) => format!("⌘{c}"),
            Stroke::Enter => "Enter".into(),
            Stroke::Esc => "Esc".into(),
            Stroke::Tab => "Tab".into(),
        })
        .collect()
}

impl KeyState {
    /// The prefix pressed, waiting for its second stroke.
    pub fn pending(&self) -> Option<char> {
        match self.pending.as_slice() {
            [Stroke::Char(c)] => Some(*c),
            _ => None,
        }
    }

    pub fn reset(&mut self) {
        self.pending.clear();
    }

    /// One stroke more.
    pub fn feed(&mut self, s: Stroke) -> Fed {
        if s == Stroke::Esc && !self.pending.is_empty() {
            self.pending.clear();
            return Fed::Cancelled;
        }
        self.pending.push(s);
        let mut longer = false;
        for (seq, a) in bindings() {
            let st = strokes(seq);
            if st == self.pending {
                self.pending.clear();
                return Fed::Action(a);
            }
            if st.len() > self.pending.len() && st.starts_with(&self.pending) {
                longer = true;
            }
        }
        if longer {
            return Fed::Pending;
        }
        let typed = shown(&self.pending);
        self.pending.clear();
        Fed::Unbound(typed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_all(k: &mut KeyState, seq: &str) -> Vec<Fed> {
        strokes(seq).into_iter().map(|s| k.feed(s)).collect()
    }

    #[test]
    fn every_binding_is_in_the_help_under_its_topic() {
        let h = help();
        for (seq, a) in bindings() {
            assert!(h.covers(seq), "{seq} ({a:?}) is not in the help");
        }
        // Every topic of the table is a topic of the help, in the same
        // order, after Type and Shared.
        let names: Vec<String> = h.topics(None).into_iter().map(|t| t.name).collect();
        let mut want = vec!["Type".to_string(), "Shared".to_string()];
        want.extend(TOPICS.iter().map(|t| t.name.to_string()));
        assert_eq!(names, want);
        // No sequence is bound twice, and none is a prefix of another
        // that would never be reached.
        let all = bindings();
        for (i, (a, _)) in all.iter().enumerate() {
            for (b, _) in &all[i + 1..] {
                assert_ne!(a, b, "{a} bound twice");
                let (sa, sb) = (strokes(a), strokes(b));
                assert!(
                    !sb.starts_with(&sa) && !sa.starts_with(&sb),
                    "{a} and {b}: one is a prefix of the other"
                );
            }
        }
    }

    #[test]
    fn sequences_run_their_actions() {
        let mut k = KeyState::default();
        for (seq, a) in bindings() {
            let fed = feed_all(&mut k, seq);
            assert_eq!(fed.last(), Some(&Fed::Action(a)), "{seq}");
            for f in &fed[..fed.len() - 1] {
                assert_eq!(f, &Fed::Pending, "{seq}");
            }
        }
        assert_eq!(k.feed(Stroke::Char('g')), Fed::Pending);
        assert_eq!(k.pending(), Some('g'));
        assert_eq!(k.feed(Stroke::Esc), Fed::Cancelled);
        assert_eq!(k.pending(), None);
        assert_eq!(k.feed(Stroke::Char('g')), Fed::Pending);
        assert_eq!(k.feed(Stroke::Char('q')), Fed::Unbound("gq".into()));
        assert_eq!(k.feed(Stroke::Char('j')), Fed::Action(Action::Down));
        // q quits and p profiles, each one key, and neither starts a
        // longer sequence (g then q is still not a key).
        assert_eq!(k.feed(Stroke::Char('q')), Fed::Action(Action::Quit));
        assert_eq!(k.feed(Stroke::Char('p')), Fed::Action(Action::ProfileCalls));
        for (seq, _) in bindings() {
            for c in ['q', 'p'] {
                let st = strokes(seq);
                assert!(
                    st.len() == 1 || st[0] != Stroke::Char(c),
                    "{seq} starts with {c}"
                );
            }
        }
    }

    /// `q` is placed with the window's keys, `p` with profiling, and the
    /// help says what each does.
    #[test]
    fn q_and_p_are_in_their_topics() {
        let topic_of = |a: Action| {
            TOPICS
                .iter()
                .find(|t| t.rows.iter().any(|r| r.binds.iter().any(|b| b.1 == a)))
                .map(|t| t.name)
        };
        assert_eq!(topic_of(Action::Quit), Some(TOPIC_WINDOW));
        assert_eq!(topic_of(Action::ProfileCalls), Some(TOPIC_PROFILE));
        // Wide enough that no row is cut.
        let text = help().render(320);
        println!("{text}");
        assert!(text.contains("quit earwig"), "{text}");
        assert!(text.contains("profile the next calls, or stop"), "{text}");
        assert!(text.contains(":restart inspect"), "{text}");
    }

    /// The hint rows, pinned at 80 and 120 columns: what the owner reads
    /// before a release. A change here is a change to the help's layout.
    #[test]
    fn hint_rows_at_80_and_120_columns() {
        let rows = |prefix: Option<char>, w: usize| -> Vec<String> {
            let first = hint_line(prefix, w, 0);
            (0..first.pages)
                .map(|p| hint_line(prefix, w, p).text)
                .collect()
        };
        #[cfg(target_os = "macos")]
        let (wide, second_page) = (
            "j/k move  Enter/o open  h/l pane  / filter  n/N match  g +go  y +copy  x +window  : command  ⌘, settings  ? keys",
            "y +copy  x +window  : command  ⌘, settings  ... 2/2  ? keys",
        );
        // Linux: the settings key is ctrl+, (the rest is the same).
        #[cfg(not(target_os = "macos"))]
        let (wide, second_page) = (
            "j/k move  Enter/o open  h/l pane  / filter  n/N match  g +go  y +copy  x +window  : command  ctrl+, settings  ? keys",
            "y +copy  x +window  : command  ctrl+, settings  ... 2/2  ? keys",
        );
        assert_eq!(rows(None, 120), [wide]);
        assert_eq!(
            rows(None, 80),
            [
                "j/k move  Enter/o open  h/l pane  / filter  n/N match  g +go  ... 1/2  ? keys",
                second_page,
            ]
        );
        for w in [80, 120] {
            assert_eq!(
                rows(Some('g'), w),
                ["g first row  o outbound  b back  t next view  T previous view  Esc cancel"]
            );
            assert_eq!(
                rows(Some('y'), w),
                ["y row (as curl)  u URL  r response body  Esc cancel"]
            );
            assert_eq!(rows(Some('x'), w), ["x title+tab bars  Esc cancel"]);
            assert_eq!(
                rows(Some('d'), w),
                ["d remove row  D remove all rows  Esc cancel"]
            );
        }
        // Every prefix the table has is named, and has a hint.
        for (seq, _) in bindings() {
            if let [Stroke::Char(p), _] = strokes(seq).as_slice() {
                assert!(prefix_title(*p).is_some(), "{p}");
                assert!(!hint_entries(Some(*p)).is_empty());
            }
        }
    }

    #[test]
    fn the_command_line_completes_the_helps_commands() {
        assert_eq!(
            commands(),
            [
                "close",
                "attach ",
                "run",
                "restart",
                "restart decrypt",
                "restart inspect",
                "proxy on",
                "proxy off",
                "export",
                "profile on",
                "profile off",
                "settings",
                "help",
            ]
        );
        assert_eq!(complete("se"), ("settings".into(), vec!["settings".into()]));
        assert_eq!(
            complete("re"),
            (
                "restart".into(),
                vec![
                    "restart".into(),
                    "restart decrypt".into(),
                    "restart inspect".into()
                ]
            )
        );
        assert_eq!(complete("p").0, "pro");
        assert_eq!(complete("prof").0, "profile o");
        assert_eq!(complete("prox").0, "proxy o");
        assert_eq!(complete("zz"), ("zz".into(), vec![]));
    }

    #[test]
    fn the_help_reads_by_task() {
        let text = help().render(100);
        assert!(text.starts_with("Type\n"), "{text}");
        for t in TOPICS {
            assert!(text.contains(&format!("\n  {}\n", t.name)), "{text}");
        }
    }
}
