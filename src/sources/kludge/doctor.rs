//! `pluck doctor kludge` and Kludge › Check Kludge (3.11.1): the calls
//! every level depends on, run through Pluck's own `Runner`, binary and
//! environment, reported as text to send. "pluck also has a ton of
//! options none of them really return anything": at work Kludge's own
//! search answers, so what differs is Pluck's side (its env under
//! launchd, its timeouts, its parsers against that Kludge).
//!
//! For each call: the argv, exit code, time, stderr (300 characters,
//! ANSI gone, a line that looks secret masked), stdout's size and, only
//! for output that holds no secrets, its first 200 bytes; then whether
//! Pluck's parser reads it. Never a note's or a code chunk's text.
//!
//! 3.12.1: `kludge embeddings check` (`--json`, its text from a Kludge
//! without it) and `kludge server status`, each as one line: the verdict,
//! the embedder and the tables written by another model; whether the
//! server runs, its embedder and its re-embed. Never a probe's error,
//! the store's path or a row.
//!
//! 3.14.0: `kludge ask --help`, one line: `ask: available (agent <name>)`
//! or `needs a newer Kludge`. The agent is `[search] ask_agent`, read from
//! the file `KLUDGE_CONFIG_PATH` names, else from `kludge config export
//! config` (only that key is kept). A real ask is never run: it is a
//! model call.
//!
//! 3.14.3: `kludge ask --dry-run --json` (Kludge 6.12.0) first: `ask:
//! available (agent <name>, <kind>, from <source>)`, or Kludge's reason
//! there is none. It retrieves nothing and calls no model. The `ask
//! --help` and TOML reading above is the fallback for 6.10.0 and 6.11.0.

use std::path::Path;
use std::time::{Duration, Instant};

use super::super::mask;
use super::{
    Bin, CHECK_TIMEOUT, EMBED_FIRST, LIST_TIMEOUT, NEEDS_NEWER, Runner, TOOL, cli, looks_secret,
    parse,
};
use crate::command::Failure;

/// What a call's stdout may show in the report.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Show {
    /// The first 200 bytes (a version, root paths).
    Head,
    /// The first 200 bytes with every URL's query cut (`?…`): `http ls`
    /// lists method, path and URL, and a URL's query can carry a key.
    HeadNoQuery,
    /// The size only (code snippets, note titles).
    Size,
}

/// The calls, as the panel makes them (`kg search` with `--k 20`, `notes
/// ls` with `-n 0`), how long each may take, what is shown, and the
/// parser the panel reads it with.
type Check = (
    &'static [&'static str],
    Duration,
    Show,
    fn(&str) -> Result<usize, String>,
);

fn checks() -> Vec<Check> {
    vec![
        (&["--version"], LIST_TIMEOUT, Show::Head, |t| {
            Ok(usize::from(!t.trim().is_empty()))
        }),
        (&["kg", "roots", "--json"], LIST_TIMEOUT, Show::Head, |t| {
            parse::kg_roots(t).map(|v| v.len())
        }),
        // It embeds the query: the first call loads the model.
        (
            &["kg", "search", "test", "--k", "20", "--json"],
            EMBED_FIRST,
            Show::Size,
            |t| parse::kg_scored(t).map(|v| v.len()),
        ),
        (
            &["notes", "ls", "-n", "0", "--json"],
            LIST_TIMEOUT,
            Show::Size,
            |t| parse::notes_tree(t).map(|v| v.len()),
        ),
        (
            &["http", "ls", "--json"],
            LIST_TIMEOUT,
            Show::HeadNoQuery,
            |t| parse::http_tree(t).map(|v| v.len()),
        ),
    ]
}

/// The report for the `kludge` at `bin`, run as this process runs it.
/// `where_` says which process this is (the daemon, a terminal).
pub fn report(bin: Option<&Path>, where_: &str) -> String {
    let runner = bin.map(|b| Bin(b.to_path_buf()));
    report_with(runner.as_ref().map(|r| r as &dyn Runner), bin, where_)
}

