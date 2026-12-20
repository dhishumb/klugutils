//! What the key help says about a binding in plain words: the **topic** it is listed under
//! (`tabs`, `panes`, `hints`, ...: the drill-down in `:keys`), the **short word** the
//! one-row key hint shows for it (`xt` is `t tab bar`, `xx` is `x title+tab bar`, never the
//! command line), and the **name** of a prefix key (`x` is `+window/view`).
//!
//! Every table here is keyed by what the binding runs, so a user's own binding of a known
//! command reads the same as the default, and a command nobody named falls back to its
//! description's first words ([`word`]) and the topic `other` ([`topic`]). The tests walk
//! every default binding of both platforms: each has a topic, a word from [`WORDS`] and,
//! for a prefix, a name from [`PREFIX_NAMES`].

use crate::command::CommandRegistry;
use crate::keys::KeySequence;

/// The topics in the order `:keys` lists them after Type and Shared. Normal mode's keys
/// go by what they do; the keys of a mode of its own (caret, the command line, a prompt)
/// are that mode's topic, unless they act on panes, tabs or the window from anywhere.
pub const TOPICS: &[&str] = &[
    "tabs",
    "panes",
    "navigation",
    "scroll",
    "hints",
    "open",
    "bookmarks",
    "search",
    "yank",
    "zoom",
    "window/view",
    "page",
    "downloads",
    "passwords",
    "sessions",
    "settings",
    "modes",
    "marks & macros",
    "help",
    "insert",
    "caret",
    "command line",
    "prompt",
    "passthrough",
    TOPIC_OTHER,
];

/// Where a command nobody placed goes (`klug_help::TOPIC_OTHER`).
pub const TOPIC_OTHER: &str = klug_help::TOPIC_OTHER;

/// Topics whose keys stay in their own topic in every mode: a pane chord in insert mode
/// is still a pane key, not an insert-mode one.
const EVERYWHERE: &[&str] = &[
    "tabs",
    "panes",
    "passwords",
    "window/view",
    "settings",
    "zoom",
    "sessions",
    "search",
    "help",
];

/// The topic of a mode with keys of its own; `None` for normal mode (its keys go by
/// what they do) and for a mode Ermine does not know.
pub fn mode_topic(mode: &str) -> Option<&'static str> {
    Some(match mode {
        "insert" => "insert",
        "hint" => "hints",
        "caret" => "caret",
        "command" => "command line",
        "prompt" | "yesno" => "prompt",
        "passthrough" => "passthrough",
        "register" | "set_mark" | "jump_mark" | "record_macro" | "run_macro" => "marks & macros",
        _ => return None,
    })
}

/// The command a binding runs, for the tables: the first command of a `;;` chain, and for
/// a `cmd-set-text` preset the command it types (`cmd-set-text -s :open -t` is `open`,
/// with the args `-t`; `/` and `?` are `search`, `:` alone is `:`).
fn head(command: &str) -> (String, Vec<String>) {
    let first = command.split(";;").next().unwrap_or("").trim();
    let words: Vec<&str> = first.split_whitespace().collect();
    match words.split_first() {
        Some((&"cmd-set-text", rest)) => {
            let rest: Vec<&str> = rest
                .iter()
                .copied()
                .skip_while(|w| w.starts_with('-'))
                .collect();
            match rest.split_first() {
                Some((w, args)) if w.starts_with('/') || w.starts_with('?') => (
                    "search".into(),
                    args.iter().map(|s| s.to_string()).collect(),
                ),
                Some((w, args)) => {
                    let name = w.trim_start_matches(':');
                    let name = if name.is_empty() { ":" } else { name };
                    (name.into(), args.iter().map(|s| s.to_string()).collect())
                }
                None => (":".into(), Vec::new()),
            }
        }
        Some((name, args)) => (
            name.to_string(),
            args.iter().map(|s| s.to_string()).collect(),
        ),
        None => (String::new(), Vec::new()),
    }
}

