//! The generated references under `docs/reference/`: every command, every setting and every
//! default key binding, rendered as Markdown from the tables the browser itself runs on
//! (`commands::builtin_commands`, `settings::SETTINGS`, `defaults`). Pure: the test at the
//! bottom compares the strings with the checked-in files and rewrites them when
//! `ERMINE_BLESS_DOCS=1` is set.

use crate::command::{ArgKind, ArgSpec, CommandRegistry, CommandSpec, VARIABLES};
use crate::config::{UNSUPPORTED_VALUES, Value, to_toml};
use crate::defaults::{DEFAULT_BINDINGS, LINUX_WM_CHORDS, PANE_CHORDS, TEXT_FIELD_CHORDS};
use crate::markdown::slug;
use crate::settings::{SETTINGS, SettingSpec, default_value};
use std::collections::BTreeSet;
use std::fmt::Write as _;

/// The user docs shown at `ermine://help/<topic>`, cheat sheet first: `(topic, file under
/// docs/, title)`. A topic is never a command or setting name, since `:help NAME` looks
/// those up under the same URL (`help_topics_are_free` checks).
pub const HELP_PAGES: &[(&str, &str, &str)] = &[
    ("cheatsheet", "CHEATSHEET.md", "Cheat sheet"),
    ("guide", "GUIDE.md", "User guide"),
    ("config", "CONFIG.md", "Configuration"),
    ("qutebrowser", "QUTEBROWSER.md", "Coming from qutebrowser"),
    ("troubleshooting", "TROUBLESHOOTING.md", "Troubleshooting"),
    ("sso", "SSO.md", "Corporate sign-in"),
];

/// Where a link in a bundled doc points inside the browser: `target` as written in
/// `docs/*.md` (relative to `docs/`). Links between bundled docs go to their help pages,
/// the generated references to the pages that list the same thing, other repository
/// files to GitHub; absolute URLs and fragments stay.
pub fn help_link(target: &str) -> String {
    if target.starts_with('#') || target.contains("://") || target.starts_with("mailto:") {
        return target.to_string();
    }
    let (path, frag) = match target.split_once('#') {
        Some((p, f)) => (p, format!("#{f}")),
        None => (target, String::new()),
    };
    if let Some((topic, _, _)) = HELP_PAGES.iter().find(|(_, file, _)| *file == path) {
        return format!("ermine://help/{topic}{frag}");
    }
    match path {
        "reference/COMMANDS.md" => return "ermine://help#commands".into(),
        "reference/SETTINGS.md" => return "ermine://settings".into(),
        "reference/KEYS.md" => return "ermine://bindings".into(),
        _ => {}
    }
    // Resolve `..` against docs/ for the GitHub URL.
    let mut parts: Vec<&str> = vec!["docs"];
    for seg in path.split('/') {
        match seg {
            "." | "" => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    format!(
        "https://github.com/dhishumb/ermine/blob/main/{}{frag}",
        parts.join("/")
    )
}

/// The command that regenerates the files, quoted at the top of each.
pub const REGENERATE: &str = "ERMINE_BLESS_DOCS=1 cargo test -p ermine-core docs";

/// The source of `builtin_commands`, read for its `// Ermine-only:` markers.
const COMMANDS_SRC: &str = include_str!("commands.rs");

/// Which commands and arguments are Ermine's own rather than qutebrowser's.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ErmineOnly {
    pub commands: BTreeSet<String>,
    /// `(command, argument)` for Ermine's arguments of qutebrowser commands.
    pub args: BTreeSet<(String, String)>,
}

/// Ermine's own commands and arguments, from the markers in `commands.rs`: anything
/// declared between a `// Ermine-only: ...` line and the next `// Ermine-only end.` line
/// (the rule `tools/check-interfaces.py` applies too).
pub fn ermine_only(src: &str) -> ErmineOnly {
    #[derive(Clone, Copy, PartialEq)]
    enum Want {
        Command,
        Arg,
    }
    let mut out = ErmineOnly::default();
    let mut region = false;
    let mut want: Option<Want> = None;
    let mut current: Option<(String, bool)> = None;
    for line in src.lines() {
        let t = line.trim_start();
        if t.starts_with("mod tests") || t.starts_with("#[cfg(test)]") {
            break;
        }
        if t.starts_with("// Ermine-only end") {
            region = false;
            continue;
        }
        if t.starts_with("// Ermine-only:") {
            region = true;
            continue;
        }
        if t.starts_with("//") {
            continue;
        }
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let rest = &line[i..];
            if rest.starts_with("//") {
                break;
            }
            if b[i] == b'"' {
                let mut j = i + 1;
                while j < b.len() && b[j] != b'"' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                let lit = &line[i + 1..j.min(b.len())];
                match want.take() {
                    Some(Want::Command) => {
                        if region {
                            out.commands.insert(lit.to_string());
                        }
                        current = Some((lit.to_string(), region));
                    }
                    Some(Want::Arg) => {
                        if let Some((cmd, false)) = &current
                            && region
                        {
                            out.args.insert((cmd.clone(), lit.to_string()));
                        }
                    }
                    None => {}
                }
                i = j + 1;
                continue;
            }
            if let Some(after) = rest.strip_prefix("CommandSpec::new(") {
                want = Some(Want::Command);
                i = line.len() - after.len();
                continue;
            }
            if let Some(after) = rest.strip_prefix("ArgSpec::")
                && let Some(p) = after.find('(')
                && after[..p]
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '_')
            {
                want = Some(Want::Arg);
                i = line.len() - after.len() + p + 1;
                continue;
            }
            i += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

/// Markdown-safe text: `<`/`>` outside code spans become entities (descriptions name keys
/// like `<Escape>`, which Markdown would take for HTML), and in tables `|` is escaped.
fn text(s: &str, table: bool) -> String {
    let balanced = s.matches('`').count().is_multiple_of(2);
    let mut code = false;
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '`' if balanced => {
                code = !code;
                out.push(c);
            }
            '<' if !code => out.push_str("&lt;"),
            '>' if !code => out.push_str("&gt;"),
            '|' if table => out.push_str("\\|"),
            '\n' => out.push(' '),
            _ => out.push(c),
        }
    }
    out
}

