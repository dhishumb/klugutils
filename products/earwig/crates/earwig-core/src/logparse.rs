//! Turn log lines into level / time / source / message.
//!
//! Understood shapes, tried in order:
//! - JSON objects (`{"level":"info","msg":"..."}`, tracing-subscriber's
//!   `fields.message`, pino/bunyan numeric levels, Serilog `@l`/`@m`).
//! - logfmt (`time=... level=warn msg="disk low" free=10`).
//! - Text with a level word near the start: `INFO msg`, `[WARN] msg`,
//!   `2024-01-01T00:00:00Z  INFO my_crate::db: msg`,
//!   `[2024-01-01T00:00:00Z INFO  my_crate] msg` (env_logger),
//!   `2024-01-01 12:00:00,123 - app.db - ERROR - msg` (Python logging),
//!   `WARNING:root:msg` (Python basicConfig).
//!
//! - Rust panics: `thread 'main' panicked at src/main.rs:4:5:` and the
//!   `note: run with `RUST_BACKTRACE=1` ...` line after it are errors.
//!
//! Anything else is kept whole: level unknown, message = the raw line.
//! Web servers' access-log lines are also read as requests
//! ([`parse_access`]: uvicorn, gunicorn, werkzeug, morgan, tower-http,
//! actix, common/combined log format).
//! [`LineParser`] parses a source's lines in order and gives continuation
//! lines (indented stack frames, the lines of a panic message) the level
//! of the line they continue.

use std::collections::BTreeMap;

use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use serde_json::{Map, Value};

use crate::model::{Level, LineFormat, Millis};

pub use crate::accesslog::parse_access;

/// A parsed line, before a session gives it an id, pid and source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedLine {
    /// Time stated by the line, when it has one earwig can read.
    pub ts_ms: Option<Millis>,
    pub level: Level,
    pub target: Option<String>,
    pub message: String,
    pub fields: BTreeMap<String, String>,
    pub format: LineFormat,
    /// The line without terminal colour codes or line ending.
    pub raw: String,
}

impl ParsedLine {
    fn raw(raw: String) -> ParsedLine {
        ParsedLine {
            ts_ms: None,
            level: Level::Unknown,
            target: None,
            message: raw.clone(),
            fields: BTreeMap::new(),
            format: LineFormat::Raw,
            raw,
        }
    }
}

const LEVEL_KEYS: &[&str] = &[
    "level",
    "lvl",
    "severity",
    "levelname",
    "loglevel",
    "log.level",
    "@l",
    "level_name",
];
const MESSAGE_KEYS: &[&str] = &["msg", "message", "@m", "@mt", "event", "text", "log"];
const TIME_KEYS: &[&str] = &[
    "time",
    "timestamp",
    "ts",
    "@timestamp",
    "@t",
    "t",
    "datetime",
    "asctime",
];
const TARGET_KEYS: &[&str] = &[
    "target",
    "logger",
    "logger_name",
    "module",
    "component",
    "caller",
    "name",
];

/// Parse one line from a file or a process's output.
pub fn parse_line(line: &str) -> ParsedLine {
    let raw = strip_ansi(line.trim_end_matches(['\n', '\r']));
    let t = raw.trim();
    if t.starts_with('{')
        && let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(t)
    {
        return parse_json(obj, raw.clone());
    }
    if is_rust_panic(t) || is_rust_panic_note(t) {
        return ParsedLine {
            level: Level::Error,
            message: t.to_string(),
            format: LineFormat::Text,
            ..ParsedLine::raw(raw)
        };
    }
    if let Some(p) = parse_logfmt(t, &raw) {
        return p;
    }
    if let Some(p) = parse_text(t, &raw) {
        return p;
    }
    ParsedLine::raw(raw)
}

/// `thread 'main' panicked at src/main.rs:4:5:` (Rust 1.73 and later) or
/// `thread 'main' panicked at 'msg', src/main.rs:4:5` (earlier).
fn is_rust_panic(t: &str) -> bool {
    t.starts_with("thread '") && t.contains("' panicked at ")
}

/// The note Rust prints at the end of a panic message.
fn is_rust_panic_note(t: &str) -> bool {
    t.starts_with("note: run with `RUST_BACKTRACE=")
        || t.starts_with("note: Some details are omitted, run with `RUST_BACKTRACE=")
}

