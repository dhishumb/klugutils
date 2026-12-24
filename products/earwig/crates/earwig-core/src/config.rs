//! `config.toml`: the window's settings, in earwig's folder next to
//! `window.json` (`$EARWIG_STATE_DIR`, else `~/.klugutils/data/earwig`).
//!
//! - Every option is in [`OPTIONS`]; the file earwig writes when there is
//!   none ([`template`]) holds each as a commented line with its default,
//!   so the file says what can be set (the klugutils rule).
//! - The file is read line by line ([`parse`]): `name = value`, `#`
//!   comments, blank lines. A line earwig cannot read (an unknown name, a
//!   value of the wrong kind or out of range, anything that is not
//!   `name = value`) is ignored, its option keeps its default, and
//!   [`Loaded::message`] says so in one line. A broken file never stops
//!   the window.
//! - Settings changes one value at a time ([`set_value`]): that option's
//!   line is replaced, or a line is added under its commented default;
//!   every other line, comments and order included, stays as it was.
//!
//! Only plain TOML values are used (booleans, integers, strings), so the
//! file is TOML for any other tool that reads it.

use std::path::{Path, PathBuf};

use crate::ProjectNaming;

/// The file's name in earwig's folder.
pub const FILE_NAME: &str = "config.toml";

/// Where the window's config lives: `config.toml` in earwig's state
/// folder (`$EARWIG_STATE_DIR`, else earwig's data folder), next to
/// `window.json`.
pub fn path() -> PathBuf {
    crate::proxy::shared::state_dir().join(FILE_NAME)
}

/// Light or dark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    /// Follow macOS's appearance.
    #[default]
    System,
    Dark,
    Light,
}

/// How the tables' Time column reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimeFormat {
    /// `14:03:07.120`.
    #[default]
    Clock,
    /// `12s ago`.
    Relative,
}

/// Whether "HTTPS proxy for my shells" comes back on at start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShellProxyAtStart {
    /// On again when it was on when earwig quit (what earwig always did).
    #[default]
    Last,
    /// Always off at start.
    Off,
}

/// The settings, each at its default until the file says otherwise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Hide the title bar and the tab strips (`xx`). On by default (since
    /// 0.12): the key row and `?` stay; a value in the file is respected.
    pub hide_bars: bool,
    pub theme: Theme,
    pub time_format: TimeFormat,
    /// Projects named by folder or by package (the side panel's "Names").
    pub project_names: ProjectNaming,
    /// Credentials in decoded traffic shown as `[redacted, N chars]`.
    pub redact_secrets: bool,
    /// How often sockets are polled, in milliseconds.
    pub poll_interval_ms: u64,
    /// The Profile tab's "Sample for", in seconds.
    pub profile_seconds: u32,
    /// Library packages the Profile pane treats as the app's own code
    /// (their functions are steps, not folded framework frames): names,
    /// `*` matching any run of characters (`node_*`).
    pub profile_own_packages: Vec<String>,
    /// Locals (or closure variables) of a step function whose value names
    /// the step (`node_id`): read by earwig's Python agent when the
    /// function is newly called during a profile window.
    pub profile_step_labels: Vec<String>,
    /// Step functions timed exactly from their first call while
    /// profiling (Python 3.12+): qualified names, `*` for any run of
    /// characters, optionally `module:qualname`.
    pub profile_step_functions: Vec<String>,
    pub shell_proxy_at_start: ShellProxyAtStart,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            hide_bars: true,
            theme: Theme::System,
            time_format: TimeFormat::Clock,
            project_names: ProjectNaming::Folder,
            redact_secrets: true,
            poll_interval_ms: 500,
            profile_seconds: 3,
            profile_own_packages: Vec::new(),
            profile_step_labels: Vec::new(),
            profile_step_functions: Vec::new(),
            shell_proxy_at_start: ShellProxyAtStart::Last,
        }
    }
}

/// The range `poll_interval_ms` accepts.
pub const POLL_INTERVAL_MS: (u64, u64) = (100, 10_000);
/// The range `profile_seconds` accepts (the Profile tab's own range).
pub const PROFILE_SECONDS: (u32, u32) = (1, 300);