/// `s` as an inline code span, whatever backticks it holds.
fn code(s: &str, table: bool) -> String {
    let s = if table {
        s.replace('|', "\\|")
    } else {
        s.to_string()
    };
    if s.contains('`') {
        format!("`` {s} ``")
    } else {
        format!("`{s}`")
    }
}

fn header(out: &mut String, title: &str, source: &str) {
    let _ = writeln!(out, "# {title}\n");
    let _ = writeln!(
        out,
        "Generated from {source} by `crates/ermine-core/src/docs.rs`; do not edit by hand.\n\
         Regenerate with `{REGENERATE}`.\n"
    );
}

fn arg_usage(a: &ArgSpec) -> String {
    match &a.kind {
        ArgKind::Flag {
            short, takes_value, ..
        } => {
            let flag = match short {
                Some(s) => format!("-{s}"),
                None => format!("--{}", a.name),
            };
            if *takes_value {
                format!("[{flag} {}]", a.name.to_uppercase().replace('-', "_"))
            } else {
                format!("[{flag}]")
            }
        }
        ArgKind::Positional { optional: true } => format!("[{}]", a.name),
        ArgKind::Positional { optional: false } => a.name.clone(),
        ArgKind::Vararg { optional: true } => format!("[{} ...]", a.name),
        ArgKind::Vararg { optional: false } => format!("{} ...", a.name),
    }
}

fn usage(spec: &CommandSpec) -> String {
    let mut parts = vec![format!(":{}", spec.name)];
    parts.extend(spec.args.iter().filter(|a| a.is_flag()).map(arg_usage));
    parts.extend(spec.positional_args().map(arg_usage));
    parts.join(" ")
}

fn arg_name(a: &ArgSpec) -> String {
    match &a.kind {
        ArgKind::Flag {
            short: Some(s),
            takes_value,
            ..
        } => {
            let v = if *takes_value {
                format!(" {}", a.name.to_uppercase().replace('-', "_"))
            } else {
                String::new()
            };
            format!(
                "{}, {}",
                code(&format!("-{s}{v}"), true),
                code(&format!("--{}{v}", a.name), true)
            )
        }
        ArgKind::Flag {
            short: None,
            takes_value,
            ..
        } => {
            let v = if *takes_value {
                format!(" {}", a.name.to_uppercase().replace('-', "_"))
            } else {
                String::new()
            };
            code(&format!("--{}{v}", a.name), true)
        }
        _ => code(&a.name, true),
    }
}

