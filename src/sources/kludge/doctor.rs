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

use std::path::Path;
use std::time::{Duration, Instant};

use super::super::mask;
use super::{Bin, EMBED_FIRST, LIST_TIMEOUT, Runner, looks_secret, parse};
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
    out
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
        assert_eq!(r.matches("did not start").count(), 5);
        assert!(r.contains("\n  PATH="));
        let none = report(None, "in a test");
        assert!(none.contains("kludge: not found"));
    }
}
