//! A Kludge run (3.8.0): a command started for a row (a send, a token
//! fetch, Login, Logout, an index; 3.9.0: a file import, a collection
//! run), its output streaming into a run view in the panel. Captured with
//! no TTY and stdin closed (3.11.0: a curl import is the form's, with no
//! run view); kept per row until the source resets, so leaving the view
//! does not stop it.
//!
//! 3.14.0: `kludge ask - --json` (the question on stdin, so it never shows
//! in `ps`) is read event by event into `AskOut`: the answer's text, its
//! sources, the agent, Kludge's error. Its log line has the exit code,
//! the time, the sources per kind and the agent, never the question, the
//! answer, a source or Kludge's stderr.
//!
//! 3.14.3: a 6.12.0 code source carries its root's path (`root`), so
//! `kg roots` is asked only for one that does not.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{
    CAP, LIST_TIMEOUT, NEEDS_NEWER, Payload, Runner, call, log_line, now_secs, parse,
    server_status, verb_of,
};
use crate::command::{Failure, Pipe};

/// What a run is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::sources) enum RunKind {
    Send,
    Token,
    Login,
    Logout,
    Index,
    /// `http import <path>` (3.9.0; a curl command is the form's since
    /// 3.11.0).
    Import,
    /// `http run <collection[/folder]>` (3.9.0).
    Collection,
    /// `kludge embeddings check` (3.11.1); `--json` since 3.12.1, read
    /// into rows (`EmbedCheck::lines`), its exit 1 a result.
    Check,
    /// `kludge ask - --json` (3.11.1; real since 3.14.0): JSONL read
    /// into `AskOut` as it comes.
    Ask,
}

impl RunKind {
    /// Its stdout is JSON: parsed at the end, never shown as is (a
    /// token's holds the token; a send's, 3.18.0, is shown formatted).
    pub(in crate::sources) fn json(self) -> bool {
        matches!(self, RunKind::Token | RunKind::Login | RunKind::Send)
    }
}

/// A command running (or done) for a row, its output streaming into a
/// run view.
pub(in crate::sources) struct Run {
    pub(in crate::sources) title: String,
    pub(in crate::sources) kind: RunKind,
    pub(in crate::sources) since: Instant,
    pub(in crate::sources) cancel: Arc<AtomicBool>,
    pub(in crate::sources) out: Arc<Mutex<RunOut>>,
}

impl Run {
    pub(in crate::sources) fn running(&self) -> bool {
        lock(&self.out).end.is_none()
    }
}

pub(in crate::sources) fn lock(m: &Mutex<RunOut>) -> std::sync::MutexGuard<'_, RunOut> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A run's output so far.
#[derive(Default)]
pub(in crate::sources) struct RunOut {
    /// Whole lines, stderr marked, in the order they ended.
    pub(in crate::sources) lines: Vec<(bool, String)>,
    /// The unfinished line of stdout, of stderr.
    pub(in crate::sources) partial: [Vec<u8>; 2],
    /// A JSON verb's stdout (`RunKind::json`).
    pub(in crate::sources) json: Vec<u8>,
    pub(in crate::sources) bytes: usize,
    pub(in crate::sources) truncated: bool,
    /// The end line (`exit 0 · 1.2 s`); None while it runs.
    pub(in crate::sources) end: Option<String>,
    pub(in crate::sources) ok: bool,
    /// It failed with an older Kludge's usage error.
    pub(in crate::sources) newer: bool,
    /// What the view shows above the output once done: a login's lines,
    /// a token's source and expiry.
    pub(in crate::sources) summary: Vec<String>,
    /// The fetched token, kept only while its view is open.
    pub(in crate::sources) token: Option<String>,
    pub(in crate::sources) viewing: bool,
    /// An ask's answer (`RunKind::Ask`): its stdout lines go here.
    pub(in crate::sources) ask: Option<AskOut>,
    /// A send's `--json` answer may be this big (`http::SEND_JSON_CAP`;
    /// 0: `CAP`).
    pub(in crate::sources) json_cap: usize,
    /// A send's response as its view shows it (3.18.0), once it ended.
    pub(in crate::sources) send: Option<crate::sources::http::Formatted>,
}