/// Cargo's right-aligned status lines (`   Compiling foo v0.1.0`,
/// `    Finished ...`): indented, but their own lines, not a
/// continuation of the warning before them.
fn is_cargo_status(t: &str) -> bool {
    const VERBS: &[&str] = &[
        "Adding",
        "Archiving",
        "Blocking",
        "Building",
        "Checking",
        "Compiling",
        "Documenting",
        "Downloaded",
        "Downloading",
        "Fetching",
        "Finished",
        "Fresh",
        "Installed",
        "Installing",
        "Locking",
        "Packaging",
        "Removed",
        "Replacing",
        "Running",
        "Updating",
        "Uploading",
        "Verifying",
        "Waiting",
    ];
    t.split_once(' ')
        .is_some_and(|(verb, _)| VERBS.contains(&verb))
}

/// Parses the lines of one source in order. Continuation lines get the
/// level and target of the line they continue: indented lines (stack
/// frames) after any line, and every unparsed line of a Rust panic
/// message up to its `note:` line.
#[derive(Clone, Debug, Default)]
pub struct LineParser {
    last: Option<(Level, Option<String>)>,
    /// Lines left that may still belong to a panic message.
    in_panic: u16,
}

/// A panic message (with its backtrace) longer than this many lines ends
/// anyway: later unparsed lines are the program's own output again.
const PANIC_LINES: u16 = 200;

impl LineParser {
    pub fn new() -> LineParser {
        LineParser::default()
    }

    /// Parse the next line of the source.
    pub fn parse(&mut self, line: &str) -> ParsedLine {
        self.follow(parse_line(line))
    }

    /// Apply the continuation rules to a line parsed some other way (the
    /// unified log's entries).
    pub fn follow(&mut self, mut p: ParsedLine) -> ParsedLine {
        let blank = p.raw.trim().is_empty();
        let indented = p.raw.starts_with(' ') || p.raw.starts_with('\t');
        let unparsed = p.format == LineFormat::Raw;
        let t = p.raw.trim();
        let panic_line = self.in_panic > 0 && !blank && (unparsed || is_rust_panic_note(t));
        if (unparsed && indented && !blank && !is_cargo_status(t)) || panic_line {
            if let Some((level, target)) = &self.last {
                p.level = *level;
                p.target = target.clone();
            }
            self.in_panic = if is_rust_panic_note(t) {
                0
            } else {
                self.in_panic.saturating_sub(1)
            };
        } else {
            self.in_panic = if is_rust_panic(t) { PANIC_LINES } else { 0 };
            self.last = Some((p.level, p.target.clone()));
        }
        p
    }
}

/// Remove ANSI escape sequences (colours, cursor moves).
pub fn strip_ansi(s: &str) -> String {
    if !s.contains('\x1b') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                // CSI: parameters then one final byte in @..~
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                // OSC: up to BEL or ESC \
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        chars.next();
                        break;
                    }
                }
            }
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}

fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn level_from_value(v: &Value) -> Option<Level> {
    match v {
        Value::String(s) => Level::parse_word(s, true),
        Value::Number(n) => n.as_i64().and_then(Level::from_number),
        _ => None,
    }
}

/// Seconds, milliseconds or microseconds since the epoch, by magnitude.
fn epoch_to_ms(x: f64) -> Option<Millis> {
    if !x.is_finite() || x <= 0.0 {
        return None;
    }
    let ms = if x < 1e11 {
        x * 1000.0
    } else if x < 1e14 {
        x
    } else if x < 1e17 {
        x / 1000.0
    } else {
        x / 1_000_000.0
    };
    Some(ms as Millis)
}

fn time_from_value(v: &Value) -> Option<Millis> {
    match v {
        Value::String(s) => parse_timestamp(s),
        Value::Number(n) => n.as_f64().and_then(epoch_to_ms),
        _ => None,
    }
}