/// The topic of what `command` does, whatever the mode; `None` when no table names it.
pub fn family(command: &str) -> Option<&'static str> {
    let (name, args) = head(command);
    let positional = args.iter().any(|a| !a.starts_with('-'));
    let flag = |f: &str| args.iter().any(|a| a == f);
    Some(match name.as_str() {
        "open" if positional => "open",
        "open" if flag("-w") => "window/view",
        "open" => "tabs",
        "undo" => "tabs",
        n if n.starts_with("tab-") && n != "tab-merge" => "tabs",
        n if n.starts_with("pane-") || n == "tab-merge" => "panes",
        "back" | "forward" | "reload" | "stop" | "home" | "navigate" | "frame-focus"
        | "link-select" | "link-follow" | "selection-follow" | "focus-input" | "history"
        | "click-element" => "navigation",
        "scroll" | "scroll-page" | "scroll-to-perc" | "scroll-px" | "scroll-to-anchor" => "scroll",
        "hint" | "hint-follow" => "hints",
        n if n.starts_with("quickmark-") || n.starts_with("bookmark-") => "bookmarks",
        "search" | "search-next" | "search-prev" => "search",
        "yank" => "yank",
        "zoom" | "zoom-in" | "zoom-out" => "zoom",
        "config-cycle" | "config-toggle" => {
            // The window's look is a view key; a per-site content toggle a setting.
            let setting = args.iter().find(|a| !a.starts_with('-') && a.contains('.'));
            match setting {
                Some(s)
                    if ["tabs.", "panes.", "window.", "statusbar."]
                        .iter()
                        .any(|p| s.starts_with(p)) =>
                {
                    "window/view"
                }
                _ => "settings",
            }
        }
        "fullscreen" | "window-top-toggle" | "close" | "window-only" => "window/view",
        "print" | "view-source" | "devtools" | "devtools-focus" | "screenshot" => "page",
        n if n.starts_with("download") => "downloads",
        n if n.starts_with("password-") => "passwords",
        n if n.starts_with("session-") || n == "quit" || n == "restart" => "sessions",
        "set" | "bind" | "unbind" | "save" | "config-edit" | "config-source" | "config-clear" => {
            "settings"
        }
        n if n.starts_with("config-") => "settings",
        "mode-enter" => match args.first().map(String::as_str) {
            Some("set_mark" | "jump_mark") => "marks & macros",
            _ => "modes",
        },
        "mode-leave" | "clear-keychain" | "nop" | "cmd-repeat-last" | "cmd-repeat" | "later"
        | "cmd-later" => "modes",
        n if n.starts_with("macro-") => "marks & macros",
        "set-mark" | "jump-mark" => "marks & macros",
        "keys" | "help" => "help",
        "edit-text" | "insert-text" | "fake-key" | "edit-url" => "insert",
        n if n.starts_with("move-to-") || n.starts_with("selection-") => "caret",
        ":" => "command line",
        n if n.starts_with("command-") || n.starts_with("completion-") || n.starts_with("rl-") => {
            "command line"
        }
        n if n.starts_with("prompt-") => "prompt",
        _ => return None,
    })
}

/// The topic `:keys` lists a binding of `command` in `mode` under: its [`family`] in
/// normal mode; in a mode of its own ([`mode_topic`]) that mode's topic, unless the family
/// is one of the keys that work from anywhere (panes, tabs, the window); `other` when no
/// table names the command.
pub fn topic(mode: &str, command: &str) -> &'static str {
    let fam = family(command);
    match (mode_topic(mode), fam) {
        (Some(_), Some(f)) if EVERYWHERE.contains(&f) => f,
        (Some(m), _) => m,
        (None, Some(f)) => f,
        (None, None) => TOPIC_OTHER,
    }
}