/// `report` through `runner` (the panel's, or a fake).
pub fn report_with(runner: Option<&dyn Runner>, bin: Option<&Path>, where_: &str) -> String {
    let mut out = format!(
        "pluck {} · kludge doctor, {where_} (pid {})\n",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    );
    for line in env_lines() {
        out.push_str(&format!("  {line}\n"));
    }
    let (Some(runner), Some(bin)) = (runner, bin) else {
        out.push_str(
            "  kludge: not found in PATH, ~/.local/bin, /opt/homebrew/bin or /usr/local/bin\n",
        );
        return out;
    };
    out.push_str(&format!("  kludge: {}\n", bin.display()));
    for (args, timeout, show, read) in checks() {
        out.push('\n');
        out.push_str(&check(runner, args, timeout, show, read));
    }
    out.push('\n');
    out.push_str(&embeddings(runner));
    out.push('\n');
    out.push_str(&server(runner));
    out.push('\n');
    out.push_str(&ask(
        runner,
        std::env::var_os("KLUDGE_CONFIG_PATH").as_deref(),
    ));
    out
}

/// `kludge ask --dry-run --json` (6.12.0), else `kludge ask --help`:
/// whether this Kludge has `ask`, and which agent answers when that is
/// cheap to know. Never a real ask.
pub(super) fn ask(r: &dyn Runner, config_path: Option<&std::ffi::OsStr>) -> String {
    let args = ["ask", "--dry-run", "--json"].map(String::from);
    let t = Instant::now();
    let (code, res) = cli::answer(&TOOL, r, &args, LIST_TIMEOUT, None);
    let ms = t.elapsed().as_millis();
    let mut out = "$ kludge ask --dry-run --json\n".to_string();
    match res {
        Ok(o) => {
            let code = code.map_or("none".to_string(), |c| c.to_string());
            out.push_str(&format!("  exit {code} in {ms} ms\n"));
            match parse::ask_plan(&o.text) {
                Some(Ok(plan)) => {
                    out.push_str(&format!("  ask: available (agent {})\n", plan.words()));
                    return out;
                }
                Some(Err(m)) => {
                    out.push_str(&format!("  ask: {}\n", parse::ask_failure(&m)));
                    return out;
                }
                // A store that did not open (7.0.0): an ask would fail
                // the same way.
                None if parse::store_closed(&o.stderr).is_some() => {
                    out.push_str(&format!("  stderr: {}\n", stderr_text(&o.stderr)));
                    out.push_str(&closed_line(&o.stderr));
                    return out;
                }
                // An older Kludge: what it has, below.
                None => {}
            }
        }
        Err(f) => {
            out.push_str(&not_run(&f, LIST_TIMEOUT));
            return out;
        }
    }
    out.push_str(&ask_help(r, config_path));
    out
}

/// Before 6.12.0: `kludge ask --help`, and the agent from the config
/// (the file `KLUDGE_CONFIG_PATH` names, else `config export config`).
fn ask_help(r: &dyn Runner, config_path: Option<&std::ffi::OsStr>) -> String {
    let args = ["ask", "--help"].map(String::from);
    let t = Instant::now();
    let (code, res) = cli::answer(&TOOL, r, &args, LIST_TIMEOUT, None);
    let ms = t.elapsed().as_millis();
    let mut out = "$ kludge ask --help\n".to_string();
    let o = match res {
        Ok(o) => o,
        Err(f) => {
            out.push_str(&not_run(&f, LIST_TIMEOUT));
            return out;
        }
    };
    let code = code.map_or("none".to_string(), |c| c.to_string());
    out.push_str(&format!("  exit {code} in {ms} ms\n"));
    if !parse::ask_known(&format!("{}{}", o.text, o.stderr)) {
        out.push_str(&format!("  ask: {NEEDS_NEWER}\n"));
        return out;
    }
    let agent = match config_path {
        // The override file wins over the store; without the key the
        // chat's default answers.
        Some(p) => std::fs::read_to_string(p)
            .ok()
            .map(|t| parse::ask_agent(&t).unwrap_or_default()),
        None => {
            let export = ["config", "export", "config"].map(String::from);
            cli::call(&TOOL, r, &export, LIST_TIMEOUT, None)
                .ok()
                .and_then(|o| parse::ask_agent(&o.text))
        }
    };
    out.push_str(&format!(
        "  ask: available{}\n",
        agent_words(agent.as_deref())
    ));
    out
}

/// ` (agent echo)`, ` (agent: the chat's default)`, or nothing when it
/// is not known.
fn agent_words(agent: Option<&str>) -> String {
    match agent.map(str::trim) {
        Some("") => " (agent: the chat's default; [search] ask_agent is empty)".into(),
        Some(a) => format!(" (agent {a})"),
        None => String::new(),
    }
}