/// `kludge ask --json`'s answer as it comes (3.14.0).
#[derive(Default)]
pub(in crate::sources) struct AskOut {
    pub(in crate::sources) text: String,
    pub(in crate::sources) sources: Vec<parse::AskSource>,
    /// The agent that answered (`done`).
    pub(in crate::sources) agent: Option<String>,
    /// Kludge's `error` event (the last line of a failed ask).
    pub(in crate::sources) error: Option<String>,
    pub(in crate::sources) done: bool,
    /// `kg roots`' paths (asked at the end when a code source has no
    /// `root` of its own, before 6.12.0): what a code ref's root name
    /// stands for.
    pub(in crate::sources) roots: Vec<String>,
}

impl AskOut {
    /// One stdout line; false when it is not one of the events (kept as
    /// a line, then).
    fn take(&mut self, line: &str) -> bool {
        match parse::ask_event(line) {
            Some(parse::AskEvent::Text(t)) => self.text.push_str(&t),
            Some(parse::AskEvent::Source(src)) => self.sources.push(src),
            Some(parse::AskEvent::Done { agent }) => {
                self.agent = agent;
                self.done = true;
            }
            Some(parse::AskEvent::Error(e)) => self.error = Some(e),
            None => return false,
        }
        true
    }

    /// The sources per kind, for the log and the footer: `code 3, note 2,
    /// http 1` (`none`).
    pub(in crate::sources) fn counts(&self) -> String {
        let mut by: Vec<(&str, usize)> = Vec::new();
        for s in &self.sources {
            match by.iter_mut().find(|(k, _)| *k == s.kind) {
                Some((_, n)) => *n += 1,
                None => by.push((s.kind.as_str(), 1)),
            }
        }
        if by.is_empty() {
            return "none".into();
        }
        by.iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl RunOut {
    pub(in crate::sources) fn take(&mut self, pipe: Pipe, b: &[u8], json: bool) {
        if json && pipe == Pipe::Out {
            let cap = if self.json_cap == 0 {
                CAP
            } else {
                self.json_cap
            };
            if self.json.len() < cap {
                self.json.extend_from_slice(b);
            } else {
                self.truncated = true;
            }
            return;
        }
        let i = usize::from(pipe == Pipe::Err);
        self.partial[i].extend_from_slice(b);
        while let Some(nl) = self.partial[i].iter().position(|&c| c == b'\n') {
            let line: Vec<u8> = self.partial[i].drain(..=nl).collect();
            self.push(i == 1, &line[..line.len() - 1]);
        }
    }

    /// The unfinished lines, once the run is over.
    pub(in crate::sources) fn flush(&mut self) {
        for i in 0..2 {
            if !self.partial[i].is_empty() {
                let line = std::mem::take(&mut self.partial[i]);
                self.push(i == 1, &line);
            }
        }
    }

    /// One line, ANSI codes gone; a line rewritten with `\r` (a progress
    /// bar) is shown as it ended. Past `CAP` nothing more is kept.
    pub(in crate::sources) fn push(&mut self, err: bool, raw: &[u8]) {
        if self.truncated {
            return;
        }
        if self.bytes + raw.len() > CAP {
            self.truncated = true;
            return;
        }
        self.bytes += raw.len() + 1;
        let text = String::from_utf8_lossy(raw);
        if !err
            && let Some(a) = self.ask.as_mut()
            && a.take(&text)
        {
            return;
        }
        let last = text.rsplit('\r').find(|s| !s.is_empty()).unwrap_or("");
        self.lines.push((err, parse::strip_ansi(last)));
    }

    pub(in crate::sources) fn stderr(&self) -> String {
        self.lines
            .iter()
            .filter(|(e, _)| *e)
            .map(|(_, l)| l.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// A run's thread: stream the call into `out`, log it as verb, exit code
/// and time (never its output), then the end line, the summary of a JSON
/// verb (a fetched token is kept only while its view is open) and what
/// the footer says.
#[allow(clippy::too_many_arguments)]
pub(in crate::sources) fn run_thread(
    r: &dyn Runner,
    args: &[String],
    input: Option<&[u8]>,
    timeout: Duration,
    cancel: &AtomicBool,
    out: &Mutex<RunOut>,
    kind: RunKind,
    title: &str,
) -> Payload {
    let t = Instant::now();
    let check_json = kind == RunKind::Check && args.iter().any(|a| a == "--json");
    let json = kind.json() || check_json;
    let (code, res) = r.stream(args, input, timeout, Some(cancel), &mut |pipe, b| {
        lock(out).take(pipe, b, json)
    });
    // A Kludge whose `embeddings check` has no `--json`: the text, asked
    // again without it.
    if check_json && res.is_err() && code.is_some() {
        let said = lock(out).stderr();
        if parse::needs_newer(&said) && said.contains("--json") {
            say!("kludge: embeddings check has no --json here; asking for its text");
            let viewing = lock(out).viewing;
            *lock(out) = RunOut {
                viewing,
                ..RunOut::default()
            };
            let text: Vec<String> = args.iter().filter(|a| *a != "--json").cloned().collect();
            return run_thread(r, &text, input, timeout, cancel, out, kind, title);
        }
    }
    let took = t.elapsed();
    let verb = verb_of(args);
    let ms = took.as_millis();
    // A code source names its root by name: `kg roots` says where it is,
    // unless Kludge gave its path (`root`, 6.12.0).
    if kind == RunKind::Ask {
        let code = lock(out).ask.as_ref().is_some_and(|a| {
            a.sources
                .iter()
                .any(|s| s.kind == "code" && s.root.is_none())
        });
        if code {
            let roots = ["kg", "roots", "--json"].map(String::from);
            let found = call(r, &roots, LIST_TIMEOUT, None)
                .ok()
                .and_then(|o| parse::kg_roots(&o.text).ok())
                .unwrap_or_default();
            if let Some(a) = lock(out).ask.as_mut() {
                a.roots = found.into_iter().map(|(root, _)| root).collect();
            }
        }
    }
    let asked = (kind == RunKind::Ask).then(|| {
        let o = lock(out);
        let a = o.ask.as_ref();
        format!(
            " · sources {} · agent {}",
            a.map_or("none".into(), AskOut::counts),
            a.and_then(|a| a.agent.as_deref()).unwrap_or("none")
        )
    });
    match (&res, code) {
        // An ask: never its stderr (it can quote the question or the
        // answer's sources).
        (Err(Failure::Cancelled), _) if asked.is_some() => {
            say!("kludge: ask stopped after {ms} ms")
        }
        (Err(Failure::TimedOut), _) if asked.is_some() => {
            say!("kludge: ask timed out after {ms} ms")
        }
        (Err(Failure::Spawn(_)), _) if asked.is_some() => {
            say!("kludge: ask did not start ({ms} ms)")
        }
        (_, Some(c)) if asked.is_some() => say!(
            "kludge: ask exit {c} in {ms} ms{}",
            asked.as_deref().unwrap_or("")
        ),
        (Err(Failure::Cancelled), _) => say!("kludge: {verb} stopped after {ms} ms"),
        (Err(Failure::TimedOut), _) => say!("kludge: {verb} timed out after {ms} ms"),
        (Err(Failure::Spawn(e)), _) => say!("kludge: {verb} did not start ({ms} ms): {e}"),
        (Err(_), Some(c)) => say!(
            "kludge: {verb} exit {c} in {ms} ms: {}",
            log_line(&lock(out).stderr())
        ),
        (_, Some(c)) => say!("kludge: {verb} exit {c} in {ms} ms"),
        (_, None) => say!("kludge: {verb} did not run ({ms} ms)"),
    }
    // The check's answer (exit 0 or 1 alike), and what a running server
    // is re-embedding (6.8.0 does it by itself: a table, the code index).
    let checked = if check_json && matches!(res, Ok(()) | Err(Failure::Exit(_))) {
        let text = String::from_utf8_lossy(&lock(out).json).into_owned();
        parse::embed_check(&text).ok().map(|c| {
            let reembed = server_status(r).and_then(|st| {
                let index = st.index.as_ref().map(|i| format!("code index: {i}…"));
                let parts: Vec<String> = st
                    .reembed_line(None, false)
                    .into_iter()
                    .chain(index)
                    .collect();
                (!parts.is_empty()).then(|| parts.join("; "))
            });
            (c, reembed)
        })
    } else {
        None
    };
    let mut o = lock(out);
    o.flush();
    let secs = format!("{:.1} s", took.as_secs_f64());
    let end = match (&res, code) {
        (Err(Failure::Cancelled), _) => format!("stopped · {secs}"),
        (Err(Failure::TimedOut), _) => format!("stopped: no end in {} s", timeout.as_secs()),
        (Err(Failure::Spawn(e)), _) => format!("did not start: {e}"),
        (_, Some(c)) => format!("exit {c} · {secs}"),
        (_, None) => format!("ended by a signal · {secs}"),
    };
    o.ok = res.is_ok();
    o.newer = !o.ok && parse::needs_newer(&o.stderr());
    // Exit 1 with a verdict is the check's answer, not a failure.
    let mut check_line = None;
    if let Some((c, reembed)) = &checked {
        o.ok = true;
        o.newer = false;
        o.summary = c.lines(reembed.as_deref());
        check_line = Some(c.summary());
    } else if kind == RunKind::Check && !check_json && matches!(res, Err(Failure::Exit(_))) {
        let text: Vec<&str> = o
            .lines
            .iter()
            .filter(|(e, _)| !*e)
            .map(|(_, l)| l.as_str())
            .collect();
        if let Some(line) = parse::check_text_summary(&text.join("\n")) {
            o.ok = true;
            check_line = Some(line);
        }
    } else if check_json && res.is_ok() {
        let msg = "couldn't read Kludge's answer (embeddings check --json)";
        o.ok = false;
        o.lines.push((true, msg.to_string()));
        o.summary = vec![msg.to_string()];
    }
    let mut token = None;
    let json_out = String::from_utf8_lossy(&o.json).into_owned();
    o.json.clear();
    if o.ok {
        match kind {
            RunKind::Token => match parse::token(&json_out) {
                Ok((tok, info)) => {
                    o.summary = vec![
                        format!("source   {}", info.source),
                        format!(
                            "expiry   {}",
                            parse::expiry_words(info.expires_at, now_secs(), "none known")
                        ),
                    ];
                    if o.viewing {
                        o.token = Some(tok);
                    }
                    token = Some(info);
                }
                Err(e) => {
                    o.ok = false;
                    o.summary = vec![e];
                }
            },
            RunKind::Login => match parse::login(&json_out) {
                Ok(l) => o.summary = parse::login_lines(&l, now_secs()),
                Err(e) => {
                    o.ok = false;
                    o.summary = vec![e];
                }
            },
            RunKind::Logout => o.summary = vec!["logged out (stored credentials removed)".into()],
            RunKind::Ask if o.ask.as_ref().is_some_and(|a| a.error.is_some()) => o.ok = false,
            RunKind::Send
            | RunKind::Index
            | RunKind::Import
            | RunKind::Collection
            | RunKind::Check
            | RunKind::Ask => {}
        }
    }
    // A send (3.18.0, `--json`): its response formatted; stdout that is
    // not the JSON (an older Kludge's text) shown as it came, line by line.
    let mut sent = None;
    if kind == RunKind::Send && !json_out.trim().is_empty() {
        let notes = o.stderr();
        match crate::sources::http::send_view(&json_out, &notes) {
            Ok(f) if !o.truncated => {
                sent = f.status.clone();
                o.lines.retain(|(e, _)| !*e);
                o.send = Some(f);
            }
            Ok(_) | Err(_) if o.truncated => {
                o.lines.push((
                    true,
                    "the response was too big to show here: `kludge http send` in a terminal shows it"
                        .into(),
                ));
            }
            _ => {
                let text: Vec<(bool, String)> = json_out
                    .lines()
                    .map(|l| (false, parse::strip_ansi(l)))
                    .collect();
                o.lines.splice(0..0, text);
            }
        }
    }
    // An import says what it imported; a collection run how its steps went
    // (also when one failed: exit 1).
    let said = match kind {
        RunKind::Import => parse::imported_line(&o.stderr()).map(str::to_string),
        RunKind::Collection => {
            let out: Vec<&str> = o
                .lines
                .iter()
                .filter(|(e, _)| !*e)
                .map(|(_, l)| l.as_str())
                .collect();
            parse::run_line(&out.join("\n")).map(str::to_string)
        }
        _ => None,
    };
    // A coloured error report (`Error:` / `0: …` / `Location:` …) shows
    // as its message only (3.9.0: a refused import said `Error:`).
    if !o.ok
        && o.lines
            .iter()
            .any(|(e, l)| *e && l.trim_start().starts_with("Location:"))
    {
        let msg = parse::error_text(&o.stderr());
        o.lines.retain(|(e, _)| !*e);
        o.lines.extend(msg.lines().map(|l| (true, l.to_string())));
    }
    // A store that did not open (Kludge 7.0.0): the footer says why in
    // `store_closed`'s words.
    let first_err = parse::store_closed(&o.stderr()).or_else(|| {
        o.stderr()
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(str::to_string)
    });
    // An ask's footer: who answered and from what, or Kludge's error;
    // never the question.
    let asked = o.ask.as_ref().map(|a| match &a.error {
        Some(e) => format!("Ask: {}", parse::ask_failure(e)),
        None if o.ok => format!(
            "Ask: answered by {} · sources {} · {secs}",
            a.agent.as_deref().unwrap_or("the agent"),
            a.counts()
        ),
        None => match &first_err {
            Some(e) if res.is_err() && code.is_some() => {
                format!("Ask: {}", parse::ask_failure(e))
            }
            _ => format!("Ask: {end}"),
        },
    });
    let status = if o.newer {
        NEEDS_NEWER.to_string()
    } else if let Some(line) = asked {
        line
    } else if let Some(line) = check_line {
        format!("{title}: {line}")
    } else if let Some(line) = said.filter(|_| o.ok || kind == RunKind::Collection) {
        line
    } else if o.ok && matches!(kind, RunKind::Login | RunKind::Logout) {
        o.summary.first().cloned().unwrap_or_default()
    } else if o.ok && kind == RunKind::Token {
        format!("{title}: fetched")
    } else if let Some(line) = sent.filter(|_| o.ok) {
        format!("{title}: {line}")
    } else if o.ok {
        format!("{title}: {end}")
    } else {
        match (o.summary.first(), first_err) {
            (Some(e), _) => format!("{title}: {e}"),
            (None, Some(e)) if res.is_err() && code.is_some() => format!("{title}: {e}"),
            _ => format!("{title}: {end}"),
        }
    };
    o.end = Some(end);
    Payload::Ran {
        ok: o.ok,
        status,
        token,
    }
}

/// A row's tag for its run: `running 3 s`, then the end line.
pub(in crate::sources) fn run_tag(r: &Run) -> String {
    match &lock(&r.out).end {
        None => format!("running {} s", r.since.elapsed().as_secs()),
        Some(e) => e.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_split_into_lines_per_pipe_cleaned_and_capped() {
        let mut o = RunOut::default();
        o.take(Pipe::Out, b"HTTP 200 OK\nhal", false);
        o.take(Pipe::Err, b"\x1b[33mwarn\x1b[0m: slow\n", false);
        o.take(
            Pipe::Out,
            b"f a line\nindexing 1/3\rindexing 3/3\r\n",
            false,
        );
        o.take(Pipe::Err, b"no newline at the end", false);
        o.flush();
        assert_eq!(
            o.lines,
            [
                (false, "HTTP 200 OK".to_string()),
                (true, "warn: slow".to_string()),
                (false, "half a line".to_string()),
                (false, "indexing 3/3".to_string()),
                (true, "no newline at the end".to_string()),
            ]
        );
        assert_eq!(o.stderr(), "warn: slow\nno newline at the end");
        // A JSON verb's stdout is kept aside, never as lines.
        let mut j = RunOut::default();
        j.take(Pipe::Out, br#"{"token":"x"}"#, true);
        assert!(j.lines.is_empty());
        assert_eq!(j.json, br#"{"token":"x"}"#);
        // Past the cap: truncated, nothing more kept.
        let mut big = RunOut::default();
        let line = vec![b'x'; 1000];
        for _ in 0..(CAP / 1000 + 5) {
            big.take(Pipe::Out, &line, false);
            big.take(Pipe::Out, b"\n", false);
        }
        assert!(big.truncated);
        assert!(big.bytes <= CAP);
    }
}
