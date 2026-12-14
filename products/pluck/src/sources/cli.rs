//! Driving a tool's command line (3.12.0, taken out of the Kludge source
//! for the Issei one). A tree source runs its tool through a `Runner`
//! (the real binary, or a fake in tests), never through a shell, with a
//! timeout; each call is logged as verb, exit code and time, plus the
//! first stderr line of a failure, masked when it looks like it holds a
//! secret; never its output. A `Tool` names whose log prefix and
//! newer-version line a call uses.
//!
//! Also here: finding the binary, an older tool's usage error
//! (`needs_newer`), cleaning what a failed call said, the Ply session
//! listing of an Open … level, and the press-twice confirm.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use crate::command::{self, Failure, Output, Pipe};

/// Most output kept from one call; past it the detail says `… truncated`.
pub const CAP: usize = 1024 * 1024;
/// A second press within this long confirms (a REAL AWS run, a delete, a
/// prod launch).
pub const CONFIRM: Duration = Duration::from_secs(3);

/// Whose calls these are: the log's prefix (`kludge`), the name in a
/// message (`Kludge`), and what an older one's usage error turns into.
pub struct Tool {
    pub log: &'static str,
    pub name: &'static str,
    pub newer: &'static str,
}

/// Runs `tool args…` (or `ply args…`): the real binary, or a fake in
/// tests.
pub trait Runner: Send + Sync {
    fn run(
        &self,
        args: &[String],
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>);

    /// `run` with `input` on stdin (a value to store). The default drops
    /// it (a fake records it).
    fn run_in(
        &self,
        args: &[String],
        input: Option<&[u8]>,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        let _ = input;
        self.run(args, timeout, cancel)
    }

    /// `run`, keeping up to `cap` bytes of stdout (a `db get` value). The
    /// default keeps what `run` keeps (the fakes).
    fn run_cap(
        &self,
        args: &[String],
        timeout: Duration,
        cap: usize,
    ) -> (Option<i32>, Result<Output, Failure>) {
        let _ = cap;
        self.run(args, timeout, None)
    }

    /// `run` with `env` added to the child's environment and no cancel
    /// (3.16.0: `ply run`, which hands its PATH on). The default ignores
    /// `env` (a fake records it).
    fn run_env(
        &self,
        args: &[String],
        env: &[(String, String)],
        timeout: Duration,
    ) -> (Option<i32>, Result<Output, Failure>) {
        let _ = env;
        self.run(args, timeout, None)
    }

    /// `run_in`, handing the output to `sink` as it comes (a run view).
    /// The default hands it over at the end, stdout then stderr (the
    /// fakes).
    fn stream(
        &self,
        args: &[String],
        input: Option<&[u8]>,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
        sink: &mut dyn FnMut(Pipe, &[u8]),
    ) -> (Option<i32>, Result<(), Failure>) {
        let (code, r) = self.run_in(args, input, timeout, cancel);
        match r {
            Ok(o) => {
                sink(Pipe::Out, o.text.as_bytes());
                sink(Pipe::Err, o.stderr.as_bytes());
                (code, Ok(()))
            }
            Err(Failure::Exit(e)) => {
                sink(Pipe::Err, e.as_bytes());
                (code, Err(Failure::Exit(String::new())))
            }
            Err(f) => (code, Err(f)),
        }
    }

    /// A run stopped with SIGTERM, never killed (an Issei launch): no
    /// deadline, `env` added to the child's environment, `on_pid` told
    /// the child's pid once it runs; when `stop` turns true the child
    /// gets one SIGTERM and is waited for. The default is `stream` with
    /// `stop` as its cancel flag (the fakes override it).
    fn stream_term(
        &self,
        args: &[String],
        env: &[(String, String)],
        stop: &AtomicBool,
        on_pid: &mut dyn FnMut(u32),
        sink: &mut dyn FnMut(Pipe, &[u8]),
    ) -> (Option<i32>, Result<(), Failure>) {
        let _ = (env, on_pid);
        self.stream(args, None, Duration::from_secs(24 * 3600), Some(stop), sink)
    }

