//! `:grep` project-wide search.
//!
//! Hybrid backend: `rg` on `$PATH` is preferred (parsed line-by-line
//! from its stdout); when missing we fall back to an in-process walk
//! using `ignore` + `regex`. Either way results are streamed through
//! a `std::sync::mpsc` channel that the editor drains in its render
//! tick — same shape as `dap_*_rx`.

use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

/// Hard cap on hits per search. Anything past this gets dropped on the
/// floor — the overlay is not a haystack viewer.
const MAX_HITS: usize = 500;

/// One match. Lines/columns are 1-based to match grep/rg/DAP wire
/// conventions; the editor subtracts 1 when seeking the cursor.
#[derive(Clone, Debug)]
pub struct GrepHit {
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
    pub preview: String,
}

/// Streamed messages from a search task. The task ends the stream
/// with exactly one `Done` or `Error(_)` message.
#[derive(Debug)]
pub enum GrepMsg {
    Hit(GrepHit),
    Done,
    Error(String),
}

/// One-shot probe for `rg` on `$PATH`. Cheap (~10ms) and only run
/// once per process via the cache field on `EditorTab`.
pub fn detect_rg() -> bool {
    Command::new("rg")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Spawn a search and return the receiver. The sender thread exits
/// when the work is done or when the receiver is dropped (next `send`
/// errors, we break the loop).
pub fn spawn_search(pattern: String, root: PathBuf, use_rg: bool) -> Receiver<GrepMsg> {
    let (tx, rx) = mpsc::channel::<GrepMsg>();
    thread::spawn(move || {
        if use_rg {
            run_rg(&pattern, &root, &tx);
        } else {
            run_inprocess(&pattern, &root, &tx);
        }
    });
    rx
}

fn run_rg(pattern: &str, root: &std::path::Path, tx: &Sender<GrepMsg>) {
    let mut child = match Command::new("rg")
        .args([
            "--no-heading",
            "--line-number",
            "--column",
            "--color=never",
            "--no-messages",
            "--",
            pattern,
        ])
        .arg(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(GrepMsg::Error(format!("rg spawn failed: {e}")));
            return;
        }
    };

    let Some(stdout) = child.stdout.take() else {
        let _ = tx.send(GrepMsg::Error("rg produced no stdout".into()));
        return;
    };

    let reader = BufReader::new(stdout);
    let mut count = 0usize;
    for line in reader.lines().flatten() {
        if count >= MAX_HITS {
            break;
        }
        if let Some(hit) = parse_rg_line(&line) {
            count += 1;
            if tx.send(GrepMsg::Hit(hit)).is_err() {
                let _ = child.kill();
                return;
            }
        }
    }
    let _ = child.wait();
    let _ = tx.send(GrepMsg::Done);
}

/// Parse one `rg --line-number --column` row: `path:line:col:preview`.
/// `path` can contain colons on Windows but kludge runs on
/// macOS/Linux primarily; absolute paths begin with `/` so a leading
/// colon never appears. We split from the left and stop after the
/// third colon so the preview can contain colons freely.
fn parse_rg_line(line: &str) -> Option<GrepHit> {
    let (path, rest) = split_once_path_col(line)?;
    let (line_str, rest) = rest.split_once(':')?;
    let (col_str, preview) = rest.split_once(':')?;
    Some(GrepHit {
        path: PathBuf::from(path),
        line: line_str.parse().ok()?,
        col: col_str.parse().ok()?,
        preview: preview.to_string(),
    })
}

/// Split the leading path off an rg row. Walk from the left until we
/// find a `:` followed by an ASCII digit — that's the line-number
/// separator. Handles paths with colons-in-name better than a naive
/// `splitn(4, ':')`.
fn split_once_path_col(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b':' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
            return Some((&line[..i], &line[i + 1..]));
        }
    }
    None
}

fn run_inprocess(pattern: &str, root: &std::path::Path, tx: &Sender<GrepMsg>) {
    let re = match regex::Regex::new(pattern) {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(GrepMsg::Error(format!("regex: {e}")));
            return;
        }
    };

    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_exclude(true)
        .build();

    let mut count = 0usize;
    for entry in walker.flatten() {
        if count >= MAX_HITS {
            break;
        }
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let path = entry.path();
        let Ok(contents) = std::fs::read_to_string(path) else {
            // Likely a binary file — skip silently.
            continue;
        };
        for (idx, line) in contents.lines().enumerate() {
            if let Some(m) = re.find(line) {
                let hit = GrepHit {
                    path: path.to_path_buf(),
                    line: (idx + 1) as u32,
                    col: (m.start() + 1) as u32,
                    preview: line.to_string(),
                };
                count += 1;
                if tx.send(GrepMsg::Hit(hit)).is_err() {
                    return;
                }
                if count >= MAX_HITS {
                    break;
                }
            }
        }
    }
    let _ = tx.send(GrepMsg::Done);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_unix_path() {
        let h = parse_rg_line("src/lib.rs:42:7:    println!(\"hi\");").unwrap();
        assert_eq!(h.path, PathBuf::from("src/lib.rs"));
        assert_eq!(h.line, 42);
        assert_eq!(h.col, 7);
        assert_eq!(h.preview, "    println!(\"hi\");");
    }

    #[test]
    fn parse_absolute_path() {
        let h = parse_rg_line("/abs/path/file.rs:1:1:fn main() {").unwrap();
        assert_eq!(h.path, PathBuf::from("/abs/path/file.rs"));
        assert_eq!(h.line, 1);
        assert_eq!(h.col, 1);
        assert_eq!(h.preview, "fn main() {");
    }

    #[test]
    fn parse_preview_with_colons() {
        let h = parse_rg_line("a.rs:5:10:let url = \"http://x.com:8080\";").unwrap();
        assert_eq!(h.line, 5);
        assert_eq!(h.col, 10);
        assert_eq!(h.preview, "let url = \"http://x.com:8080\";");
    }

    #[test]
    fn rejects_malformed() {
        assert!(parse_rg_line("no colons here").is_none());
        assert!(parse_rg_line("file:notanumber:1:x").is_none());
    }
}
