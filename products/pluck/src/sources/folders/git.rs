//! Git for the Folders source (Unreleased): finding the binary, the
//! environment every child gets, bounded reads, what git's porcelain
//! output says, each operation's argv, and what a failure means in words.
//!
//! Safety, enforced here and nowhere else:
//!
//! - **No prompt can hang or pop.** Every child gets `SAFE_ENV`:
//!   `GIT_TERMINAL_PROMPT=0`, `GIT_ASKPASS`/`SSH_ASKPASS` set to a program
//!   that fails (`SSH_ASKPASS_REQUIRE=force`, so ssh asks it, not a tty),
//!   `GCM_INTERACTIVE=never`, the editors set to that failing program, no
//!   pager; `GPG_TTY` is taken out. Stdin is `/dev/null` and the child
//!   leads a process group of its own with no terminal (`command`).
//! - **No Keychain dialog by Pluck's doing.** Every git call starts with
//!   `-c credential.helper=` (git's documented reset of the helper list:
//!   the `osxkeychain` helper Xcode's and Homebrew's git configure, and
//!   Git Credential Manager, never run from Pluck); with `gh` found, its
//!   helper is the only one, for `https://<host>` (gh keeps its token as
//!   Pluck's Pull requests already read it). A remote that wants any
//!   other login fails at once, and the run view says to run it once in a
//!   terminal (`explain`).
//! - **Signing never asks.** A commit that git will sign with OpenPGP
//!   gets `gpg.program` pointed at a wrapper that runs the user's gpg with
//!   `--batch --pinentry-mode error` (`gpg_wrapper`): a key gpg-agent has
//!   unlocked signs, any other fails with the line saying so. SSH signing
//!   with the default `ssh-keygen` asks through `SSH_ASKPASS` (which
//!   fails); with a signer of its own (`gpg.ssh.program`, such as
//!   1Password's, which asks in a window) it is refused, as X.509 is
//!   (`run.rs`, `Step::Commit`).
//! - **Nothing destructive, nothing forced.** The only operations are
//!   the argv builders below: no `--force`, no `reset`, no `clean`, no
//!   `checkout -- <path>`, no branch delete, no `--amend`, no rebase, no
//!   `--no-verify`. A pull is `--ff-only --no-rebase`. A value the user
//!   typed (a message, a branch name, a title) is one `--opt=value`
//!   argument, so a leading `-` can never become an option; a path follows
//!   `--` with `--literal-pathspecs`.
//! - **Reads take no lock.** `GIT_OPTIONAL_LOCKS=0`, so a `git status`
//!   killed at its time limit leaves no `index.lock` behind.
//! - **Nothing secret is logged or shown.** The log has the verb, the
//!   exit code and the time; a remote URL is shown only with its userinfo
//!   cut out (`strip_userinfo`), and every run line passes `redact_line`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::command::{self, Failure};

/// A folder's state (`git status`) gets this long; past it the row says
/// git did not answer and the list goes on.
pub const READ_LIMIT: Duration = Duration::from_secs(4);
/// `rev-parse`, `config`, `branch`, `stash list`: all local and quick.
pub const QUICK: Duration = Duration::from_secs(4);
/// A diff for the preview.
pub const DIFF_LIMIT: Duration = Duration::from_secs(4);
/// A stage or unstage (it writes the index): past this it gets one
/// SIGTERM, on which git removes its `index.lock`; never SIGKILL.
pub const INDEX_LIMIT: Duration = Duration::from_secs(60);
/// Most of a diff kept for the preview.
pub const DIFF_CAP: usize = 256 * 1024;
/// Most of a read's stdout kept.
pub const READ_CAP: usize = 4 * 1024 * 1024;

/// Variables every git and gh child loses: a `GPG_TTY` would point gpg's
/// pinentry at a terminal that is not ours.
pub const UNSET: [&str; 3] = ["GPG_TTY", "GIT_DIR", "GIT_WORK_TREE"];

/// A program that fails at once, for every "ask the user" hook.
pub fn failing_program() -> String {
    ["/usr/bin/false", "/bin/false"]
        .iter()
        .find(|p| Path::new(p).exists())
        .map_or_else(|| "false".to_string(), |p| (*p).to_string())
}