/// `docs/reference/COMMANDS.md`: every command in `reg`, alphabetically, with its usage,
/// arguments, modes and description. Commands flagged `not_implemented` and debug commands
/// are listed separately at the end.
pub fn commands_md(reg: &CommandRegistry) -> String {
    let ermine = ermine_only(COMMANDS_SRC);
    let mut out = String::new();
    header(&mut out, "Commands", "`crates/ermine-core/src/commands.rs`");
    out.push_str(
        "Every command Ermine knows. Type them on the command line after `:` (`o` and `:` \
         open it), bind them to keys (`docs/CONFIG.md`), chain them with `;;`, or send them \
         over RPC (`ermine-cli :COMMAND`). Names, arguments and flags are qutebrowser's; \
         commands and arguments marked **Ermine** are Ermine's own. A command that takes a \
         count accepts a number typed before its key (`3d`) or `:cmd-run-with-count`.\n\n\
         ",
    );
    let vars: Vec<String> = VARIABLES.iter().map(|v| format!("`{{{v}}}`")).collect();
    let _ = writeln!(
        out,
        "In arguments, the variables {} are replaced with the current page's values before \
         the command runs (`{{{{url}}}}` gives a literal `{{url}}`); commands noted below pass \
         them on unreplaced.\n",
        vars.join(", ")
    );
    let (main, rest): (Vec<&CommandSpec>, Vec<&CommandSpec>) =
        reg.specs().partition(|s| !s.not_implemented && !s.debug);
    out.push_str("## Index\n\n");
    let index: Vec<String> = main
        .iter()
        .map(|s| format!("[`:{}`](#{})", s.name, s.name))
        .collect();
    out.push_str(&index.join(" · "));
    out.push_str("\n\n## Commands\n\n");
    for spec in &main {
        command_section(&mut out, spec, &ermine);
    }
    out.push_str(
        "## Debug and not implemented\n\n\
         Known to the parser so `:help` and error messages name them, but hidden from \
         completion. Commands marked *not implemented* report that when run; the debug \
         commands are qutebrowser's developer tools.\n\n",
    );
    for spec in &rest {
        command_section(&mut out, spec, &ermine);
    }
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

fn command_section(out: &mut String, spec: &CommandSpec, ermine: &ErmineOnly) {
    let _ = writeln!(out, "### :{}\n", spec.name);
    let mut tags = Vec::new();
    if ermine.commands.contains(&spec.name) {
        tags.push("**Ermine**");
    }
    if spec.not_implemented {
        tags.push("*not implemented*");
    }
    if spec.debug {
        tags.push("*debug*");
    }
    if !tags.is_empty() {
        let _ = write!(out, "{} · ", tags.join(" · "));
    }
    let _ = writeln!(out, "{}\n", text(&spec.desc, false));
    let _ = writeln!(out, "    {}\n", usage(spec));
    if !spec.args.is_empty() {
        out.push_str("| Argument | Description |\n|---|---|\n");
        for a in &spec.args {
            let mut desc = text(&a.desc, true);
            if let Some(choices) = &a.choices {
                let c: Vec<String> = choices.iter().map(|c| code(c, true)).collect();
                let _ = write!(desc, " One of {}.", c.join(", "));
            }
            if let ArgKind::Flag {
                default: Some(d), ..
            } = &a.kind
            {
                let _ = write!(desc, " Default {}.", code(d, true));
            }
            if ermine.args.contains(&(spec.name.clone(), a.name.clone())) {
                desc = format!("**Ermine** · {desc}");
            }
            let _ = writeln!(out, "| {} | {} |", arg_name(a), desc.trim());
        }
        out.push('\n');
    }
    let mut notes = Vec::new();
    if spec.takes_count {
        notes.push("Takes a count.".to_string());
    }
    if let Some(modes) = &spec.modes {
        let names: Vec<String> = modes.iter().map(|m| code(m.name(), false)).collect();
        notes.push(format!("Modes: {}.", names.join(", ")));
    }
    if spec.no_cmd_split {
        notes.push("`;;` is part of the arguments, not a separator.".to_string());
    }
    if spec.no_replace_variables {
        notes.push("`{url}`-style variables are passed on unreplaced.".to_string());
    }
    if !notes.is_empty() {
        let _ = writeln!(out, "{}\n", notes.join(" "));
    }
}

/// Ermine's own settings: the `auth.*`, `panes.*`, `content.viewer.*` and `tabs.discard.*`
/// namespaces and `content.javascript.jit` (`EXTRA` in `tools/gen-settings.py`).
pub fn is_ermine_setting(name: &str) -> bool {
    name.starts_with("auth.")
        || name.starts_with("panes.")
        || name.starts_with("content.viewer.")
        || name.starts_with("tabs.discard.")
        || name == "content.javascript.jit"
}

/// A setting's value as it is written in `config.toml`.
fn toml_value(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        other => to_toml(other).to_string(),
    }
}