/// One option: its name, its default as the file writes it, the values
/// it takes and what it does (the template's comment).
#[derive(Clone, Copy, Debug)]
pub struct Opt {
    pub name: &'static str,
    /// The default as TOML (`false`, `"system"`, `500`).
    pub default: &'static str,
    /// The template's comment after the value.
    pub about: &'static str,
    /// The template's section heading this option sits under.
    pub section: &'static str,
}

/// Every option, in the template's order.
pub const OPTIONS: &[Opt] = &[
    Opt {
        name: "hide_bars",
        default: "true",
        about: "hide the title bar and the tab strips (xx in the window toggles it)",
        section: "Window",
    },
    Opt {
        name: "theme",
        default: "\"system\"",
        about: "system | dark | light",
        section: "Window",
    },
    Opt {
        name: "time_format",
        default: "\"clock\"",
        about: "clock (14:03:07.120) | relative (12s ago): the tables' Time column",
        section: "Window",
    },
    Opt {
        name: "project_names",
        default: "\"folder\"",
        about: "folder | package: what projects are called in the list and the tabs",
        section: "Window",
    },
    Opt {
        name: "redact_secrets",
        default: "true",
        about: "credentials in decoded traffic show as [redacted, N chars]; false keeps \
                them (sessions opened after the change)",
        section: "Sessions",
    },
    Opt {
        name: "poll_interval_ms",
        default: "500",
        about: "how often sockets are polled, 100-10000 (sessions opened after the change)",
        section: "Sessions",
    },
    Opt {
        name: "profile_seconds",
        default: "3",
        about: "the Whole program tab's \"Sample for\", 1-300",
        section: "Sessions",
    },
    Opt {
        name: "profile_own_packages",
        default: "\"\"",
        about: "optional: more packages a call's This call pane counts as your code, \
                comma-separated, * for any characters (\"cfaas_engine, node_*\"). Without it \
                your code is the project folder plus the path, editable and workspace \
                dependencies pyproject.toml, uv.lock and package.json name",
        section: "Sessions",
    },
    Opt {
        name: "profile_step_labels",
        default: "\"\"",
        about: "optional: Python locals that name a step, comma-separated (\"node_id\"), \
                read when a function is newly called while profiling (strings and integers, \
                80 characters, never a name that looks like a secret). Empty: earwig's own \
                (node_id, step, task, tool, stage, node), a step only when your code \
                calls one function with different values in one call. On Python 3.12+ the \
                calls they name are timed exactly once samples have seen the function",
        section: "Sessions",
    },
    Opt {
        name: "profile_step_functions",
        default: "\"\"",
        about: "optional: Python step functions timed exactly from their first call while \
                profiling (3.12+), comma-separated qualified names, * for any characters, \
                optionally module:qualname (\"call_node.<locals>.run\"): the steps are their \
                calls, named by the step labels. Empty: functions found by their labels",
        section: "Sessions",
    },
    Opt {
        name: "shell_proxy_at_start",
        default: "\"last\"",
        about: "last (on again if it was on when earwig quit) | off",
        section: "HTTPS proxy for my shells",
    },
];

/// The file earwig writes when there is none: a header, then every
/// option commented out at its default, by section.
pub fn template() -> String {
    let mut out = String::from(
        "# earwig configuration: config.toml in earwig's folder (~/.klugutils/data/earwig,\n\
         # or $EARWIG_STATE_DIR when set).\n\
         #\n\
         # Every option is below, commented out at its default. To change one, delete the\n\
         # \"# \" in front of it and edit the value, or use Settings in the window (the gear,\n\
         # or cmd+,), which changes only that option's line. earwig reads this file at start\n\
         # and again when it changes. A line it cannot read is ignored (that option keeps its\n\
         # default) and the window says which line.\n",
    );
    let width = OPTIONS
        .iter()
        .map(|o| o.name.len() + 3 + o.default.len())
        .max()
        .unwrap_or(0);
    let mut section = "";
    for o in OPTIONS {
        if o.section != section {
            section = o.section;
            out.push_str(&format!("\n# --- {section} ---\n"));
        }
        let line = format!("{} = {}", o.name, o.default);
        out.push_str(&format!("# {line:<width$}  # {}\n", o.about));
    }
    out
}