/// Where a topic is listed: its place in [`TOPICS`] (an unknown one last).
pub fn topic_rank(topic: &str) -> usize {
    TOPICS
        .iter()
        .position(|t| *t == topic)
        .unwrap_or(TOPICS.len())
}

/// The short words the key hint shows, by the exact command line of a default binding.
/// One to three words; a word may say more than [`klug_help::short_word`] would, never
/// less, and it is never the command line.
pub const WORDS: &[(&str, &str)] = &[
    (
        "clear-keychain ;; search ;; fullscreen --leave ;; download-bar-toggle --hide",
        "clear",
    ),
    ("cmd-set-text -s :open", "open URL"),
    ("cmd-set-text :open {url:pretty}", "edit URL"),
    ("cmd-set-text -s :open -t", "open in tab"),
    ("cmd-set-text :open -t -r {url:pretty}", "edit URL in tab"),
    ("cmd-set-text -s :open -b", "open bg tab"),
    ("cmd-set-text :open -b -r {url:pretty}", "edit URL bg tab"),
    ("config-cycle tabs.show always never", "tab bar"),
    ("config-cycle panes.borders", "pane borders"),
    ("window-top-toggle", "title+tab bar"),
    ("download-bar-toggle", "downloads bar"),
    ("cmd-set-text -s :open -w", "open in window"),
    ("cmd-set-text :open -w {url:pretty}", "edit URL in window"),
    ("cmd-set-text /", "find"),
    ("cmd-set-text ?", "find back"),
    ("cmd-set-text :", "command line"),
    ("open -t", "new tab"),
    ("open -w", "new window"),
    ("open -p", "private tab"),
    ("tab-close", "close tab"),
    ("close", "close window"),
    ("tab-close -o", "close, other way"),
    ("tab-only", "only this tab"),
    ("cmd-set-text -sr :tab-focus", "tab number"),
    ("tab-move", "move tab"),
    ("tab-move -", "move tab left"),
    ("tab-move +", "move tab right"),
    ("tab-next", "next tab"),
    ("tab-prev", "prev tab"),
    ("tab-clone", "clone tab"),
    ("reload", "reload"),
    ("reload -f", "hard reload"),
    ("back", "back"),
    ("back -t", "back in tab"),
    ("back -w", "back in window"),
    ("forward", "forward"),
    ("forward -t", "forward in tab"),
    ("forward -w", "forward in window"),
    ("fullscreen", "fullscreen"),
    ("hint", "follow link"),
    ("hint all tab", "link in tab"),
    ("hint all window", "link in window"),
    ("hint all tab-bg", "link bg tab"),
    ("hint links pane", "link in pane"),
    ("hint all tab-fg", "link fg tab"),
    ("hint all hover", "hover"),
    ("hint images", "image"),
    ("hint images tab", "image in tab"),
    ("hint links fill :open {hint-url}", "edit link"),
    ("hint links fill :open -t -r {hint-url}", "edit link, tab"),
    ("hint links yank", "yank link"),
    ("hint links yank-primary", "yank link (sel)"),
    ("hint --rapid links tab-bg", "many bg tabs"),
    ("hint --rapid links window", "many windows"),
    ("hint links download", "download link"),
    ("hint inputs", "text field"),
    ("hint text caret", "caret at text"),
    ("hint inputs --first", "first field"),
    ("focus-input", "menu's field"),
    ("link-select next", "next link"),
    ("link-select prev", "prev link"),
    ("link-follow", "follow selected"),
    ("frame-focus next", "next frame"),
    ("frame-focus prev", "prev frame"),
    ("frame-focus main", "main frame"),
    ("scroll left", "scroll ←"),
    ("scroll down", "scroll ↓"),
    ("scroll up", "scroll ↑"),
    ("scroll right", "scroll →"),
    ("undo", "reopen tab"),
    ("undo -w", "reopen window"),
    ("scroll-to-perc 0", "top"),
    ("scroll-to-perc", "bottom"),
    ("search-next", "next match"),
    ("search-prev", "prev match"),
    ("mode-enter insert", "insert mode"),
    ("mode-enter caret", "caret mode"),
    (
        "mode-enter caret ;; selection-toggle --line",
        "select lines",
    ),
    ("mode-enter set_mark", "set mark"),
    ("mode-enter jump_mark", "jump to mark"),
    ("yank", "URL"),
    ("yank -s", "URL (sel)"),
    ("yank title", "title"),
    ("yank title -s", "title (sel)"),
    ("yank domain", "domain"),
    ("yank domain -s", "domain (sel)"),
    ("yank pretty-url", "pretty URL"),
    ("yank pretty-url -s", "pretty URL (sel)"),
    ("yank inline [{title}]({url:yank})", "markdown link"),
    ("yank inline [{title}]({url:yank}) -s", "markdown (sel)"),
    ("open -- {clipboard}", "clipboard"),
    ("open -- {primary}", "selection"),
    ("open -t -- {clipboard}", "clipboard in tab"),
    ("open -t -- {primary}", "selection in tab"),
    ("open -w -- {clipboard}", "clipboard in window"),
    ("open -w -- {primary}", "selection in window"),
    ("quickmark-save", "save quickmark"),
    ("cmd-set-text -s :quickmark-load", "quickmark"),
    ("cmd-set-text -s :quickmark-load -t", "quickmark in tab"),
    ("cmd-set-text -s :quickmark-load -w", "quickmark in window"),
    ("bookmark-add", "bookmark"),
    ("bookmark-add --ask-folder", "bookmark to folder"),
    ("cmd-set-text -s :bookmark-load", "bookmark"),
    ("cmd-set-text -s :bookmark-load -t", "bookmark in tab"),
    ("cmd-set-text -s :bookmark-load -w", "bookmark in window"),
    ("save", "save config"),
    ("cmd-set-text -s :set", "set option"),
    ("cmd-set-text -s :set -t", "set for now"),
    ("cmd-set-text -s :bind", "bind key"),
    ("zoom-out", "zoom out"),
    ("zoom-in", "zoom in"),
    ("zoom", "reset zoom"),
    ("navigate prev", "prev page"),
    ("navigate next", "next page"),
    ("navigate prev -t", "prev page, tab"),
    ("navigate next -t", "next page, tab"),
    ("navigate up", "URL up"),
    ("navigate up -t", "URL up, tab"),
    ("navigate increment", "increment URL"),
    ("navigate decrement", "decrement URL"),
    ("devtools", "devtools"),
    ("devtools left", "left"),
    ("devtools bottom", "bottom"),
    ("devtools top", "top"),
    ("devtools right", "right"),
    ("devtools window", "own window"),
    ("devtools-focus", "focus devtools"),
    ("download", "download page"),
    ("download-cancel", "cancel download"),
    ("download-clear", "clear downloads"),
    ("view-source", "view source"),
    ("cmd-set-text -s :tab-select", "pick tab"),
    ("cmd-set-text :tab-select name:", "tab by name"),
    ("tab-focus last", "last used tab"),
    ("nop", "nothing"),
    ("mode-enter passthrough", "passthrough"),
    ("quit", "quit"),
    ("keys", "keys"),
    ("pane-zoom", "zoom pane"),
    ("pane-fullscreen", "pane fullscreen"),
    ("pane-reset", "reset panes"),
    ("pane-focus left", "focus left"),
    ("pane-focus right", "focus right"),
    ("pane-focus down", "focus down"),
    ("pane-focus up", "focus up"),
    ("pane-focus master", "focus master"),
    ("pane-promote", "promote"),
    ("pane-ratio -", "master smaller"),
    ("pane-ratio +", "master bigger"),
    ("pane-masters +", "more masters"),
    ("pane-masters -", "fewer masters"),
    ("bookmark-jump", "bookmark picker"),
    ("password-fill", "fill login"),
    ("quit --save", "save and quit"),
    ("scroll-page 0 1", "page down"),
    ("scroll-page 0 -1", "page up"),
    ("scroll-page 0 0.5", "half page down"),
    ("scroll-page 0 -0.5", "half page up"),
    ("tab-focus 1", "tab 1"),
    ("tab-focus 2", "tab 2"),
    ("tab-focus 3", "tab 3"),
    ("tab-focus 4", "tab 4"),
    ("tab-focus 5", "tab 5"),
    ("tab-focus 6", "tab 6"),
    ("tab-focus 7", "tab 7"),
    ("tab-focus 8", "tab 8"),
    ("tab-focus -1", "last tab"),
    ("home", "home page"),
    ("stop", "stop"),
    ("print", "print"),
    ("set", "settings page"),
    ("bookmark-list --jump", "bookmarks, jump"),
    ("bookmark-list", "bookmarks page"),
    ("history", "history page"),
    ("selection-follow", "follow selection"),
    ("selection-follow -t", "selection in tab"),
    ("cmd-repeat-last", "repeat"),
    ("tab-pin", "pin tab"),
    ("tab-mute", "mute tab"),
    ("tab-give", "give tab"),
    ("macro-record", "record macro"),
    ("macro-run", "run macro"),
    ("edit-text", "edit in editor"),
    ("insert-text -- {primary}", "paste selection"),
    ("mode-leave", "leave mode"),
    ("fake-key <Escape>", "Esc to page"),
    ("hint-follow", "follow"),
    ("hint links", "links only"),
    ("command-history-prev", "history back"),
    ("command-history-next", "history forward"),
    ("completion-item-focus --history prev", "up"),
    ("completion-item-focus --history next", "down"),
    ("completion-item-focus prev", "prev item"),
    ("completion-item-focus next", "next item"),
    ("completion-item-focus next-category", "next group"),
    ("completion-item-focus prev-category", "prev group"),
    ("completion-item-focus next-page", "page down"),
    ("completion-item-focus prev-page", "page up"),
    ("completion-item-del", "delete item"),
    ("completion-item-yank", "copy item"),
    ("completion-item-yank --sel", "copy item (sel)"),
    ("command-accept", "run"),
    ("command-accept --rapid", "run, stay"),
    ("rl-backward-char", "char left"),
    ("rl-forward-char", "char right"),
    ("rl-backward-word", "word left"),
    ("rl-forward-word", "word right"),
    ("rl-beginning-of-line", "line start"),
    ("rl-end-of-line", "line end"),
    ("rl-unix-line-discard", "delete to start"),
    ("rl-kill-line", "delete to end"),
    ("rl-kill-word", "delete word"),
    ("rl-rubout \" \"", "delete word back"),
    ("rl-filename-rubout", "delete path part"),
    ("rl-backward-kill-word", "delete word back"),
    ("rl-yank", "paste deleted"),
    ("rl-delete-char", "delete char"),
    ("rl-backward-delete-char", "backspace"),
    ("prompt-accept", "accept"),
    ("prompt-open-download", "open download"),
    ("prompt-open-download --pdfjs", "open in pdf.js"),
    ("prompt-item-focus prev", "prev item"),
    ("prompt-item-focus next", "next item"),
    ("prompt-yank", "copy"),
    ("prompt-yank --sel", "copy (sel)"),
    ("prompt-fileselect-external", "file picker"),
    ("prompt-accept yes", "yes"),
    ("prompt-accept no", "no"),
    ("prompt-accept --save yes", "always yes"),
    ("prompt-accept --save no", "always no"),
    ("selection-toggle", "select"),
    ("selection-toggle --line", "select lines"),
    ("selection-drop", "drop selection"),
    ("mode-enter normal", "normal mode"),
    ("move-to-next-line", "line down"),
    ("move-to-prev-line", "line up"),
    ("move-to-next-char", "char right"),
    ("move-to-prev-char", "char left"),
    ("move-to-end-of-word", "word end"),
    ("move-to-next-word", "next word"),
    ("move-to-prev-word", "prev word"),
    ("selection-reverse", "other end"),
    ("move-to-start-of-next-block", "next block"),
    ("move-to-start-of-prev-block", "prev block"),
    ("move-to-end-of-next-block", "next block end"),
    ("move-to-end-of-prev-block", "prev block end"),
    ("move-to-start-of-line", "line start"),
    ("move-to-end-of-line", "line end"),
    ("move-to-start-of-document", "top"),
    ("move-to-end-of-document", "bottom"),
    ("yank selection -s", "yank (sel)"),
    ("yank selection", "yank"),
    ("selection-toggle --on ;; move-to-prev-char", "select left"),
    ("selection-toggle --on ;; move-to-next-line", "select down"),
    ("selection-toggle --on ;; move-to-prev-line", "select up"),
    ("selection-toggle --on ;; move-to-next-char", "select right"),
    ("pane-new", "new pane"),
    ("pane-close", "close pane"),
    ("pane-focus next", "next pane"),
    ("pane-break", "break out"),
    ("pane-move", "move pane"),
    ("tab-merge", "merge a tab"),
    ("pane-layout toggle", "toggle layout"),
    ("pane-rename", "rename pane"),
    ("tab-rename", "rename tab"),
    ("config-edit", "edit config"),
];