fn parse_json(mut obj: Map<String, Value>, raw: String) -> ParsedLine {
    // tracing-subscriber puts the message and fields under "fields".
    if let Some(Value::Object(inner)) = obj.remove("fields") {
        for (k, v) in inner {
            obj.entry(k).or_insert(v);
        }
    }
    let mut take = |keys: &[&str]| -> Option<(String, Value)> {
        let k = keys.iter().find(|k| obj.contains_key(**k))?;
        obj.remove_entry(*k)
    };
    let level = take(LEVEL_KEYS)
        .and_then(|(_, v)| level_from_value(&v))
        .unwrap_or(Level::Unknown);
    let message = take(MESSAGE_KEYS).map(|(_, v)| value_text(&v));
    let ts_ms = take(TIME_KEYS).and_then(|(_, v)| time_from_value(&v));
    let target = take(TARGET_KEYS)
        .map(|(_, v)| value_text(&v))
        .filter(|s| !s.is_empty());
    let fields: BTreeMap<String, String> =
        obj.into_iter().map(|(k, v)| (k, value_text(&v))).collect();
    let message = message.unwrap_or_else(|| {
        if fields.is_empty() {
            raw.clone()
        } else {
            fields
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" ")
        }
    });
    ParsedLine {
        ts_ms,
        level,
        target,
        message,
        fields,
        format: LineFormat::Json,
        raw,
    }
}

/// Split a logfmt line into pairs. `None` when a token is not `key=value`.
fn logfmt_pairs(s: &str) -> Option<Vec<(String, String)>> {
    let mut pairs = Vec::new();
    let mut chars = s.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }
        let mut key = String::new();
        while let Some(&c) = chars.peek() {
            if c == '=' || c.is_whitespace() {
                break;
            }
            if c == '"' {
                return None;
            }
            key.push(c);
            chars.next();
        }
        let mut value = String::new();
        if chars.peek() != Some(&'=') {
            return None;
        }
        {
            chars.next();
            if chars.peek() == Some(&'"') {
                chars.next();
                let mut closed = false;
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => {
                            if let Some(n) = chars.next() {
                                value.push(match n {
                                    'n' => '\n',
                                    't' => '\t',
                                    other => other,
                                });
                            }
                        }
                        '"' => {
                            closed = true;
                            break;
                        }
                        c => value.push(c),
                    }
                }
                if !closed {
                    return None;
                }
            } else {
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() {
                        break;
                    }
                    value.push(c);
                    chars.next();
                }
            }
        }
        if key.is_empty() {
            return None;
        }
        pairs.push((key, value));
    }
    Some(pairs)
}