/// `kludge embeddings check --json` (exit 1 on a mismatch is its answer),
/// or its text from a Kludge without `--json`, as one summary line.
fn embeddings(r: &dyn Runner) -> String {
    let mut args: Vec<String> = ["embeddings", "check", "--json"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let mut out = String::new();
    loop {
        let t = Instant::now();
        let (code, res) = cli::answer(&TOOL, r, &args, CHECK_TIMEOUT, None);
        let ms = t.elapsed().as_millis();
        out.push_str(&format!("$ kludge {}\n", args.join(" ")));
        let o = match res {
            Ok(o) => o,
            Err(f) => {
                out.push_str(&not_run(&f, CHECK_TIMEOUT));
                return out;
            }
        };
        let code = code.map_or("none".to_string(), |c| c.to_string());
        out.push_str(&format!("  exit {code} in {ms} ms\n"));
        let json = args.last().is_some_and(|a| a == "--json");
        let line = if json {
            parse::embed_check(&o.text).ok().map(|c| c.summary())
        } else {
            parse::check_text_summary(&o.text)
        };
        if let Some(line) = line {
            out.push_str(&format!("  embeddings: {line}\n"));
            return out;
        }
        if json && cli::needs_newer(&o.stderr) && o.stderr.contains("--json") {
            // No `--json` in this Kludge: its text.
            args.pop();
            continue;
        }
        let err = stderr_text(&o.stderr);
        if cli::needs_newer(&o.stderr) {
            out.push_str(&format!("  embeddings: {NEEDS_NEWER}\n"));
        } else if !err.is_empty() {
            out.push_str(&format!("  stderr: {err}\n"));
            out.push_str(&closed_line(&o.stderr));
        }
        out.push_str(&format!(
            "  Pluck reads it: NO ({} bytes on stdout)\n",
            o.text.len()
        ));
        return out;
    }
}

/// `kludge server status --json` (its text from an older Kludge):
/// whether it runs, its embedder, its re-embed.
fn server(r: &dyn Runner) -> String {
    let t = Instant::now();
    let (args, code, res) = super::read_server_status(r);
    let ms = t.elapsed().as_millis();
    let mut out = format!("$ kludge {}\n", args.join(" "));
    match res {
        Ok(st) => {
            let code = code.map_or("none".to_string(), |c| c.to_string());
            out.push_str(&format!("  exit {code} in {ms} ms\n"));
            out.push_str(&format!("  server: {}\n", st.summary()));
        }
        Err(f) => out.push_str(&not_run(&f, LIST_TIMEOUT)),
    }
    out
}

/// A call that did not run to an end, as `check` words it.
fn not_run(f: &Failure, timeout: Duration) -> String {
    match f {
        Failure::TimedOut => format!(
            "  no answer in {} s (timed out; Pluck gives it that long)\n",
            timeout.as_secs()
        ),
        Failure::Cancelled => "  cancelled\n".into(),
        Failure::Spawn(e) => format!("  did not start: {e}\n"),
        Failure::Exit(e) => format!("  failed: {}\n{}", stderr_text(e), closed_line(e)),
    }
}

/// The report from inside the daemon (its env is launchd's).
pub fn daemon_report() -> String {
    report(super::detect().as_deref(), "in the daemon")
}

/// PATH, HOME, the working directory, and Kludge's own variables (a
/// path's value; any other only that it is set).
fn env_lines() -> Vec<String> {
    let var = |k: &str| std::env::var(k).unwrap_or_else(|_| "(unset)".into());
    let mut v = vec![
        format!("PATH={}", var("PATH")),
        format!("HOME={}", var("HOME")),
        format!("XDG_RUNTIME_DIR={}", var("XDG_RUNTIME_DIR")),
        format!(
            "cwd={}",
            std::env::current_dir().map_or("(none)".into(), |d| d.display().to_string())
        ),
    ];
    let mut kludge: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| k.starts_with("KLUDGE_"))
        .collect();
    kludge.sort();
    for (k, val) in kludge {
        if ["_PATH", "_DIR", "_HOME"].iter().any(|s| k.ends_with(s)) {
            v.push(format!("{k}={val}"));
        } else {
            v.push(format!("{k} is set"));
        }
    }
    v
}