/// The per-site toggles (`tsh`, `tSu`, ...): `config-cycle -p [-t] -u PATTERN SETTING`,
/// named by the pattern; the prefix names the setting and whether it lasts.
fn site_toggle_word(command: &str) -> Option<&'static str> {
    let first = command.split(";;").next()?.trim();
    let words: Vec<&str> = first.split_whitespace().collect();
    if words.first() != Some(&"config-cycle") || !words.contains(&"-p") {
        return None;
    }
    let pattern = words
        .iter()
        .position(|w| *w == "-u")
        .and_then(|i| words.get(i + 1))?;
    Some(match *pattern {
        "*://{url:host}/*" => "this host",
        "*://*.{url:host}/*" => "host+subdomains",
        "{url}" => "this URL",
        _ => "this site",
    })
}

/// Whether [`word`] has a word for `command` from the tables (not the fallback).
pub fn has_word(command: &str) -> bool {
    let line = command.trim();
    WORDS.iter().any(|(c, _)| *c == line) || site_toggle_word(line).is_some()
}

/// The hint's short word for `command`: [`WORDS`], the per-site toggles' pattern, else the
/// first words of the command's description (`klug_help::short_word` of its first
/// clause), else the command's name. Never the command line.
pub fn word(registry: &CommandRegistry, command: &str) -> String {
    let line = command.trim();
    if let Some((_, w)) = WORDS.iter().find(|(c, _)| *c == line) {
        return (*w).to_string();
    }
    if let Some(w) = site_toggle_word(line) {
        return w.to_string();
    }
    let first = line.split(";;").next().unwrap_or("").trim();
    let name = match first.split_whitespace().next() {
        Some("cmd-set-text") => head(first).0,
        Some(n) => n.to_string(),
        None => return String::new(),
    };
    let from_desc = registry
        .get(&name)
        .map(|spec| klug_help::short_word(&crate::help::clause(&spec.desc)))
        .unwrap_or_default();
    if from_desc.is_empty() {
        name.replace('-', " ")
    } else {
        from_desc
    }
}