    /// `stream_term` in `cwd`, the child leading a process group of its
    /// own whose every process gets the SIGTERM, stdin closed (3.52.0: a
    /// make target in the panel, `command::stream_group`). The default is
    /// `stream_term`, `cwd` dropped (the fakes override it).
    fn stream_group(
        &self,
        args: &[String],
        env: &[(String, String)],
        cwd: &Path,
        stop: &AtomicBool,
        on_pid: &mut dyn FnMut(u32),
        sink: &mut dyn FnMut(Pipe, &[u8]),
    ) -> (Option<i32>, Result<(), Failure>) {
        let _ = cwd;
        self.stream_term(args, env, stop, on_pid, sink)
    }
}

/// The real binary at the path.
pub struct Bin(pub PathBuf);

impl Runner for Bin {
    fn run(
        &self,
        args: &[String],
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        command::run_with(&self.0, &a, timeout, cancel, CAP)
    }

    fn run_cap(
        &self,
        args: &[String],
        timeout: Duration,
        cap: usize,
    ) -> (Option<i32>, Result<Output, Failure>) {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        command::run_with(&self.0, &a, timeout, None, cap)
    }

    fn run_in(
        &self,
        args: &[String],
        input: Option<&[u8]>,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        command::run_input(&self.0, &a, input, timeout, cancel, CAP)
    }

    fn run_env(
        &self,
        args: &[String],
        env: &[(String, String)],
        timeout: Duration,
    ) -> (Option<i32>, Result<Output, Failure>) {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        command::run_env(&self.0, &a, env, timeout)
    }

    fn stream(
        &self,
        args: &[String],
        input: Option<&[u8]>,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
        sink: &mut dyn FnMut(Pipe, &[u8]),
    ) -> (Option<i32>, Result<(), Failure>) {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        command::stream_input(&self.0, &a, input, timeout, cancel, sink)
    }

    fn stream_term(
        &self,
        args: &[String],
        env: &[(String, String)],
        stop: &AtomicBool,
        on_pid: &mut dyn FnMut(u32),
        sink: &mut dyn FnMut(Pipe, &[u8]),
    ) -> (Option<i32>, Result<(), Failure>) {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        command::stream_term(&self.0, &a, env, stop, on_pid, sink)
    }

    fn stream_group(
        &self,
        args: &[String],
        env: &[(String, String)],
        cwd: &Path,
        stop: &AtomicBool,
        on_pid: &mut dyn FnMut(u32),
        sink: &mut dyn FnMut(Pipe, &[u8]),
    ) -> (Option<i32>, Result<(), Failure>) {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        command::stream_group(&self.0, &a, env, cwd, stop, on_pid, sink)
    }
}

/// The first `name` that `is_exe` accepts among `$PATH`, `~/.local/bin`,
/// `/opt/homebrew/bin` and `/usr/local/bin` (launchd's PATH is minimal).
pub fn find_binary(
    name: &str,
    path_var: Option<&OsStr>,
    home: Option<&Path>,
    is_exe: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = path_var
        .map(|p| std::env::split_paths(p).map(|d| d.join(name)).collect())
        .unwrap_or_default();
    if let Some(h) = home {
        candidates.push(h.join(".local/bin").join(name));
    }
    candidates.push(Path::new("/opt/homebrew/bin").join(name));
    candidates.push(Path::new("/usr/local/bin").join(name));
    candidates.into_iter().find(|c| is_exe(c))
}

/// How long a run has taken: `12.3 s`, `3 m 5 s`, `1 h 4 m`.
pub fn took(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{:.1} s", d.as_secs_f64())
    } else if s < 3600 {
        format!("{} m {} s", s / 60, s % 60)
    } else {
        format!("{} h {} m", s / 3600, s / 60 % 60)
    }
}

/// `http show` / `env show` … : the words the log names a call by.
pub fn verb_of(args: &[String]) -> String {
    args.iter().take(2).cloned().collect::<Vec<_>>().join(" ")
}

/// Whether a line of a tool's output looks like it holds a secret (a
/// header or JSON field `secret_span` knows, or a word like `token`).
pub fn looks_secret(line: &str) -> bool {
    let low = line.to_lowercase();
    secret_span(line).is_some()
        || [
            "token",
            "secret",
            "password",
            "bearer",
            "api_key",
            "apikey",
            "authorization",
            "cookie",
        ]
        .iter()
        .any(|w| low.contains(w))
}