fn check(
    r: &dyn Runner,
    args: &[&str],
    timeout: Duration,
    show: Show,
    read: fn(&str) -> Result<usize, String>,
) -> String {
    let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let t = Instant::now();
    let (code, res) = r.run(&argv, timeout, None);
    let ms = t.elapsed().as_millis();
    say!(
        "kludge: doctor: {} exit {} in {ms} ms",
        args.join(" "),
        code.map_or("none".into(), |c| c.to_string())
    );
    let mut out = format!("$ kludge {}\n", args.join(" "));
    let code = code.map_or("none".to_string(), |c| c.to_string());
    let (stdout, stderr) = match &res {
        Ok(o) => {
            out.push_str(&format!("  exit {code} in {ms} ms\n"));
            (Some(o.text.as_str()), o.stderr.as_str())
        }
        Err(Failure::Exit(e)) => {
            out.push_str(&format!("  exit {code} in {ms} ms (failed)\n"));
            (None, e.as_str())
        }
        Err(Failure::TimedOut) => {
            out.push_str(&format!(
                "  no answer in {} s (timed out; Pluck gives it that long)\n",
                timeout.as_secs()
            ));
            (None, "")
        }
        Err(Failure::Cancelled) => {
            out.push_str("  cancelled\n");
            (None, "")
        }
        Err(Failure::Spawn(e)) => {
            out.push_str(&format!("  did not start: {e}\n"));
            (None, "")
        }
    };
    let err = stderr_text(stderr);
    if !err.is_empty() {
        out.push_str(&format!("  stderr: {err}\n"));
    }
    out.push_str(&closed_line(stderr));
    if let Some(text) = stdout {
        out.push_str(&format!("  stdout: {} bytes\n", text.len()));
        match show {
            Show::Head => out.push_str(&format!("  head: {:?}\n", head(text))),
            Show::HeadNoQuery => out.push_str(&format!(
                "  head: {:?} (URL queries cut)\n",
                head(&no_query(text))
            )),
            Show::Size => {}
        }
        match read(text) {
            Ok(n) => out.push_str(&format!("  Pluck reads it: yes ({n} rows at the top)\n")),
            Err(e) => out.push_str(&format!("  Pluck reads it: NO ({e})\n")),
        }
    }
    out
}

/// `  hint: <why>` when stderr says the store did not open (Kludge
/// 7.0.0; `parse::store_closed`), else nothing.
fn closed_line(stderr: &str) -> String {
    parse::store_closed(stderr).map_or(String::new(), |h| format!("  hint: {h}\n"))
}

/// stderr for the report: ANSI gone, each line that looks secret masked,
/// on one line, the first 300 characters.
fn stderr_text(stderr: &str) -> String {
    let clean = parse::strip_ansi(stderr);
    let lines: Vec<String> = clean
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| {
            if looks_secret(l) {
                mask(l)
            } else {
                l.to_string()
            }
        })
        .collect();
    lines.join(" | ").chars().take(300).collect()
}

/// The first 200 bytes (cut at a character boundary).
fn head(t: &str) -> &str {
    let mut end = t.len().min(200);
    while !t.is_char_boundary(end) {
        end -= 1;
    }
    &t[..end]
}

/// `t` with each URL's query (`?` up to a quote or space) as `?…`.
fn no_query(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut skipping = false;
    for c in t.chars() {
        if skipping {
            if c == '"' || c.is_whitespace() {
                skipping = false;
                out.push(c);
            }
            continue;
        }
        if c == '?' {
            out.push_str("?…");
            skipping = true;
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_is_cut_and_a_secret_line_masked() {
        assert_eq!(
            no_query(r#"{"url":"https://h.test/v1?api_key=fake-1111&x=2","method":"GET"}"#),
            r#"{"url":"https://h.test/v1?…","method":"GET"}"#
        );
        assert_eq!(
            stderr_text("\x1b[91mwarn\x1b[0m: slow\nAuthorization: Bearer fake-token-0000\n"),
            "warn: slow | ••••••••0000"
        );
        assert_eq!(head(&"é".repeat(150)).len(), 200);
    }

    #[test]
    fn the_report_says_how_each_call_went() {
        // A binary that is not there: every call says it did not start.
        let r = report(Some(Path::new("/nonexistent/kludge")), "in a test");
        assert!(r.contains("kludge: /nonexistent/kludge"));
        assert!(
            r.contains("$ kludge kg search test --k 20 --json\n  did not start: "),
            "{r}"
        );
        assert_eq!(r.matches("did not start").count(), 8);
        assert!(r.contains("\n  PATH="));
        let none = report(None, "in a test");
        assert!(none.contains("kludge: not found"));
    }
}
