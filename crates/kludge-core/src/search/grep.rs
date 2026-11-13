//! Text mode of the workspace search modal (moved here from the
//! editor's old `:grep` overlay).
//!
//! Hybrid backend: `rg` on `$PATH` is preferred (parsed line-by-line
//! from its stdout); when missing we fall back to an in-process walk
//! using `ignore` + `regex`. Either way results are streamed through
//! a `std::sync::mpsc` channel that the modal drains in its poll
//! step, each message tagged with the query's generation.
//!
//! The query is a regex when it parses as one and a literal otherwise
//! (`rg -F`, or `regex::escape` in-process), so typing `foo(` searches
//! for `foo(` instead of erroring on the unbalanced paren.

use kludge_agents::walk::Excludes;

use super::filter::{FilterSpec, PathFilter};

use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        OnceLock,
        mpsc::{self, Receiver, Sender},
    },
};

/// Hard cap on hits per search. Anything past this gets dropped on the
/// floor — the modal is not a haystack viewer.
pub const MAX_HITS: usize = 500;

/// Longest preview line kept per hit; minified files otherwise ship
/// megabytes of one line into the results list.
const MAX_PREVIEW: usize = 400;

/// One match. Lines/columns are 1-based to match grep/rg/DAP wire
/// conventions; the editor subtracts 1 when seeking the cursor.
#[derive(Clone, Debug)]
pub struct GrepHit {
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
    pub preview: String,
}

/// Streamed messages from a search task. The task starts with one
/// `Backend` and ends the stream with exactly one `Done` or `Error(_)`.
#[derive(Debug)]
pub enum GrepMsg {
    /// `true` when `rg` is doing the work, `false` for the in-process walk.
    Backend(bool),
    Hit(GrepHit),
    Done,
    Error(String),
}

/// How a query is handed to the backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextPattern {
    /// The pattern as the backend should see it (escaped for in-process
    /// literal search).
    pub pattern: String,
    /// True when the query was not a valid regex and is searched verbatim.
    pub literal: bool,
}

/// Decide regex-vs-literal for `query`: a regex when it parses, a
/// literal otherwise.
pub fn text_pattern(query: &str) -> TextPattern {
    TextPattern {
        pattern: query.to_string(),
        literal: regex::Regex::new(query).is_err(),
    }
}

/// Whether `rg` is on `$PATH`. Probed once per process (~10ms), and only
/// ever from a worker thread — the first search pays for it.
pub fn rg_available() -> bool {
    static RG: OnceLock<bool> = OnceLock::new();
    *RG.get_or_init(detect_rg)
}

