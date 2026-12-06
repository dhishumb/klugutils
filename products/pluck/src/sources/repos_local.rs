//! Repos' code search without GitHub's index (Unreleased).
//!
//! On the user's first real use of `/word` (3.40/3.41), GitHub's code
//! search answered `{"total_count":0,"incomplete_results":true}` for any
//! word in their own public repository: the REST API searches GitHub's
//! legacy index, which leaves many repositories (and most forks) out, so
//! Pluck said "found no files" about code it had never searched. Now a
//! repository is searched where its files are:
//!
//! 1. A clone on disk (the clones the top lists, `github::scan_paths`):
//!    `git grep` at a commit of it, through a `Runner` (never a shell):
//!    the open ref when the clone has it (`<ref>`, else `origin/<ref>`),
//!    else its `HEAD`, said so. No checkout; the working tree is not
//!    touched.
//! 2. A copy fetched once on Enter (`Fetch this repository to search
//!    it`): `gh api repos/<o>/<r>/tarball/<ref>` written to a file as it
//!    comes (`Gh::download`), its names checked (`tar -tzf`: none
//!    absolute, none with a `..`, one top folder), unpacked (`tar -xzf
//!    … --strip-components=1`), symlinks taken out, then `grep -r` over
//!    it. Kept under `<data>/cache/repos/<host>/<owner>/<repo>/<tree
//!    sha>/` (`Copies`), at most `KEPT` copies and `KEPT_BYTES` in all,
//!    the least recently searched removed first. Downloaded and unpacked
//!    under `.part-<sha>` names and renamed into place only when whole,
//!    so a stopped or failed fetch leaves nothing a later search trusts.
//!    Nothing from it is ever run.
//!
//! The typed text is one literal phrase (`-F`), any case (`-i`), binary
//! files skipped (`-I`). At most `PER_FILE` lines of a file, `LINES_MAX`
//! lines and `BYTES_MAX` bytes are read (the process is ended there) and
//! `github::CODE_MAX` files shown, each with its line numbers. The log
//! has the verbs, exit codes, counts and times: never the words, a path
//! or a repository.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::super::cli::Runner;
use super::github::{self, CodeFound, CodeHit, Content, Fragment, Gh};
use crate::command::{Failure, Pipe};

/// A file's lines read at most.
pub const PER_FILE: usize = 5;
/// Lines read from one search at most (the process is ended there).
pub const LINES_MAX: usize = 200;
/// Bytes read from one search at most.
pub const BYTES_MAX: usize = 256 * 1024;
/// A line's characters shown at most.
const LINE_CHARS: usize = 400;
/// One search's (or a `rev-parse`'s) deadline.
pub const SEARCH_TIMEOUT: Duration = Duration::from_secs(20);
/// A repository bigger than this (GitHub's `size`, or the download
/// itself) is not fetched.
pub const FETCH_MAX: u64 = 200 * 1024 * 1024;
/// The download's deadline.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Listing and unpacking the download, each.
const UNPACK_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Copies kept at most, and their bytes in all.
pub const KEPT: usize = 5;
pub const KEPT_BYTES: u64 = 500 * 1024 * 1024;
/// Names in a download at most.
const ENTRIES_MAX: usize = 300_000;

/// The programs a search without GitHub runs, and where copies are kept
/// (each None: that way is not offered).
#[derive(Clone, Default)]
pub struct Tools {
    pub git: Option<Arc<dyn Runner>>,
    pub tar: Option<Arc<dyn Runner>>,
    pub grep: Option<Arc<dyn Runner>>,
    /// `<data>/cache/repos`.
    pub cache: Option<PathBuf>,
}

impl Tools {
    /// This machine's `git`, `tar` and `grep`, and Pluck's cache folder.
    pub fn detect() -> Tools {
        let bin =
            |p: Option<PathBuf>| p.map(|p| Arc::new(super::super::cli::Bin(p)) as Arc<dyn Runner>);
        let first = |c: &[&str]| {
            c.iter()
                .map(PathBuf::from)
                .find(|p| crate::command::is_executable(p))
        };
        Tools {
            git: bin(first(GIT)),
            tar: bin(first(&["/usr/bin/tar", "/bin/tar"])),
            grep: bin(first(&["/usr/bin/grep", "/bin/grep"])),
            cache: crate::paths::dir().map(|d| d.join("cache").join("repos")),
        }
    }