fn parse_logfmt(t: &str, raw: &str) -> Option<ParsedLine> {
    if !t.contains('=') {
        return None;
    }
    let pairs = logfmt_pairs(t)?;
    let known = pairs.iter().any(|(k, _)| {
        LEVEL_KEYS.contains(&k.as_str())
            || MESSAGE_KEYS.contains(&k.as_str())
            || TIME_KEYS.contains(&k.as_str())
    });
    // Every token must be key=value (a sentence with one `=` in it is not
    // logfmt), and at least one key must be a well-known one.
    if pairs.len() < 2 || !known {
        return None;
    }
    let mut map: BTreeMap<String, String> = pairs.into_iter().collect();
    let mut take = |keys: &[&str]| keys.iter().find_map(|k| map.remove(*k));
    let level = take(LEVEL_KEYS)
        .and_then(|v| Level::parse_word(&v, true))
        .unwrap_or(Level::Unknown);
    let message = take(MESSAGE_KEYS);
    let ts_ms = take(TIME_KEYS)
        .and_then(|v| parse_timestamp(&v).or_else(|| v.parse::<f64>().ok().and_then(epoch_to_ms)));
    let target = take(TARGET_KEYS).filter(|s| !s.is_empty());
    let message = message.unwrap_or_else(|| {
        map.iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(" ")
    });
    Some(ParsedLine {
        ts_ms,
        level,
        target,
        message,
        fields: map,
        format: LineFormat::Logfmt,
        raw: raw.to_string(),
    })
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

fn strip_wrappers(tok: &str) -> &str {
    tok.trim_start_matches(['[', '(', '<'])
        .trim_end_matches([':', '|', ',', ';'])
        .trim_end_matches([']', ')', '>'])
        .trim_end_matches(':')
}

fn is_timestamp_token(tok: &str) -> bool {
    let t = tok
        .trim_start_matches('[')
        .trim_end_matches([']', ',', ':']);
    let Some(first) = t.chars().next() else {
        return false;
    };
    if !first.is_ascii_digit() {
        return false;
    }
    let digits = t.chars().filter(|c| c.is_ascii_digit()).count();
    let seps = t.chars().any(|c| matches!(c, '-' | ':' | '/' | 'T'));
    digits >= 4
        && seps
        && t.chars().all(|c| {
            c.is_ascii_digit() || matches!(c, '-' | ':' | '/' | '.' | ',' | 'T' | 'Z' | '+')
        })
}

fn is_separator(tok: &str) -> bool {
    matches!(tok, "-" | "--" | "|" | ":" | "::" | "—" | ">" | "=>")
}

/// Where a level word sits in a line and how it was written.
fn level_token(tok: &str) -> Option<(Level, bool)> {
    let bracketed = tok.starts_with('[') || tok.starts_with('<') || tok.starts_with('(');
    let colon = tok.ends_with(':');
    let word = strip_wrappers(tok);
    // `WARNING:root:message` (Python basicConfig)
    if let Some((head, _)) = word.split_once(':')
        && head.chars().all(|c| c.is_ascii_uppercase())
        && let Some(l) = Level::parse_word(head, false)
    {
        return Some((l, true));
    }
    let level = Level::parse_word(word, false)?;
    let upper = word.chars().all(|c| c.is_ascii_uppercase());
    Some((level, upper || bracketed || colon))
}

fn parse_text(t: &str, raw: &str) -> Option<ParsedLine> {
    let tokens: Vec<&str> = t.split_whitespace().collect();
    let mut ts_parts: Vec<&str> = Vec::new();
    let mut others: Vec<&str> = Vec::new();
    let mut i = 0;
    // `Dec 18 19:24:44` (syslog)
    if tokens.len() > 3
        && MONTHS.contains(&tokens[0].to_ascii_lowercase().as_str())
        && tokens[1].chars().all(|c| c.is_ascii_digit())
        && is_timestamp_token(tokens[2])
    {
        i = 3;
    }
    let found = loop {
        let tok = *tokens.get(i)?;
        if i >= 8 {
            return None;
        }
        if is_timestamp_token(tok) {
            ts_parts.push(tok);
        } else if is_separator(tok) {
        } else if let Some((level, strong)) = level_token(tok) {
            // A plain lowercase word only counts right at the start
            // ("info started"), not mid-sentence ("connected to info server").
            if strong || others.is_empty() {
                break (level, tok);
            }
            others.push(tok);
        } else {
            others.push(tok);
            if others.len() > 2 {
                return None;
            }
        }
        i += 1;
    };
    let (level, level_tok) = found;

    // The message is everything after the level token, in the original
    // spacing; `WARNING:root:msg` carries target and message inside it.
    let after_level = {
        let pos = token_end(t, &tokens, i);
        &t[pos..]
    };
    let mut target: Option<String> = others
        .last()
        .map(|o| strip_wrappers(o).to_string())
        .filter(|s| s.chars().any(|c| c.is_alphabetic()));
    let mut rest = after_level.trim_start();

    if let Some(colon) = level_tok.find(':')
        && colon + 1 < level_tok.len()
    {
        // WARNING:root:msg → target "root", message "msg"
        let tail = &level_tok[colon + 1..];
        let joined = if rest.is_empty() {
            tail.to_string()
        } else {
            format!("{tail} {rest}")
        };
        let (tgt, msg) = joined.split_once(':').unwrap_or(("", joined.as_str()));
        if !tgt.is_empty() {
            target = Some(tgt.to_string());
        }
        return Some(text_line(
            ts_parts,
            level,
            target,
            msg.trim().to_string(),
            raw,
        ));
    }

    // Skip separators right after the level ("INFO -- : msg", "ERROR - msg").
    loop {
        let next = rest.split_whitespace().next().unwrap_or("");
        if !next.is_empty() && is_separator(next) {
            rest = rest[next.len()..].trim_start();
        } else {
            break;
        }
    }
    // A module/target right after the level: `INFO my_crate::db: msg` or
    // env_logger's `INFO  my_crate] msg`.
    if let Some(next) = rest.split_whitespace().next() {
        let ends = next.ends_with(':') || next.ends_with(']');
        let core = next.trim_end_matches([':', ']']);
        let looks_like_module = !core.is_empty()
            && core.chars().all(|c| {
                c.is_alphanumeric()
                    || matches!(c, '_' | ':' | '.' | '/' | '-' | '{' | '}' | '=' | '<' | '>')
            });
        if ends && looks_like_module && rest.len() > next.len() {
            target = Some(core.to_string());
            rest = rest[next.len()..].trim_start();
        }
    }
    let mut line = text_line(ts_parts, level, target, rest.to_string(), raw);
    line.fields = trailing_fields(rest);
    Some(line)
}

/// The `key=value` pairs that end a text line, as `tracing`'s default
/// format and many others write them (`prompt done agent=a ms=9647`).
/// Values are unquoted words, quoted strings, or comma lists
/// (`agents=a, b, c`). Empty when the line does not end in pairs. The
/// message keeps them too: this only makes them filterable fields.
fn trailing_fields(text: &str) -> BTreeMap<String, String> {
    let starts = text
        .char_indices()
        .filter(|&(i, c)| {
            (i == 0 || text[..i].ends_with(char::is_whitespace))
                && (c.is_ascii_alphabetic() || c == '_')
        })
        .map(|(i, _)| i)
        .take(64);
    for i in starts {
        if let Some(pairs) = field_run(&text[i..]) {
            return pairs.into_iter().collect();
        }
    }
    BTreeMap::new()
}

/// `text` as nothing but `key=value` pairs.
fn field_run(text: &str) -> Option<Vec<(String, String)>> {
    let mut pairs = Vec::new();
    let mut rest = text.trim_end();
    while !rest.is_empty() {
        let eq = rest.find('=')?;
        let key = &rest[..eq];
        let ident = key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
        if key.is_empty() || !ident {
            return None;
        }
        rest = &rest[eq + 1..];
        let value;
        if let Some(q) = rest.strip_prefix('"') {
            // A quoted value: up to the closing quote, `\"` escaped.
            let mut out = String::new();
            let mut chars = q.char_indices();
            let mut end = None;
            while let Some((j, c)) = chars.next() {
                match c {
                    '\\' => {
                        if let Some((_, n)) = chars.next() {
                            out.push(n);
                        }
                    }
                    '"' => {
                        end = Some(j + 1);
                        break;
                    }
                    c => out.push(c),
                }
            }
            rest = &q[end?..];
            if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
                return None;
            }
            value = out;
        } else {
            // Words; one ending in a comma continues the value.
            let mut end = 0;
            loop {
                let word_end = rest[end..]
                    .find(char::is_whitespace)
                    .map_or(rest.len(), |k| end + k);
                let word = &rest[end..word_end];
                let next = rest[word_end..].trim_start();
                let continues = word.ends_with(',')
                    && !next.is_empty()
                    && !next.split_whitespace().next().unwrap_or("").contains('=');
                end = word_end;
                if !continues {
                    break;
                }
                end = rest.len() - next.len();
            }
            value = rest[..end].to_string();
            rest = &rest[end..];
        }
        pairs.push((key.to_string(), value));
        rest = rest.trim_start();
    }
    (!pairs.is_empty()).then_some(pairs)
}