/// The environment every git and gh child gets on top of Pluck's own
/// (module docs). `path`: the launch PATH (hooks find node, gpg, gh).
pub fn safe_env(path: &str, fail: &str) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = vec![
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GIT_ASKPASS", fail),
        ("SSH_ASKPASS", fail),
        ("SSH_ASKPASS_REQUIRE", "force"),
        ("GCM_INTERACTIVE", "never"),
        ("GIT_EDITOR", fail),
        ("GIT_SEQUENCE_EDITOR", fail),
        ("GIT_PAGER", "cat"),
        ("PAGER", "cat"),
        ("GIT_OPTIONAL_LOCKS", "0"),
        ("LC_ALL", "C"),
        ("GH_PROMPT_DISABLED", "1"),
        ("GH_NO_UPDATE_NOTIFIER", "1"),
        ("NO_COLOR", "1"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    if !path.is_empty() {
        v.push(("PATH".into(), path.to_string()));
    }
    v
}

/// Where git is looked for: the launch PATH's directories, then Homebrew's
/// and the developer tools'. On macOS `/usr/bin/git` is a shim that, with
/// no developer tools installed, opens Apple's "install the tools" dialog:
/// it is taken only when the tools it runs are there.
pub fn find_git(path: &str, is_exe: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::split_paths(path).collect();
    for d in ["/opt/homebrew/bin", "/usr/local/bin"] {
        dirs.push(PathBuf::from(d));
    }
    let shim = Path::new("/usr/bin/git");
    let dev_tools = [
        "/Library/Developer/CommandLineTools/usr/bin/git",
        "/Applications/Xcode.app/Contents/Developer/usr/bin/git",
    ];
    for d in dirs {
        let g = d.join("git");
        if cfg!(target_os = "macos") && g == shim {
            continue;
        }
        if is_exe(&g) {
            return Some(g);
        }
    }
    if cfg!(target_os = "macos") {
        dev_tools
            .iter()
            .map(PathBuf::from)
            .find(|p| is_exe(p))
            .map(|_| shim.to_path_buf())
            .filter(|p| is_exe(p))
    } else {
        Some(shim.to_path_buf()).filter(|p| is_exe(p))
    }
}

/// Git as the source runs it: the binary, the environment, the `-c`
/// options in front of every call, and where the signing wrapper goes.
#[derive(Clone, Debug)]
pub struct Git {
    pub bin: PathBuf,
    pub env: Vec<(String, String)>,
    /// `-c credential.helper=` and gh's helper (module docs).
    pub pre: Vec<String>,
    /// A private directory for the signing wrapper (None: Pluck's own,
    /// `outside::dir`, made when a signed commit needs it).
    pub wrapper_dir: Option<PathBuf>,
}

/// The `-c` options every call starts with: the helper list reset, then
/// gh's helper for `https://<host>` when gh was found.
pub fn pre_args(gh: Option<&Path>, host: &str) -> Vec<String> {
    let mut v = vec!["-c".to_string(), "credential.helper=".to_string()];
    if let Some(gh) = gh
        && !host.is_empty()
    {
        v.push("-c".into());
        v.push(format!(
            "credential.https://{host}.helper=!{} auth git-credential",
            crate::terminal::shell_quote(&gh.to_string_lossy())
        ));
    }
    v
}

impl Git {
    /// The full argv of one call: the `-c` options, then `args`.
    pub fn argv(&self, args: &[String]) -> Vec<String> {
        let mut a = self.pre.clone();
        a.extend(args.iter().cloned());
        a
    }

    /// A bounded read in `cwd` (a group of its own, killed at `limit`):
    /// stdout, or what went wrong in one line. Logged as the verb only.
    pub fn read(&self, cwd: &Path, args: &[&str], limit: Duration) -> Result<String, String> {
        self.read_bytes(cwd, args, limit, READ_CAP)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    pub fn read_bytes(
        &self,
        cwd: &Path,
        args: &[&str],
        limit: Duration,
        cap: usize,
    ) -> Result<Vec<u8>, String> {
        self.read_logged(cwd, args, limit, cap, true)
    }

    /// `read_bytes`; `log`: a failed exit is logged (a `config --get` of
    /// a key that is not set exits 1, which says nothing).
    fn read_logged(
        &self,
        cwd: &Path,
        args: &[&str],
        limit: Duration,
        cap: usize,
        log: bool,
    ) -> Result<Vec<u8>, String> {
        let argv = self.argv(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let a: Vec<&str> = argv.iter().map(String::as_str).collect();
        let t = Instant::now();
        let (code, r) = command::run_group(&self.bin, &a, &self.env, &UNSET, cwd, limit, cap);
        let ms = t.elapsed().as_millis();
        let verb = args.first().copied().unwrap_or("");
        match r {
            Ok(o) => Ok(o.bytes),
            Err(Failure::TimedOut) => {
                say!(
                    "folders: git {verb} did not answer in {} s",
                    limit.as_secs()
                );
                Err(format!(
                    "git {verb} did not answer in {} s",
                    limit.as_secs()
                ))
            }
            Err(Failure::Spawn(e)) => {
                say!("folders: git {verb} did not start: {e}");
                Err(format!("git did not start: {e}"))
            }
            Err(f) => {
                let line = one_line(f.first_line());
                if log && (ms > 1000 || code != Some(128)) {
                    say!(
                        "folders: git {verb} exit {} in {ms} ms",
                        code.map_or("-".to_string(), |c| c.to_string())
                    );
                }
                Err(if line.is_empty() {
                    format!("git {verb} failed")
                } else {
                    line
                })
            }
        }
    }

    /// A call that writes the index (a stage, an unstage): no deadline
    /// kill, as a read has, but one SIGTERM to its group at `limit` (git
    /// then removes its `index.lock`), and waited for. Ok, or git's line.
    pub fn write(&self, cwd: &Path, args: &[String], limit: Duration) -> Result<(), String> {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let argv = self.argv(args);
        let a: Vec<&str> = argv.iter().map(String::as_str).collect();
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        {
            let (stop, done) = (stop.clone(), done.clone());
            std::thread::spawn(move || {
                let until = Instant::now() + limit;
                while Instant::now() < until {
                    if done.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                stop.store(true, Ordering::Relaxed);
            });
        }
        let mut err = Vec::new();
        let t = Instant::now();
        let (code, r) = command::stream_group_env(
            &self.bin,
            &a,
            &self.env,
            &UNSET,
            cwd,
            &stop,
            &mut |_| {},
            &mut |pipe, b| {
                if pipe == command::Pipe::Err && err.len() < 64 * 1024 {
                    err.extend_from_slice(b);
                }
            },
        );
        done.store(true, Ordering::Relaxed);
        let verb = args
            .iter()
            .find(|a| !a.starts_with('-'))
            .cloned()
            .unwrap_or_default();
        say!(
            "folders: git {verb} exit {} in {} ms",
            code.map_or("-".to_string(), |c| c.to_string()),
            t.elapsed().as_millis()
        );
        match r {
            Ok(()) => Ok(()),
            Err(_) if stop.load(Ordering::Relaxed) => Err(format!(
                "git {verb} did not finish in {} s: stopped",
                limit.as_secs()
            )),
            Err(Failure::Spawn(e)) => Err(format!("git did not start: {e}")),
            Err(_) => {
                let l = one_line(&String::from_utf8_lossy(&err));
                Err(if l.is_empty() {
                    format!("git {verb} failed")
                } else {
                    l
                })
            }
        }
    }

    /// `git config --get <key>` in `cwd` (None: unset or unreadable).
    pub fn config(&self, cwd: &Path, key: &str) -> Option<String> {
        self.read_logged(cwd, &["config", "--get", key], QUICK, 64 * 1024, false)
            .ok()
            .map(|b| String::from_utf8_lossy(&b).trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

/// git's line without `fatal: ` / `error: ` and cut to one line.
pub fn one_line(s: &str) -> String {
    let l = s
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let l = l
        .strip_prefix("fatal: ")
        .or_else(|| l.strip_prefix("error: "))
        .unwrap_or(l);
    l.chars().take(200).collect()
}

// ───────────────────────── status ─────────────────────────

/// Which list a changed file is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Staged,
    Changed,
    Untracked,
}

impl Group {
    pub fn word(self) -> &'static str {
        match self {
            Group::Staged => "staged",
            Group::Changed => "changed",
            Group::Untracked => "untracked",
        }
    }
}

/// One entry of the status list (a file staged and changed again is two).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub group: Group,
    /// Relative to the repository's top.
    pub path: String,
    /// A rename's or copy's old path.
    pub orig: Option<String>,
    /// `modified`, `added`, `deleted`, `renamed`, `copied`, `type
    /// changed`, `conflict`, `new`.
    pub what: &'static str,
}

/// `git status --porcelain=v2 -z --branch --show-stash`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// The branch; None when HEAD is detached.
    pub branch: Option<String>,
    /// HEAD's commit; None before the first commit.
    pub oid: Option<String>,
    pub upstream: Option<String>,
    /// `+a -b` against the upstream; None without one (or it is gone).
    pub ahead_behind: Option<(u32, u32)>,
    pub stashes: u32,
    pub entries: Vec<Entry>,
}

fn letter(c: char) -> &'static str {
    match c {
        'M' => "modified",
        'A' => "added",
        'D' => "deleted",
        'R' => "renamed",
        'C' => "copied",
        'T' => "type changed",
        'U' => "conflict",
        _ => "changed",
    }
}

/// Read porcelain v2 with `-z` (records end in NUL; a rename's old path
/// is the next record).
pub fn parse_status(raw: &[u8]) -> Result<Status, String> {
    let text = String::from_utf8_lossy(raw);
    let mut st = Status::default();
    let mut recs = text.split('\0').filter(|r| !r.is_empty());
    while let Some(r) = recs.next() {
        if let Some(h) = r.strip_prefix("# ") {
            let (k, v) = h.split_once(' ').unwrap_or((h, ""));
            match k {
                "branch.oid" => st.oid = (v != "(initial)").then(|| v.to_string()),
                "branch.head" => st.branch = (v != "(detached)").then(|| v.to_string()),
                "branch.upstream" => st.upstream = Some(v.to_string()),
                "branch.ab" => {
                    let mut it = v.split_whitespace();
                    let a = it.next().and_then(|a| a.strip_prefix('+')?.parse().ok());
                    let b = it.next().and_then(|b| b.strip_prefix('-')?.parse().ok());
                    if let (Some(a), Some(b)) = (a, b) {
                        st.ahead_behind = Some((a, b));
                    }
                }
                "stash" => st.stashes = v.trim().parse().unwrap_or(0),
                _ => {}
            }
            continue;
        }
        let kind = r.chars().next().unwrap_or(' ');
        match kind {
            '1' | '2' => {
                let n = if kind == '1' { 9 } else { 10 };
                let f: Vec<&str> = r.splitn(n, ' ').collect();
                if f.len() < n {
                    return Err(format!("git status: a record it could not read ({kind})"));
                }
                let xy: Vec<char> = f[1].chars().collect();
                let path = f[n - 1].to_string();
                let orig = if kind == '2' {
                    recs.next().map(str::to_string)
                } else {
                    None
                };
                let (x, y) = (
                    xy.first().copied().unwrap_or('.'),
                    xy.get(1).copied().unwrap_or('.'),
                );
                if x != '.' {
                    st.entries.push(Entry {
                        group: Group::Staged,
                        path: path.clone(),
                        orig: orig.clone(),
                        what: letter(x),
                    });
                }
                if y != '.' {
                    st.entries.push(Entry {
                        group: Group::Changed,
                        path,
                        orig: None,
                        what: letter(y),
                    });
                }
            }
            'u' => {
                let f: Vec<&str> = r.splitn(11, ' ').collect();
                if f.len() < 11 {
                    return Err("git status: a conflict it could not read".into());
                }
                st.entries.push(Entry {
                    group: Group::Changed,
                    path: f[10].to_string(),
                    orig: None,
                    what: "conflict",
                });
            }
            '?' => st.entries.push(Entry {
                group: Group::Untracked,
                path: r[2..].to_string(),
                orig: None,
                what: "new",
            }),
            // Ignored files are never asked for.
            _ => {}
        }
    }
    let rank = |g: Group| match g {
        Group::Staged => 0,
        Group::Changed => 1,
        Group::Untracked => 2,
    };
    st.entries.sort_by(|a, b| {
        rank(a.group)
            .cmp(&rank(b.group))
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(st)
}

impl Status {
    pub fn count(&self, g: Group) -> usize {
        self.entries.iter().filter(|e| e.group == g).count()
    }

    /// The compact state a folder's row shows: `2 staged · 1 changed ·
    /// 3 untracked · ↑1 ↓2 · 1 stash`, or `clean`.
    pub fn compact(&self) -> String {
        let mut v: Vec<String> = Vec::new();
        for g in [Group::Staged, Group::Changed, Group::Untracked] {
            let n = self.count(g);
            if n > 0 {
                v.push(format!("{n} {}", g.word()));
            }
        }
        if v.is_empty() {
            v.push("clean".into());
        }
        match (self.ahead_behind, &self.upstream) {
            (Some((0, 0)), _) => {}
            (Some((a, 0)), _) => v.push(format!("↑{a}")),
            (Some((0, b)), _) => v.push(format!("↓{b}")),
            (Some((a, b)), _) => v.push(format!("↑{a} ↓{b}")),
            (None, Some(_)) => v.push("upstream gone".into()),
            (None, None) if self.branch.is_some() && self.oid.is_some() => {
                v.push("no upstream".into())
            }
            (None, None) => {}
        }
        if self.stashes > 0 {
            v.push(format!(
                "{} stash{}",
                self.stashes,
                if self.stashes == 1 { "" } else { "es" }
            ));
        }
        v.join(" · ")
    }

    /// The branch, or `detached at abc1234`, or `no commits yet`.
    pub fn head_words(&self) -> String {
        match (&self.branch, &self.oid) {
            (Some(b), Some(_)) => b.clone(),
            (Some(b), None) => format!("{b} (no commits yet)"),
            (None, Some(o)) => format!("detached at {}", &o[..o.len().min(7)]),
            (None, None) => "no commits yet".into(),
        }
    }
}

/// `status --porcelain=v2 -z --branch --show-stash`, untracked folders
/// collapsed as git does by default.
pub fn status_args() -> Vec<&'static str> {
    vec![
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--show-stash",
        "--untracked-files=normal",
        "--ignore-submodules=dirty",
    ]
}

// ───────────────────────── branches and stashes ─────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub current: bool,
    pub upstream: String,
    /// `ahead 1, behind 2`, `gone`, or empty.
    pub track: String,
    /// Unix seconds of its last commit.
    pub when: i64,
    pub subject: String,
}

/// `for-each-ref`'s format for `parse_branches` (NUL between fields).
pub const BRANCH_FORMAT: &str = "--format=%(HEAD)%00%(refname:short)%00%(upstream:short)%00%(upstream:track,nobracket)%00%(committerdate:unix)%00%(contents:subject)";

pub fn branch_args() -> Vec<&'static str> {
    vec![
        "for-each-ref",
        "--sort=-committerdate",
        BRANCH_FORMAT,
        "refs/heads",
    ]
}

/// The local branches, the current first, then the most recent.
pub fn parse_branches(text: &str) -> Vec<Branch> {
    let mut v: Vec<Branch> = text
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\0').collect();
            if f.len() < 6 || f[1].is_empty() {
                return None;
            }
            Some(Branch {
                current: f[0] == "*",
                name: f[1].to_string(),
                upstream: f[2].to_string(),
                track: f[3].to_string(),
                when: f[4].trim().parse().unwrap_or(0),
                subject: f[5].to_string(),
            })
        })
        .collect();
    v.sort_by_key(|b| (!b.current, -b.when));
    v
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    /// `stash@{0}`.
    pub name: String,
    /// The stash commit, checked again before it is applied, popped or
    /// dropped (a stash made meanwhile renumbers them).
    pub sha: String,
    pub when: i64,
    /// `WIP on main: abc1234 msg` / `On main: message`.
    pub subject: String,
}

