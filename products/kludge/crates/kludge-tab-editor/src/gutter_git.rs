//! Git in the editor: the signs gutter (`+` added, `~` changed, `_`
//! deleted below - ASCII), the hunks `]c` / `[c` walk, stage / reset /
//! preview of the hunk under the cursor (`<leader> g s` / `g r` / `g p`)
//! and the blame of a line (`<leader> g b`, `g l` as end-of-line text).
//!
//! Like the Git tab, this shells out to `git` (never libgit2). Every git
//! call runs on one worker thread per Editor tab (`kludge-editor-git`);
//! results come back on a channel the tab drains in `Tab::poll`, never in
//! `render`. The diff is the buffer's text - unsaved edits included -
//! against the index (`git show :<path>`), computed in-process, so the
//! signs follow typing (300 ms after it settles) as well as saves and
//! index changes. No `git`, no repo, an untracked file: no signs, no
//! error.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};

/// A gutter sign.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sign {
    Added,
    Changed,
    /// Lines were deleted below this row.
    Deleted,
}

impl Sign {
    /// The ASCII glyph.
    pub(crate) fn glyph(self) -> &'static str {
        match self {
            Self::Added => "+",
            Self::Changed => "~",
            Self::Deleted => "_",
        }
    }
}

/// One hunk between the index and the buffer. `old_index` / `new_index`
/// are 0-based line indexes, the counts may be zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hunk {
    pub old_index: usize,
    pub old_lines: Vec<String>,
    pub new_index: usize,
    pub new_lines: Vec<String>,
}

impl Hunk {
    /// The buffer rows this hunk covers (a deletion: the row above it).
    pub(crate) fn rows(&self) -> (usize, usize) {
        if self.new_lines.is_empty() {
            let r = self.new_index.saturating_sub(1);
            (r, r)
        } else {
            (self.new_index, self.new_index + self.new_lines.len() - 1)
        }
    }

    /// The row `]c` lands on.
    pub(crate) fn first_row(&self) -> usize {
        self.rows().0
    }

    /// `@@ -a,b +c,d @@` for a patch against the index that holds only
    /// this hunk (so the new side starts where the old one does).
    fn header(&self) -> String {
        let (ol, nl) = (self.old_lines.len(), self.new_lines.len());
        let a = if ol == 0 {
            self.old_index
        } else {
            self.old_index + 1
        };
        let c = if nl == 0 {
            self.old_index
        } else {
            self.old_index + 1
        };
        format!("@@ -{a},{ol} +{c},{nl} @@")
    }

    /// The hunk as unified-diff text (the `<leader> g p` preview).
    pub(crate) fn preview(&self) -> String {
        let (ol, nl) = (self.old_lines.len(), self.new_lines.len());
        let a = if ol == 0 {
            self.old_index
        } else {
            self.old_index + 1
        };
        let c = if nl == 0 {
            self.new_index
        } else {
            self.new_index + 1
        };
        let mut out = format!("@@ -{a},{ol} +{c},{nl} @@\n");
        for l in &self.old_lines {
            out.push('-');
            out.push_str(l);
            out.push('\n');
        }
        for l in &self.new_lines {
            out.push('+');
            out.push_str(l);
            out.push('\n');
        }
        out
    }
}

fn split_lines(text: &str) -> Vec<&str> {
    let t = text.strip_suffix('\n').unwrap_or(text);
    if t.is_empty() && text.is_empty() {
        return Vec::new();
    }
    t.split('\n').collect()
}

/// The hunks between the index text and the buffer text, line by line.
pub(crate) fn hunks_between(index: &str, buffer: &str) -> Vec<Hunk> {
    let a = split_lines(index);
    let b = split_lines(buffer);
    let ops = similar::capture_diff_slices(similar::Algorithm::Myers, &a, &b);
    let mut out: Vec<Hunk> = Vec::new();
    for op in ops {
        let (tag, o, n) = op.as_tag_tuple();
        if tag == similar::DiffTag::Equal {
            continue;
        }
        let old_lines: Vec<String> = a[o.clone()].iter().map(|s| s.to_string()).collect();
        let new_lines: Vec<String> = b[n.clone()].iter().map(|s| s.to_string()).collect();
        // Merge a delete + insert that touch into one changed hunk.
        if let Some(last) = out.last_mut()
            && last.old_index + last.old_lines.len() == o.start
            && last.new_index + last.new_lines.len() == n.start
        {
            last.old_lines.extend(old_lines);
            last.new_lines.extend(new_lines);
            continue;
        }
        out.push(Hunk {
            old_index: o.start,
            old_lines,
            new_index: n.start,
            new_lines,
        });
    }
    out
}