fn text_line(
    ts_parts: Vec<&str>,
    level: Level,
    target: Option<String>,
    message: String,
    raw: &str,
) -> ParsedLine {
    let ts = ts_parts
        .iter()
        .map(|p| p.trim_start_matches('[').trim_end_matches([']', ',', ':']))
        .collect::<Vec<_>>()
        .join(" ");
    ParsedLine {
        ts_ms: if ts.is_empty() {
            None
        } else {
            parse_timestamp(&ts)
        },
        level,
        target,
        message,
        fields: BTreeMap::new(),
        format: LineFormat::Text,
        raw: raw.to_string(),
    }
}

/// Byte offset in `t` just past token `idx` of `tokens` (split on
/// whitespace).
fn token_end(t: &str, tokens: &[&str], idx: usize) -> usize {
    let mut pos = 0;
    for (n, tok) in tokens.iter().enumerate() {
        let start = pos + t[pos..].find(tok).unwrap_or(0);
        pos = start + tok.len();
        if n == idx {
            break;
        }
    }
    pos
}

/// Parse the timestamp shapes logs commonly use. Times without a zone are
/// taken as local time. Returns `None` for time-of-day only.
pub fn parse_timestamp(s: &str) -> Option<Millis> {
    let s = s.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return u64::try_from(dt.timestamp_millis()).ok();
    }
    let norm = s.replace(',', ".");
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f%z",
        "%Y-%m-%dT%H:%M:%S%.f%z",
        "%Y-%m-%d %H:%M:%S%.f %z",
    ] {
        if let Ok(dt) = DateTime::parse_from_str(&norm, fmt) {
            return u64::try_from(dt.timestamp_millis()).ok();
        }
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y/%m/%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y/%m/%d %H:%M:%S",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(&norm, fmt) {
            return Local
                .from_local_datetime(&naive)
                .earliest()
                .and_then(|dt| u64::try_from(dt.timestamp_millis()).ok());
        }
    }
    None
}