pub fn stash_args() -> Vec<&'static str> {
    vec!["stash", "list", "--format=%gd%x00%H%x00%ct%x00%gs"]
}

pub fn parse_stashes(text: &str) -> Vec<Stash> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\0').collect();
            (f.len() >= 4 && f[0].starts_with("stash@{")).then(|| Stash {
                name: f[0].to_string(),
                sha: f[1].to_string(),
                when: f[2].trim().parse().unwrap_or(0),
                subject: f[3].to_string(),
            })
        })
        .collect()
}

// ───────────────────────── names ─────────────────────────

/// A branch name typed for a new branch, before git checks it: not empty,
/// no leading `-` (it would read as an option), no `@{` (git would expand
/// it), no spaces. `git check-ref-format --branch` then has the last word.
pub fn branch_name_ok(name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("type a name for the branch".into());
    }
    if n.starts_with('-') {
        return Err("a branch name cannot start with -".into());
    }
    if n.contains("@{") || n.chars().any(char::is_whitespace) {
        return Err(format!("{n:?} is not a branch name git takes"));
    }
    Ok(())
}

// ───────────────────────── operations ─────────────────────────

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// Stage one entry (relative path; a folder stages what is in it).
pub fn stage_args(path: &str) -> Vec<String> {
    s(&["--literal-pathspecs", "add", "--", path])
}