fn detect_rg() -> bool {
    Command::new("rg")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// What a Text search is narrowed by besides the pattern.
#[derive(Clone, Debug, Default)]
pub struct TextFilters {
    /// Include filters (types, globs, path prefix).
    pub spec: FilterSpec,
    /// `[search] exclude` patterns (the root's `.kludge/search-ignore`
    /// is read on the worker).
    pub exclude: Vec<String>,
}

/// The compiled filters, built on the worker.
struct Narrow {
    filter: PathFilter,
    excludes: Excludes,
}

impl Narrow {
    fn keep(&self, root: &Path, path: &Path) -> bool {
        !self.excludes.is_excluded(path, false) && self.filter.matches_abs(root, path)
    }
}

/// Spawn a search for `query` under `root` and return the receiver. Every
/// message carries `generation`. `force_inproc` skips `rg` even when it's
/// installed (tests and the fallback measurement). The worker exits when
/// the work is done or the receiver is dropped (the next `send` errors).
/// Unfiltered — tests and measurements; the modal uses [`spawn_filtered`].
#[cfg(test)]
pub fn spawn_search(
    query: String,
    root: PathBuf,
    generation: u64,
    force_inproc: bool,
) -> Receiver<(u64, GrepMsg)> {
    spawn_filtered(
        query,
        root,
        generation,
        force_inproc,
        TextFilters::default(),
    )
}

/// [`spawn_search`], narrowed by `filters`: only hits in files that pass
/// count toward the cap.
pub fn spawn_filtered(
    query: String,
    root: PathBuf,
    generation: u64,
    force_inproc: bool,
    filters: TextFilters,
) -> Receiver<(u64, GrepMsg)> {
    let (tx, rx) = mpsc::channel::<(u64, GrepMsg)>();
    super::spawn_named("kludge-search-grep", move || {
        let pat = text_pattern(&query);
        let use_rg = !force_inproc && rg_available();
        if tx.send((generation, GrepMsg::Backend(use_rg))).is_err() {
            return;
        }
        let narrow = Narrow {
            filter: PathFilter::new(&filters.spec),
            excludes: Excludes::load(&root, &filters.exclude),
        };
        if use_rg {
            run_rg(&pat, &root, &filters, &narrow, generation, &tx);
        } else {
            run_inprocess(&pat, &root, &narrow, generation, &tx);
        }
    });
    rx
}

fn clip_preview(mut s: String) -> String {
    if s.len() > MAX_PREVIEW {
        let mut cut = MAX_PREVIEW;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
    s
}

fn run_rg(
    pat: &TextPattern,
    root: &Path,
    filters: &TextFilters,
    narrow: &Narrow,
    g: u64,
    tx: &Sender<(u64, GrepMsg)>,
) {
    let mut cmd = Command::new("rg");
    // Globs and the ignore file resolve against the root, like the walk.
    cmd.current_dir(root);
    cmd.args([
        "--no-heading",
        "--line-number",
        "--column",
        "--color=never",
        "--no-messages",
    ]);
    if pat.literal {
        cmd.arg("--fixed-strings");
    }
    // Exclusions up front so rg doesn't descend into them; every hit is
    // still checked against the compiled filters below.
    if let Some(f) = narrow.excludes.ignore_file() {
        cmd.arg("--ignore-file").arg(f);
    }
    for p in &filters.exclude {
        let p = p.trim();
        if !p.is_empty() && !p.starts_with('#') && !p.starts_with('!') {
            cmd.arg("--glob").arg(format!("!{p}"));
        }
    }
    // `in:` narrows the walk itself.
    let prefix = filters
        .spec
        .prefix
        .trim()
        .trim_start_matches("./")
        .trim_start_matches('/');
    let target = if prefix.is_empty() {
        root.to_path_buf()
    } else {
        root.join(prefix)
    };
    let mut child = match cmd
        .arg("--")
        .arg(&pat.pattern)
        .arg(&target)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send((g, GrepMsg::Error(format!("rg spawn failed: {e}"))));
            return;
        }
    };

    let Some(stdout) = child.stdout.take() else {
        let _ = tx.send((g, GrepMsg::Error("rg produced no stdout".into())));
        return;
    };

    let reader = BufReader::new(stdout);
    let mut count = 0usize;
    for line in reader.lines().map_while(Result::ok) {
        if count >= MAX_HITS {
            break;
        }
        if let Some(mut hit) = parse_rg_line(&line) {
            if !narrow.keep(root, &hit.path) {
                continue;
            }
            count += 1;
            hit.preview = clip_preview(hit.preview);
            if tx.send((g, GrepMsg::Hit(hit))).is_err() {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
    }
    // Past the cap rg is still walking; don't wait for it to finish.
    let _ = child.kill();
    let _ = child.wait();
    let _ = tx.send((g, GrepMsg::Done));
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

fn run_inprocess(
    pat: &TextPattern,
    root: &Path,
    narrow: &Narrow,
    g: u64,
    tx: &Sender<(u64, GrepMsg)>,
) {
    let source = if pat.literal {
        regex::escape(&pat.pattern)
    } else {
        pat.pattern.clone()
    };
    let re = match regex::Regex::new(&source) {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send((g, GrepMsg::Error(format!("regex: {e}"))));
            return;
        }
    };

    let excludes = narrow.excludes.clone();
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_exclude(true)
        .filter_entry(move |e| {
            e.file_name() != ".git"
                && !excludes.is_excluded(e.path(), e.file_type().is_some_and(|t| t.is_dir()))
        })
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
        if !narrow.filter.matches_abs(root, path) {
            continue;
        }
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
                    preview: clip_preview(line.to_string()),
                };
                count += 1;
                if tx.send((g, GrepMsg::Hit(hit))).is_err() {
                    return;
                }
                if count >= MAX_HITS {
                    break;
                }
            }
        }
    }
    let _ = tx.send((g, GrepMsg::Done));
}