/// A value as the file has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Str(String),
}

/// A line that was ignored: its number (from 1), its text and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub line: usize,
    pub text: String,
    pub why: String,
}

/// What reading the file gave: the settings, and the lines ignored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Loaded {
    pub config: Config,
    /// The first [`MAX_PROBLEMS`] lines ignored.
    pub problems: Vec<Problem>,
    /// How many more were ignored past those.
    pub more: usize,
}

/// How many ignored lines are kept (a file of garbage is not kept line
/// by line).
pub const MAX_PROBLEMS: usize = 20;
/// The most of the file that is read: earwig's settings are a few
/// hundred bytes; anything past this is ignored as one problem.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
/// The most of a line a problem keeps.
const MAX_PROBLEM_TEXT: usize = 200;

impl Loaded {
    /// The one line the window shows about ignored lines (`None`: every
    /// line was read). `config.toml line 7 ignored (theme: "purple" is
    /// not system, dark or light); that option keeps its default.`
    pub fn message(&self) -> Option<String> {
        let first = self.problems.first()?;
        Some(match self.problems.len() + self.more {
            1 => format!(
                "{FILE_NAME} line {} ignored ({}); that option keeps its default.",
                first.line, first.why
            ),
            n => {
                // At most five line numbers: a file of garbage gives one
                // short line too.
                let mut lines: Vec<String> = self
                    .problems
                    .iter()
                    .take(5)
                    .map(|p| p.line.to_string())
                    .collect();
                if n > 5 {
                    lines.push(format!("{} more", n - 5));
                }
                format!(
                    "{FILE_NAME} lines {} ignored ({}, and more); those options keep their \
                     defaults.",
                    lines.join(", "),
                    first.why,
                )
            }
        })
    }
}

/// The value text of a `name = value` line, without a trailing comment
/// (a `#` outside quotes). `None` when the line is not `name = value`.
fn split_line(line: &str) -> Option<(&str, &str, &str)> {
    let (name, rest) = line.split_once('=')?;
    let name = name.trim();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    // Where the value ends: a `#` outside a string.
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut end = rest.len();
    for (i, c) in rest.char_indices() {
        match quote {
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if c == '\\' && q == '"' {
                    escaped = true;
                } else if c == q {
                    quote = None;
                }
            }
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' => {
                end = i;
                break;
            }
            None => {}
        }
    }
    Some((name, rest[..end].trim(), &rest[end..]))
}

/// A TOML scalar: `true`/`false`, an integer (`_` allowed), a basic or
/// literal string on one line.
fn parse_value(s: &str) -> Option<Value> {
    match s {
        "true" => return Some(Value::Bool(true)),
        "false" => return Some(Value::Bool(false)),
        _ => {}
    }
    if let Some(inner) = s.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')) {
        return (!inner.contains('\'')).then(|| Value::Str(inner.to_string()));
    }
    if let Some(inner) = s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        let mut out = String::new();
        let mut it = inner.chars();
        while let Some(c) = it.next() {
            match c {
                '\\' => match it.next()? {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    _ => return None,
                },
                '"' => return None,
                c => out.push(c),
            }
        }
        return Some(Value::Str(out));
    }
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit() || c == '_')
        && !digits.starts_with('_')
        && !digits.ends_with('_')
    {
        return s.replace('_', "").parse().ok().map(Value::Int);
    }
    None
}

fn shown(v: &Value) -> String {
    match v {
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Str(s) => format!("\"{s}\""),
    }
}

fn want_bool(v: &Value) -> Result<bool, String> {
    match v {
        Value::Bool(b) => Ok(*b),
        other => Err(format!("{} is not true or false", shown(other))),
    }
}

fn want_int(v: &Value, lo: i64, hi: i64) -> Result<i64, String> {
    match v {
        Value::Int(i) if (lo..=hi).contains(i) => Ok(*i),
        Value::Int(i) => Err(format!("{i} is not {lo}-{hi}")),
        other => Err(format!("{} is not a number", shown(other))),
    }
}