/// Parse one line of `log stream --style ndjson`. Returns `None` for the
/// banner (`Filtering the log data using ...`) and non-log events.
pub fn parse_oslog(line: &str) -> Option<ParsedLine> {
    let t = line.trim();
    if !t.starts_with('{') {
        return None;
    }
    let Value::Object(obj) = serde_json::from_str::<Value>(t).ok()? else {
        return None;
    };
    let event_type = obj.get("eventType").and_then(Value::as_str).unwrap_or("");
    if !event_type.is_empty() && event_type != "logEvent" {
        return None;
    }
    let level = match obj.get("messageType").and_then(Value::as_str).unwrap_or("") {
        "Debug" => Level::Debug,
        "Info" => Level::Info,
        "Default" => Level::Notice,
        "Error" => Level::Error,
        "Fault" => Level::Fatal,
        _ => Level::Unknown,
    };
    let message = obj
        .get("eventMessage")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let ts_ms = obj
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(parse_timestamp);
    let s = |k: &str| {
        obj.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let target = match (s("subsystem"), s("category")) {
        (Some(sub), Some(cat)) => Some(format!("{sub}:{cat}")),
        (Some(sub), None) => Some(sub),
        _ => s("senderImagePath").map(|p| p.rsplit('/').next().unwrap_or(&p).to_string()),
    };
    let mut fields = BTreeMap::new();
    for k in ["processID", "threadID", "senderImagePath"] {
        if let Some(v) = obj.get(k) {
            fields.insert(k.to_string(), value_text(v));
        }
    }
    Some(ParsedLine {
        ts_ms,
        level,
        target,
        raw: message.clone(),
        message,
        fields,
        format: LineFormat::OsLog,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(line: &str) -> ParsedLine {
        parse_line(line)
    }

    #[test]
    fn json_lines() {
        let l = p(
            r#"{"level":"warn","msg":"disk low","time":"2024-05-01T10:00:00Z","logger":"storage","free_mb":12}"#,
        );
        assert_eq!(l.format, LineFormat::Json);
        assert_eq!(l.level, Level::Warn);
        assert_eq!(l.message, "disk low");
        assert_eq!(l.target.as_deref(), Some("storage"));
        assert_eq!(l.ts_ms, Some(1_714_557_600_000));
        assert_eq!(l.fields.get("free_mb").map(String::as_str), Some("12"));

        // tracing-subscriber JSON
        let l = p(
            r#"{"timestamp":"2024-05-01T10:00:00.250Z","level":"ERROR","fields":{"message":"query failed","rows":0},"target":"app::db"}"#,
        );
        assert_eq!(l.level, Level::Error);
        assert_eq!(l.message, "query failed");
        assert_eq!(l.target.as_deref(), Some("app::db"));
        assert_eq!(l.ts_ms, Some(1_714_557_600_250));
        assert_eq!(l.fields.get("rows").map(String::as_str), Some("0"));

        // pino / bunyan: numeric level, epoch millis
        let l = p(r#"{"level":30,"time":1714557600000,"pid":1,"hostname":"h","msg":"listening"}"#);
        assert_eq!(l.level, Level::Info);
        assert_eq!(l.ts_ms, Some(1_714_557_600_000));
        assert_eq!(l.message, "listening");

        // no message key: fields become the message
        let l = p(r#"{"severity":"debug","a":1}"#);
        assert_eq!(l.level, Level::Debug);
        assert_eq!(l.message, "a=1");

        // a JSON array is not a log object
        assert_eq!(p("[1,2,3]").format, LineFormat::Raw);
    }

    #[test]
    fn logfmt_lines() {
        let l =
            p(r#"time=2024-05-01T10:00:00Z level=info msg="request done" status=200 path=/api"#);
        assert_eq!(l.format, LineFormat::Logfmt);
        assert_eq!(l.level, Level::Info);
        assert_eq!(l.message, "request done");
        assert_eq!(l.ts_ms, Some(1_714_557_600_000));
        assert_eq!(l.fields.get("status").map(String::as_str), Some("200"));
        assert_eq!(l.fields.get("path").map(String::as_str), Some("/api"));

        let l = p(r#"lvl=eror msg="it \"broke\"" module=worker"#);
        assert_eq!(l.level, Level::Error);
        assert_eq!(l.message, r#"it "broke""#);
        assert_eq!(l.target.as_deref(), Some("worker"));

        // a sentence containing `=` is not logfmt
        let l = p("set x=1 for the next run");
        assert_eq!(l.format, LineFormat::Raw);
    }

    #[test]
    fn level_msg_text_lines() {
        let l = p("INFO server started on :8080");
        assert_eq!(
            (l.level, l.message.as_str()),
            (Level::Info, "server started on :8080")
        );
        assert_eq!(l.format, LineFormat::Text);

        let l = p("[WARN] cache miss ratio high");
        assert_eq!(
            (l.level, l.message.as_str()),
            (Level::Warn, "cache miss ratio high")
        );

        let l = p("error: could not open config");
        assert_eq!(
            (l.level, l.message.as_str()),
            (Level::Error, "could not open config")
        );

        // tracing default format
        let l = p("2024-05-01T10:00:00.123456Z  INFO my_app::http: GET /health 200");
        assert_eq!(l.level, Level::Info);
        assert_eq!(l.target.as_deref(), Some("my_app::http"));
        assert_eq!(l.message, "GET /health 200");
        assert_eq!(l.ts_ms, Some(1_714_557_600_123));

        // env_logger
        let l = p("[2024-05-01T10:00:00Z ERROR my_app] boom");
        assert_eq!(l.level, Level::Error);
        assert_eq!(l.target.as_deref(), Some("my_app"));
        assert_eq!(l.message, "boom");

        // Python logging default formatter
        let l = p("2024-05-01 10:00:00,500 - app.db - WARNING - slow query");
        assert_eq!(l.level, Level::Warn);
        assert_eq!(l.target.as_deref(), Some("app.db"));
        assert_eq!(l.message, "slow query");
        assert!(l.ts_ms.is_some());

        // Python basicConfig
        let l = p("WARNING:root:low memory");
        assert_eq!(l.level, Level::Warn);
        assert_eq!(l.target.as_deref(), Some("root"));
        assert_eq!(l.message, "low memory");

        // Rails
        let l = p("I, [2024-05-01T10:00:00.123 #1234]  INFO -- : Started GET \"/\"");
        assert_eq!(l.level, Level::Info);
        assert_eq!(l.message, "Started GET \"/\"");

        // colours are stripped
        let l = p("\x1b[32m INFO\x1b[0m ready");
        assert_eq!(
            (l.level, l.message.as_str(), l.raw.as_str()),
            (Level::Info, "ready", " INFO ready")
        );
    }

    #[test]
    fn trailing_key_values_become_fields() {
        // tracing-subscriber's default format (flowsmith-server's log).
        let l = p(
            "2026-12-19T05:19:58.752873Z  INFO flowsmith_server: prompt agent=aalpaca flow=- chars=32 gateway_ms=\"0.06\"",
        );
        assert_eq!(l.target.as_deref(), Some("flowsmith_server"));
        assert_eq!(
            l.message,
            "prompt agent=aalpaca flow=- chars=32 gateway_ms=\"0.06\""
        );
        let f = |k: &str| l.fields.get(k).map(String::as_str);
        assert_eq!(f("agent"), Some("aalpaca"));
        assert_eq!(f("flow"), Some("-"));
        assert_eq!(f("gateway_ms"), Some("0.06"));
        let l = p(
            "2026-12-19T05:19:42Z  INFO flowsmith_server: agents config=/a b.toml agents=ollama, aalpaca, copilot default=aalpaca",
        );
        // `config=/a` is followed by a plain word: the run starts later.
        assert_eq!(l.fields.get("config"), None);
        assert_eq!(
            l.fields.get("agents").map(String::as_str),
            Some("ollama, aalpaca, copilot")
        );
        assert_eq!(l.fields.get("default").map(String::as_str), Some("aalpaca"));
        // Pairs mid-sentence, or none: no fields.
        assert!(p("INFO set x=1 and go on").fields.is_empty());
        assert!(p("WARN disk almost full").fields.is_empty());
        assert!(p("ERROR bad \"quote x=\"1").fields.is_empty());
        let l = p("INFO done msg=\"two words\" ok=true");
        assert_eq!(l.fields.get("msg").map(String::as_str), Some("two words"));
    }

    #[test]
    fn cargo_output_keeps_its_own_lines() {
        let mut lp = LineParser::new();
        let w = lp.parse("warning: unused variable: `x`");
        assert_eq!(w.level, Level::Warn);
        let at = lp.parse("  --> src/main.rs:2:9");
        assert_eq!(at.level, Level::Warn);
        let note = lp.parse("  = note: `#[warn(unused_variables)]` on by default");
        assert_ne!(note.target.as_deref(), Some("="));
        let done =
            lp.parse("    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.20s");
        assert_eq!(done.level, Level::Unknown);
        let run = lp.parse("     Running `target/debug/flowsmith-server`");
        assert_eq!(run.level, Level::Unknown);
    }

    #[test]
    fn rust_panic_lines_are_errors_and_carry_over() {
        let mut lp = LineParser::new();
        let lines = [
            "2026-12-18T09:41:02.611Z  WARN worker::handler: message 7f3a has no order_id",
            "thread 'main' panicked at src/handler.rs:88:14:",
            "called `Result::unwrap()` on an `Err` value: Json(Error(\"missing field\"))",
            "stack backtrace:",
            "   0: worker::handler::handle",
            "note: Some details are omitted, run with `RUST_BACKTRACE=full` for a verbose backtrace.",
            "plain output after the panic",
        ];
        let got: Vec<Level> = lines.iter().map(|l| lp.parse(l).level).collect();
        assert_eq!(
            got,
            [
                Level::Warn,
                Level::Error,
                Level::Error,
                Level::Error,
                Level::Error,
                Level::Error,
                Level::Unknown
            ]
        );
        // Each line alone: the panic and its note are errors, not NOTICE.
        assert_eq!(
            p("thread 'tokio-runtime-worker' panicked at 'boom', src/x.rs:1:1").level,
            Level::Error
        );
        let note =
            p("note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace");
        assert_eq!((note.level, note.format), (Level::Error, LineFormat::Text));
        // Other `note:` lines keep their reading.
        assert_eq!(p("note: disk is getting full").level, Level::Notice);
        // Indented lines continue whatever came before, as before.
        let mut lp = LineParser::new();
        lp.parse("ERROR db: query failed");
        assert_eq!(lp.parse("    at query (db.js:3:9)").level, Level::Error);
        assert_eq!(lp.parse("unrelated").level, Level::Unknown);
    }

    #[test]
    fn unparsed_lines_keep_raw_text() {
        for line in [
            "connected to info server at 10.0.0.1",
            "hello world",
            "   at com.example.Foo.bar(Foo.java:12)",
            "",
        ] {
            let l = p(line);
            assert_eq!(l.format, LineFormat::Raw, "{line:?}");
            assert_eq!(l.level, Level::Unknown, "{line:?}");
            assert_eq!(l.message, line);
            assert_eq!(l.raw, line);
        }
    }

    #[test]
    fn oslog_ndjson() {
        assert!(
            parse_oslog(r#"Filtering the log data using "processIdentifier == 715""#).is_none()
        );
        let line = r#"{"timezoneName":"","messageType":"Error","eventType":"logEvent","subsystem":"com.example.app","category":"net","processImagePath":"/Applications/App.app/Contents/MacOS/App","senderImagePath":"/usr/lib/libnetwork.dylib","timestamp":"2024-05-01 10:00:00.250000-0400","eventMessage":"connection reset","processID":715,"threadID":99}"#;
        let l = parse_oslog(line).unwrap();
        assert_eq!(l.level, Level::Error);
        assert_eq!(l.message, "connection reset");
        assert_eq!(l.target.as_deref(), Some("com.example.app:net"));
        assert_eq!(l.ts_ms, Some(1_714_572_000_250));
        assert_eq!(l.format, LineFormat::OsLog);
        let activity = r#"{"eventType":"activityCreateEvent","eventMessage":"x"}"#;
        assert!(parse_oslog(activity).is_none());
    }

    #[test]
    fn timestamps() {
        assert_eq!(
            parse_timestamp("2024-05-01T10:00:00Z"),
            Some(1_714_557_600_000)
        );
        assert_eq!(
            parse_timestamp("2024-05-01T12:00:00+02:00"),
            Some(1_714_557_600_000)
        );
        assert!(parse_timestamp("2024-05-01 10:00:00,123").is_some());
        assert!(parse_timestamp("10:00:00").is_none());
    }
}
