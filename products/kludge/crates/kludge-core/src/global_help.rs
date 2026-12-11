//! The shell's key tables (docs/plans/help-one-source.md): the global
//! keys, a pending chord, the overlays (the workspace search modal's
//! common keys, the command palette, the `?` modal, the session switcher,
//! the profile picker, the system popup), the chat and the inline
//! terminal. One [`HelpTable`] each, and nothing else holds these keys:
//! the `?` modal's global categories, `docs/guides/keys.md`'s `## Global`
//! and each overlay's Here section ([`App::here_help`]) are derived from
//! them. The chat's `!` commands are [`crate::chat::CHAT_COMMANDS`].
//!
//! [`App::here_help`]: crate::app::App

use kludge_tab_api::{HelpSection, HelpTable, SearchMode};

/// The keys that work in every tab.
pub(crate) const GLOBAL: HelpTable = HelpTable {
    title: "Global",
    here: "Here: global",
    keys: &[
        (
            "? / F1",
            "help",
            "Toggle this help (F1 works from inside an editor buffer too)",
        ),
        (
            "<leader> ?",
            "help",
            "Toggle this help (the chord the editor also answers)",
        ),
        ("~", "system popup", "Toggle system / process popup"),
        (
            "q",
            "quit",
            "Quit: asks first - y / q ends this session (quits with --standalone), Esc or any other key stays; [ui] confirm_quit = false skips it",
        ),
        (
            "i / <leader> i",
            "focus chat",
            "Focus chat input (the chord works in every tab, a buffer included)",
        ),
        (
            "Space",
            "leader",
            "The leader, in every tab - no tab binds a bare Space; toggles are t / m / Enter",
        ),
        (
            "Esc",
            "back to the tab",
            "Leave the chat input (the chat stays shown), or hide a focused terminal (its shell keeps running) - the keys go back to the tab",
        ),
        (
            "<leader> c",
            "cycle chat",
            "Cycle chat: collapsed -> normal -> maximized, focusing its input when shown (Esc gives the keys back); also `\\` where the tab is not typing",
        ),
        (
            "<leader> s",
            "terminal",
            "Show the inline terminal (started on first use) and give it the keys; Esc hides it again, its shell kept (also `` ` `` where the tab is not typing)",
        ),
        ("!", "suspend", "Suspend to $SHELL (exit shell to return)"),
        ("Tab / S-Tab", "cycle tabs", "Cycle tabs"),
        (
            "1..9 / <leader> 1..9",
            "tab N",
            "Jump to tab N (leave an input-capturing tab with Esc first)",
        ),
        (
            "<leader> <leader> e / g / h / c / n / s / f",
            "tab by letter",
            "Bring a tab forward by letter: editor / git / http / cloud / notes / settings / files (built on first visit; the second leader shows the letters)",
        ),
        (
            "<leader> <leader> q",
            "quit",
            "Quit, from every tab (an editor buffer too): the q confirm, naming unsaved buffers; in an edit session (kludge <file>) it is :qa - refused while a buffer is dirty",
        ),
        (
            "<leader> <leader> <leader>",
            "sessions",
            "Session switcher: the server's sessions; Enter moves this terminal to one (also F4 > Switch session..., keymap session.switch)",
        ),
        (
            "F4",
            "palette",
            "Open the cross-app command palette (from every tab, an input-capturing one included)",
        ),
        (
            "<leader> f / F3",
            "search files",
            "Workspace search - Files mode (F3 from every tab, an input-capturing one included)",
        ),
        (
            "<leader> /",
            "search text",
            "Workspace search - Text (grep) mode",
        ),
        (
            "<leader> p",
            "profile",
            "Profile picker: @ marks this session's app profile; Enter sets it (also F4 > Set app profile...)",
        ),
    ],
};

/// A chord prefix pending (the leader pressed, the next key decides).
pub(crate) const PENDING: HelpTable = HelpTable {
    title: "A chord pending (which-key sheet)",
    here: "Here: a chord pending",
    keys: &[
        (
            "a chord key",
            "run it",
            "Run the chord; pause after the prefix and the which-key sheet lists the keys from here ([editor] which_key_delay_ms, 300 ms; 0 opens it at once)",
        ),
        (
            "Esc",
            "cancel",
            "Cancel the pending chord; nothing reaches the tab",
        ),
        (
            "Backspace",
            "back",
            "Back one level of the chord (from the tab group to the leader's level); at the first level it cancels",
        ),
        (
            "Right / Left",
            "more",
            "The sheet is one line: when a level has more keys than fit it says ... 1/3 and Right / Left show the next / previous page (only while the sheet is up and has pages; otherwise the keys go on as before)",
        ),
        (
            "other key",
            "to the tab",
            "Not a chord: the leader is replayed to the tab and the key goes to the tab too, never to a shell key",
        ),
        (
            "F4 > keys",
            "pin the sheet",
            "Pin the which-key sheet for the current level (keymap which_key.pin); again closes it",
        ),
    ],
};