    /// The fetched copies, when a fetch can be made and searched.
    pub fn copies(&self) -> Option<Copies> {
        self.tar.as_ref()?;
        self.grep.as_ref()?;
        self.cache.clone().map(|root| Copies { root })
    }
}

/// Where `git` is looked for. On macOS `/usr/bin/git` is a stub that
/// offers to install the developer tools (a window) when they are
/// missing: it is never run; the tools' own `git` is, or Homebrew's.
#[cfg(target_os = "macos")]
const GIT: &[&str] = &[
    "/opt/homebrew/bin/git",
    "/usr/local/bin/git",
    "/Library/Developer/CommandLineTools/usr/bin/git",
    "/Applications/Xcode.app/Contents/Developer/usr/bin/git",
];
#[cfg(not(target_os = "macos"))]
const GIT: &[&str] = &["/usr/bin/git", "/bin/git", "/usr/local/bin/git"];

/// Where a file a local search found is read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Local {
    /// A clone, at a commit (`git cat-file blob <commit>:<path>`).
    Clone { dir: PathBuf, commit: String },
    /// A fetched copy's folder.
    Copy { dir: PathBuf },
}

// ───────────────────────── reading a search ─────────────────────────

/// Where `words` (one phrase) is in `line`, ignoring ASCII case, as byte
/// ranges (at most 8).
pub fn marks_in(line: &str, words: &str) -> Vec<(usize, usize)> {
    if words.is_empty() {
        return Vec::new();
    }
    let (low, w) = (line.to_ascii_lowercase(), words.to_ascii_lowercase());
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = low.get(from..).and_then(|s| s.find(&w)) {
        let (a, b) = (from + i, from + i + w.len());
        if line.is_char_boundary(a) && line.is_char_boundary(b) {
            out.push((a, b));
        }
        from = b;
        if out.len() >= 8 {
            break;
        }
    }
    out
}