/// The sign per buffer row.
pub(crate) fn signs(hunks: &[Hunk]) -> BTreeMap<usize, Sign> {
    let mut out = BTreeMap::new();
    for h in hunks {
        if h.new_lines.is_empty() {
            out.insert(h.first_row(), Sign::Deleted);
            continue;
        }
        let kind = if h.old_lines.is_empty() {
            Sign::Added
        } else {
            Sign::Changed
        };
        for r in h.new_index..h.new_index + h.new_lines.len() {
            out.insert(r, kind);
        }
    }
    out
}

/// The hunk covering buffer `row`.
pub(crate) fn hunk_at(hunks: &[Hunk], row: usize) -> Option<&Hunk> {
    hunks.iter().find(|h| {
        let (a, b) = h.rows();
        row >= a && row <= b
    })
}

/// A patch staging `hunk` alone (`git apply --cached --unidiff-zero`).
pub(crate) fn patch_for(hunk: &Hunk, rel: &str) -> String {
    let mut out = format!("diff --git a/{rel} b/{rel}\n--- a/{rel}\n+++ b/{rel}\n");
    out.push_str(&hunk.header());
    out.push('\n');
    for l in &hunk.old_lines {
        out.push('-');
        out.push_str(l);
        out.push('\n');
    }
    for l in &hunk.new_lines {
        out.push('+');
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// `buffer` with `hunk` put back to the index's lines (`<leader> g r`).
pub(crate) fn reset_text(buffer: &str, hunk: &Hunk) -> String {
    let trailing = buffer.ends_with('\n');
    let mut rows: Vec<String> = split_lines(buffer).iter().map(|s| s.to_string()).collect();
    let end = (hunk.new_index + hunk.new_lines.len()).min(rows.len());
    let start = hunk.new_index.min(end);
    rows.splice(start..end, hunk.old_lines.iter().cloned());
    let mut out = rows.join("\n");
    if trailing {
        out.push('\n');
    }
    out
}

/// One blamed line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Blame {
    pub author: String,
    pub date: String,
    pub summary: String,
    pub sha: String,
}

impl Blame {
    /// `author  date  summary  sha` (the status line, the `g l` text).
    pub(crate) fn line(&self) -> String {
        format!(
            "{}  {}  {}  {}",
            self.author, self.date, self.summary, self.sha
        )
    }
}

/// `YYYY-MM-DD` for a Unix time (UTC; civil-from-days).
pub(crate) fn ymd(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Parse `git blame --porcelain` for one line.
pub(crate) fn parse_blame(out: &str) -> Option<Blame> {
    let mut lines = out.lines();
    let first = lines.next()?;
    let sha = first.split_whitespace().next()?.to_string();
    let mut b = Blame {
        author: String::new(),
        date: String::new(),
        summary: String::new(),
        sha: sha.chars().take(8).collect(),
    };
    for l in lines {
        if let Some(a) = l.strip_prefix("author ") {
            b.author = a.to_string();
        } else if let Some(t) = l.strip_prefix("author-time ") {
            b.date = t.trim().parse::<i64>().map(ymd).unwrap_or_default();
        } else if let Some(s) = l.strip_prefix("summary ") {
            b.summary = s.to_string();
        }
    }
    if sha.chars().all(|c| c == '0') {
        b.author = "you".into();
        b.summary = "not committed yet".into();
    }
    Some(b)
}

// ---------------------------------------------------------------------
// The worker
// ---------------------------------------------------------------------

/// Work for the git thread. `env` is the session's child environment.
pub(crate) enum GitJob {
    /// Diff `text` (the buffer, unsaved edits included) against the index.
    Diff {
        path: PathBuf,
        text: String,
        rev: u64,
        env: Vec<(String, String)>,
    },
    /// Stage one hunk.
    Stage {
        path: PathBuf,
        hunk: Hunk,
        env: Vec<(String, String)>,
    },
    /// Blame 0-based `row` of `text`.
    Blame {
        path: PathBuf,
        row: usize,
        text: String,
        eol: bool,
        env: Vec<(String, String)>,
    },
}

/// What came back.
pub(crate) enum GitResult {
    /// `None`: not in a repo, untracked, no `git` - no signs.
    Diff {
        path: PathBuf,
        rev: u64,
        hunks: Option<Vec<Hunk>>,
        /// The thread the job ran on (the test checks it is not the
        /// session's).
        thread: String,
    },
    Staged {
        path: PathBuf,
        result: Result<(), String>,
    },
    Blame {
        path: PathBuf,
        row: usize,
        eol: bool,
        result: Result<Blame, String>,
    },
}

fn git(dir: &Path, env: &[(String, String)]) -> Command {
    let mut c = Command::new(git_program(env));
    c.arg("-C")
        .arg(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::piped());
    kludge_tab_api::apply_env(&mut c, env);
    c
}

/// `git`, found on the `PATH` the child gets when `env` sets one - as
/// `execvp` would find it. std starts a bare program name under a changed
/// `PATH` with `fork` + `execvp`, and a `fork` of the server takes every
/// allocator lock for its length and leaves every page copy-on-write until
/// the child execs: each diff (asked 300 ms into every burst of typing,
/// two `git` runs) stalled the session's frame. With a full path std uses
/// `posix_spawn`. Not found, or `env` leaves `PATH` alone: the bare name,
/// started as before (the same error when there is none).
fn git_program(env: &[(String, String)]) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bare = PathBuf::from("git");
    let Some((_, path)) = env.iter().rev().find(|(k, _)| k == "PATH") else {
        return bare;
    };
    if path.is_empty() {
        return bare;
    }
    std::env::split_paths(path)
        // An empty entry is the current directory, as for `execvp`.
        .map(|d| {
            if d.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                d
            }
        })
        .map(|d| d.join("git"))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
        .unwrap_or(bare)
}