fn want_word<'a>(v: &'a Value, words: &[&str]) -> Result<&'a str, String> {
    let list = match words {
        [a, b] => format!("{a} or {b}"),
        [rest @ .., last] => format!("{}, or {last}", rest.join(", ")),
        [] => String::new(),
    };
    match v {
        Value::Str(s) if words.contains(&s.as_str()) => Ok(s.as_str()),
        other => Err(format!("{} is not {list}", shown(other))),
    }
}

/// The most packages `profile_own_packages` holds.
pub const MAX_OWN_PACKAGES: usize = 64;

/// A comma-separated list of package names (letters, digits, `_ - . @ /`
/// and `*`), empty entries skipped.
fn want_packages(v: &Value) -> Result<Vec<String>, String> {
    let Value::Str(s) = v else {
        return Err(format!(
            "{} is not a quoted list of package names",
            shown(v)
        ));
    };
    let mut out: Vec<String> = Vec::new();
    for name in s.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        let ok = name.len() <= 100
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-.@/*".contains(c));
        if !ok {
            return Err(format!("\"{name}\" is not a package name"));
        }
        if !out.iter().any(|o| o == name) {
            out.push(name.to_string());
        }
    }
    if out.len() > MAX_OWN_PACKAGES {
        return Err(format!("more than {MAX_OWN_PACKAGES} packages"));
    }
    Ok(out)
}

/// The most names `profile_step_labels` holds.
pub const MAX_STEP_LABELS: usize = 8;

/// A comma-separated list of identifiers that do not look like secrets.
fn want_names(v: &Value) -> Result<Vec<String>, String> {
    let Value::Str(s) = v else {
        return Err(format!("{} is not a quoted list of names", shown(v)));
    };
    let mut out: Vec<String> = Vec::new();
    for name in s.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        if !crate::profile::python::label_name_ok(name) {
            return Err(format!(
                "\"{name}\" is not a name earwig reads (an identifier that does not look like \
                 a secret)"
            ));
        }
        if !out.iter().any(|o| o == name) {
            out.push(name.to_string());
        }
    }
    if out.len() > MAX_STEP_LABELS {
        return Err(format!("more than {MAX_STEP_LABELS} names"));
    }
    Ok(out)
}

/// The most patterns `profile_step_functions` holds.
pub const MAX_STEP_FUNCTIONS: usize = 16;

/// A step function pattern earwig accepts: a qualified name (`run`,
/// `call_node.<locals>.run`), `*` for any characters, optionally after a
/// module and a colon (`app.services.flow_graph:call_node.*`).
pub fn step_function_ok(p: &str) -> bool {
    let ok_part = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_alphanumeric() || "_.<>*".contains(c))
    };
    p.len() <= 200
        && match p.split_once(':') {
            Some((m, q)) => ok_part(m) && ok_part(q) && !q.contains(':'),
            None => ok_part(p),
        }
}

/// A comma-separated list of step function patterns.
fn want_functions(v: &Value) -> Result<Vec<String>, String> {
    let Value::Str(s) = v else {
        return Err(format!(
            "{} is not a quoted list of function names",
            shown(v)
        ));
    };
    let mut out: Vec<String> = Vec::new();
    for p in s.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        if !step_function_ok(p) {
            return Err(format!(
                "\"{p}\" is not a function name (a qualified name such as \
                 call_node.<locals>.run, * for any characters, optionally module:name)"
            ));
        }
        if !out.iter().any(|o| o == p) {
            out.push(p.to_string());
        }
    }
    if out.len() > MAX_STEP_FUNCTIONS {
        return Err(format!("more than {MAX_STEP_FUNCTIONS} functions"));
    }
    Ok(out)
}

impl Config {
    /// Set option `name` from `v`; the reason when the name is unknown or
    /// the value does not fit.
    pub fn apply(&mut self, name: &str, v: &Value) -> Result<(), String> {
        match name {
            "hide_bars" => self.hide_bars = want_bool(v)?,
            "theme" => {
                self.theme = match want_word(v, &["system", "dark", "light"])? {
                    "dark" => Theme::Dark,
                    "light" => Theme::Light,
                    _ => Theme::System,
                }
            }
            "time_format" => {
                self.time_format = match want_word(v, &["clock", "relative"])? {
                    "relative" => TimeFormat::Relative,
                    _ => TimeFormat::Clock,
                }
            }
            "project_names" => {
                let w = want_word(v, &["folder", "package"])?;
                self.project_names = ProjectNaming::parse(w).unwrap_or_default();
            }
            "redact_secrets" => self.redact_secrets = want_bool(v)?,
            "poll_interval_ms" => {
                let (lo, hi) = POLL_INTERVAL_MS;
                self.poll_interval_ms = want_int(v, lo as i64, hi as i64)? as u64;
            }
            "profile_seconds" => {
                let (lo, hi) = PROFILE_SECONDS;
                self.profile_seconds = want_int(v, lo.into(), hi.into())? as u32;
            }
            "profile_own_packages" => self.profile_own_packages = want_packages(v)?,
            "profile_step_labels" => self.profile_step_labels = want_names(v)?,
            "profile_step_functions" => self.profile_step_functions = want_functions(v)?,
            "shell_proxy_at_start" => {
                self.shell_proxy_at_start = match want_word(v, &["last", "off"])? {
                    "off" => ShellProxyAtStart::Off,
                    _ => ShellProxyAtStart::Last,
                }
            }
            _ => return Err(format!("{name} is not an earwig option")),
        }
        Ok(())
    }

    /// Option `name`'s value as the file writes it (`None`: no such
    /// option).
    pub fn value_text(&self, name: &str) -> Option<String> {
        let word = |s: &str| format!("\"{s}\"");
        Some(match name {
            "hide_bars" => self.hide_bars.to_string(),
            "theme" => word(match self.theme {
                Theme::System => "system",
                Theme::Dark => "dark",
                Theme::Light => "light",
            }),
            "time_format" => word(match self.time_format {
                TimeFormat::Clock => "clock",
                TimeFormat::Relative => "relative",
            }),
            "project_names" => word(self.project_names.as_str()),
            "redact_secrets" => self.redact_secrets.to_string(),
            "poll_interval_ms" => self.poll_interval_ms.to_string(),
            "profile_seconds" => self.profile_seconds.to_string(),
            "profile_own_packages" => word(&self.profile_own_packages.join(", ")),
            "profile_step_labels" => word(&self.profile_step_labels.join(", ")),
            "profile_step_functions" => word(&self.profile_step_functions.join(", ")),
            "shell_proxy_at_start" => word(match self.shell_proxy_at_start {
                ShellProxyAtStart::Last => "last",
                ShellProxyAtStart::Off => "off",
            }),
            _ => return None,
        })
    }

    /// The options whose values differ between `self` and `other`.
    pub fn changed(&self, other: &Config) -> Vec<&'static str> {
        OPTIONS
            .iter()
            .filter(|o| self.value_text(o.name) != other.value_text(o.name))
            .map(|o| o.name)
            .collect()
    }
}

/// Read a config file's text. Lines earwig cannot read are listed in
/// [`Loaded::problems`] and leave their option at its default; a later
/// line for the same option wins.
pub fn parse(text: &str) -> Loaded {
    let mut out = Loaded::default();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut problems = Vec::new();
        if let Some((name, value, _)) = split_line(line) {
            match parse_value(value) {
                None => problems.push(format!(
                    "{name}: {value:?} is not a value (true, false, a number or \"text\")"
                )),
                Some(v) => {
                    if let Err(why) = out.config.apply(name, &v) {
                        problems.push(if why.ends_with("is not an earwig option") {
                            why
                        } else {
                            format!("{name}: {why}")
                        });
                    }
                }
            }
        } else {
            let shown: String = line.chars().take(60).collect();
            problems.push(format!("{shown:?} is not name = value"));
        }
        for why in problems {
            out.note(i + 1, line, why);
        }
    }
    out
}

impl Loaded {
    /// Keep a problem, or count it once [`MAX_PROBLEMS`] are kept.
    fn note(&mut self, line: usize, text: &str, why: String) {
        if self.problems.len() >= MAX_PROBLEMS {
            self.more += 1;
            return;
        }
        self.problems.push(Problem {
            line,
            text: text.chars().take(MAX_PROBLEM_TEXT).collect(),
            why,
        });
    }
}

/// Read the file at `path`. No file, or one that cannot be read: the
/// defaults (a file that cannot be read says so as its problem).
pub fn load(path: &Path) -> Loaded {
    use std::io::Read;
    let read = std::fs::File::open(path).and_then(|f| {
        let mut bytes = Vec::new();
        f.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
        Ok(bytes)
    });
    match read {
        Ok(mut bytes) => {
            let too_big = bytes.len() as u64 > MAX_FILE_BYTES;
            bytes.truncate(MAX_FILE_BYTES as usize);
            let mut l = parse(&String::from_utf8_lossy(&bytes));
            if too_big {
                let lines = bytes.iter().filter(|b| **b == b'\n').count();
                l.note(
                    lines + 1,
                    "",
                    format!(
                        "the file is over {} KiB: the rest is not read",
                        MAX_FILE_BYTES / 1024
                    ),
                );
            }
            l
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Loaded::default(),
        Err(e) => {
            let mut l = Loaded::default();
            l.note(0, "", format!("cannot read it: {e}"));
            l
        }
    }
}

/// `text` with option `name` set to `value` (TOML text, as
/// [`Config::value_text`] gives it), every other line untouched:
///
/// - the last line that sets it is rewritten in place (its indent and a
///   trailing comment kept);
/// - else a line is added right under its commented default
///   (`# name = ...`), which stays;
/// - else it is added at the end.
pub fn set_value(text: &str, name: &str, value: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let sets = |l: &str| {
        let t = l.trim();
        !t.starts_with('#') && split_line(t).is_some_and(|(n, _, _)| n == name)
    };
    let commented = |l: &str| {
        l.trim()
            .strip_prefix('#')
            .and_then(|rest| split_line(rest.trim()))
            .is_some_and(|(n, _, _)| n == name)
    };
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    if let Some(i) = lines.iter().rposition(|l| sets(l)) {
        // Only the value's characters change: the spacing round it and
        // its comment stay as the user wrote them.
        let l = lines[i];
        if let Some((_, old, _)) = split_line(l) {
            // `old` is a slice of `l`: where it starts in it.
            let at = old.as_ptr() as usize - l.as_ptr() as usize;
            out[i] = format!("{}{value}{}", &l[..at], &l[at + old.len()..]);
        }
        return out.concat();
    }
    let new_line = format!("{name} = {value}\n");
    if let Some(i) = lines.iter().position(|l| commented(l)) {
        if !out[i].ends_with('\n') {
            out[i].push('\n');
        }
        out.insert(i + 1, new_line);
        return out.concat();
    }
    let mut s = out.concat();
    if !s.is_empty() && !s.ends_with('\n') {
        s.push('\n');
    }
    s.push_str(&new_line);
    s
}

/// Write `text` to `path` through a temporary file in the same folder
/// (a reader never sees half a file), making the folder if needed.
fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("toml.tmp-{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Write the template at `path` unless a file is there already. Returns
/// whether it wrote one.
pub fn ensure_template(path: &Path) -> std::io::Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    write_atomic(path, &template())?;
    Ok(true)
}

/// Set option `name` to `value` in the file at `path` ([`set_value`];
/// the template first when there is no file), leaving every other line.
pub fn write_value(path: &Path, name: &str, value: &str) -> std::io::Result<()> {
    let text = match std::fs::read(path) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => template(),
        Err(e) => return Err(e),
    };
    let new = set_value(&text, name, value);
    if new == text && path.exists() {
        return Ok(());
    }
    write_atomic(path, &new)
}

/// What identifies a version of the file cheaply: its length and
/// modification time (`None`: no file).
pub fn stamp(path: &Path) -> Option<(u64, std::time::SystemTime)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_holds_every_option_commented_at_its_default() {
        let t = template();
        let d = Config::default();
        for o in OPTIONS {
            let want = format!("# {} = {}", o.name, o.default);
            assert!(
                t.lines().any(|l| l.starts_with(&want)),
                "no commented default for {}:\n{t}",
                o.name
            );
            // The default written is the default used.
            assert_eq!(
                d.value_text(o.name).as_deref(),
                Some(o.default),
                "{}",
                o.name
            );
        }
        // Commented out: reading it gives the defaults, with no problems.
        assert_eq!(parse(&t), Loaded::default());
        // Uncommenting every line still gives the defaults.
        let open: String = t
            .lines()
            .map(|l| match l.strip_prefix("# ") {
                Some(rest) if OPTIONS.iter().any(|o| rest.starts_with(o.name)) => rest,
                _ => l,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(parse(&open), Loaded::default(), "{open}");
    }

    #[test]
    fn values_are_read_and_bad_lines_are_ignored_with_one_message() {
        let l = parse(
            "theme = \"dark\"  # mine\n\
             hide_bars = true\n\
             poll_interval_ms = 1_000\n\
             time_format = 'relative'\n",
        );
        assert!(l.problems.is_empty(), "{:?}", l.problems);
        assert_eq!(l.config.theme, Theme::Dark);
        assert!(l.config.hide_bars);
        assert_eq!(l.config.poll_interval_ms, 1000);
        assert_eq!(l.config.time_format, TimeFormat::Relative);

        let l = parse("hide_bars = true\ntheme = \"purple\"\n");
        assert!(l.config.hide_bars);
        assert_eq!(l.config.theme, Theme::System);
        assert_eq!(
            l.message().unwrap(),
            "config.toml line 2 ignored (theme: \"purple\" is not system, dark, or light); \
             that option keeps its default."
        );

        let l = parse("[window]\nprofile_seconds = 999\ncolour = 1\nredact_secrets = yes\n");
        assert_eq!(l.problems.len(), 4, "{:?}", l.problems);
        assert_eq!(l.config, Config::default());
        assert_eq!(
            l.message().unwrap(),
            "config.toml lines 1, 2, 3, 4 ignored (\"[window]\" is not name = value, and \
             more); those options keep their defaults."
        );
        assert!(l.problems[1].why.contains("999 is not 1-300"));
        assert!(l.problems[2].why.contains("colour is not an earwig option"));

        // A file of garbage still gives one short line, and keeps only
        // the first problems.
        let l = parse(&"what\n".repeat(400));
        assert_eq!(
            (l.problems.len(), l.more),
            (MAX_PROBLEMS, 400 - MAX_PROBLEMS)
        );
        assert_eq!(
            l.message().unwrap(),
            "config.toml lines 1, 2, 3, 4, 5, 395 more ignored (\"what\" is not name = value, \
             and more); those options keep their defaults."
        );
    }

    #[test]
    fn set_value_changes_one_line_and_keeps_the_rest() {
        let t = template();
        // Under its commented default; nothing else moves.
        let s = set_value(&t, "theme", "\"dark\"");
        assert_eq!(parse(&s).config.theme, Theme::Dark);
        let removed: Vec<&str> = t.lines().filter(|l| !s.lines().any(|x| x == *l)).collect();
        assert!(removed.is_empty(), "{removed:?}");
        let added: Vec<&str> = s.lines().filter(|l| !t.lines().any(|x| x == *l)).collect();
        assert_eq!(added, ["theme = \"dark\""]);
        let at = s.lines().position(|l| l == "theme = \"dark\"").unwrap();
        assert!(s.lines().nth(at - 1).unwrap().starts_with("# theme = "));

        // An existing line is changed in place: only the value's
        // characters, the spacing and the comment as they were.
        let user = "# mine\n\n  theme   =  \"light\"   # for the day\nhide_bars = true\n";
        let s = set_value(user, "theme", "\"dark\"");
        assert_eq!(
            s,
            "# mine\n\n  theme   =  \"dark\"   # for the day\nhide_bars = true\n"
        );
        // A line with no newline at the end, a value with `#` in quotes.
        assert_eq!(
            set_value("theme = \"a#b\"", "theme", "\"light\""),
            "theme = \"light\""
        );
        // An option with no line at all goes at the end.
        let s = set_value("hide_bars = true", "theme", "\"dark\"");
        assert_eq!(s, "hide_bars = true\ntheme = \"dark\"\n");
    }

    #[test]
    fn write_value_creates_the_template_then_edits_one_line() {
        let dir = std::env::temp_dir().join(format!("earwig-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join(FILE_NAME);
        assert_eq!(load(&p), Loaded::default());
        write_value(&p, "hide_bars", "true").unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.starts_with("# earwig configuration"), "{text}");
        assert!(load(&p).config.hide_bars);
        assert!(!ensure_template(&p).unwrap(), "an existing file is kept");
        // A user's file: only the one line changes.
        std::fs::write(&p, "# my notes\nhide_bars = true # x\ntheme = \"purple\"\n").unwrap();
        write_value(&p, "hide_bars", "false").unwrap();
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "# my notes\nhide_bars = false # x\ntheme = \"purple\"\n"
        );
        // A huge file: only its start is read, and it says so.
        let mut big = "hide_bars = true\n".to_string();
        big.push_str(&"# padding padding padding padding\n".repeat(10_000));
        assert!(big.len() as u64 > MAX_FILE_BYTES);
        std::fs::write(&p, &big).unwrap();
        let l = load(&p);
        assert!(l.config.hide_bars);
        assert_eq!(l.problems.len(), 1, "{:?}", l.problems);
        assert!(
            l.problems[0].why.contains("over 256 KiB"),
            "{:?}",
            l.problems
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn step_labels_are_names_that_are_not_secrets() {
        let l = parse("profile_step_labels = \"node_id, step\"\n");
        assert!(l.problems.is_empty(), "{:?}", l.problems);
        assert_eq!(l.config.profile_step_labels, ["node_id", "step"]);
        for bad in ["api_token", "password", "node id", "9lives"] {
            let l = parse(&format!("profile_step_labels = \"{bad}\"\n"));
            assert_eq!(l.problems.len(), 1, "{bad}");
            assert!(l.config.profile_step_labels.is_empty());
        }
    }

    #[test]
    fn step_functions_are_qualified_names() {
        let l = parse(
            "profile_step_functions = \"call_node.<locals>.run, app.flow:run_*,, call_node.<locals>.run\"\n",
        );
        assert!(l.problems.is_empty(), "{:?}", l.problems);
        assert_eq!(
            l.config.profile_step_functions,
            ["call_node.<locals>.run", "app.flow:run_*"]
        );
        // Written back, it reads the same.
        let s = set_value(
            &template(),
            "profile_step_functions",
            &l.config.value_text("profile_step_functions").unwrap(),
        );
        assert_eq!(
            parse(&s).config.profile_step_functions,
            l.config.profile_step_functions
        );
        for bad in ["run()", "a:b:c", "x y", ":run", "os.system;rm"] {
            let l = parse(&format!("profile_step_functions = \"{bad}\"\n"));
            assert_eq!(l.problems.len(), 1, "{bad}");
            assert!(l.config.profile_step_functions.is_empty());
        }
        // The template has it, commented, at its default.
        assert!(template().contains("# profile_step_functions = \"\""));
    }

    #[test]
    fn own_packages_are_a_quoted_list() {
        let l =
            parse("profile_own_packages = \"cfaas_engine, node_*,, @acme/steps , cfaas_engine\"\n");
        assert!(l.problems.is_empty(), "{:?}", l.problems);
        assert_eq!(
            l.config.profile_own_packages,
            ["cfaas_engine", "node_*", "@acme/steps"]
        );
        assert_eq!(
            l.config.value_text("profile_own_packages").unwrap(),
            "\"cfaas_engine, node_*, @acme/steps\""
        );
        // Written back, it reads the same.
        let s = set_value(
            &template(),
            "profile_own_packages",
            &l.config.value_text("profile_own_packages").unwrap(),
        );
        assert_eq!(parse(&s).config, l.config);
        let bad = parse("profile_own_packages = \"a b\"\nprofile_own_packages = true\n");
        assert_eq!(bad.problems.len(), 2, "{:?}", bad.problems);
        assert!(bad.config.profile_own_packages.is_empty());
        let many: Vec<String> = (0..=MAX_OWN_PACKAGES).map(|i| format!("p{i}")).collect();
        let l = parse(&format!("profile_own_packages = \"{}\"\n", many.join(",")));
        assert!(
            l.problems[0].why.contains("more than 64"),
            "{:?}",
            l.problems
        );
    }
}