/// Unstage one entry (a rename: both its paths). Before the first commit
/// there is no HEAD to restore from: it leaves the index (`rm --cached`
/// keeps the file as it is on disk).
pub fn unstage_args(path: &str, orig: Option<&str>, unborn: bool) -> Vec<String> {
    let mut a = if unborn {
        s(&[
            "--literal-pathspecs",
            "rm",
            "--cached",
            "-r",
            "-q",
            "--",
            path,
        ])
    } else {
        s(&["--literal-pathspecs", "restore", "--staged", "--", path])
    };
    if let Some(o) = orig {
        a.push(o.to_string());
    }
    a
}

pub fn stage_all_args() -> Vec<String> {
    s(&["add", "--all"])
}

/// Everything out of the index, nothing on disk touched.
pub fn unstage_all_args(unborn: bool) -> Vec<String> {
    if unborn {
        s(&["rm", "--cached", "-r", "-q", "--", "."])
    } else {
        s(&["restore", "--staged", "--", "."])
    }
}

/// A commit of what is staged: the first line, then the body as its own
/// paragraph. Each `--message=` is one argument.
pub fn commit_args(summary: &str, body: &str) -> Vec<String> {
    let mut a = vec![
        "commit".to_string(),
        format!("--message={}", summary.trim()),
    ];
    if !body.trim().is_empty() {
        a.push(format!("--message={}", body.trim()));
    }
    a
}