/// `(repo root, path relative to it with /)`, or `None` outside a repo.
fn repo_of(path: &Path, env: &[(String, String)]) -> Option<(PathBuf, String)> {
    let dir = path.parent()?;
    let out = git(dir, env)
        .args(["rev-parse", "--show-toplevel"])
        .stdout(Stdio::piped())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let root = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let root = std::fs::canonicalize(&root).unwrap_or(root);
    let full = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let rel = full.strip_prefix(&root).ok()?;
    let rel = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    Some((root, rel))
}

fn run_with_stdin(mut cmd: Command, input: &str) -> Result<String, String> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("git: {e}"))?;
    if let Some(mut si) = child.stdin.take() {
        let _ = si.write_all(input.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| format!("git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.lines().next().unwrap_or("git failed").to_string())
    }
}

fn run(job: GitJob) -> GitResult {
    match job {
        GitJob::Diff {
            path,
            text,
            rev,
            env,
        } => {
            let hunks = repo_of(&path, &env).and_then(|(root, rel)| {
                let out = git(&root, &env)
                    .args(["show", &format!(":{rel}")])
                    .stdout(Stdio::piped())
                    .output()
                    .ok()?;
                if !out.status.success() {
                    return None;
                }
                let index = String::from_utf8_lossy(&out.stdout);
                Some(hunks_between(&index, &text))
            });
            GitResult::Diff {
                path,
                rev,
                hunks,
                thread: std::thread::current().name().unwrap_or("").to_string(),
            }
        }
        GitJob::Stage { path, hunk, env } => {
            let result = match repo_of(&path, &env) {
                None => Err("not in a git repository".to_string()),
                Some((root, rel)) => {
                    let mut c = git(&root, &env);
                    c.args(["apply", "--cached", "--unidiff-zero", "-"]);
                    run_with_stdin(c, &patch_for(&hunk, &rel)).map(|_| ())
                }
            };
            GitResult::Staged { path, result }
        }
        GitJob::Blame {
            path,
            row,
            text,
            eol,
            env,
        } => {
            let result = match repo_of(&path, &env) {
                None => Err("not in a git repository".to_string()),
                Some((root, rel)) => {
                    let n = (row + 1).to_string();
                    let mut c = git(&root, &env);
                    c.args([
                        "blame",
                        "--porcelain",
                        "-L",
                        &format!("{n},{n}"),
                        "--contents",
                        "-",
                        "--",
                    ])
                    .arg(&rel);
                    run_with_stdin(c, &text)
                        .and_then(|o| parse_blame(&o).ok_or_else(|| "no blame".to_string()))
                }
            };
            GitResult::Blame {
                path,
                row,
                eol,
                result,
            }
        }
    }
}

/// The tab's git thread: started on the first job, gone with the tab.
#[derive(Default)]
pub(crate) struct GitWorker {
    tx: Option<Sender<GitJob>>,
    rx: Option<Receiver<GitResult>>,
    /// Jobs sent and not answered yet.
    out: usize,
}

impl GitWorker {
    /// Queue `job` on the worker thread.
    pub(crate) fn send(&mut self, job: GitJob) {
        if self.tx.is_none() {
            let (jtx, jrx) = mpsc::channel::<GitJob>();
            let (rtx, rrx) = mpsc::channel::<GitResult>();
            let spawned = std::thread::Builder::new()
                .name("kludge-editor-git".into())
                .spawn(move || {
                    while let Ok(job) = jrx.recv() {
                        if rtx.send(run(job)).is_err() {
                            return;
                        }
                    }
                });
            if spawned.is_err() {
                return;
            }
            self.tx = Some(jtx);
            self.rx = Some(rrx);
        }
        if let Some(tx) = self.tx.as_ref()
            && tx.send(job).is_ok()
        {
            self.out += 1;
        }
    }

    /// Every job sent has been answered (tests).
    #[cfg(test)]
    pub(crate) fn idle(&self) -> bool {
        self.out == 0
    }

    /// Results that arrived.
    pub(crate) fn drain(&mut self) -> Vec<GitResult> {
        let Some(rx) = self.rx.as_ref() else {
            return Vec::new();
        };
        let got: Vec<GitResult> = rx.try_iter().collect();
        self.out = self.out.saturating_sub(got.len());
        got
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A changed `PATH` gets `git` by its full path (so std can
    /// `posix_spawn` it instead of forking the server); no `PATH` in the
    /// env, a removed one, or no `git` on it: the bare name, as before.
    #[test]
    fn git_is_found_on_the_childs_path() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("kludge-gitprog-{}", std::process::id()));
        let (bin, empty) = (dir.join("bin"), dir.join("empty"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&empty).unwrap();
        let git = bin.join("git");
        std::fs::write(&git, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = |p: String| vec![("PATH".to_string(), p)];
        let both = format!("{}:{}", empty.display(), bin.display());
        assert_eq!(git_program(&path(both)), git);
        assert_eq!(git_program(&[]), PathBuf::from("git"));
        assert_eq!(git_program(&path(String::new())), PathBuf::from("git"));
        assert_eq!(
            git_program(&path(empty.display().to_string())),
            PathBuf::from("git")
        );
        // The last `PATH` wins, as `apply_env` sets them in order.
        let env = vec![
            ("PATH".to_string(), empty.display().to_string()),
            ("PATH".to_string(), bin.display().to_string()),
        ];
        assert_eq!(git_program(&env), git);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hunks_and_signs() {
        let index = "a\nb\nc\nd\ne\n";
        let buf = "a\nB\nc\nnew\nd\n";
        let h = hunks_between(index, buf);
        assert_eq!(h.len(), 3, "{h:?}");
        let s = signs(&h);
        assert_eq!(s.get(&1), Some(&Sign::Changed));
        assert_eq!(s.get(&3), Some(&Sign::Added));
        assert_eq!(s.get(&4), Some(&Sign::Deleted), "e deleted below d");
        assert_eq!(
            hunk_at(&h, 3).map(|x| x.new_lines.clone()),
            Some(vec!["new".into()])
        );
        assert!(hunk_at(&h, 0).is_none());
        assert_eq!(reset_text(buf, &h[0]), "a\nb\nc\nnew\nd\n");
        assert_eq!(reset_text(buf, &h[1]), "a\nB\nc\nd\n");
        assert_eq!(reset_text(buf, &h[2]), "a\nB\nc\nnew\nd\ne\n");
        assert!(h[0].preview().starts_with("@@ -2,1 +2,1 @@\n-b\n+B\n"));
        assert!(patch_for(&h[1], "x.txt").contains("@@ -3,0 +4,1 @@\n+new\n"));
    }

    #[test]
    fn blame_porcelain_and_dates() {
        let out = "0123456789abcdef0123456789abcdef01234567 3 3 1\nauthor Ada\n\
                   author-mail <a@x>\nauthor-time 1700000000\nauthor-tz +0000\n\
                   summary fix the parser\nfilename a.rs\n\tlet x = 1;\n";
        let b = parse_blame(out).unwrap();
        assert_eq!(b.line(), "Ada  2023-11-14  fix the parser  01234567");
        assert_eq!(ymd(0), "1970-01-01");
        assert_eq!(ymd(951_782_400), "2000-02-29");
        let z = parse_blame(
            "0000000000000000000000000000000000000000 1 1 1\nauthor Not Committed Yet\n",
        )
        .unwrap();
        assert_eq!(z.summary, "not committed yet");
    }
}