/// A failed call's first stderr line for the log, masked
/// (`super::mask`) when it looks like it holds a secret.
pub fn log_line(stderr: &str) -> String {
    let first = error_text(stderr);
    let first = first.lines().next().unwrap_or("").trim();
    if looks_secret(first) {
        super::mask(first)
    } else {
        first.chars().take(200).collect()
    }
}

/// Run one call: logged as verb, exit code and time (never its output).
pub fn call(
    tool: &Tool,
    runner: &dyn Runner,
    args: &[String],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<Output, String> {
    let t = Instant::now();
    let (code, r) = runner.run(args, timeout, cancel);
    reported(tool, args, timeout, t, code, r)
}

/// `call` keeping up to `cap` bytes of stdout (`db get`).
pub fn call_cap(
    tool: &Tool,
    runner: &dyn Runner,
    args: &[String],
    timeout: Duration,
    cap: usize,
) -> Result<Output, String> {
    let t = Instant::now();
    let (code, r) = runner.run_cap(args, timeout, cap);
    reported(tool, args, timeout, t, code, r)
}

/// A call's end in the log, and its failure in words.
pub fn reported(
    tool: &Tool,
    args: &[String],
    timeout: Duration,
    t: Instant,
    code: Option<i32>,
    r: Result<Output, Failure>,
) -> Result<Output, String> {
    log_end(tool, args, t, code, r.as_ref().err());
    r.map_err(|f| failure_text(tool, args, timeout, code, f))
}

/// A call's end in the log: verb, exit code, time, and a failure's first
/// stderr line (masked when it looks secret).
fn log_end(tool: &Tool, args: &[String], t: Instant, code: Option<i32>, f: Option<&Failure>) {
    let ms = t.elapsed().as_millis();
    let verb = verb_of(args);
    let log = tool.log;
    match (f, code) {
        (Some(Failure::Cancelled), _) => say!("{log}: {verb} cancelled after {ms} ms"),
        (Some(Failure::TimedOut), _) => say!("{log}: {verb} timed out after {ms} ms"),
        (Some(Failure::Spawn(e)), _) => say!("{log}: {verb} did not start ({ms} ms): {e}"),
        (Some(Failure::Exit(err)), Some(c)) => {
            say!("{log}: {verb} exit {c} in {ms} ms: {}", log_line(err))
        }
        (_, Some(c)) => say!("{log}: {verb} exit {c} in {ms} ms"),
        (_, None) => say!("{log}: {verb} did not run ({ms} ms)"),
    }
}

/// A failure in words: an older tool's usage error is its newer-version
/// line; an exit, its first line and the exit code.
pub fn failure_text(
    tool: &Tool,
    args: &[String],
    timeout: Duration,
    code: Option<i32>,
    f: Failure,
) -> String {
    let log = tool.log;
    match f {
        Failure::Exit(err) if needs_newer(&err) => tool.newer.into(),
        // The exit code after the first line: a level that failed says
        // how, never only that it is empty.
        Failure::Exit(err) => with_code(error_text(&err), code),
        Failure::TimedOut => format!(
            "{log} {} did not answer in {} s",
            verb_of(args),
            timeout.as_secs()
        ),
        Failure::Cancelled => "cancelled".into(),
        Failure::Spawn(e) => format!("{log}: {e}"),
    }
}

/// A call whose exit code is part of its answer (3.12.1: `kludge
/// embeddings check` exits 1 on a mismatch with its JSON on stdout):
/// the exit code and what it wrote, whatever the code (stdout up to
/// `CAP`); Err only when it did not run to an end (did not start, timed
/// out, cancelled), worded by `failure_text`. Logged as `call` is.
/// Issei's `lint --json` (exit 1 with findings) is read the same way.
pub fn answer(
    tool: &Tool,
    runner: &dyn Runner,
    args: &[String],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> (Option<i32>, Result<Output, Failure>) {
    let t = Instant::now();
    let (mut out, mut err, mut truncated) = (Vec::new(), Vec::new(), false);
    let (code, r) = runner.stream(args, None, timeout, cancel, &mut |pipe, b| {
        let buf = if pipe == Pipe::Out {
            &mut out
        } else {
            &mut err
        };
        let room = CAP.saturating_sub(buf.len());
        truncated |= b.len() > room;
        buf.extend_from_slice(&b[..b.len().min(room)]);
    });
    let stderr = String::from_utf8_lossy(&err).into_owned();
    let ran = match r {
        Ok(()) => Ok(()),
        Err(Failure::Exit(_)) => Err(Failure::Exit(stderr.clone())),
        Err(f) => Err(f),
    };
    log_end(tool, args, t, code, ran.as_ref().err());
    match ran {
        Ok(()) | Err(Failure::Exit(_)) => (
            code,
            Ok(Output {
                text: String::from_utf8_lossy(&out).into_owned(),
                truncated,
                stderr,
            }),
        ),
        Err(f) => (code, Err(f)),
    }
}

/// `call` with `input` on stdin (a value to store; it never goes on the
/// command line or into the log).
pub fn call_in(
    tool: &Tool,
    runner: &dyn Runner,
    args: &[String],
    input: Option<&[u8]>,
    timeout: Duration,
) -> Result<Output, String> {
    call_input(tool, runner, args, input, timeout, None)
}

/// `call_in` that `cancel` can stop (a search's query on stdin, Kludge
/// 7.1.0).
pub fn call_input(
    tool: &Tool,
    runner: &dyn Runner,
    args: &[String],
    input: Option<&[u8]>,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<Output, String> {
    let t = Instant::now();
    let (code, r) = runner.run_in(args, input, timeout, cancel);
    let ms = t.elapsed().as_millis();
    let verb = verb_of(args);
    let log = tool.log;
    match (&r, code) {
        (Err(Failure::Exit(err)), Some(c)) => {
            say!("{log}: {verb} exit {c} in {ms} ms: {}", log_line(err))
        }
        (Err(Failure::Spawn(e)), _) => say!("{log}: {verb} did not start ({ms} ms): {e}"),
        (_, Some(c)) => say!("{log}: {verb} exit {c} in {ms} ms"),
        (_, None) => say!("{log}: {verb} did not finish ({ms} ms)"),
    }
    r.map_err(|f| match f {
        Failure::Exit(err) if needs_newer(&err) => tool.newer.into(),
        Failure::Exit(err) => error_text(&err),
        Failure::TimedOut => format!("{log} {verb} did not answer in {} s", timeout.as_secs()),
        Failure::Cancelled => "cancelled".into(),
        Failure::Spawn(e) => format!("{log}: {e}"),
    })
}

/// A parser's answer for the call `args`: its error says the tool's
/// answer could not be read (another version's shape), and the log names
/// the verb and the error (serde's words, never the output).
pub fn read<T>(tool: &Tool, args: &[String], r: Result<T, String>) -> Result<T, String> {
    r.map_err(|e| {
        // serde quotes the value it could not read (an env value, a DB
        // row): the log keeps the shape of the error only.
        say!(
            "{}: {}: couldn't read its answer: {}",
            tool.log,
            verb_of(args),
            redact_quoted(&e)
        );
        format!("couldn't read {}'s answer ({e})", tool.name)
    })
}

/// `text` with ` (exit N)` after its first line.
pub fn with_code(text: String, code: Option<i32>) -> String {
    let Some(c) = code else {
        return text;
    };
    match text.split_once('\n') {
        Some((first, rest)) => format!("{first} (exit {c})\n{rest}"),
        None => format!("{text} (exit {c})"),
    }
}

/// An older tool's answer to a verb or flag it does not know: a usage
/// error (Kludge's `unknown subcommand`, `unknown or malformed
/// subcommand`, `unknown flag`; clap's `unrecognized subcommand`,
/// `unexpected argument`, which Issei prints) after the usage text. Not
/// a bare `unknown`: an unknown preset prefix is an ordinary error.
pub fn needs_newer(stderr: &str) -> bool {
    let t = strip_ansi(stderr).to_lowercase();
    [
        "unknown subcommand",
        "unknown or malformed subcommand",
        "unknown flag",
        // Kludge 6.6.0, a verb it does not know at the top (`ask`).
        "unknown argument \"",
        // clap (Issei): `error: unrecognized subcommand 'x'`, `error:
        // unexpected argument '--x' found`.
        "unrecognized subcommand",
        "unexpected argument",
    ]
    .iter()
    .any(|m| t.contains(m))
}

/// Text with ANSI colour codes removed (Kludge's error reports are coloured).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// What a failed call said, cleaned: ANSI codes gone, and for a coloured
/// report (`Error:` / `0: <message>` / `Location:` …) only the message
/// lines. The error row shows the first line, the detail view all of it.
pub fn error_text(stderr: &str) -> String {
    let clean = strip_ansi(stderr);
    let mut lines: Vec<String> = Vec::new();
    for line in clean.lines() {
        let t = line.trim();
        if t.is_empty() || t == "Error:" {
            continue;
        }
        // A usage error (6.4.0's `http import`, exit 2) prints the usage
        // after its message.
        if t.starts_with("Location:") || t.starts_with("Backtrace omitted") || t == "usage:" {
            break;
        }
        let t = t
            .split_once(": ")
            .filter(|(n, _)| n.chars().all(|c| c.is_ascii_digit()))
            .map_or(t, |(_, rest)| rest);
        lines.push(t.to_string());
    }
    if lines.is_empty() {
        "failed".into()
    } else {
        lines.join("\n")
    }
}

/// The first 200 characters of `t` on one line.
pub fn one_line(t: &str) -> String {
    t.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect()
}

/// Where the secret is in one line of `http send -i` output, as a byte
/// range: the value of an `Authorization`, `Proxy-Authorization`,
/// `Cookie` or `Set-Cookie` header, or of any header whose name has
/// `token`, `secret` or `key`; or the value of a JSON string field whose
/// name has `token`, `secret` or `password` (a token endpoint's body).
pub fn secret_span(line: &str) -> Option<std::ops::Range<usize>> {
    secret_header(line).or_else(|| secret_json(line))
}

fn secret_header(line: &str) -> Option<std::ops::Range<usize>> {
    let (name, rest) = line.split_once(':')?;
    let n = name.trim();
    if n.is_empty() || n != name || !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    let n = n.to_ascii_lowercase();
    let named = [
        "authorization",
        "proxy-authorization",
        "cookie",
        "set-cookie",
    ]
    .contains(&n.as_str());
    if !named && !["token", "secret", "key"].iter().any(|w| n.contains(w)) {
        return None;
    }
    let value = rest.trim();
    if value.is_empty() {
        return None;
    }
    let start = line.len() - rest.len() + (rest.len() - rest.trim_start().len());
    Some(start..start + value.len())
}

/// The first `"…name…": "value"` in `line` whose name says secret.
fn secret_json(line: &str) -> Option<std::ops::Range<usize>> {
    let mut at = 0;
    while let Some(q) = line[at..].find('"') {
        let ks = at + q + 1;
        let ke = ks + line[ks..].find('"')?;
        let after = &line[ke + 1..];
        let colon = after.trim_start();
        if let Some(v) = colon.strip_prefix(':') {
            let v = v.trim_start();
            let name = line[ks..ke].to_ascii_lowercase();
            if let Some(body) = v.strip_prefix('"') {
                let vs = line.len() - body.len();
                let mut end = None;
                let mut esc = false;
                for (i, c) in body.char_indices() {
                    match c {
                        '\\' if !esc => esc = true,
                        '"' if !esc => {
                            end = Some(vs + i);
                            break;
                        }
                        _ => esc = false,
                    }
                }
                let ve = end?;
                if ["token", "secret", "password"]
                    .iter()
                    .any(|w| name.contains(w))
                    && ve > vs
                {
                    return Some(vs..ve);
                }
                at = ve + 1;
                continue;
            }
        }
        at = ke + 1;
    }
    None
}

/// An Open … level (Open Kludge, Open Issei, a code hit): the Ply
/// sessions `ply ls` lists, Pluck's own (`pluck-*`) left out, as
/// (name, window open, hint). No Ply daemon is the same as no session.
pub fn ply_sessions(
    ply: &dyn Runner,
    argv: &[String],
    log: &str,
    timeout: Duration,
) -> Vec<(String, bool, String)> {
    let line = crate::terminal::shell_line(argv);
    let (_, out) = ply.run(&["ls".to_string()], timeout, None);
    let (sessions, locked) = match out {
        Ok(o) => (
            crate::terminal::parse_ply_sessions(&o.text),
            crate::ply::says_locked(&o.stderr),
        ),
        Err(e) => {
            say!("{log}: ply ls: {e}");
            (Vec::new(), false)
        }
    };
    sessions
        .into_iter()
        .filter(|(name, _)| !crate::terminal::is_pluck_session(name))
        .map(|(name, attached)| {
            let window = if attached { "window open" } else { "no window" };
            let hint = format!("types `{line}` into its focused pane · {window}");
            (name, attached, crate::ply::noted_hint(&hint, locked))
        })
        .collect()
}

/// `text` with every `"…"` and `` `…` `` span emptied (an error or a panic
/// message quoting a value, for the log).
pub fn redact_quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut open: Option<char> = None;
    for c in text.chars() {
        match open {
            Some(q) if c == q => {
                out.push('…');
                out.push(c);
                open = None;
            }
            Some(_) => {}
            None => {
                out.push(c);
                if c == '"' || c == '`' {
                    open = Some(c);
                }
            }
        }
    }
    if open.is_some() {
        out.push('…');
    }
    out
}

/// A first press waiting for its second (`CONFIRM`), and what it was for.
#[derive(Default)]
pub struct Armed(Option<(String, Instant)>);

impl Armed {
    /// Whether a second press within `CONFIRM` of a first one for `what`
    /// confirms it; a first press arms it.
    pub fn confirm(&mut self, what: String) -> bool {
        match &self.0 {
            Some((w, at)) if *w == what && at.elapsed() < CONFIRM => {
                self.0 = None;
                true
            }
            _ => {
                self.0 = Some((what, Instant::now()));
                false
            }
        }
    }

    /// Something else happened: a first press waiting is forgotten.
    pub fn clear(&mut self) {
        self.0 = None;
    }

    /// What a first press still waiting (within `CONFIRM`) was for.
    pub fn pending(&self) -> Option<&str> {
        self.0
            .as_ref()
            .filter(|(_, at)| at.elapsed() < CONFIRM)
            .map(|(w, _)| w.as_str())
    }

    /// What the first press waiting was for.
    #[cfg(test)]
    pub fn what(&self) -> Option<&str> {
        self.0.as_ref().map(|(w, _)| w.as_str())
    }

    /// A first press for `what` made at `at` (a test's expired press).
    #[cfg(test)]
    pub fn arm_at(&mut self, what: String, at: Instant) {
        self.0 = Some((what, at));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clap_usage_errors_mean_an_older_tool() {
        // What Issei 1.5.0 says to a verb and a flag it does not know.
        assert!(needs_newer(
            "error: unrecognized subcommand 'bogus'\n\nUsage: issei [COMMAND]\n"
        ));
        assert!(needs_newer(
            "error: unexpected argument '--bogus' found\n\nUsage: issei list [OPTIONS]\n"
        ));
        assert!(needs_newer("Error: unknown flag: --reveal"));
        assert!(!needs_newer("issei: no project `nope`"));
        assert!(!needs_newer("unknown preset prefix"));
    }

    #[test]
    fn a_binary_is_found_on_path_then_in_the_usual_places() {
        let home = Path::new("/Users/me");
        let only = |want: &'static str| move |p: &Path| p == Path::new(want);
        let path = std::ffi::OsString::from("/b:/c");
        assert_eq!(
            find_binary("issei", Some(&path), Some(home), only("/c/issei")),
            Some(PathBuf::from("/c/issei"))
        );
        assert_eq!(
            find_binary(
                "issei",
                None,
                Some(home),
                only("/Users/me/.local/bin/issei")
            ),
            Some(PathBuf::from("/Users/me/.local/bin/issei"))
        );
        assert_eq!(
            find_binary("issei", None, None, only("/usr/local/bin/issei")),
            Some(PathBuf::from("/usr/local/bin/issei"))
        );
        assert_eq!(
            find_binary("issei", Some(&path), Some(home), |_| false),
            None
        );
    }

    #[test]
    fn a_second_press_confirms_only_the_same_thing() {
        let mut a = Armed::default();
        assert!(!a.confirm("x".into()));
        assert!(!a.confirm("y".into()), "another thing arms anew");
        assert!(a.confirm("y".into()));
        assert!(!a.confirm("y".into()), "used up");
        a.clear();
        assert!(!a.confirm("y".into()));
    }
}