/// A push: to the upstream; with none, `--set-upstream <remote> HEAD`
/// (the branch under its own name). Never forced.
pub fn push_args(upstream: bool, remote: &str) -> Vec<String> {
    if upstream {
        s(&["push"])
    } else {
        s(&["push", "--set-upstream", remote, "HEAD"])
    }
}

/// A pull that only fast-forwards (`--no-rebase` too, so a configured
/// `pull.rebase` cannot turn it into a rebase).
pub fn pull_args() -> Vec<String> {
    s(&["pull", "--ff-only", "--no-rebase"])
}

pub fn fetch_args() -> Vec<String> {
    s(&["fetch"])
}

/// Switch to a local branch (git refuses when changes would be lost; it
/// is never forced).
pub fn switch_args(name: &str) -> Vec<String> {
    s(&["switch", "--no-guess", name])
}

/// A new branch from HEAD, switched to.
pub fn create_args(name: &str) -> Vec<String> {
    vec!["switch".into(), format!("--create={name}")]
}

pub fn check_ref_args(name: &str) -> Vec<String> {
    s(&["check-ref-format", "--branch", name])
}

/// Stash everything, untracked files too.
pub fn stash_push_args(message: &str) -> Vec<String> {
    let mut a = s(&["stash", "push", "--include-untracked"]);
    if !message.trim().is_empty() {
        a.push(format!("--message={}", message.trim()));
    }
    a
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StashVerb {
    Apply,
    Pop,
    Drop,
}

impl StashVerb {
    pub fn word(self) -> &'static str {
        match self {
            StashVerb::Apply => "apply",
            StashVerb::Pop => "pop",
            StashVerb::Drop => "drop",
        }
    }
}