/// The workspace search modal's keys every mode shares that its mode
/// tables don't hold (each mode's own keys: [`crate::search::help_table`]).
pub(crate) const SEARCH: HelpTable = HelpTable {
    title: "Workspace search",
    here: "Here: workspace search",
    keys: &[
        (
            "<leader> f / F3",
            "open: Files",
            "Open the modal in Files mode (F3 from every tab, an input-capturing one included)",
        ),
        (
            "<leader> /",
            "open: Text",
            "Open the modal in Text (grep) mode",
        ),
        (
            "S-Tab",
            "previous mode",
            "The previous mode (Tab is the next), keeping the query",
        ),
        (
            "? (in the modal)",
            "query text",
            "Typed into the query: F1 is the help in the modal",
        ),
    ],
};

/// The command palette (F4).
pub(crate) const PALETTE: HelpTable = HelpTable {
    title: "Command palette (F4)",
    here: "Here: command palette",
    keys: &[
        (
            "type",
            "filter",
            "Filter the entries - app actions, Tab N, every chat !command; every printable key is filter text, j and k included",
        ),
        ("Up / Down", "move", "Move the selection"),
        ("PgUp / PgDn", "move by ten", "Move the selection ten rows"),
        ("Home / End", "first / last", "The first / last entry"),
        ("Backspace", "edit", "Delete the filter's last character"),
        (
            "Enter",
            "run",
            "Run the selected entry; a !command is put in the chat input for you to finish and send",
        ),
        ("Esc", "close", "Close the palette"),
        (
            "(End this session) Enter / y",
            "end it",
            "Confirm End this session: it closes for good, not just detached",
        ),
        (
            "(End this session) Esc / n",
            "keep it",
            "Keep the session; other keys wait for an answer",
        ),
    ],
};

/// The `?` modal itself.
pub(crate) const HELP_MODAL: HelpTable = HelpTable {
    title: "Key help (?)",
    here: "Here: key help",
    keys: &[
        ("j / k | Up / Down", "move", "Move through the keys"),
        (
            "h / l | Left / Right | Tab / S-Tab",
            "category",
            "Previous / next category (drops a kept search)",
        ),
        ("g / G | Home / End", "first / last", "The first / last key"),
        ("PgUp / PgDn", "move by ten", "Move ten rows"),
        (
            "/",
            "search",
            "Fuzzy-search every binding, Here included, matched characters highlighted; with the embedder loaded, ~related rows follow",
        ),
        (
            "(search) Enter",
            "keep hits",
            "Keep the hits and browse them with j / k",
        ),
        (
            "(search) Esc",
            "clear",
            "Clear the search and go back to browsing",
        ),
        (
            "(search) Up / Down | PgUp / PgDn",
            "move",
            "Move through the hits while typing (j and k are search text)",
        ),
        (
            "(search) Backspace",
            "edit",
            "Delete the query's last character",
        ),
        ("Esc", "close", "Clear a kept search, else close"),
        ("q / ?", "close", "Close"),
    ],
};

/// The session switcher (`<leader> <leader> <leader>`).
pub(crate) const SWITCHER: HelpTable = HelpTable {
    title: "Session switcher",
    here: "Here: session switcher",
    keys: &[
        (
            "Enter",
            "switch",
            "Move this terminal to the selected detached session; the one you leave keeps running detached (this session: closes; an attached one: refused)",
        ),
        ("Esc / q", "close", "Close"),
        (
            "j / k | Up / Down",
            "select",
            "Select a session (id, tab in front, cwd, attached / detached, age); wraps around",
        ),
        (
            "n",
            "new",
            "Start a new session in this session's directory and move to it",
        ),
        (
            "d",
            "end",
            "End the selected detached session for good: asks y, any other key keeps it",
        ),
        (
            "g / G | Home / End",
            "first / last",
            "The first / last session",
        ),
        ("R", "refresh", "Re-read the list"),
        (
            "? / F1",
            "keys",
            "This list, over the switcher; Esc gives the switcher back",
        ),
    ],
};