fn section_of(name: &str) -> &str {
    name.split_once('.').map_or("general", |(s, _)| s)
}

/// `docs/reference/SETTINGS.md`: every setting, grouped by its first name segment in
/// `SETTINGS` order, with type, default, allowed values and description.
pub fn settings_md() -> String {
    let mut out = String::new();
    header(&mut out, "Settings", "`crates/ermine-core/src/settings.rs`");
    out.push_str(
        "Every setting, with qutebrowser's names, types and defaults (Ermine's start page \
         `ermine://start` is the one changed default). Settings marked **Ermine** are \
         Ermine's own. Write them in `~/.ermine/config.toml` or change them with `:set` \
         (`docs/CONFIG.md`). Defaults are shown as TOML; `null` means unset. \
         `config.example.toml`, which Ermine keeps next to `config.toml`, lists the same \
         settings commented out at their defaults, ready to copy.\n\n\
         Ermine accepts every qutebrowser setting so a qutebrowser configuration loads, but \
         it does not act on all of them: those marked **No effect in Ermine** are accepted \
         and ignored (the `qt.*` settings and `backend` describe QtWebEngine; others are \
         not implemented yet), and `:set` and `ermine --check-config` say so. Settings \
         that say \"needs a restart\" or \"applies in new tabs\" take effect then, not at once. \
         `:help SETTING` and `ermine://settings` show the same descriptions in the browser.\n\n",
    );
    let mut sections: Vec<&str> = Vec::new();
    for s in SETTINGS {
        let sec = section_of(s.name);
        if !sections.contains(&sec) {
            sections.push(sec);
        }
    }
    out.push_str("## Sections\n\n");
    let index: Vec<String> = sections
        .iter()
        .map(|s| format!("[{s}](#{})", slug(s)))
        .collect();
    out.push_str(&index.join(" · "));
    out.push_str("\n\n");
    for sec in &sections {
        let _ = writeln!(out, "## {sec}\n");
        for s in SETTINGS.iter().filter(|s| section_of(s.name) == *sec) {
            setting_section(&mut out, s);
        }
    }
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

fn setting_section(out: &mut String, s: &SettingSpec) {
    let _ = writeln!(out, "### {}\n", s.name);
    if is_ermine_setting(s.name) {
        out.push_str("**Ermine** · ");
    }
    let _ = writeln!(out, "{}\n", text(s.desc, false));
    if let Some(why) = crate::support::reason(s.name) {
        let _ = writeln!(out, "**No effect in Ermine**: {why}.\n");
    }
    let ty = if s.elem.is_empty() {
        s.ty.to_string()
    } else {
        format!("{} of {}", s.ty, s.elem)
    };
    let _ = writeln!(out, "- Type: {}", code(&ty, false));
    if let Some(d) = default_value(s.name) {
        let _ = writeln!(out, "- Default: {}", code(&toml_value(&d), false));
    }
    if !s.valid.is_empty() {
        let v: Vec<String> = s.valid.iter().map(|v| code(v, false)).collect();
        let _ = writeln!(out, "- Values: {}", v.join(", "));
    }
    for (_, value, why) in UNSUPPORTED_VALUES.iter().filter(|(n, _, _)| *n == s.name) {
        let _ = writeln!(out, "- Refused in Ermine: {} ({why})", code(value, false));
    }
    match (s.min, s.max) {
        (Some(a), Some(b)) => {
            let _ = writeln!(out, "- Range: {a} to {b}");
        }
        (Some(a), None) => {
            let _ = writeln!(out, "- Minimum: {a}");
        }
        (None, Some(b)) => {
            let _ = writeln!(out, "- Maximum: {b}");
        }
        (None, None) => {}
    }
    let mut flags = Vec::new();
    if s.none_ok {
        flags.push("may be `null`");
    }
    if s.supports_pattern {
        flags.push("per-site (`[[pattern]]`, `:set -u`)");
    }
    if s.restart || crate::support::AT_STARTUP.contains(&s.name) {
        flags.push("needs a restart");
    }
    if crate::support::NEW_TABS.contains(&s.name) {
        flags.push("applies in new tabs");
    }
    if !flags.is_empty() {
        let _ = writeln!(out, "- {}", capitalize(&flags.join("; ")));
    }
    out.push('\n');
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// A default binding as KEYS.md's topic tables list it: `(mode, keys, command line)`.
type ModeBinding = (&'static str, &'static str, &'static str);

/// KEYS.md's "By topic": every default binding under the topic `:keys` and `ermine keys`
/// list it in (`keytopics::topic`), with the plain words the key hint shows.
fn by_topic(out: &mut String) {
    use crate::keytopics::{TOPICS, topic, word};
    let registry = crate::commands::builtin_commands();
    out.push_str(
        "## By topic\n\n\
         The same keys grouped as `:keys`, the key hint and `ermine keys` group them. In \
         the browser, `:keys` opens on the topic of the mode you are in; Left/Right or \
         Tab switch topics and typing searches all of them. `ermine keys [--json|--tsv] \
         [QUERY]` prints the keys in effect, your bindings included, without starting the \
         browser.\n\n",
    );
    let topics: Vec<(&str, Vec<ModeBinding>)> = TOPICS
        .iter()
        .map(|t| {
            let rows = DEFAULT_BINDINGS
                .iter()
                .flat_map(|(mode, bindings)| bindings.iter().map(move |(k, c)| (*mode, *k, *c)))
                .filter(|(mode, _, c)| !c.is_empty() && topic(mode, c) == *t)
                .collect();
            (*t, rows)
        })
        .filter(|(_, rows): &(&str, Vec<_>)| !rows.is_empty())
        .collect();
    let index: Vec<String> = topics
        .iter()
        .map(|(t, _)| format!("[{t}](#{})", slug(&format!("Topic: {t}"))))
        .collect();
    out.push_str(&index.join(" · "));
    out.push_str("\n\n");
    for (t, rows) in topics {
        // "Topic:" keeps the anchors apart from the mode sections (`## insert`).
        let _ = writeln!(out, "### Topic: {t}\n");
        out.push_str("| Key | Mode | What | Command |\n|---|---|---|---|\n");
        for (mode, keys, cmdline) in rows {
            let _ = writeln!(
                out,
                "| {} | {mode} | {} | {} |",
                code(keys, true),
                text(&word(&registry, cmdline), true),
                code(cmdline, true)
            );
        }
        out.push('\n');
    }
}

/// `docs/reference/KEYS.md`: the default bindings by topic, then per mode
/// (`DEFAULT_BINDINGS`), then the pane and tab chords (`PANE_CHORDS`) with their macOS and
/// Linux forms.
pub fn keys_md() -> String {
    let ermine = ermine_only(COMMANDS_SRC);
    let is_ermine = |cmdline: &str| {
        cmdline
            .split(";;")
            .filter_map(|c| c.split_whitespace().next())
            .any(|c| ermine.commands.contains(c))
    };
    let mut out = String::new();
    header(
        &mut out,
        "Default key bindings",
        "`crates/ermine-core/src/defaults.rs`",
    );
    out.push_str(
        "Keys are written as in `config.toml` and `:bind`: a plain character is that key, \
         `<Ctrl-x>`, `<Alt-x>`, `<Shift-x>` and `<Meta-x>` are chords (Meta is ⌘ on macOS), \
         and named keys are `<Return>`, `<Escape>`, `<Tab>`, `<Space>`, `<Up>`, `<F1>` and \
         so on. Several keys in a row are a sequence: `gg` is `g` then `g`, `<Meta-p>n` is \
         ⌘p then `n`. A count typed first repeats or targets the command (`5j`, `2d`).\n\n\
         Commands marked **Ermine** are Ermine's own; everything else is qutebrowser's \
         default. Your bindings in `config.toml` or from `:bind` take precedence \
         (`docs/CONFIG.md`), and `<Space>?` or `F1` lists the bindings in effect.\n\n",
    );
    by_topic(&mut out);
    out.push_str("## Modes\n\n");
    let mut modes: Vec<String> = DEFAULT_BINDINGS
        .iter()
        .map(|(m, _)| format!("[{m}](#{})", slug(m)))
        .collect();
    modes.push("[Aliases](#aliases)".into());
    modes.push("[Pane and tab chords](#pane-and-tab-chords)".into());
    out.push_str(&modes.join(" · "));
    out.push_str("\n\n");
    for (mode, bindings) in DEFAULT_BINDINGS {
        let _ = writeln!(out, "## {mode}\n");
        out.push_str("| Key | Command |\n|---|---|\n");
        for (keys, cmdline) in *bindings {
            let mark = if is_ermine(cmdline) {
                " **Ermine**"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "| {} | {}{mark} |",
                code(keys, true),
                code(cmdline, true)
            );
        }
        out.push('\n');
    }
    out.push_str(
        "## Aliases\n\n\
         Default command aliases (the `aliases` setting): typing the alias on the command \
         line runs the command.\n\n\
         | Alias | Command |\n|---|---|\n",
    );
    if let Some(Value::Dict(aliases)) = default_value("aliases") {
        for (alias, cmd) in &aliases {
            let cmd = cmd.as_str().unwrap_or_default();
            let _ = writeln!(
                out,
                "| {} | {} |",
                code(&format!(":{alias}"), true),
                code(cmd, true)
            );
        }
    }
    out.push('\n');
    out.push_str(
        "## Pane and tab chords\n\n\
         Ermine's chords for panes and tabs (the same keys as the plyterm terminal), with \
         the standalone ones at the end: help, the command line, settings and Chrome's \
         find keys (⌘f opens the `/` search line, ⌘g and ⌘⇧g go to the next and previous \
         match). On macOS each is bound in normal mode twice, with ⌘ (`<Meta-...>`) and \
         with Alt (`<Alt-...>`), and in insert and passthrough mode with ⌘ only. On Linux \
         the chord is Ctrl+Alt (`<Ctrl-Alt-...>`, Alt until 3.5.0, which dwm and other \
         tiling window managers keep for themselves) in every mode, and normal mode also \
         takes Super (`<Meta-...>`). The chords a text field needs stay with the page in \
         insert mode (last column). Linux leaves Ctrl+Alt+1..9 to the window manager \
         (dwm's toggleview): ⌘t then a digit (`<Ctrl-Alt-t>1`) goes to a tab there, and \
         `<Ctrl-Alt-p>` is the panes group instead of `print`.\n\n\
         `<Meta-p>` and `<Meta-t>` start two-key groups: ⌘p then a letter for panes, ⌘t \
         then a letter for tabs.\n\n\
         | macOS | Linux | Command | Insert mode |\n|---|---|---|---|\n",
    );
    for (keys, cmdline) in PANE_CHORDS {
        let linux = if LINUX_WM_CHORDS.contains(keys) {
            "(the window manager's)".to_string()
        } else {
            code(&crate::defaults::linux(keys), true)
        };
        let insert = if TEXT_FIELD_CHORDS.contains(keys) {
            "no (text field)"
        } else {
            "yes"
        };
        let _ = writeln!(
            out,
            "| {} | {linux} | {} | {insert} |",
            code(keys, true),
            code(cmdline, true)
        );
    }
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::builtin_commands;
    use std::path::PathBuf;

    /// `NOT_IMPLEMENTED` in the shell (crates/ermine-app/src/shell.rs), which marks those
    /// commands `not_implemented` at startup; the reference marks them the same way.
    fn not_implemented() -> Vec<String> {
        let path = root().join("crates/ermine-app/src/shell.rs");
        let src = std::fs::read_to_string(&path).expect("read shell.rs");
        let start = src
            .find("const NOT_IMPLEMENTED: &[&str] = &[")
            .expect("NOT_IMPLEMENTED in shell.rs");
        let body = &src[start..];
        let body = &body[..body.find("];").expect("end of NOT_IMPLEMENTED")];
        body.lines()
            .skip(1)
            .filter_map(|l| l.trim().strip_prefix('"')?.split('"').next())
            .map(str::to_string)
            .collect()
    }

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn registry() -> CommandRegistry {
        let mut reg = builtin_commands();
        let names = not_implemented();
        assert!(names.len() > 5, "NOT_IMPLEMENTED parsed to {names:?}");
        for name in names {
            let mut spec = reg
                .unregister(&name)
                .expect("NOT_IMPLEMENTED names a command");
            spec.not_implemented = true;
            reg.register(spec);
        }
        reg
    }

    #[test]
    fn ermine_only_markers() {
        let e = ermine_only(COMMANDS_SRC);
        let reg = builtin_commands();
        for c in [
            "pane-new",
            "pane-move",
            "tab-merge",
            "keys",
            "focus-input",
            "bookmark-import",
        ] {
            assert!(e.commands.contains(c), "{c}");
        }
        for c in ["open", "later", "bookmark-add", "tab-select"] {
            assert!(!e.commands.contains(c), "{c}");
        }
        assert!(e.args.contains(&("open".into(), "pane".into())));
        assert!(e.args.contains(&("bookmark-add".into(), "folder".into())));
        assert!(
            e.args
                .contains(&("bookmark-add".into(), "ask-folder".into()))
        );
        for c in &e.commands {
            assert!(reg.get(c).is_some(), "{c}");
        }
        for (c, a) in &e.args {
            assert!(
                reg.get(c)
                    .is_some_and(|s| s.args.iter().any(|x| &x.name == a)),
                "{c} {a}"
            );
        }
    }

    #[test]
    fn help_topics_are_free() {
        let reg = builtin_commands();
        for (topic, file, _) in HELP_PAGES {
            assert!(reg.get(topic).is_none(), "{topic} is a command");
            assert!(crate::config::spec(topic).is_none(), "{topic} is a setting");
            assert!(root().join("docs").join(file).exists(), "docs/{file}");
        }
    }

    #[test]
    fn help_links() {
        assert_eq!(help_link("GUIDE.md#panes"), "ermine://help/guide#panes");
        assert_eq!(help_link("CHEATSHEET.md"), "ermine://help/cheatsheet");
        assert_eq!(help_link("reference/KEYS.md"), "ermine://bindings");
        assert_eq!(
            help_link("RPC.md#methods"),
            "https://github.com/dhishumb/ermine/blob/main/docs/RPC.md#methods"
        );
        assert_eq!(
            help_link("../README.md"),
            "https://github.com/dhishumb/ermine/blob/main/README.md"
        );
        assert_eq!(help_link("#modes"), "#modes");
        assert_eq!(help_link("https://example.org/"), "https://example.org/");
    }

    #[test]
    fn markdown_text() {
        assert_eq!(
            text("map <Ctrl-[> to `<Escape>`", false),
            "map &lt;Ctrl-[&gt; to `<Escape>`"
        );
        assert_eq!(text("a | b", true), "a \\| b");
        assert_eq!(code("`", false), "`` ` ``");
    }

    /// The checked-in references match the code. `ERMINE_BLESS_DOCS=1` writes them.
    #[test]
    fn docs_reference_is_current() {
        let files = [
            ("docs/reference/COMMANDS.md", commands_md(&registry())),
            ("docs/reference/SETTINGS.md", settings_md()),
            ("docs/reference/KEYS.md", keys_md()),
        ];
        let bless = std::env::var_os("ERMINE_BLESS_DOCS").is_some_and(|v| v == "1");
        let mut stale = Vec::new();
        for (rel, want) in files {
            let path = root().join(rel);
            if bless {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, &want).unwrap();
                continue;
            }
            match std::fs::read_to_string(&path) {
                Ok(have) if have == want => {}
                _ => stale.push(rel),
            }
        }
        assert!(
            stale.is_empty(),
            "{} out of date with the code; run `{REGENERATE}` and commit the result",
            stale.join(", ")
        );
    }
}