/// `stash apply|pop|drop --quiet? stash@{n}` (the name was read from
/// `stash list` and is checked against its commit before the run).
pub fn stash_verb_args(verb: StashVerb, name: &str) -> Vec<String> {
    s(&["stash", verb.word(), name])
}

/// The diff a preview shows for one entry; None for an untracked file
/// (the preview reads its first lines itself).
pub fn diff_args(e: &Entry) -> Option<Vec<String>> {
    let mut a = s(&["--literal-pathspecs", "diff", "--no-color", "--no-ext-diff"]);
    match e.group {
        Group::Staged => a.push("--cached".into()),
        Group::Changed => {}
        Group::Untracked => return None,
    }
    a.push("--".into());
    a.push(e.path.clone());
    if let Some(o) = &e.orig {
        a.push(o.clone());
    }
    Some(a)
}

// ───────────────────────── words ─────────────────────────

/// What a failed run's output means, in a sentence saying what to do;
/// None: git's own last line says it.
pub fn explain(output: &str, host: &str) -> Option<String> {
    let low = output.to_ascii_lowercase();
    let has = |w: &str| low.contains(w);
    if has("terminal prompts disabled")
        || has("could not read username")
        || has("could not read password")
        || has("authentication failed")
        || has("invalid username or password")
    {
        let gh = if host.is_empty() {
            String::new()
        } else {
            format!(" and gh's login for {host}")
        };
        return Some(format!(
            "git wanted a login it could not get without asking. Pluck never asks and \
             never uses the Keychain (SSH keys{gh} only): run it once in a terminal"
        ));
    }
    if has("host key verification failed") {
        return Some(
            "ssh does not know this host yet: run it once in a terminal to confirm its key".into(),
        );
    }
    if has("permission denied (publickey") || has("passphrase") {
        return Some(
            "ssh had no key it could use without asking (a passphrase, or none in the agent): \
             ssh-add, or run it once in a terminal"
                .into(),
        );
    }
    if has("gpg failed to sign") || has("failed to sign the data") || has("no pinentry") {
        return Some(
            "signing needs your passphrase, which Pluck will not ask for: commit once in a \
             terminal (gpg-agent then holds it for a while)"
                .into(),
        );
    }
    if has("not possible to fast-forward")
        || has("diverging branches")
        || has("cannot fast-forward")
    {
        return Some(
            "your branch and its upstream have both moved on, so it cannot fast-forward: \
             nothing was changed (merge or rebase in a terminal)"
                .into(),
        );
    }
    if has("[rejected]") || has("non-fast-forward") || has("fetch first") {
        return Some("the remote has commits you do not have: pull first (nothing pushed)".into());
    }
    if has("would be overwritten") || has("please commit your changes or stash them") {
        return Some(
            "git refused: your changes would be overwritten. Commit or stash them first \
             (nothing was changed)"
                .into(),
        );
    }
    if has("please tell me who you are") || has("unable to auto-detect email") {
        return Some(
            "git does not know who you are: set user.name and user.email (git config)".into(),
        );
    }
    None
}