/// The keys of an overlay that answers `?` with the help (the session
/// switcher, the profile picker) as its one footer line at most `width`
/// wide: the table's rows but the `?` one, which is the tail.
pub(crate) fn overlay_footer(table: &HelpTable, width: usize) -> String {
    kludge_tab_api::table_line(
        table.keys.iter().filter(|(k, _, _)| !k.starts_with('?')),
        width,
        &kludge_tab_api::help_tail(true),
    )
    .text
}

/// A width for an overlay box that fits its footer whole when that is
/// at most `cap` columns, else `cap` (the footer then pages).
pub(crate) fn overlay_footer_room(table: &HelpTable, cap: usize) -> usize {
    overlay_footer(table, usize::MAX).chars().count().min(cap)
}

/// The profile picker (`<leader> p`).
pub(crate) const PROFILE_PICKER: HelpTable = HelpTable {
    title: "Profile picker (<leader> p)",
    here: "Here: profile picker",
    keys: &[
        (
            "Enter",
            "use it",
            "Use the selected profile (the app profile, or the HTTP tab's pin from F4 > Set HTTP profile...)",
        ),
        ("Esc / q", "cancel", "Close without picking"),
        (
            "j / k | Up / Down",
            "select",
            "Select a profile (@ marks this session's app profile)",
        ),
        (
            "g / G | Home / End",
            "first / last",
            "The first / last profile",
        ),
        (
            "? / F1",
            "keys",
            "This list, over the picker; Esc gives the picker back",
        ),
    ],
};

/// The system / process popup (`~`).
pub(crate) const PROCESS: HelpTable = HelpTable {
    title: "System popup (~)",
    here: "Here: system popup",
    keys: &[
        ("j / k | Up / Down", "select", "Select a process"),
        (
            "/",
            "filter",
            "Filter the processes by name, pid or command: type, Backspace edits, Enter or Esc stops typing (the filter stays)",
        ),
        (
            "K",
            "kill",
            "Send SIGTERM to the selected process: asks y, any other key cancels",
        ),
        (
            "g",
            "sparkline",
            "Switch the sparkline between CPU and memory",
        ),
        ("~ / Esc", "close", "Close the popup"),
    ],
};

/// The chat input, focused (`i`, `<leader> i`, `<leader> c`, `\`).
pub(crate) const CHAT_INPUT: HelpTable = HelpTable {
    title: "Chat (when focused)",
    here: "Here: chat input",
    keys: &[
        (
            "Enter",
            "send",
            "Send the line: a !command runs (see Chat commands), anything else goes to the agent the router picks",
        ),
        (
            "Esc",
            "leave",
            "Leave the chat input; the chat stays shown and keeps what you typed",
        ),
        ("Up / Down", "scroll", "Scroll the transcript a line"),
        ("PgUp / PgDn", "page", "Scroll the transcript a page"),
        (
            "Home",
            "top",
            "The top of the transcript (stops following new lines)",
        ),
        ("End", "follow", "Follow the newest lines again"),
        ("Backspace", "edit", "Delete the input's last character"),
        (
            "@ (empty input)",
            "@ picker",
            "Open the @ picker: the next key acts (p, x, @, ?)",
        ),
        (
            "paste",
            "paste",
            "Pasted text goes into the input, newlines kept",
        ),
    ],
};

/// The chat's `@` picker (`@` on an empty input).
pub(crate) const CHAT_PICKER: HelpTable = HelpTable {
    title: "Chat - @ picker",
    here: "Here: @ picker",
    keys: &[
        (
            "p",
            "process snapshot",
            "Attach a system / process snapshot to your next turn",
        ),
        ("x", "clear", "Clear the queued attachments (as !detach)"),
        (
            "@",
            "sticky",
            "Toggle sticky attachments: they stay queued across turns until cleared",
        ),
        (
            "?",
            "picker keys",
            "Show the picker's keys in the transcript",
        ),
    ],
};

/// What the chat asks while a plan, a coder run or a `!design` waits on
/// an answer (the input empty).
pub(crate) const CHAT_CONFIRMS: HelpTable = HelpTable {
    title: "Chat - answering a confirm",
    here: "Here: chat confirm",
    keys: &[
        (
            "(!apply) y / Enter",
            "run step",
            "Run this step of the plan",
        ),
        ("(!apply) n", "skip step", "Skip this step"),
        (
            "(!apply) a",
            "run the rest",
            "Run this step and every remaining one without asking (as !apply --yolo)",
        ),
        (
            "(!apply) q",
            "abort",
            "Stop the apply: no further step runs (other keys are ignored until it ends)",
        ),
        (
            "(!agent plan) y / Enter",
            "run the plan",
            "Run the coder's plan, step by step",
        ),
        ("(!agent plan) n / q", "abort", "Abort the coder run"),
        (
            "(!design) y",
            "send / save",
            "Send the question with the context whose counts are shown; after the answer, y again saves it as a decision note; any other key cancels",
        ),
    ],
};