/// One line of a search's output: `name\0LINE\0text` (git grep `-z`) or
/// `name\0LINE:text` (grep `--null`), the name after `strip` (git's
/// `<commit>:`, grep's `<dir>/`). None: not one (or a path that is not
/// a repository's).
pub fn parse_line<'a>(rec: &'a str, strip: &str) -> Option<(&'a str, u32, &'a str)> {
    let (name, rest) = rec.split_once('\0')?;
    let path = name.strip_prefix(strip)?;
    if path.is_empty() || !github::valid_path(path) {
        return None;
    }
    let (num, text) = match rest.split_once('\0') {
        Some((n, t)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => (n, t),
        _ => rest.split_once(':')?,
    };
    let line = num.parse().ok().filter(|&n: &u32| n > 0)?;
    Some((path, line, text.trim_end_matches('\r')))
}

/// A search's output as one hit per file, in the order found: at most
/// `PER_FILE` lines of each, `github::CODE_MAX` files. `cut`: the output
/// was ended early (more may match).
pub fn hits_of(out: &str, strip: &str, words: &str, cut: bool) -> CodeFound {
    let mut hits: Vec<CodeHit> = Vec::new();
    let mut more = cut;
    for rec in out.split('\n') {
        let Some((path, line, text)) = parse_line(rec, strip) else {
            continue;
        };
        let at = match hits.iter().position(|h| h.path == path) {
            Some(i) => i,
            None if hits.len() >= github::CODE_MAX => {
                more = true;
                continue;
            }
            None => {
                hits.push(CodeHit {
                    path: path.to_string(),
                    fragments: Vec::new(),
                });
                hits.len() - 1
            }
        };
        let h = &mut hits[at];
        if h.fragments.len() >= PER_FILE {
            continue;
        }
        let text: String = text.chars().take(LINE_CHARS).collect();
        let marks = marks_in(&text, words);
        h.fragments.push(Fragment {
            text,
            marks,
            line: Some(line),
        });
    }
    CodeFound {
        total: hits.len() as u64,
        hits,
        incomplete: more,
    }
}

/// `runner args…` read for at most `LINES_MAX` lines or `BYTES_MAX`
/// bytes (then ended): what it printed, and whether it was ended early.
/// Exit 1 with nothing on stderr is no match (grep's and git grep's).
/// `cancel` ends it (Err `cancelled`). Logged as `verb`, the exit code,
/// the lines and the time.
pub fn bounded(
    runner: &dyn Runner,
    verb: &str,
    args: &[String],
    cancel: &AtomicBool,
) -> Result<(String, bool), String> {
    let t = Instant::now();
    let stop = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    let (mut out, mut err, mut cut) = (Vec::new(), Vec::new(), false);
    let (code, r) = std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) {
                    stop.store(true, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let r = runner.stream(args, None, SEARCH_TIMEOUT, Some(&stop), &mut |pipe, b| {
            match pipe {
                Pipe::Out if !cut => {
                    let room = BYTES_MAX.saturating_sub(out.len());
                    out.extend_from_slice(&b[..b.len().min(room)]);
                    // The first `LINES_MAX` lines kept, the rest dropped.
                    let end = out
                        .iter()
                        .enumerate()
                        .filter(|&(_, &c)| c == b'\n')
                        .nth(LINES_MAX - 1)
                        .map(|(i, _)| i + 1);
                    if let Some(end) = end {
                        out.truncate(end);
                    }
                    if b.len() > room || end.is_some() {
                        cut = true;
                        stop.store(true, Ordering::Relaxed);
                    }
                }
                Pipe::Out => {}
                Pipe::Err => {
                    let room = (16 * 1024usize).saturating_sub(err.len());
                    err.extend_from_slice(&b[..b.len().min(room)]);
                }
            }
        });
        done.store(true, Ordering::Relaxed);
        r
    });
    let text = String::from_utf8_lossy(&out).into_owned();
    let stderr = String::from_utf8_lossy(&err).into_owned();
    let lines = text.lines().count();
    let ms = t.elapsed().as_millis();
    let code_s = code.map_or("-".to_string(), |c| c.to_string());
    say!(
        "repos: {verb} exit {code_s} · {lines} lines{} in {ms} ms",
        if cut { ", cut" } else { "" }
    );
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    match r {
        Ok(()) => Ok((text, cut)),
        Err(Failure::Cancelled) if cut => Ok((text, true)),
        Err(Failure::Exit(_)) if code == Some(1) && stderr.trim().is_empty() => {
            Ok((String::new(), false))
        }
        Err(Failure::Exit(_)) => Err(first_line(&stderr)),
        Err(Failure::TimedOut) => Err(format!(
            "{verb} did not answer in {} s",
            SEARCH_TIMEOUT.as_secs()
        )),
        Err(Failure::Cancelled) => Err("cancelled".into()),
        Err(Failure::Spawn(e)) => Err(format!("couldn't start {verb} ({e})")),
    }
}

/// stderr's first line, without any path in it (for a row).
fn first_line(stderr: &str) -> String {
    let l = stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("failed");
    l.split_whitespace()
        .filter(|w| !w.contains('/'))
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect()
}

// ───────────────────────── a clone ─────────────────────────

/// The commit of a clone searched, and how a row names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloneAt {
    pub dir: PathBuf,
    pub commit: String,
    /// The open ref, `origin/<ref>`, or `HEAD`.
    pub label: String,
    /// Said when the open ref is not in the clone.
    pub note: Option<String>,
}

/// `git -C <dir> rev-parse --verify --quiet <rev>^{commit}`.
pub fn rev_parse_args(dir: &Path, rev: &str) -> Vec<String> {
    vec![
        "-C".into(),
        dir.to_string_lossy().into_owned(),
        "rev-parse".into(),
        "--verify".into(),
        "--quiet".into(),
        format!("{rev}^{{commit}}"),
    ]
}