/// The Text mode's keys: the footer's hints ([`footer_keys`]) and the
/// `?` modal's "Workspace search - Text" section come from this table.
pub const TEXT_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "type",
        "query",
        "Grep the files under the root: a regex, or a literal when it isn't one (runs as you pause)",
    ),
    (
        "in: t: g: !g:",
        "narrow",
        "Filter tokens in the query: in:src/ (path prefix), t:py (file type), g:*.rs (include glob), !g:*_test.py (exclude glob); they override the F7 form",
    ),
    (
        "F6",
        "folder",
        "Search another folder: an absolute path, ~/x, or relative to the root (..); Up / Down walk the recent roots",
    ),
    (
        "F7",
        "filter",
        "Filter form: types, include globs, exclude globs, path prefix (kept for the session)",
    ),
    (
        "F2",
        "replace",
        "Replace across the hits: type the replacement ($1 groups), Enter reviews, t excludes / includes a hit, Enter applies in the Editor, Esc steps back",
    ),
    (
        "Up / Down",
        "select",
        "Move the selection (PgUp / PgDn by ten)",
    ),
    ("S-Up / S-Down", "scroll", "Scroll the preview"),
    ("Enter", "open", "Open the hit in the Editor at its line"),
    (
        "Tab",
        "mode",
        "Cycle Files | Text | Vector | RAG | Ask, keeping the query",
    ),
    ("F1", "help", "This help, on the current mode's keys"),
    ("Esc", "close", "Close the modal"),
];

/// The footer's key hints, most useful first (the line is cut from the
/// right), from [`TEXT_HERE`].
pub fn footer_keys() -> String {
    super::footer_from(TEXT_HERE, &["F6", "F7", "F1", "F2", "Tab", "Enter", "Esc"])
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

    fn collect(rx: Receiver<(u64, GrepMsg)>) -> (Vec<GrepHit>, bool) {
        let mut hits = Vec::new();
        let mut rg = false;
        while let Ok((_, m)) = rx.recv_timeout(std::time::Duration::from_secs(10)) {
            match m {
                GrepMsg::Backend(b) => rg = b,
                GrepMsg::Hit(h) => hits.push(h),
                GrepMsg::Done => break,
                GrepMsg::Error(e) => panic!("search error: {e}"),
            }
        }
        (hits, rg)
    }

    fn fixture() -> PathBuf {
        let dir = crate::search::test_dir("grep");
        std::fs::write(dir.join("a.txt"), "call foo(1)\nfooo bar\nnothing\n").unwrap();
        dir
    }

    /// Plan test 3: an invalid regex is a literal; a valid one is a regex.
    #[test]
    fn invalid_regex_is_searched_as_a_literal() {
        assert!(text_pattern("foo(").literal);
        assert!(!text_pattern("fo+").literal);
        let dir = fixture();
        for force_inproc in [true, false] {
            let (hits, _) = collect(spawn_search("foo(".into(), dir.clone(), 1, force_inproc));
            assert_eq!(hits.len(), 1, "force_inproc={force_inproc}: {hits:?}");
            assert!(hits[0].preview.contains("foo("));
            assert_eq!((hits[0].line, hits[0].col), (1, 6));

            // `fo+` is a regex: it matches both `foo(` and `fooo`.
            let (hits, _) = collect(spawn_search("fo+".into(), dir.clone(), 2, force_inproc));
            assert_eq!(hits.len(), 2, "force_inproc={force_inproc}: {hits:?}");
            assert_eq!(hits.iter().map(|h| h.line).collect::<Vec<_>>(), vec![1, 2]);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn every_message_carries_the_generation() {
        let dir = fixture();
        let rx = spawn_search("bar".into(), dir.clone(), 42, true);
        while let Ok((g, m)) = rx.recv_timeout(std::time::Duration::from_secs(10)) {
            assert_eq!(g, 42);
            if matches!(m, GrepMsg::Done) {
                break;
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