/// A URL with any `user:password@` cut out (`https://tok@h/x` →
/// `https://h/x`); an scp-like `git@host:o/r` is left (no secret in it).
pub fn strip_userinfo(url: &str) -> String {
    let Some(i) = url.find("://") else {
        return url.to_string();
    };
    let rest = &url[i + 3..];
    let auth_end = rest.find('/').unwrap_or(rest.len());
    match rest[..auth_end].rfind('@') {
        Some(at) => format!("{}{}", &url[..i + 3], &rest[at + 1..]),
        None => url.to_string(),
    }
}

/// A run's line with every URL's userinfo cut out.
pub fn redact_line(line: &str) -> String {
    if !line.contains("://") {
        return line.to_string();
    }
    line.split(' ')
        .map(|w| {
            if w.contains("://") {
                strip_userinfo(w)
            } else {
                w.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether `commit` here would be signed, and how: (on, `gpg.format`).
pub fn signing(gpgsign: Option<&str>, format: Option<&str>) -> Option<&'static str> {
    let on = matches!(
        gpgsign.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("true" | "yes" | "on" | "1")
    );
    if !on {
        return None;
    }
    Some(match format.map(str::trim) {
        Some("ssh") => "ssh",
        Some("x509") => "x509",
        _ => "openpgp",
    })
}

/// The signing wrapper's text: the user's gpg, told never to ask.
pub fn wrapper_text(real: &str) -> String {
    format!(
        "#!/bin/sh\nexec {} --batch --no-tty --pinentry-mode error \"$@\"\n",
        crate::terminal::shell_quote(real)
    )
}

/// Write the signing wrapper for `real` into `dir` (0700, the file 0700):
/// its path.
pub fn gpg_wrapper(dir: &Path, real: &str) -> Result<PathBuf, String> {
    let dir = &crate::outside::private_dir(dir).map_err(|e| format!("signing wrapper: {e}"))?;
    let name = format!("gpg-noask-{:016x}.sh", fnv(real));
    let p = dir.join(name);
    let text = wrapper_text(real);
    if std::fs::read_to_string(&p).ok().as_deref() != Some(text.as_str()) {
        let tmp = dir.join(format!(".gpg-noask-{}.tmp", std::process::id()));
        std::fs::write(&tmp, &text).map_err(|e| format!("signing wrapper: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("signing wrapper: {e}"))?;
        }
        std::fs::rename(&tmp, &p).map_err(|e| format!("signing wrapper: {e}"))?;
    }
    Ok(p)
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}