/// `git -C <dir> -c core.fsmonitor=false grep -n -I -i -F -z --no-color
/// --no-column --full-name [--max-count=PER_FILE] -e <words> <commit>
/// --`: the commit searched, not the working tree; the words one `-e`
/// value (never a flag of git's), a literal phrase; a user's
/// `color.grep` or `grep.column` can't change what is printed.
pub fn git_grep_args(dir: &Path, commit: &str, words: &str, max_count: bool) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "-C".into(),
        dir.to_string_lossy().into_owned(),
        "-c".into(),
        "core.fsmonitor=false".into(),
        "grep".into(),
        "-n".into(),
        "-I".into(),
        "-i".into(),
        "-F".into(),
        "-z".into(),
        "--no-color".into(),
        "--no-column".into(),
        "--full-name".into(),
    ];
    if max_count {
        a.push(format!("--max-count={PER_FILE}"));
    }
    a.extend(["-e".into(), words.into(), commit.into(), "--".into()]);
    a
}

/// The commit to search in the clone at `dir`: the open ref when it has
/// it, else `origin/<ref>`, else its `HEAD` (said).
pub fn clone_at(
    git: &dyn Runner,
    dir: &Path,
    r#ref: &str,
    cancel: &AtomicBool,
) -> Result<CloneAt, String> {
    let mut tries: Vec<String> = Vec::new();
    if github::valid_ref(r#ref) {
        tries.push(r#ref.to_string());
        tries.push(format!("origin/{}", r#ref));
    }
    tries.push("HEAD".into());
    for rev in tries {
        let t = Instant::now();
        let (code, r) = git.run(&rev_parse_args(dir, &rev), SEARCH_TIMEOUT, Some(cancel));
        say!(
            "repos: git rev-parse exit {} in {} ms",
            code.map_or("-".to_string(), |c| c.to_string()),
            t.elapsed().as_millis()
        );
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let Ok(o) = r else {
            if let Err(Failure::Spawn(e)) = r {
                return Err(format!("couldn't start git ({e})"));
            }
            continue;
        };
        let sha = o.text.trim().to_ascii_lowercase();
        if !github::valid_sha(&sha) {
            continue;
        }
        let note = (rev == "HEAD" && rev != r#ref)
            .then(|| format!("your clone has no {}: searched its HEAD", r#ref));
        return Ok(CloneAt {
            dir: dir.to_path_buf(),
            commit: sha,
            label: rev,
            note,
        });
    }
    Err("git couldn't read the clone".into())
}

/// Search the clone at `dir` for `words` at the open ref (`clone_at`).
/// An older git without `--max-count` (before 2.38) is asked again
/// without it.
pub fn search_clone(
    git: &dyn Runner,
    dir: &Path,
    r#ref: &str,
    words: &str,
    cancel: &AtomicBool,
) -> Result<(CodeFound, CloneAt), String> {
    let at = clone_at(git, dir, r#ref, cancel)?;
    let strip = format!("{}:", at.commit);
    let r = match bounded(
        git,
        "git grep",
        &git_grep_args(dir, &at.commit, words, true),
        cancel,
    ) {
        Err(e) if e.contains("max-count") => bounded(
            git,
            "git grep",
            &git_grep_args(dir, &at.commit, words, false),
            cancel,
        ),
        r => r,
    };
    let (out, cut) = r?;
    Ok((hits_of(&out, &strip, words, cut), at))
}

// ───────────────────────── a fetched copy ─────────────────────────

/// `grep -r -n -I -i -F --null -m PER_FILE -e <words> -- <dir>`.
pub fn grep_args(dir: &Path, words: &str) -> Vec<String> {
    vec![
        "-r".into(),
        "-n".into(),
        "-I".into(),
        "-i".into(),
        "-F".into(),
        "--null".into(),
        "-m".into(),
        PER_FILE.to_string(),
        "-e".into(),
        words.into(),
        "--".into(),
        dir.to_string_lossy().into_owned(),
    ]
}

/// Search the fetched copy at `dir` for `words`.
pub fn search_copy(
    grep: &dyn Runner,
    dir: &Path,
    words: &str,
    cancel: &AtomicBool,
) -> Result<CodeFound, String> {
    let (out, cut) = bounded(grep, "grep", &grep_args(dir, words), cancel)?;
    let strip = format!("{}/", dir.to_string_lossy());
    Ok(hits_of(&out, &strip, words, cut))
}

/// A file a local search found, as a preview reads it: at most
/// `github::PREVIEW_MAX` (more is `TooBig`). A copy's file is opened
/// only when no symlink is on its way.
pub fn read_file(git: Option<&dyn Runner>, at: &Local, path: &str) -> Result<Content, String> {
    if !github::valid_path(path) || path.is_empty() {
        return Err("not a path in the repository".into());
    }
    let max = github::PREVIEW_MAX;
    match at {
        Local::Clone { dir, commit } => {
            let git = git.ok_or("git isn't here any more")?;
            let args: Vec<String> = vec![
                "-C".into(),
                dir.to_string_lossy().into_owned(),
                "cat-file".into(),
                "blob".into(),
                format!("{commit}:{path}"),
            ];
            let t = Instant::now();
            let (code, r) = git.run_cap(&args, SEARCH_TIMEOUT, max as usize + 1);
            say!(
                "repos: git cat-file exit {} in {} ms",
                code.map_or("-".to_string(), |c| c.to_string()),
                t.elapsed().as_millis()
            );
            match r {
                Ok(o) if o.truncated || o.text.len() as u64 > max => {
                    Ok(Content::TooBig(o.text.len() as u64))
                }
                Ok(o) => Ok(github::content_of(o.text.as_bytes())),
                Err(f) => Err(format!("git couldn't read it ({f})")),
            }
        }
        Local::Copy { dir } => {
            use std::io::Read;
            let mut cur = dir.clone();
            for seg in path.split('/') {
                cur.push(seg);
                let m = std::fs::symlink_metadata(&cur)
                    .map_err(|e| format!("couldn't read it ({e})"))?;
                if m.file_type().is_symlink() {
                    return Err("a symlink (not followed)".into());
                }
            }
            let mut o = std::fs::OpenOptions::new();
            o.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.custom_flags(libc::O_NOFOLLOW);
            }
            let f = o
                .open(&cur)
                .map_err(|e| format!("couldn't read it ({e})"))?;
            let size = f.metadata().map(|m| m.len()).unwrap_or(0);
            if size > max {
                return Ok(Content::TooBig(size));
            }
            let mut b = Vec::new();
            f.take(max + 1)
                .read_to_end(&mut b)
                .map_err(|e| format!("couldn't read it ({e})"))?;
            Ok(github::content_of(&b))
        }
    }
}

/// The fetched copies: `<root>/<host>/<owner>/<repo>/<sha>/`, each with
/// `<sha>.used` beside it (`<seconds> <bytes> <ref>`: when it was last
/// searched, its size, the ref it was fetched for).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copies {
    pub root: PathBuf,
}

/// One copy kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub dir: PathBuf,
    pub used: i64,
    pub bytes: u64,
    pub r#ref: String,
}

/// How far a fetch is (read by its row).
#[derive(Debug, Default)]
pub struct Progress {
    pub bytes: AtomicU64,
    pub unpacking: AtomicBool,
}

impl Copies {
    /// A repository's folder (names checked, owner and repo lower case).
    pub fn repo_dir(&self, host: &str, owner: &str, repo: &str) -> Option<PathBuf> {
        let host = github::clean_host(host)
            .ok()
            .filter(|h| !h.is_empty() && !h.contains(['/', '\\']) && h != "." && h != "..")?;
        (github::valid_name(owner, true) && github::valid_name(repo, false)).then(|| {
            self.root
                .join(host)
                .join(owner.to_ascii_lowercase())
                .join(repo.to_ascii_lowercase())
        })
    }

    /// The whole copy of `sha` when there is one (a real folder, not a
    /// symlink; a `.part-` one is never it).
    pub fn find(&self, host: &str, owner: &str, repo: &str, sha: &str) -> Option<PathBuf> {
        if !github::valid_sha(sha) {
            return None;
        }
        let d = self.repo_dir(host, owner, repo)?.join(sha);
        std::fs::symlink_metadata(&d)
            .is_ok_and(|m| m.is_dir())
            .then_some(d)
    }

    /// Mark the copy at `dir` used now (`secs`), keeping its size and ref.
    pub fn touch(&self, dir: &Path, secs: i64) {
        let (bytes, r#ref) =
            read_used(dir).map_or_else(|| (du(dir), String::new()), |k| (k.bytes, k.r#ref));
        write_used(dir, secs, bytes, &r#ref);
    }

    /// Every copy kept.
    pub fn kept(&self) -> Vec<Kept> {
        let mut out = Vec::new();
        for host in subdirs(&self.root) {
            for owner in subdirs(&host) {
                for repo in subdirs(&owner) {
                    for d in subdirs(&repo) {
                        let name = d.file_name().map(|n| n.to_string_lossy().into_owned());
                        if !name.is_some_and(|n| github::valid_sha(&n)) {
                            continue;
                        }
                        let k = read_used(&d).unwrap_or_else(|| Kept {
                            bytes: du(&d),
                            dir: d.clone(),
                            used: 0,
                            r#ref: String::new(),
                        });
                        out.push(Kept { dir: d, ..k });
                    }
                }
            }
        }
        out
    }

    /// Least recently searched first, copies go until at most `KEPT` and
    /// `KEPT_BYTES` are left; `keep` (the one just made) stays.
    pub fn evict(&self, keep: &Path) -> usize {
        let mut v = self.kept();
        v.sort_by_key(|k| k.used);
        let mut n = v.len();
        let mut total: u64 = v.iter().map(|k| k.bytes).sum();
        let mut gone = 0;
        for k in &v {
            if n <= KEPT && total <= KEPT_BYTES {
                break;
            }
            if k.dir == keep {
                continue;
            }
            remove_copy(&k.dir);
            n -= 1;
            total = total.saturating_sub(k.bytes);
            gone += 1;
        }
        gone
    }
}

fn subdirs(d: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(d) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

fn used_file(dir: &Path) -> PathBuf {
    let mut s = dir.as_os_str().to_owned();
    s.push(".used");
    PathBuf::from(s)
}

fn read_used(dir: &Path) -> Option<Kept> {
    let t = std::fs::read_to_string(used_file(dir)).ok()?;
    let mut w = t.split_whitespace();
    Some(Kept {
        dir: dir.to_path_buf(),
        used: w.next()?.parse().ok()?,
        bytes: w.next()?.parse().ok()?,
        r#ref: w.next().unwrap_or("").to_string(),
    })
}

fn write_used(dir: &Path, secs: i64, bytes: u64, r#ref: &str) {
    let _ = std::fs::write(used_file(dir), format!("{secs} {bytes} {}\n", r#ref));
}

/// A copy and its `.used` gone.
pub fn remove_copy(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_file(used_file(dir));
}

/// The bytes of the files below `dir` (symlinks not followed).
pub fn du(dir: &Path) -> u64 {
    let mut n = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let Ok(m) = std::fs::symlink_metadata(e.path()) else {
                continue;
            };
            if m.is_dir() {
                stack.push(e.path());
            } else if m.is_file() {
                n += m.len();
            }
        }
    }
    n
}

/// Every symlink below `dir` taken out (a copy is searched and read, and
/// nothing in it may point outside it). How many.
fn unlink_symlinks(dir: &Path) -> usize {
    let mut n = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let Ok(m) = std::fs::symlink_metadata(e.path()) else {
                continue;
            };
            if m.file_type().is_symlink() {
                if std::fs::remove_file(e.path()).is_ok() {
                    n += 1;
                }
            } else if m.is_dir() {
                stack.push(e.path());
            }
        }
    }
    n
}

/// One name of a download, to be unpacked with its top folder stripped:
/// Ok(true) for a file or folder, Ok(false) for one that holds none (an
/// empty line, `pax_global_header`: git's comment); Err when it is
/// absolute, holds a `..`, or is below another top folder than `top`
/// (the first name's, kept there).
fn check_name(name: &str, top: &mut Option<String>) -> Result<bool, String> {
    let name = name.trim_end_matches('\r');
    if name.is_empty() || name == "pax_global_header" {
        return Ok(false);
    }
    let outside = || Err("it holds a path outside its folder".to_string());
    if name.starts_with('/') || name.contains('\0') {
        return outside();
    }
    let name = name.strip_prefix("./").unwrap_or(name);
    let mut segs = name.split('/');
    let first = segs.next().unwrap_or("");
    if first.is_empty() || first == ".." || segs.any(|s| s == "..") {
        return outside();
    }
    match top {
        None => *top = Some(first.to_string()),
        Some(t) if t != first => return Err("it holds more than one top folder".into()),
        _ => {}
    }
    Ok(true)
}

/// Whether a download's names are all safe (`check_name`): how many.
#[cfg(test)]
pub fn check_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Result<usize, String> {
    let mut top = None;
    let mut n = 0;
    for name in names {
        if check_name(name, &mut top)? {
            n += 1;
            if n > ENTRIES_MAX {
                return Err(format!("more than {ENTRIES_MAX} files"));
            }
        }
    }
    if n == 0 {
        return Err("it was empty".into());
    }
    Ok(n)
}

/// `tar -tzf <file>`, each name checked as it comes (`check_name`; the
/// listing is ended at the first bad one).
fn check_listing(tar: &dyn Runner, file: &Path, cancel: &AtomicBool) -> Result<usize, String> {
    let args: Vec<String> = vec![
        "-t".into(),
        "-z".into(),
        "-f".into(),
        file.to_string_lossy().into_owned(),
    ];
    let t = Instant::now();
    let (mut buf, mut top, mut seen, mut bad) = (Vec::new(), None, 0usize, None::<String>);
    let check = |line: &[u8], top: &mut Option<String>, seen: &mut usize| match check_name(
        &String::from_utf8_lossy(line),
        top,
    ) {
        Ok(true) => {
            *seen += 1;
            (*seen > ENTRIES_MAX).then(|| format!("more than {ENTRIES_MAX} files"))
        }
        Ok(false) => None,
        Err(e) => Some(e),
    };
    let stop = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    let (code, r) = std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) {
                    stop.store(true, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let r = tar.stream(&args, None, UNPACK_TIMEOUT, Some(&stop), &mut |pipe, b| {
            if pipe != Pipe::Out || bad.is_some() {
                return;
            }
            buf.extend_from_slice(b);
            while let Some(i) = buf.iter().position(|&c| c == b'\n') {
                let line: Vec<u8> = buf.drain(..=i).collect();
                if let Some(e) = check(&line[..i], &mut top, &mut seen) {
                    bad = Some(e);
                    stop.store(true, Ordering::Relaxed);
                    return;
                }
            }
        });
        done.store(true, Ordering::Relaxed);
        r
    });
    if bad.is_none() && !buf.is_empty() {
        bad = check(&buf, &mut top, &mut seen);
    }
    say!(
        "repos: tar list exit {} · {seen} names in {} ms",
        code.map_or("-".to_string(), |c| c.to_string()),
        t.elapsed().as_millis()
    );
    if let Some(e) = bad {
        return Err(format!("not unpacked: {e}"));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    match r {
        Ok(()) if seen > 0 => Ok(seen),
        Ok(()) => Err("not unpacked: it was empty".into()),
        Err(Failure::TimedOut) => Err("tar did not finish listing it".into()),
        Err(_) => Err("not unpacked: tar couldn't read it".into()),
    }
}

/// `tar -x -z -f <file> -C <dir> --strip-components=1 --no-same-owner
/// --no-same-permissions`: its files below `dir`, the top folder
/// GitHub's archive puts them in left out, owned by the user with
/// Pluck's private modes.
pub fn untar_args(file: &Path, dir: &Path) -> Vec<String> {
    vec![
        "-x".into(),
        "-z".into(),
        "-f".into(),
        file.to_string_lossy().into_owned(),
        "-C".into(),
        dir.to_string_lossy().into_owned(),
        "--strip-components=1".into(),
        "--no-same-owner".into(),
        "--no-same-permissions".into(),
    ]
}

/// What a fetch needs, taken to its thread.
pub struct Fetch {
    pub gh: Gh,
    pub tar: Arc<dyn Runner>,
    pub copies: Copies,
    pub owner: String,
    pub repo: String,
    pub r#ref: String,
    pub sha: String,
    /// The most the download may be (`FETCH_MAX`).
    pub max: u64,
}

/// Removes a fetch's `.part-` file and folder when dropped, unless kept.
struct Parts {
    file: PathBuf,
    dir: PathBuf,
}

impl Drop for Parts {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Fetch `f.ref` of `f.owner/f.repo` and keep it as the copy of
/// `f.sha`: downloaded to `.part-<sha>.tar.gz` (at most `FETCH_MAX`),
/// its names checked, unpacked into `.part-<sha>/`, symlinks taken out,
/// renamed to `<sha>/` once whole. Older copies of the same ref go, then
/// the least recently searched past `KEPT`/`KEPT_BYTES`. Any failure or
/// `cancel` leaves no copy. Ok: the copy's folder.
pub fn fetch(f: &Fetch, cancel: &AtomicBool, progress: &Progress) -> Result<PathBuf, String> {
    let t0 = Instant::now();
    let repo_dir = f
        .copies
        .repo_dir(&f.gh.host, &f.owner, &f.repo)
        .ok_or("not a repository Pluck can keep")?;
    if !github::valid_sha(&f.sha) || !github::valid_ref(&f.r#ref) {
        return Err("GitHub gave no commit for this ref".into());
    }
    std::fs::create_dir_all(&repo_dir).map_err(|e| format!("couldn't make the cache ({e})"))?;
    crate::paths::create_private_dir(&f.copies.root);
    // A fetch that never finished (Pluck stopped mid-way): gone.
    if let Ok(rd) = std::fs::read_dir(&repo_dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(".part-") {
                let p = e.path();
                let _ = std::fs::remove_file(&p).or_else(|_| std::fs::remove_dir_all(&p));
            }
        }
    }
    let parts = Parts {
        file: repo_dir.join(format!(".part-{}.tar.gz", f.sha)),
        dir: repo_dir.join(format!(".part-{}", f.sha)),
    };
    let path = github::tarball_path(&f.owner, &f.repo, &f.r#ref);
    let n =
        f.gh.download(
            &path,
            &parts.file,
            f.max,
            FETCH_TIMEOUT,
            cancel,
            &progress.bytes,
        )
        .map_err(|e| match e {
            github::GhError::Failed(s) => s,
            e => e.row(&f.gh.host),
        })?;
    progress.unpacking.store(true, Ordering::Relaxed);
    check_listing(f.tar.as_ref(), &parts.file, cancel)?;
    crate::paths::create_private_dir(&parts.dir);
    let t = Instant::now();
    let (code, r) = f.tar.run(
        &untar_args(&parts.file, &parts.dir),
        UNPACK_TIMEOUT,
        Some(cancel),
    );
    say!(
        "repos: tar unpack exit {} in {} ms",
        code.map_or("-".to_string(), |c| c.to_string()),
        t.elapsed().as_millis()
    );
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    r.map_err(|e| format!("tar couldn't unpack it ({})", first_line(&e.to_string())))?;
    let links = unlink_symlinks(&parts.dir);
    let bytes = du(&parts.dir);
    if bytes > KEPT_BYTES {
        return Err(format!(
            "{} unpacked: more than the {} kept",
            github::size_label(bytes),
            github::size_label(KEPT_BYTES)
        ));
    }
    let dest = repo_dir.join(&f.sha);
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    remove_copy(&dest);
    write_used(&dest, github::now_secs(), bytes, &f.r#ref);
    std::fs::rename(&parts.dir, &dest).map_err(|e| {
        let _ = std::fs::remove_file(used_file(&dest));
        format!("couldn't keep it ({e})")
    })?;
    drop(parts);
    // The ref moved: its older copy goes.
    let mut gone = 0;
    for k in f.copies.kept() {
        if k.dir != dest && k.dir.parent() == Some(&repo_dir) && k.r#ref == f.r#ref {
            remove_copy(&k.dir);
            gone += 1;
        }
    }
    gone += f.copies.evict(&dest);
    say!(
        "repos: fetched {} download, {} unpacked, {links} symlinks out, {gone} older copies gone, in {} ms",
        github::size_label(n),
        github::size_label(bytes),
        t0.elapsed().as_millis()
    );
    Ok(dest)
}

#[cfg(test)]
#[path = "repos_local_tests.rs"]
pub(crate) mod tests;