/// The inline terminal, focused (`<leader> s`, `` ` ``).
pub(crate) const TERMINAL: HelpTable = HelpTable {
    title: "Terminal (when focused)",
    here: "Here: terminal",
    keys: &[
        (
            "Esc",
            "hide",
            "Hide the terminal and give the keys back; its shell keeps running, and <leader> s or ` shows it again as it was",
        ),
        (
            "any other key",
            "to the shell",
            "Goes to the shell - ` and Space included, and the shell's own Ctrl keys",
        ),
        (
            "paste",
            "to the shell",
            "Pasted text goes to the shell (bracketed when the program in it asked)",
        ),
    ],
};

/// The shell's tables after [`GLOBAL`], in the order `?` lists them and
/// `keys.md` writes them (the leader chords between [`GLOBAL`] and
/// these; the search modes after [`SEARCH`]).
pub(crate) const OVERLAYS: &[&HelpTable] = &[
    &PALETTE,
    &HELP_MODAL,
    &SWITCHER,
    &PROFILE_PICKER,
    &PROCESS,
    &CHAT_INPUT,
    &CHAT_PICKER,
    &CHAT_CONFIRMS,
    &crate::chat::CHAT_COMMANDS,
    &TERMINAL,
];

/// The search modal's mode tables, in `Tab` order.
const SEARCH_MODES: [SearchMode; 5] = [
    SearchMode::Files,
    SearchMode::Text,
    SearchMode::Vector,
    SearchMode::Rag,
    SearchMode::Ask,
];

/// Every global table in reference order: [`GLOBAL`], [`PENDING`],
/// [`SEARCH`], each search mode's, then [`OVERLAYS`].
pub(crate) fn tables() -> Vec<&'static HelpTable> {
    let mut out: Vec<&'static HelpTable> = vec![&GLOBAL, &PENDING, &SEARCH];
    out.extend(SEARCH_MODES.iter().map(|m| crate::search::help_table(*m)));
    out.extend(OVERLAYS.iter().copied());
    out
}

/// The `?` modal's global categories and the reference's global
/// sections: one per [`tables`] entry.
pub(crate) fn sections() -> Vec<HelpSection> {
    tables().iter().map(|t| t.section()).collect()
}

/// The title of the `?` modal's **Type** category ([`type_section`]).
pub(crate) const TYPE_TITLE: &str = "Type";

/// What you can type into, in the order the Type category lists it:
/// the command palette, the chat input and its `!` commands, the
/// workspace search, and `/` in the `?` modal itself. Each is a row of
/// the table that already holds that key - nothing here is worded twice.
pub(crate) const TYPE_ROWS: &[(&HelpTable, &str)] = &[
    (&GLOBAL, "F4"),
    (&GLOBAL, "i / <leader> i"),
    (&crate::chat::CHAT_COMMANDS, "!help"),
    (&SEARCH, "<leader> f / F3"),
    (&SEARCH, "<leader> /"),
    (&HELP_MODAL, "/"),
];

/// The `?` modal's **Type** category, right after Here: [`TYPE_ROWS`]
/// looked up in their tables, the full description, prefixed with the
/// table's title where that is not [`GLOBAL`] (`Chat commands (!): List
/// the chat commands ...`). Built once: the rows are `'static` like
/// every other help row. Not a section of `keys.md` - it repeats rows
/// that are there already.
pub(crate) fn type_section() -> HelpSection {
    static ROWS: std::sync::OnceLock<Vec<(&'static str, &'static str)>> =
        std::sync::OnceLock::new();
    let rows = ROWS.get_or_init(|| {
        TYPE_ROWS
            .iter()
            .filter_map(|(table, key)| {
                let (k, _, full) = table.keys.iter().find(|(k, ..)| k == key)?;
                // By title: a `const`'s address is not one address.
                if table.title == GLOBAL.title {
                    return Some((*k, *full));
                }
                let desc: &'static str =
                    Box::leak(format!("{}: {full}", table.title).into_boxed_str());
                Some((*k, desc))
            })
            .collect()
    });
    HelpSection {
        title: TYPE_TITLE,
        bindings: rows.clone(),
    }
}