/// Names of prefix keys (`(mode, keys as bound, name)`): the hint shows `x +window/view`
/// and titles that level `x window/view:`. Ermine's pane and tab groups are named with
/// each of their modifiers (⌘/Alt on macOS, Super/Ctrl+Alt on Linux).
pub const PREFIX_NAMES: &[(&str, &str, &str)] = &[
    ("normal", "g", "go"),
    ("normal", "x", "window/view"),
    ("normal", "w", "window"),
    ("normal", "wI", "devtools"),
    ("normal", ";", "hint"),
    ("normal", "y", "yank"),
    ("normal", "p", "paste"),
    ("normal", "P", "paste in tab"),
    ("normal", "s", "save/set"),
    ("normal", "S", "pages"),
    ("normal", "t", "tab/toggle"),
    ("normal", "ts", "js for now"),
    ("normal", "tS", "js"),
    ("normal", "ti", "images for now"),
    ("normal", "tI", "images"),
    ("normal", "tc", "cookies for now"),
    ("normal", "tC", "cookies"),
    ("normal", "c", "close/clear"),
    ("normal", "a", "abort"),
    ("normal", "Z", "quit"),
    ("normal", "[", "prev"),
    ("normal", "]", "next"),
    ("normal", "{", "prev in tab"),
    ("normal", "}", "next in tab"),
    ("normal", "<Space>", "panes"),
    ("*", "<Meta-p>", "panes"),
    ("*", "<Alt-p>", "panes"),
    ("*", "<Ctrl-Alt-p>", "panes"),
    ("*", "<Meta-t>", "tabs"),
    ("*", "<Alt-t>", "tabs"),
    ("*", "<Ctrl-Alt-t>", "tabs"),
    ("caret", "g", "go"),
];

/// The table's name for the prefix `prefix` in `mode` (`*` rows hold in every mode).
pub fn prefix_table_name(mode: &str, prefix: &KeySequence) -> Option<&'static str> {
    PREFIX_NAMES
        .iter()
        .find(|(m, k, _)| {
            (*m == mode || *m == "*") && KeySequence::parse(k).ok().as_ref() == Some(prefix)
        })
        .map(|(_, _, n)| *n)
}

/// A prefix's name: the table's, else the topic most of the commands under it share
/// (`commands`, in binding order; the first topic wins a tie), else `more`.
pub fn prefix_name<'a>(
    mode: &str,
    prefix: &KeySequence,
    commands: impl IntoIterator<Item = &'a str>,
) -> String {
    if let Some(n) = prefix_table_name(mode, prefix) {
        return n.to_string();
    }
    dominant_topic(mode, commands).unwrap_or("more").to_string()
}

/// The topic most of `commands` (bound in `mode`) share; the first wins a tie.
pub fn dominant_topic<'a>(
    mode: &str,
    commands: impl IntoIterator<Item = &'a str>,
) -> Option<&'static str> {
    let mut counts: Vec<(&'static str, usize)> = Vec::new();
    for c in commands {
        let t = topic(mode, c);
        match counts.iter_mut().find(|(x, _)| *x == t) {
            Some((_, n)) => *n += 1,
            None => counts.push((t, 1)),
        }
    }
    let best = counts.iter().map(|(_, n)| *n).max()?;
    counts.iter().find(|(_, n)| *n == best).map(|(t, _)| *t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::builtin_commands;
    use crate::defaults::default_bindings;

    /// Every default binding, on macOS and on Linux, has a topic from the table (none is
    /// `other`), and a word from [`WORDS`] or the site toggles' rule.
    #[test]
    fn every_bound_command_has_a_topic_and_a_word() {
        for mac in [true, false] {
            for (mode, keys, command) in default_bindings(mac) {
                assert!(
                    family(command).is_some(),
                    "mac={mac} {mode} {keys}: {command} has no topic"
                );
                assert_ne!(topic(mode, command), TOPIC_OTHER, "{mode} {keys} {command}");
                assert!(
                    TOPICS.contains(&topic(mode, command)),
                    "{mode} {keys} {command}"
                );
                assert!(
                    has_word(command),
                    "mac={mac} {mode} {keys}: {command} has no word"
                );
            }
        }
    }

    /// The hint never shows a command line: no word is, or holds, the command line of a
    /// binding that has arguments, and every word is short.
    #[test]
    fn words_are_plain() {
        let reg = builtin_commands();
        for mac in [true, false] {
            for (_, keys, command) in default_bindings(mac) {
                let w = word(&reg, command);
                assert!(!w.is_empty(), "{keys}");
                assert!(w.split_whitespace().count() <= 4, "{keys}: {w}");
                let line = command.trim();
                if line.contains(' ') {
                    assert!(!w.contains(line), "{keys}: {w}");
                }
                if line.contains(' ') {
                    assert_ne!(w, line, "{keys}");
                }
                assert!(!w.contains(" -"), "{keys}: a flag in {w:?}");
            }
        }
        // The `x` keys say what they hide.
        assert_eq!(word(&reg, "config-cycle tabs.show always never"), "tab bar");
        assert_eq!(word(&reg, "config-cycle panes.borders"), "pane borders");
        assert_eq!(word(&reg, "window-top-toggle"), "title+tab bar");
        // A command nobody worded: its description's first words, else its name.
        assert_eq!(word(&reg, "spawn mpv {url}"), "spawn external");
        assert_eq!(word(&reg, "no-such-command --flag"), "no such command");
        assert_eq!(word(&reg, "cmd-set-text -s :history-clear"), "clear all");
    }

    #[test]
    fn topics_by_mode_and_family() {
        assert_eq!(topic("normal", "pane-focus left"), "panes");
        assert_eq!(topic("insert", "pane-focus left"), "panes");
        assert_eq!(topic("insert", "edit-text"), "insert");
        assert_eq!(topic("caret", "yank selection"), "caret");
        assert_eq!(topic("caret", "scroll down"), "caret");
        assert_eq!(topic("caret", "mode-leave"), "caret");
        assert_eq!(topic("prompt", "rl-kill-line"), "prompt");
        assert_eq!(topic("command", "rl-kill-line"), "command line");
        assert_eq!(topic("yesno", "prompt-accept yes"), "prompt");
        assert_eq!(topic("hint", "hint links"), "hints");
        assert_eq!(topic("register", "mode-leave"), "marks & macros");
        assert_eq!(topic("normal", "open -t"), "tabs");
        assert_eq!(topic("normal", "open -w"), "window/view");
        assert_eq!(topic("normal", "open -t -- {clipboard}"), "open");
        assert_eq!(
            topic("normal", "config-cycle tabs.show always never"),
            "window/view"
        );
        assert_eq!(
            topic(
                "normal",
                "config-cycle -p -u {url} content.images ;; reload"
            ),
            "settings"
        );
        assert_eq!(topic("normal", "spawn mpv {url}"), TOPIC_OTHER);
        assert_eq!(
            topic("normal", "cmd-set-text -s :quickmark-load -t"),
            "bookmarks"
        );
    }

    /// Every prefix of the default keymap, in every mode and on both platforms, has a name
    /// from the table.
    #[test]
    fn every_default_prefix_is_named() {
        for mac in [true, false] {
            for (mode, keys, _) in default_bindings(mac) {
                let seq = KeySequence::parse(&keys).unwrap();
                for n in 1..seq.len() {
                    let prefix = seq.slice(0..n);
                    assert!(
                        prefix_table_name(mode, &prefix).is_some(),
                        "mac={mac} {mode} {prefix} (of {keys}) has no name"
                    );
                }
            }
        }
        let x = KeySequence::parse("x").unwrap();
        assert_eq!(prefix_name("normal", &x, []), "window/view");
        // A user's own prefix: named by what is under it.
        let comma = KeySequence::parse(",").unwrap();
        assert_eq!(
            prefix_name("normal", &comma, ["tab-pin", "tab-mute", "zoom"]),
            "tabs"
        );
        assert_eq!(prefix_name("normal", &comma, ["spawn a"]), TOPIC_OTHER);
    }
}
