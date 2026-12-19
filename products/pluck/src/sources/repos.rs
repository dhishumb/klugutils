//! Repos (3.29.0, plan `docs/plans/pluck-repo-grab.md`): "can you take a
//! look and maybe see if can build a sort of ghgrab in pluck", and, asked
//! how: "i do like the idea of not cloning the repo and just seeing what
//! i need quickly like it does without going through the steps of opening
//! a broswer typing url then fiding repo and then looking for file. it
//! has some super cool options that make life easy" (the user).
//!
//! ```text
//! Repos                type owner/repo, a GitHub link, or words to search GitHub
//!   From clipboard: rust-lang/cargo/src/cargo/core
//!   tokio-rs/axum                      recent
//!   dhishumb/pluck                     clone
//! typed "axum"         tokio-rs/axum  HTTP routing …       ★ 28k · 2d
//!                      (gh search repos, after a pause)
//!
//! tokio-rs/axum @ main            type: find any file in the repo
//!   ▸ axum/                                                  folder
//!   ▸ examples/                                              folder
//!   Cargo.toml                                               1.2 KB
//! typed "rout mod"     axum/src/routing/mod.rs
//! ```
//!
//! Everything goes through `gh` (`github.rs`: the host Settings ›
//! Browser or Ermine's extras.toml name, `GH_HOST` on every call), so the
//! work Mac's Enterprise login works with no new setup.
//!
//! The top: `From clipboard: …` when the newest clip is a link on the
//! host; the last `RECENT_MAX` repositories browsed (config
//! `repos_recent`; Ctrl+Backspace forgets one); the clones 3.28.0's scan
//! finds. Typed `owner/repo` or a link is a row of its own, first; typed
//! words (`SEARCH_MIN` characters or more) are `gh search repos` after
//! `PAUSE` with no typing. One search runs at a time: a newer text
//! cancels the one running and starts once it has ended, so typing never
//! has two `gh` processes going.
//!
//! A repository (a level per target, `targets`, interned so a row's child
//! index stays put): one `gh api repos/o/r` when no ref is given, one
//! `git/trees/<ref>` (3.32.0: its top folder only), both kept by the
//! daemon for `github::REPO_FRESH` per `repo@ref`. A pull request (Ctrl+g on its row
//! in Browser) opens at its head (`head.repo.full_name`, `head.ref`), so
//! a fork's branch opens in the fork. A link's ref that may hold a `/`
//! is the longest branch or tag its segments start with
//! (`github::pick_ref`). A ref GitHub does not have says so and offers
//! the default branch.
//!
//! 3.32.0 (plan `docs/plans/pluck-big-lists.md`): "i think we should so
//! lazy laods if possible and use search to effectively show data" (the
//! user). rust-lang/rust's whole tree is 16.6 MB and 2.7 s, torvalds/
//! linux's 17.6 MB and 3.8 s, and nothing showed until it was in. Now a
//! repository opens on its top folder (`git/trees/<ref>`, not
//! recursive), and each folder is one call as it is first opened
//! (`git/trees/<its sha>`; `contents/<folder>` for a folder a link made,
//! whose sha is not known), kept with the tree. Every path
//! (`git/trees/<ref>?recursive=1`) is asked for on a thread the first
//! time text is typed in the repository (`Index`): until it is in, the
//! search covers the folders opened so far and the footer says `indexing
//! paths…`. GitHub cuts a very large tree short (`truncated`): then the
//! folders keep opening one at a time, and the search says it covers
//! only those. A search over more than the panel's big level runs on a
//! worker (`filter_job`).
//!
//! The listing is folders first. Enter on a folder goes in; Left (or
//! Backspace with nothing typed) goes back. Typing searches every path of
//! the repository (`browser::fuzzy`, each word in order), file names that
//! start with the text first, `HITS_MAX` rows at most. Submodules and
//! symlinks are dim and cannot be previewed, marked or saved.
//!
//! Enter on a file previews it in the code view (at most
//! `github::PREVIEW_MAX`; binary, LFS pointers and larger files say what
//! they are). Ctrl+c copies a file's text (a clip like any other), Ctrl+p
//! its raw link, in the listing and the preview; Shift+Enter opens its
//! page (or a folder's) in a pane of the browser.
//!
//! Space (nothing typed) marks a file or a folder; Ctrl+s saves what is
//! marked, or the row. The save form's one field, Destination, starts at
//! the focused Ply pane's folder (`ply ls --json`: the most recently used
//! live session's focused pane), else `~/Downloads`; Left and Right go
//! through the pane's folder, `~/Downloads/<repo>` and the last
//! destination. Each file keeps its path below the folder it was marked
//! in; a lone file goes straight in. Nothing is overwritten unless asked
//! (Ctrl+Enter); more than `BIG_FILES` files or `BIG_BYTES` asks first.
//! `PARALLEL` downloads at a time; Esc stops (what is written stays).
//! Done, Enter opens the folder in a new tab of the pane's Ply session,
//! or Finder without one.
//!
//! Writing (`safe_target`): a path with `..`, an absolute one, a NUL, a
//! `\` or a `:` is refused; folders are made one at a time and a symlink
//! on the way, or where the file goes, is refused, so nothing lands
//! outside the destination; files are `create_new` unless overwriting,
//! never executable, and nothing runs from them. The log has the verbs,
//! the counts, the exit codes and the times: never a file's contents, and
//! no repository path past `owner/repo`.
//!
//! 3.40.0: "the search is mostly going to be on a single repo and a word
//! search is fine. local search i can just use kludge search" (the user).
//! In a repository, text typed with `/` first (`CODE_PREFIX`, as Ermine's
//! find on a page) searches inside its files with GitHub's code search
//! (`github::Gh::search_code`): nothing is cloned, downloaded or indexed
//! here, and the path list is not asked for. Like the top's search it
//! runs `PAUSE` after the last key, `SEARCH_MIN` characters or more, one
//! `gh` at a time (`Pause`, shared with the top: a newer text cancels the
//! one running and starts once it has ended, and neither search starts
//! while the other's process is alive). One row per file (`CODE_MAX`, one
//! page): its path, the line of its first fragment that matched; the
//! preview pane shows every fragment, the match in the accent
//! (`sources::Hits`). Enter previews the file as in the tree, at the
//! first line holding the match; Ctrl+c, Ctrl+p and Shift+Enter work on
//! it too. GitHub searches the default branch only: the file is fetched
//! from it, its rows say `@ <branch>` and a note says so when the open
//! ref is another (the default branch asked once with `repos/o/r` when
//! not known). GitHub's rate limit (about 10 a minute) is one dim row,
//! and no code search starts for `CODE_HOLD` after it; nothing retries
//! by itself. Clearing the field, or Esc, gives the tree back as it was.
//!
//! ```text
//! tokio-rs/axum @ main · /word searches inside the files
//! typed "/route_layer"  axum/src/routing/mod.rs   pub fn route_layer<L>(self, layer: L) -> Self
//!                       axum/src/docs/routing/route_layer.md   # Example
//! ```
//!
//! Unreleased (`repos_local.rs`): on the user's first real use, `/timeout`
//! typed on the list searched repository names, and inside their own
//! repository GitHub answered `total_count: 0, incomplete_results: true`
//! for any word (its API's legacy index does not cover the repository),
//! which Pluck showed as "found no files". Now a repository's files are
//! searched where they are, in this order: a clone on disk (`git grep`
//! at the open ref, instant, with line numbers); a copy fetched once on
//! Enter (`Fetch this repository to search it (26 MB, once)`, kept in
//! Pluck's cache); else GitHub's code search, whose empty-and-incomplete
//! answer (or nothing in a fork) now says GitHub has not indexed the
//! code and offers the fetch. On the list, `/word` keeps the list as it
//! is and, after the pause, goes into the highlighted repository with
//! the search (`list_search_due`); Esc comes back to the list. The Enter
//! that ends `/words` never opens a file ("it jumps to the first
//! location", the user): it starts the search at once (`search_now`;
//! from the list, in the highlighted repository) and leaves the files as
//! a list; the next Enter opens one (`app::repos`).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::browser::{self, Starter, Typed, Where};
use super::cli::Runner;
use super::github::{
    self, Cache, CodeFound, CodeHit, Content, Entry, Found, Gh, GhError, Kind, Link, RepoInfo,
};
use super::kludge::code::Preview;
use super::sweep::{self, InUse};
use super::{Action, Body, CodeView, Detail, Hits, Source, SourceId, Span, Tone, Waker};
use crate::app::Row;

#[path = "repos_local.rs"]
pub mod local;
use local::{Local, Tools};

/// The entry's name and the first crumb.
pub const NAME: &str = "Repos";
/// The search field's hint at the top.
pub const TOP_HINT: &str = "type owner/repo, a GitHub link, or words to search GitHub";
/// The repositories the top remembers.
pub const RECENT_MAX: usize = 10;
/// Typed words shorter than this search nothing.
pub const SEARCH_MIN: usize = 3;
/// A search starts after this long with no typing.
pub const PAUSE: Duration = Duration::from_millis(400);
/// The whole-repo search lists at most this many paths.
pub const HITS_MAX: usize = 200;
/// A save of more files than this asks first.
pub const BIG_FILES: usize = 500;
/// A save of more bytes than this (100 MB) asks first.
pub const BIG_BYTES: u64 = 100 * 1024 * 1024;
/// Downloads at a time.
pub const PARALLEL: usize = 4;
/// A save of a tree too big for one answer lists at most this many
/// folders it was not shown.
const WALK_MAX: usize = 2000;
/// The tag of a row from the recent list, and of a clone.
pub const RECENT_TAG: &str = "recent";
pub const CLONE_TAG: &str = "clone";
/// 3.40.0: typed text that starts with this, in a repository, searches
/// inside its files (GitHub's code search) instead of its paths.
pub const CODE_PREFIX: char = '/';
/// What typing does in a repository, after the crumbs.
pub const REPO_TIP: &str = "/word searches inside the files";
/// Unreleased: what `/` does on the list.
pub const LIST_TIP: &str = "/word searches inside the highlighted repository";
/// The search field's hint on the list.
pub const LIST_HINT: &str = "type owner/repo, a link, or words to search GitHub · /word searches inside the highlighted repository";
/// Unreleased: the footer after the Enter that ended the typing, on the
/// files a `/word` search found (the next Enter opens one).
pub const ENTER_AGAIN: &str = "the files found · Enter again opens the highlighted one";
/// `/word` on the list with no repository to search in.
pub const LIST_NONE: &str =
    "highlight a repository first: /word searches inside the highlighted one";
/// After GitHub said to slow down, no code search starts for this long
/// (its limit is about 10 a minute).
pub const CODE_HOLD: Duration = Duration::from_secs(60);
/// The row GitHub's code search limit shows.
pub const CODE_LIMIT_ROW: &str =
    "GitHub's code search limit (about 10 a minute) · wait a minute, then Ctrl+r";

/// A file or folder of target `t`: `ENTRY_ID | t << 32 | index`.
const ENTRY_ID: u64 = 1 << 62;
const CLIP_ID: u64 = 1 << 61;
const RECENT_ID: u64 = 1 << 60;
const CLONE_ID: u64 = 1 << 59;
const FOUND_ID: u64 = 1 << 58;
const DIRECT_ID: u64 = 1 << 57;
/// `Open at <branch> (the default branch)` after a ref GitHub lacks.
const DEFAULT_ID: u64 = 1 << 56;
/// A row of the save form.
const SAVE_ID: u64 = 1 << 55;
/// 3.40.0: a code search's file of target `t`: `CODE_ID | t << 32 |
/// index`.
const CODE_ID: u64 = 1 << 54;
/// Unreleased: `Fetch this repository to search it` of target `t`
/// (`FETCH_ID | t`).
const FETCH_ID: u64 = 1 << 53;
/// A dim note.
pub const INFO_ID: u64 = u64::MAX;
const LOW: u64 = 0xFFFF_FFFF;

// ───────────────────────── targets and trees ─────────────────────────

/// Where a repository opens.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum At {
    /// Its default branch, at its top.
    Default,
    /// What follows a link's `tree/` or `blob/` (the ref, then a path).
    Link { segs: Vec<String>, blob: bool },
    /// A pull request's head.
    Pr(u64),
}

/// What a repository row opens.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub owner: String,
    pub repo: String,
    pub at: At,
}

impl Target {
    pub fn top(owner: &str, repo: &str) -> Target {
        Target {
            owner: owner.into(),
            repo: repo.into(),
            at: At::Default,
        }
    }

    /// The target a link names.
    pub fn of_link(l: &Link) -> Target {
        let at = match l.pr {
            Some(n) => At::Pr(n),
            None if l.rest.is_empty() => At::Default,
            None => At::Link {
                segs: l.rest.clone(),
                blob: l.blob,
            },
        };
        Target {
            owner: l.owner.clone(),
            repo: l.repo.clone(),
            at,
        }
    }

    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// The crumb before it is loaded.
    fn label(&self) -> String {
        match &self.at {
            At::Default => self.slug(),
            At::Pr(n) => format!("{}#{n}", self.slug()),
            At::Link { segs, .. } => format!("{} @ {}", self.slug(), segs.join("/")),
        }
    }
}

/// A repository at a ref: every path (or, cut short, the folders opened
/// so far), and how to list a folder.
#[derive(Clone, Debug)]
pub struct Tree {
    pub owner: String,
    pub repo: String,
    pub r#ref: String,
    /// Unreleased: the tree's own sha at the ref (`github::tree_sha`;
    /// empty when not known): a fetched copy is kept under it.
    pub sha: String,
    pub entries: Vec<Entry>,
    /// Each entry's path, lower case (what the search matches).
    lower: Vec<String>,
    index: HashMap<String, usize>,
    /// A folder's children (`""`: the top), folders first, by name.
    kids: HashMap<String, Vec<usize>>,
    /// GitHub cut the path list short: the search covers only the
    /// folders opened.
    pub truncated: bool,
    /// Folders are listed one at a time (3.32.0: until every path is in;
    /// for good when GitHub cut that short).
    partial: bool,
    /// Listed one at a time: the folders listed.
    listed: HashSet<String>,
}

impl Tree {
    /// A tree from `entries`; a `truncated` one keeps none of them (the
    /// partial list GitHub sends would misstate folders) and lists each
    /// folder as it is opened (`add_folder`).
    pub fn new(owner: &str, repo: &str, r#ref: &str, entries: Vec<Entry>, truncated: bool) -> Tree {
        let mut t = Tree {
            owner: owner.into(),
            repo: repo.into(),
            r#ref: r#ref.into(),
            sha: String::new(),
            entries: Vec::new(),
            lower: Vec::new(),
            index: HashMap::new(),
            kids: HashMap::new(),
            truncated,
            partial: truncated,
            listed: HashSet::new(),
        };
        if !truncated {
            for e in entries {
                t.push(e);
            }
            // Folders GitHub left implicit (it never does): made, so
            // every parent is an entry.
            let parents: Vec<String> = t
                .entries
                .iter()
                .map(|e| e.parent().to_string())
                .filter(|p| !p.is_empty())
                .collect();
            for p in parents {
                t.ensure_dirs(&p);
            }
            t.rebuild_kids();
        }
        t
    }

    /// A tree with nothing listed yet (3.32.0): each folder is listed as
    /// it is opened (`add_folder`), every path once asked (`add_paths`).
    pub fn lazy(owner: &str, repo: &str, r#ref: &str) -> Tree {
        let mut t = Tree::new(owner, repo, r#ref, Vec::new(), false);
        t.partial = true;
        t
    }

    /// Every path of the repository (`recursive=1`, 3.32.0): kept, so the
    /// search covers them all and every folder is listed; cut short, only
    /// that is noted (the folders go on opening one at a time). The
    /// entries already here keep their indices (a row's child, a mark).
    pub fn add_paths(&mut self, entries: Vec<Entry>, truncated: bool) {
        if truncated {
            self.truncated = true;
            return;
        }
        for e in entries {
            self.push(e);
        }
        let parents: Vec<String> = self
            .entries
            .iter()
            .map(|e| e.parent().to_string())
            .filter(|p| !p.is_empty())
            .collect();
        for p in parents {
            self.ensure_dirs(&p);
        }
        self.rebuild_kids();
        self.partial = false;
        self.listed.clear();
    }

    /// Whether every path is here (the search covers the repository).
    pub fn whole(&self) -> bool {
        !self.partial
    }

    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    fn push(&mut self, e: Entry) -> usize {
        if let Some(&i) = self.index.get(&e.path) {
            return i;
        }
        let i = self.entries.len();
        self.index.insert(e.path.clone(), i);
        self.lower.push(e.path.to_lowercase());
        self.entries.push(e);
        i
    }

    /// Every folder on the way to `folder` (and it) as an entry, made
    /// when missing (a link into a tree cut short).
    fn ensure_dirs(&mut self, folder: &str) {
        let mut at = String::new();
        for seg in folder.split('/').filter(|s| !s.is_empty()) {
            if !at.is_empty() {
                at.push('/');
            }
            at.push_str(seg);
            if !self.index.contains_key(&at) {
                self.push(Entry {
                    path: at.clone(),
                    kind: Kind::Tree,
                    mode: "040000".into(),
                    size: 0,
                    sha: String::new(),
                });
            }
        }
    }

    fn sort_kids(&self, v: &mut [usize]) {
        v.sort_by(|&a, &b| {
            let (x, y) = (&self.entries[a], &self.entries[b]);
            y.is_dir()
                .cmp(&x.is_dir())
                .then_with(|| x.name().to_lowercase().cmp(&y.name().to_lowercase()))
        });
    }

    fn rebuild_kids(&mut self) {
        let mut kids: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, e) in self.entries.iter().enumerate() {
            kids.entry(e.parent().to_string()).or_default().push(i);
        }
        for v in kids.values_mut() {
            self.sort_kids(v);
        }
        self.kids = kids;
    }

    /// A folder's entries from its `contents` (a tree cut short).
    pub fn add_folder(&mut self, folder: &str, entries: Vec<Entry>) {
        self.ensure_dirs(folder);
        let mut v: Vec<usize> = entries
            .into_iter()
            .filter(|e| e.parent() == folder)
            .map(|e| self.push(e))
            .collect();
        self.sort_kids(&mut v);
        self.kids.insert(folder.to_string(), v);
        self.listed.insert(folder.to_string());
    }

    /// Whether `folder`'s entries are here.
    pub fn is_listed(&self, folder: &str) -> bool {
        !self.partial || self.listed.contains(folder)
    }

    pub fn children(&self, folder: &str) -> &[usize] {
        self.kids.get(folder).map_or(&[], Vec::as_slice)
    }

    pub fn find(&self, path: &str) -> Option<usize> {
        self.index.get(path).copied()
    }

    /// The paths `t` matches (each word in order, ignoring case), those
    /// whose name starts with the text first, at most `max`; and how many
    /// matched in all.
    #[cfg(test)]
    pub fn search(&self, t: &Typed, max: usize) -> (Vec<usize>, usize) {
        self.search_until(t, max, None)
    }

    /// `search`, ending early (3.32.0: a worker's) once `stop` is set.
    pub fn search_until(
        &self,
        t: &Typed,
        max: usize,
        stop: Option<&AtomicBool>,
    ) -> (Vec<usize>, usize) {
        let mut first = Vec::new();
        let mut rest = Vec::new();
        let mut n = 0;
        for (i, p) in self.lower.iter().enumerate() {
            if i.is_multiple_of(4096) && stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
                break;
            }
            if !t.hits(p) {
                continue;
            }
            n += 1;
            let name = p.rsplit('/').next().unwrap_or(p);
            if name.starts_with(&t.whole) {
                if first.len() < max {
                    first.push(i);
                }
            } else if rest.len() < max {
                rest.push(i);
            }
        }
        first.extend(rest);
        first.truncate(max);
        (first, n)
    }

    /// Every file that can be grabbed at or below `path`.
    pub fn files_under(&self, path: &str) -> Vec<usize> {
        let pre = format!("{path}/");
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.kind == Kind::Blob && e.grabbable())
            .filter(|(_, e)| path.is_empty() || e.path == path || e.path.starts_with(&pre))
            .map(|(i, _)| i)
            .collect()
    }

    /// Listed one at a time: the folders at or below `path` not listed
    /// yet.
    pub fn unlisted_under(&self, path: &str) -> Vec<String> {
        if !self.partial {
            return Vec::new();
        }
        let pre = format!("{path}/");
        let mut v: Vec<String> = self
            .entries
            .iter()
            .filter(|e| e.is_dir() && (e.path == path || e.path.starts_with(&pre)))
            .map(|e| e.path.clone())
            .filter(|p| !self.listed.contains(p))
            .collect();
        if path.is_empty() && !self.listed.contains("") {
            v.insert(0, String::new());
        }
        v
    }
}

// ───────────────────────── loading ─────────────────────────

#[derive(Clone, Debug)]
enum Stage {
    Idle,
    Busy,
    Ready {
        tree: Arc<Tree>,
        at: Instant,
    },
    /// Why, and the default branch to offer instead.
    Failed {
        why: String,
        default: Option<String>,
    },
}

/// A file or folder marked (Space), and the folder the list showed then:
/// what its saved path is kept below.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub idx: usize,
    pub base: String,
}

/// A target's state.
#[derive(Clone, Debug)]
struct Opened {
    stage: Stage,
    marks: Vec<Mark>,
    /// Folders whose call is on its way, and why one failed.
    asking: HashSet<String>,
    folder_errors: HashMap<String, String>,
    /// Every path (3.32.0), asked for by the first text typed.
    index: Index,
}

impl Opened {
    fn new() -> Opened {
        Opened {
            stage: Stage::Idle,
            marks: Vec::new(),
            asking: HashSet::new(),
            folder_errors: HashMap::new(),
            index: Index::Idle,
        }
    }
}

/// A repository's whole path list (3.32.0, `recursive=1`).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Index {
    Idle,
    Loading,
    /// Why (the search says it covers the folders opened).
    Failed(String),
}

/// What a load found: the repository's answer when it was asked, the
/// tree, and where a link pointed (a folder; a file to highlight).
struct Loaded {
    info: Option<RepoInfo>,
    tree: Tree,
    folder: String,
    file: Option<String>,
}

/// Why a load has no tree (the row's words), the default branch to
/// offer, and the repository's answer to keep.
struct Fail {
    why: String,
    default: Option<String>,
    info: Option<Box<RepoInfo>>,
}

impl Fail {
    fn of(e: GhError, host: &str) -> Fail {
        Fail {
            why: e.row(host),
            default: None,
            info: None,
        }
    }

    fn said(why: impl Into<String>) -> Fail {
        Fail {
            why: why.into(),
            default: None,
            info: None,
        }
    }
}

/// `owner/repo` split.
fn split_slug(s: &str) -> Option<(String, String)> {
    github::parse_slug(s)
}

/// Load `target` (on a worker): its default branch (`default`, when the
/// daemon knows it, else asked), a link's ref, or a pull request's head;
/// then its top folder (3.32.0: not every path), and a link's folder.
fn load(gh: &Gh, target: &Target, default: Option<String>) -> Result<Loaded, Fail> {
    let host = gh.host.clone();
    let fail = |e: GhError| Fail::of(e, &host);
    let repo_info = |o: &str, r: &str| -> Result<RepoInfo, Fail> {
        let j = gh
            .api_json("repo", &github::repo_path(o, r), None)
            .map_err(fail)?;
        github::parse_repo(&j).map_err(Fail::said)
    };
    let (mut owner, mut repo) = (target.owner.clone(), target.repo.clone());
    let mut info = None;
    let mut asked_ref = true;
    let (r#ref, folder, file) = match &target.at {
        At::Default => {
            asked_ref = false;
            let b = match default {
                Some(b) => b,
                None => {
                    let i = repo_info(&owner, &repo)?;
                    let b = i.default_branch.clone();
                    info = Some(i);
                    b
                }
            };
            (b, String::new(), None)
        }
        At::Link { segs, blob } => {
            let (rf, path) = if github::needs_refs(segs, *blob) {
                let mut names = Vec::new();
                for kind in ["heads", "tags"] {
                    let p = github::refs_path(&owner, &repo, kind, &segs[0]);
                    match gh.api_json("refs", &p, None) {
                        Ok(j) => names.extend(github::parse_refs(&j)),
                        Err(GhError::NotFound) => {}
                        Err(e) => return Err(fail(e)),
                    }
                }
                github::pick_ref(segs, *blob, &names)
            } else {
                (segs[0].clone(), segs[1..].join("/"))
            };
            if *blob {
                let parent = path.rsplit_once('/').map_or("", |(p, _)| p).to_string();
                (rf, parent, Some(path).filter(|p| !p.is_empty()))
            } else {
                (rf, path, None)
            }
        }
        At::Pr(n) => {
            let j = gh
                .api_json("pull", &github::pull_path(&owner, &repo, *n), None)
                .map_err(fail)?;
            let head = github::parse_pull(&j).map_err(Fail::said)?;
            let (o, r) = split_slug(&head.repo)
                .ok_or_else(|| Fail::said("the pull request's head is not a repository"))?;
            owner = o;
            repo = r;
            (head.branch, String::new(), None)
        }
    };
    if !github::valid_ref(&r#ref) {
        return Err(Fail::said("that ref is not one GitHub would take"));
    }
    let json = match gh.api_json("tree", &github::folder_path(&owner, &repo, &r#ref), None) {
        Ok(j) => j,
        Err(GhError::NotFound) if asked_ref => {
            // The ref, or the repository: the repository says which.
            let i = repo_info(&owner, &repo)?;
            return Err(Fail {
                why: format!("no branch or tag {} in {owner}/{repo}", r#ref),
                default: Some(i.default_branch.clone()),
                info: Some(Box::new(i)),
            });
        }
        Err(e) => return Err(fail(e)),
    };
    let (entries, truncated) = github::parse_tree(&json).map_err(Fail::said)?;
    let mut tree = Tree::lazy(&owner, &repo, &r#ref);
    tree.sha = github::tree_sha(&json).unwrap_or_default();
    if truncated {
        // A top folder too big for one answer (rare): its `contents`.
        let j = gh
            .api_json(
                "contents",
                &github::contents_path(&owner, &repo, "", &r#ref),
                None,
            )
            .map_err(fail)?;
        tree.add_folder("", github::parse_contents_dir(&j).map_err(Fail::said)?);
    } else {
        tree.add_folder("", entries);
    }
    // A link into a folder: each folder down to it too (one call each, by
    // its sha), so it shows with its file highlighted and going up is
    // instant. One that is not there is left to the level to say.
    let mut at = String::new();
    for seg in folder.split('/').filter(|s| !s.is_empty()) {
        let next = if at.is_empty() {
            seg.to_string()
        } else {
            format!("{at}/{seg}")
        };
        let Some(sha) = tree
            .find(&next)
            .map(|i| tree.entries[i].sha.clone())
            .filter(|s| github::valid_sha(s))
        else {
            break;
        };
        let Ok(es) = gh
            .api_json("tree", &github::folder_path(&owner, &repo, &sha), None)
            .map_err(|e| e.row(&host))
            .and_then(|j| github::parse_folder_tree(&j, &next))
        else {
            break;
        };
        tree.add_folder(&next, es);
        at = next;
    }
    Ok(Loaded {
        info,
        tree,
        folder,
        file,
    })
}

// ───────────────────────── the save form ─────────────────────────

/// One file of a save: its path in the repository, where it goes below
/// the destination, its size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Want {
    pub path: String,
    pub rel: String,
    pub size: u64,
}

/// What Ctrl+s would save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub owner: String,
    pub repo: String,
    pub r#ref: String,
    pub files: Vec<Want>,
    /// Marked: files and folders.
    pub marked_files: usize,
    pub marked_folders: usize,
    /// Cut short: folders to list while saving, and the folder each was
    /// marked in.
    pub unlisted: Vec<(String, String)>,
}

impl Plan {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// Whether it asks first (`BIG_FILES`, `BIG_BYTES`).
    pub fn big(&self) -> bool {
        self.files.len() > BIG_FILES || self.bytes() > BIG_BYTES
    }

    /// `2 files and 1 folder (43 files) · 212 KB`.
    pub fn summary(&self) -> String {
        let n =
            |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
        let mut parts = Vec::new();
        if self.marked_files > 0 {
            parts.push(n(self.marked_files, "file", "files"));
        }
        if self.marked_folders > 0 {
            parts.push(n(self.marked_folders, "folder", "folders"));
        }
        let what = parts.join(" and ");
        let total = if self.marked_folders > 0 {
            let more = if self.unlisted.is_empty() { "" } else { "+" };
            format!(" ({}{more})", n(self.files.len(), "file", "files"))
        } else {
            String::new()
        };
        format!("{what}{total} · {}", github::size_label(self.bytes()))
    }
}

/// The relative path `path` keeps below `base` (the folder it was marked
/// in); outside it, its name.
fn rel_to(path: &str, base: &str) -> String {
    if base.is_empty() {
        return path.to_string();
    }
    path.strip_prefix(&format!("{base}/")).map_or_else(
        || path.rsplit('/').next().unwrap_or(path).to_string(),
        str::to_string,
    )
}

/// The plan for `marks` of `tree`: each file once; a folder means every
/// file below it; one file alone goes straight into the destination.
pub fn plan(tree: &Tree, marks: &[Mark]) -> Plan {
    let mut files: Vec<Want> = Vec::new();
    let mut seen = HashSet::new();
    let (mut mf, mut md) = (0, 0);
    let mut unlisted = Vec::new();
    for m in marks {
        let Some(e) = tree.entries.get(m.idx) else {
            continue;
        };
        if !e.grabbable() {
            continue;
        }
        let under = if e.is_dir() {
            md += 1;
            for u in tree.unlisted_under(&e.path) {
                unlisted.push((u, m.base.clone()));
            }
            tree.files_under(&e.path)
        } else {
            mf += 1;
            vec![m.idx]
        };
        for i in under {
            let f = &tree.entries[i];
            if seen.insert(f.path.clone()) {
                files.push(Want {
                    path: f.path.clone(),
                    rel: rel_to(&f.path, &m.base),
                    size: f.size,
                });
            }
        }
    }
    if mf == 1 && md == 0 && files.len() == 1 {
        let name = files[0].path.rsplit('/').next().unwrap_or("").to_string();
        files[0].rel = name;
    }
    Plan {
        owner: tree.owner.clone(),
        repo: tree.repo.clone(),
        r#ref: tree.r#ref.clone(),
        files,
        marked_files: mf,
        marked_folders: md,
        unlisted,
    }
}

/// The focused pane of the most recently used live session (Pluck's own
/// `pluck-*` sessions left out): its session and folder.
pub fn focused_pane(sessions: &[crate::ply::Session]) -> Option<(String, String)> {
    let s = sessions
        .iter()
        .filter(|s| s.live && !crate::terminal::is_pluck_session(&s.name))
        .max_by_key(|s| s.last_used)?;
    let panes = || {
        s.tabs
            .iter()
            .flat_map(|t| t.panes.iter().map(move |p| (t, p)))
    };
    let p = panes()
        .find(|(t, p)| t.active && p.focused)
        .or_else(|| panes().find(|(_, p)| p.focused))
        .map(|(_, p)| p)?;
    (!p.cwd.is_empty()).then(|| (s.name.clone(), p.cwd.clone()))
}

/// `~` and `~/rest` against `home`.
fn expand(p: &str, home: &Path) -> PathBuf {
    github::expand_tilde(p, home)
}

/// `p` with `home` written `~`.
fn tilde(p: &str, home: &Path) -> String {
    let h = home.to_string_lossy();
    match p.strip_prefix(h.as_ref()) {
        Some("") => "~".into(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => p.to_string(),
    }
}

/// Where `rel` goes below `root` (canonical), made safe: no `..`, no
/// absolute path, no NUL, `\` or `:`; each folder on the way made one at
/// a time and refused when it is a symlink or a file; the file's place
/// refused when a symlink is there. Err: why (nothing was written).
pub fn safe_target(root: &Path, rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.contains(['\0', '\\', ':'])
        || !github::valid_path(rel)
    {
        return Err("not a safe path".into());
    }
    let segs: Vec<&str> = rel.split('/').collect();
    let (name, dirs) = segs.split_last().ok_or("not a safe path")?;
    let mut cur = root.to_path_buf();
    for d in dirs {
        cur.push(d);
        match std::fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err("a symlink is in the way (not followed)".into());
            }
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err("a file is in the way".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => match std::fs::create_dir(&cur) {
                Ok(()) => {}
                // Another download made it a moment ago: a folder, not a
                // symlink, is fine.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let m = std::fs::symlink_metadata(&cur)
                        .map_err(|e| format!("couldn't look ({e})"))?;
                    if m.file_type().is_symlink() || !m.is_dir() {
                        return Err("something else is in the way".into());
                    }
                }
                Err(e) => return Err(format!("couldn't make a folder ({e})")),
            },
            Err(e) => return Err(format!("couldn't look ({e})")),
        }
    }
    let canon = std::fs::canonicalize(&cur).map_err(|e| format!("couldn't look ({e})"))?;
    if !canon.starts_with(root) {
        return Err("outside the destination".into());
    }
    let target = canon.join(name);
    if std::fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("a symlink is there (not followed)".into());
    }
    Ok(target)
}

/// How a file went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wrote {
    Written,
    /// It was there and nothing is overwritten.
    Exists,
}

/// Write `bytes` at `target` (from `safe_target`): a new file, or with
/// `overwrite` over a regular file (never through a symlink).
pub fn write_file(target: &Path, bytes: &[u8], overwrite: bool) -> Result<Wrote, String> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true);
    if overwrite {
        if std::fs::symlink_metadata(target).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err("a symlink is there (not followed)".into());
        }
        o.create(true).truncate(true);
    } else {
        o.create_new(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW).mode(0o644);
    }
    let mut f = match o.open(target) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(Wrote::Exists),
        Err(e) => return Err(format!("couldn't write ({e})")),
    };
    f.write_all(bytes)
        .map_err(|e| format!("couldn't write ({e})"))?;
    Ok(Wrote::Written)
}

/// How far a save is (read by the footer while it runs).
#[derive(Debug, Default)]
pub struct Progress {
    pub done: AtomicUsize,
    pub total: AtomicUsize,
    pub bytes: AtomicU64,
}

/// What a save did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    pub dest: String,
    pub written: usize,
    /// There already (paths below the destination).
    pub exists: Vec<String>,
    /// Refused or failed, with why.
    pub refused: Vec<(String, String)>,
    pub failed: Vec<(String, String)>,
    pub cancelled: bool,
    pub bytes: u64,
}

impl Saved {
    /// The form's last line: `Saved 41 files to ~/x · 2 exist, skipped ·
    /// Ctrl+Enter overwrites`.
    pub fn line(&self) -> String {
        let mut s = format!(
            "{} {} {} to {}",
            if self.cancelled { "Stopped:" } else { "Saved" },
            self.written,
            if self.written == 1 { "file" } else { "files" },
            self.dest
        );
        if !self.exists.is_empty() {
            s.push_str(&format!(
                " · {} {}, skipped · Ctrl+Enter overwrites",
                self.exists.len(),
                if self.exists.len() == 1 {
                    "exists"
                } else {
                    "exist"
                }
            ));
        }
        if !self.refused.is_empty() {
            s.push_str(&format!(" · {} refused", self.refused.len()));
        }
        if !self.failed.is_empty() {
            s.push_str(&format!(" · {} failed", self.failed.len()));
        }
        s
    }
}

/// Save `plan` below `root` (made when missing): first the folders a tree
/// cut short did not list, then `PARALLEL` files at a time, each checked
/// (`safe_target`) and, unless `overwrite`, skipped when it is there
/// before anything is fetched. `cancel` stops it between files (a call
/// under way is ended); what is written stays.
pub fn run_save(
    gh: &Gh,
    plan: &Plan,
    root: &Path,
    shown: &str,
    overwrite: bool,
    cancel: &AtomicBool,
    progress: &Progress,
) -> Saved {
    let t0 = Instant::now();
    let mut out = Saved {
        dest: shown.to_string(),
        ..Saved::default()
    };
    let mut files = plan.files.clone();
    // A tree cut short: its folders listed now, one call each.
    let mut walk: Vec<(String, String)> = plan.unlisted.clone();
    let mut seen: HashSet<String> = files.iter().map(|f| f.path.clone()).collect();
    let mut listed = 0;
    while let Some((folder, base)) = walk.pop() {
        if cancel.load(Ordering::Relaxed) || listed >= WALK_MAX {
            break;
        }
        listed += 1;
        let p = github::contents_path(&plan.owner, &plan.repo, &folder, &plan.r#ref);
        match gh
            .api_json("contents", &p, Some(cancel))
            .map_err(|e| e.row(&gh.host))
            .and_then(|j| github::parse_contents_dir(&j))
        {
            Ok(es) => {
                for e in es {
                    if e.is_dir() {
                        walk.push((e.path.clone(), base.clone()));
                    } else if e.grabbable() && seen.insert(e.path.clone()) {
                        files.push(Want {
                            rel: rel_to(&e.path, &base),
                            path: e.path,
                            size: e.size,
                        });
                    }
                }
            }
            Err(e) => out.failed.push((folder, e)),
        }
    }
    progress.total.store(files.len(), Ordering::Relaxed);
    let root = match std::fs::create_dir_all(root).and_then(|_| std::fs::canonicalize(root)) {
        Ok(r) => r,
        Err(e) => {
            out.failed.push((
                String::new(),
                format!("couldn't make the destination ({e})"),
            ));
            return out;
        }
    };
    let next = AtomicUsize::new(0);
    let result = Mutex::new(out);
    let codes: Mutex<HashMap<String, usize>> = Mutex::new(HashMap::new());
    std::thread::scope(|sc| {
        for _ in 0..PARALLEL {
            sc.spawn(|| {
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(f) = files.get(i) else {
                        break;
                    };
                    let one = save_one(gh, plan, &root, f, overwrite, cancel, &codes);
                    let mut r = result.lock().unwrap();
                    match one {
                        Ok((Wrote::Written, n)) => {
                            r.written += 1;
                            r.bytes += n;
                            progress.bytes.fetch_add(n, Ordering::Relaxed);
                        }
                        Ok((Wrote::Exists, _)) => r.exists.push(f.rel.clone()),
                        Err(Why::Refused(e)) => r.refused.push((f.rel.clone(), e)),
                        Err(Why::Failed(e)) => r.failed.push((f.rel.clone(), e)),
                    }
                    progress.done.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    let mut out = result.into_inner().unwrap();
    out.cancelled = cancel.load(Ordering::Relaxed);
    out.exists.sort();
    let mut codes: Vec<(String, usize)> = codes.into_inner().unwrap().into_iter().collect();
    codes.sort();
    say!(
        "repos: save {}: {} written, {} there, {} refused, {} failed{}; gh {} in {} ms",
        plan.owner.clone() + "/" + &plan.repo,
        out.written,
        out.exists.len(),
        out.refused.len(),
        out.failed.len(),
        if out.cancelled { ", stopped" } else { "" },
        if codes.is_empty() {
            "no calls".to_string()
        } else {
            codes
                .iter()
                .map(|(c, n)| format!("exit {c} ×{n}"))
                .collect::<Vec<_>>()
                .join(", ")
        },
        t0.elapsed().as_millis()
    );
    out
}

enum Why {
    Refused(String),
    Failed(String),
}

fn save_one(
    gh: &Gh,
    plan: &Plan,
    root: &Path,
    f: &Want,
    overwrite: bool,
    cancel: &AtomicBool,
    codes: &Mutex<HashMap<String, usize>>,
) -> Result<(Wrote, u64), Why> {
    let target = safe_target(root, &f.rel).map_err(Why::Refused)?;
    if !overwrite && std::fs::symlink_metadata(&target).is_ok() {
        return Ok((Wrote::Exists, 0));
    }
    let p = github::contents_path(&plan.owner, &plan.repo, &f.path, &plan.r#ref);
    let got = gh.api(
        "contents raw",
        &p,
        true,
        github::SAVE_CAP + 1,
        github::FILE_TIMEOUT,
        Some(cancel),
    );
    let code = match &got {
        Ok(_) => "0".to_string(),
        Err(GhError::NotFound) => "404".to_string(),
        Err(_) => "1".to_string(),
    };
    *codes.lock().unwrap().entry(code).or_default() += 1;
    let bytes = got.map_err(|e| Why::Failed(e.row(&gh.host)))?;
    if bytes.len() > github::SAVE_CAP {
        return Err(Why::Failed("over 100 MB".into()));
    }
    let n = bytes.len() as u64;
    write_file(&target, &bytes, overwrite)
        .map(|w| (w, n))
        .map_err(Why::Refused)
}

/// Where the save form is.
enum SaveStage {
    /// `ply ls --json` is on its way (the default destination).
    Asking,
    /// The field is up (`ready`: the default not yet handed to the panel).
    Editing {
        ready: Option<String>,
    },
    Running {
        progress: Arc<Progress>,
        cancel: Arc<AtomicBool>,
    },
    Done(Saved),
}

struct SaveForm {
    plan: Plan,
    /// The pane's session and folder.
    pane: Option<(String, String)>,
    stage: SaveStage,
    /// A big save's first Enter.
    armed: bool,
    /// Where it saved (the folder Enter opens when done).
    dest: Option<PathBuf>,
}

// ───────────────────────── the source ─────────────────────────

/// A search typed in the field (3.29.0's for the top; 3.40.0: the code
/// search's too): it starts `PAUSE` after the last key, one at a time; a
/// newer text cancels the one running and starts once it has ended.
struct Pause {
    /// The text (a search's key), and when it last changed.
    typed: String,
    at: Instant,
    /// The search running: its key and its cancel flag.
    running: Option<(String, Arc<AtomicBool>)>,
}

impl Pause {
    fn new() -> Pause {
        Pause {
            typed: String::new(),
            at: Instant::now(),
            running: None,
        }
    }

    /// `key` is typed now (`can`: it would search): a new text starts the
    /// pause, and the panel is woken once it is over.
    fn typed(&mut self, key: &str, can: bool, wake: &Waker, now: Instant) {
        if key == self.typed {
            return;
        }
        self.typed = key.to_string();
        self.at = now;
        if can {
            let wake = wake.clone();
            std::thread::spawn(move || {
                std::thread::sleep(PAUSE + Duration::from_millis(10));
                wake();
            });
        }
    }

    /// Whether a search of `key` starts now: it can, the pause is over and
    /// it has no answer (`have`). One running for another text (or none
    /// wanted) is cancelled, and this one waits for it to end.
    fn due(&mut self, key: &str, can: bool, have: bool, now: Instant) -> bool {
        let want = can && now.saturating_duration_since(self.at) >= PAUSE && !have;
        if let Some((k, cancel)) = &self.running {
            if !want || k != key {
                cancel.store(true, Ordering::Relaxed);
            }
            return false;
        }
        want
    }

    /// A search of `key` starts: its cancel flag.
    fn start(&mut self, key: &str) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        self.running = Some((key.to_string(), cancel.clone()));
        cancel
    }

    /// Its process has ended.
    fn ended(&mut self) {
        self.running = None;
    }

    /// Whether a search's process is alive.
    fn busy(&self) -> bool {
        self.running.is_some()
    }

    /// The one running is cancelled (its answer will be dropped); it still
    /// counts as running until it has ended.
    fn stop(&mut self) {
        if let Some((k, cancel)) = &mut self.running {
            cancel.store(true, Ordering::Relaxed);
            k.clear();
        }
    }
}

/// 3.40.0: a code search's answer: what was found, and where.
#[derive(Clone, Debug)]
struct CodeAnswer {
    found: CodeFound,
    from: Searched,
}

/// Unreleased: where a code search looked.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Searched {
    /// GitHub's code search: the branch it searched (the default; None:
    /// not known), and what the repository's answer said of it (a fork;
    /// its size in KB) when it was had.
    GitHub {
        branch: Option<String>,
        fork: bool,
        size_kb: Option<u64>,
    },
    /// A clone on disk at a commit.
    Clone(local::CloneAt),
    /// A copy fetched from GitHub, kept under the tree's sha.
    Copy { dir: PathBuf },
}

impl CodeAnswer {
    /// The branch GitHub searched, when it is GitHub's answer.
    fn branch(&self) -> Option<&String> {
        match &self.from {
            Searched::GitHub { branch, .. } => branch.as_ref(),
            _ => None,
        }
    }

    /// Where a hit's file is read from, when not GitHub.
    fn local(&self) -> Option<Local> {
        match &self.from {
            Searched::GitHub { .. } => None,
            Searched::Clone(c) => Some(Local::Clone {
                dir: c.dir.clone(),
                commit: c.commit.clone(),
            }),
            Searched::Copy { dir } => Some(Local::Copy { dir: dir.clone() }),
        }
    }
}

/// Unreleased: how a repository's code search is answered.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Way {
    /// `git grep` in the clone at this folder.
    Clone(PathBuf),
    /// `grep -r` over the fetched copy at this folder.
    Copy(PathBuf),
    /// GitHub's code search.
    GitHub,
}

/// Unreleased: a fetch under way (one at a time).
struct Fetching {
    t: usize,
    progress: Arc<local::Progress>,
    cancel: Arc<AtomicBool>,
    /// GitHub's size of the repository, in KB.
    size_kb: Option<u64>,
}

/// The code search's last answer: its target, words and (unreleased)
/// the way it was answered (another way, as a copy fetched since, asks
/// again).
#[derive(Clone, Debug)]
struct Code {
    t: usize,
    words: String,
    way: Way,
    r: Result<CodeAnswer, GhError>,
}

/// A file a row names (3.40.0): a tree entry's, or a code search hit's at
/// the branch searched.
#[derive(Clone, Debug)]
struct FileAt {
    owner: String,
    repo: String,
    r#ref: String,
    path: String,
    /// Known for a tree's file; a hit's is not.
    size: Option<u64>,
    /// A hit's matched text: the preview opens at the first line with it.
    find: Option<String>,
    /// Unreleased: a local hit's line (the preview opens there), and
    /// where its file is read from (not GitHub).
    line: Option<u32>,
    local: Option<Local>,
}

impl FileAt {
    fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }
}

/// The key a code search of `words` in target `t` runs under.
fn code_key(t: usize, words: &str) -> String {
    format!("{t}|{words}")
}

/// The words of a code search typed in a repository (`/` first), trimmed;
/// None: a search of the paths.
pub fn code_query(q: &str) -> Option<&str> {
    q.trim_start().strip_prefix(CODE_PREFIX).map(str::trim)
}

/// The first line of `text` holding `find` (exactly, else ignoring ASCII
/// case), counted from 1.
fn line_of(text: &str, find: &str) -> Option<u32> {
    if find.is_empty() {
        return None;
    }
    let at = |hit: &dyn Fn(&str) -> bool| text.lines().position(hit).map(|i| i as u32 + 1);
    let low = find.to_ascii_lowercase();
    at(&|l| l.contains(find)).or_else(|| at(&|l| l.to_ascii_lowercase().contains(&low)))
}

/// `line` as pieces, `mark` (a byte range) in the accent; cut to about
/// `room` characters, from a little before the mark when it would not
/// show.
fn marked_spans(line: &str, mark: Option<(usize, usize)>, room: usize) -> Vec<Span> {
    let room = room.max(8);
    let Some((a, b)) = mark.filter(|&(a, b)| {
        a < b && b <= line.len() && line.is_char_boundary(a) && line.is_char_boundary(b)
    }) else {
        return vec![Span::plain(cut(line, room))];
    };
    let before = line[..a].chars().count();
    // Start a few characters before the mark when it would be cut off.
    let skip = if before + line[a..b].chars().count() + 4 > room {
        before.saturating_sub(8)
    } else {
        0
    };
    let mut out = Vec::new();
    let head: String = line[..a].chars().skip(skip).collect();
    if skip > 0 {
        out.push(Span::dim("…"));
    }
    out.push(Span::plain(head));
    out.push(Span::toned(&line[a..b], Tone::Key));
    let used: usize = out.iter().map(|s| s.text.chars().count()).sum();
    let tail = &line[b..];
    if !tail.is_empty() {
        out.push(Span::plain(cut(tail, room.saturating_sub(used).max(2))));
    }
    out
}

/// A finished piece of work, from its thread.
enum Done {
    /// The clones under the roots (unreleased: with their folders).
    Clones(Vec<(String, PathBuf)>),
    /// Unreleased: a fetch of target `t` ended: the copy's folder, or why
    /// not (`cancelled`: stopped).
    Fetched(usize, Result<PathBuf, String>),
    Loaded(usize, Box<Result<Loaded, Fail>>),
    Folder(usize, String, Result<Vec<Entry>, String>),
    /// Every path of target `t` (3.32.0), and whether GitHub cut it short.
    Index(usize, Result<(Vec<Entry>, bool), String>),
    Found(String, Result<Vec<Found>, GhError>),
    /// 3.40.0: a code search's answer, the repository's answer asked on
    /// the way (its default branch), and, after GitHub's rate limit, until
    /// when no other starts.
    Code {
        t: usize,
        words: String,
        way: Way,
        r: Box<Result<CodeAnswer, GhError>>,
        info: Option<(String, RepoInfo)>,
        hold: Option<Instant>,
    },
    Preview(u64, Result<Content, String>),
    Status(String),
    Pane(Option<(String, String)>),
    Saved(Saved),
}

#[derive(Clone, Debug)]
enum Load<T> {
    Idle,
    Loading,
    Ready(T),
}

/// What the panel does on `Action::Repos`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// Open the GitHub link (or `owner/repo`) typed in the field.
    OpenTyped,
    /// Unreleased: fetch target `t` to search it (or stop its fetch).
    Fetch(usize),
}

/// Copies to the clipboard (the real one, or a recorder in tests).
pub type Copier = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

pub struct ReposSource {
    gh_bin: Option<PathBuf>,
    ply: Option<Arc<dyn Runner>>,
    start: Arc<dyn Starter>,
    copier: Copier,
    extras: Option<github::Extras>,
    home: PathBuf,
    host_cfg: String,
    roots_cfg: Vec<String>,
    place: github::Place,
    /// The newest clip, when it is a link on the host.
    clip: Option<Link>,
    recent: Vec<String>,
    last_dest: String,
    clones: Load<Vec<String>>,
    /// Unreleased: each clone's folder, by `owner/repo` lower case.
    clone_dirs: HashMap<String, PathBuf>,
    /// Unreleased: `git`, `tar`, `grep` and the cache (fakes in tests).
    tools: Tools,
    /// Unreleased: the fetch under way, why a target's last one failed,
    /// and its progress last shown (rows are built again as it moves).
    fetch: Option<Fetching>,
    fetch_failed: HashMap<usize, String>,
    fetch_seen: u64,
    /// Unreleased: `/words` typed on the list (its pause), whether it has
    /// gone into the highlighted repository, and the target it went
    /// into (Esc there comes back to the list).
    list: Pause,
    list_went: bool,
    from_list: Option<usize>,
    /// Unreleased: by child index, handed out in order and never again,
    /// so a path into a target the sweep dropped only misses.
    targets: RefCell<sweep::IdMap<Target>>,
    target_next: std::cell::Cell<usize>,
    /// Unreleased (`sweep`): when Repos was last opened or shown.
    used: Instant,
    opened: HashMap<usize, Opened>,
    repos: Cache<RepoInfo>,
    trees: Cache<Arc<Tree>>,
    /// The top's search (`gh search repos`): what was typed, the one
    /// running.
    top: Pause,
    found: Option<(String, Result<Vec<Found>, GhError>)>,
    /// 3.40.0: the code search in a repository (`/words`), its last
    /// answer, and until when none starts after GitHub's rate limit.
    code_pause: Pause,
    code: Option<Code>,
    code_hold: Option<Instant>,
    /// Searches running now (both kinds), and the most at once (tests).
    live: Arc<AtomicUsize>,
    pub peak: Arc<AtomicUsize>,
    previews: HashMap<u64, Load<Result<Content, String>>>,
    /// A link's folder to open once its tree is in: the target, the
    /// folder, the file to highlight.
    jump: Option<(usize, String, Option<String>)>,
    save: Option<SaveForm>,
    /// Bumped when marks or a tree change (the search's memo).
    version: u64,
    memo: RefCell<Option<(String, Vec<Row>)>>,
    status: Vec<String>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
}

impl ReposSource {
    /// Repos with this Mac's `gh`, `ply` and Ermine's extras.toml.
    pub fn new() -> ReposSource {
        let mut r = ReposSource::with(
            github::detect_gh(),
            crate::terminal::Installed::detect()
                .ply
                .map(|p| Arc::new(super::cli::Bin(p)) as Arc<dyn Runner>),
            Arc::new(browser::Spawn),
            Arc::new(|t: &str| crate::paste::copy_text(t, true)),
        );
        if let Some(home) = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf()) {
            r.extras = super::browser::ermine_dir()
                .and_then(|d| github::read_extras(&github::extras_path(&d)));
            r.home = home;
            r.place = r.resolve();
        }
        r.tools = Tools::detect();
        r
    }

    /// Unreleased: the programs a search without GitHub runs and the
    /// cache (`Tools::detect`; fakes and a temp dir in tests).
    #[cfg(test)]
    pub fn set_tools(&mut self, tools: Tools) {
        self.tools = tools;
    }

    /// Repos over `gh` and `ply` (fakes in tests), no extras.toml, home
    /// `/nonexistent-home`.
    pub fn with(
        gh_bin: Option<PathBuf>,
        ply: Option<Arc<dyn Runner>>,
        start: Arc<dyn Starter>,
        copier: Copier,
    ) -> ReposSource {
        let (tx, rx) = mpsc::channel();
        let home = PathBuf::from("/nonexistent-home");
        ReposSource {
            gh_bin,
            ply,
            start,
            copier,
            extras: None,
            place: github::resolve("", &[], None, &home),
            home,
            host_cfg: String::new(),
            roots_cfg: Vec::new(),
            clip: None,
            recent: Vec::new(),
            last_dest: String::new(),
            clones: Load::Idle,
            clone_dirs: HashMap::new(),
            tools: Tools::default(),
            fetch: None,
            fetch_failed: HashMap::new(),
            fetch_seen: 0,
            list: Pause::new(),
            list_went: false,
            from_list: None,
            targets: RefCell::new(sweep::IdMap::default()),
            target_next: std::cell::Cell::new(0),
            used: Instant::now(),
            opened: HashMap::new(),
            repos: Cache::new(github::REPO_FRESH),
            trees: Cache::new(github::REPO_FRESH),
            top: Pause::new(),
            found: None,
            code_pause: Pause::new(),
            code: None,
            code_hold: None,
            live: Arc::new(AtomicUsize::new(0)),
            peak: Arc::new(AtomicUsize::new(0)),
            previews: HashMap::new(),
            jump: None,
            save: None,
            version: 0,
            memo: RefCell::new(None),
            status: Vec::new(),
            tx,
            rx,
        }
    }

    fn resolve(&self) -> github::Place {
        github::resolve(
            &self.host_cfg,
            &self.roots_cfg,
            self.extras.as_ref(),
            &self.home,
        )
    }

    /// Settings › Browser's GitHub host and clone roots (empty: extras').
    pub fn set_github(&mut self, host: &str, roots: &[String]) {
        if self.host_cfg == host && self.roots_cfg == roots {
            return;
        }
        self.host_cfg = host.to_string();
        self.roots_cfg = roots.to_vec();
        let place = self.resolve();
        if place != self.place {
            self.place = place;
            self.clones = Load::Idle;
            self.clone_dirs.clear();
            self.found = None;
        }
    }

    /// What config keeps: the recent repositories and the last destination.
    pub fn set_state(&mut self, recent: &[String], last_dest: &str) {
        self.recent = recent.to_vec();
        self.last_dest = last_dest.to_string();
    }

    /// The newest text clip (None: none): kept when it is a link on the
    /// host.
    pub fn set_clip(&mut self, text: Option<&str>) {
        self.clip = text
            .filter(|t| t.len() <= 2048)
            .and_then(|t| github::parse_link(t, &self.place.host));
    }

    fn gh(&self) -> Option<Gh> {
        self.gh_bin.clone().map(|bin| Gh {
            bin,
            host: self.place.host.clone(),
        })
    }

    /// The child index of `t` (interned: the same target, the same index).
    pub fn intern(&self, t: Target) -> usize {
        let mut v = self.targets.borrow_mut();
        if let Some((&i, _)) = v.iter().find(|(_, x)| **x == t) {
            return i;
        }
        let i = self.target_next.get();
        self.target_next.set(i + 1);
        v.insert(i, t);
        i
    }

    fn target(&self, t: usize) -> Option<Target> {
        self.targets.borrow().get(&t).cloned()
    }

    /// Unreleased (`sweep`): GitHub's answers past their freshness go;
    /// a repository's tree goes a day after it loaded unless the panel
    /// holds it; when Repos was not used for a day, previews, the last
    /// searches and why fetches failed go too. Then only the targets
    /// something still names stay interned.
    fn sweep_at(&mut self, now: Instant, held: &InUse) {
        self.repos.prune(now);
        self.trees.prune(now);
        let busy: HashSet<usize> = self
            .from_list
            .into_iter()
            .chain(self.jump.as_ref().map(|j| j.0))
            .chain(self.fetch.as_ref().map(|f| f.t))
            .chain(self.code.as_ref().map(|c| c.t))
            .collect();
        let in_use = |t: usize| held.holds_top(t) || busy.contains(&t);
        self.opened.retain(|&t, o| {
            in_use(t)
                || match &o.stage {
                    Stage::Busy => true,
                    Stage::Ready { at, .. } => !sweep::stale(*at, now),
                    Stage::Idle | Stage::Failed { .. } => false,
                }
        });
        if sweep::stale(self.used, now) && held.is_empty() {
            self.previews.clear();
            self.fetch_failed.clear();
            self.found = None;
            if self.fetch.is_none() {
                self.code = None;
            }
        }
        let opened = &self.opened;
        let failed = &self.fetch_failed;
        self.targets
            .borrow_mut()
            .retain(|&t, _| in_use(t) || opened.contains_key(&t) || failed.contains_key(&t));
        if self.targets.borrow().capacity() > 64 {
            self.targets.borrow_mut().shrink_to_fit();
        }
        self.memo.replace(None);
        self.version += 1;
    }

    /// The target typed text names: a link on the host, or `owner/repo`.
    pub fn typed_target(&self, q: &str) -> Option<Target> {
        let q = q.trim();
        if let Some(l) = github::parse_link(q, &self.place.host) {
            return Some(Target::of_link(&l));
        }
        github::parse_slug(q).map(|(o, r)| Target::top(&o, &r))
    }

    /// Open what `q` names (the panel then descends to the index).
    pub fn open_typed(&mut self, q: &str) -> Option<usize> {
        let t = self.typed_target(q)?;
        Some(self.intern(t))
    }

    /// Open pull request `n` of `repo` at its head (Browser's Ctrl+g).
    pub fn open_pr(&mut self, repo: &str, n: u64) -> Option<usize> {
        let (o, r) = github::parse_slug(repo)?;
        Some(self.intern(Target {
            owner: o,
            repo: r,
            at: At::Pr(n),
        }))
    }

    /// Unreleased: on the list, `/words` (`SEARCH_MIN` characters or more)
    /// with the pause over: true once per text. The panel then goes into
    /// the highlighted repository with it (`enter_from_list`).
    pub fn list_search_due(&mut self, query: &str) -> bool {
        let Some(words) = code_query(query).map(github::scoped_words) else {
            return false;
        };
        let due = !self.list_went
            && words.chars().count() >= SEARCH_MIN
            && words == self.list.typed
            && self.list.at.elapsed() >= PAUSE;
        if due {
            self.list_went = true;
        }
        due
    }

    /// Unreleased: the panel goes into target `t` from the list with
    /// `query` (`/words`): its code search starts as soon as the tree is
    /// in (the pause was had on the list), and Esc in it comes back.
    pub fn enter_from_list(&mut self, t: usize, query: &str) {
        self.from_list = Some(t);
        self.search_now(t, query);
    }

    /// Unreleased: the code search of `query` (`/words`) in target `t`
    /// starts as soon as it can, its pause over (Enter ends the typing).
    /// One `gh` at a time and GitHub's hold still apply (`drive_code`).
    pub fn search_now(&mut self, t: usize, query: &str) {
        let words = code_query(query)
            .map(github::scoped_words)
            .unwrap_or_default();
        self.code_pause.typed = code_key(t, &words);
        self.code_pause.at = Instant::now()
            .checked_sub(PAUSE)
            .unwrap_or_else(Instant::now);
    }

    /// Unreleased: whether the level at `path` is a search the list
    /// started (Esc there goes back to the list).
    pub fn came_from_list(&self, path: &[usize]) -> bool {
        path.len() == 1 && self.from_list == path.first().copied()
    }

    fn tree_of(&self, t: usize) -> Option<&Arc<Tree>> {
        match &self.opened.get(&t)?.stage {
            Stage::Ready { tree, .. } => Some(tree),
            _ => None,
        }
    }

    /// The folder `path` (below the top) shows: the last entry's path.
    fn folder_at(&self, path: &[usize]) -> Option<(usize, String)> {
        let (&t, below) = path.split_first()?;
        let folder = match below.last() {
            Some(&i) => self.tree_of(t)?.entries.get(i)?.path.clone(),
            None => String::new(),
        };
        Some((t, folder))
    }

    /// The entry a row names: its target and index.
    fn entry_of(&self, id: u64) -> Option<(usize, usize, &Entry)> {
        if id == INFO_ID || id & ENTRY_ID == 0 {
            return None;
        }
        let t = ((id >> 32) & 0x00FF_FFFF) as usize;
        let i = (id & LOW) as usize;
        Some((t, i, self.tree_of(t)?.entries.get(i)?))
    }

    /// 3.40.0: the code search hit a row names: its target, the hit and
    /// the answer it is in (only while it is the answer kept).
    fn hit_of(&self, id: u64) -> Option<(usize, &CodeHit, &CodeAnswer)> {
        if id == INFO_ID || id & (ENTRY_ID | CODE_ID) != CODE_ID {
            return None;
        }
        let t = ((id >> 32) & 0xFFFF) as usize;
        let i = (id & LOW) as usize;
        let c = self.code.as_ref().filter(|c| c.t == t)?;
        let a = c.r.as_ref().ok()?;
        Some((t, a.found.hits.get(i)?, a))
    }

    /// The file row `id` names (3.40.0): a tree's file at the tree's ref,
    /// or a code search hit at the branch GitHub searched. None for a
    /// folder.
    fn file_at(&self, id: u64) -> Option<FileAt> {
        if let Some((t, _, e)) = self.entry_of(id) {
            if e.is_dir() {
                return None;
            }
            let tree = self.tree_of(t)?;
            return Some(FileAt {
                owner: tree.owner.clone(),
                repo: tree.repo.clone(),
                r#ref: tree.r#ref.clone(),
                path: e.path.clone(),
                size: Some(e.size),
                find: None,
                line: None,
                local: None,
            });
        }
        let (t, hit, a) = self.hit_of(id)?;
        let tree = self.tree_of(t)?;
        Some(FileAt {
            owner: tree.owner.clone(),
            repo: tree.repo.clone(),
            r#ref: a.branch().cloned().unwrap_or_else(|| tree.r#ref.clone()),
            path: hit.path.clone(),
            size: None,
            find: hit.first_match(),
            line: hit.first_line_no(),
            local: a.local(),
        })
    }

    fn info(hint: &str) -> Row {
        Row::Node {
            source: SourceId::Repos,
            text: String::new(),
            hint: hint.into(),
            tag: String::new(),
            id: INFO_ID,
            child: None,
            dim: true,
        }
    }

    fn node(text: String, hint: String, tag: String, id: u64, child: Option<usize>) -> Row {
        Row::Node {
            source: SourceId::Repos,
            text,
            hint,
            tag,
            id,
            child,
            dim: false,
        }
    }

    // ── the top ──

    fn top_rows(&self, q: &str) -> Vec<Row> {
        let q = q.trim();
        // Unreleased: `/words` searches inside the highlighted repository:
        // the list stays as it is (nothing filtered, no `search repos`).
        if code_query(q).is_some() {
            let rows = self.top_rows("");
            if rows
                .iter()
                .any(|r| matches!(r, Row::Node { child: Some(_), .. }))
            {
                return rows;
            }
            let mut v: Vec<Row> = rows
                .into_iter()
                .filter(|r| !matches!(r, Row::Node { hint, .. } if hint == TOP_HINT))
                .collect();
            v.push(Self::info(LIST_NONE));
            return v;
        }
        let mut out = Vec::new();
        if q.is_empty() {
            if let Some(l) = &self.clip {
                out.push(Self::node(
                    format!("From clipboard: {}", l.label()),
                    String::new(),
                    String::new(),
                    CLIP_ID,
                    Some(self.intern(Target::of_link(l))),
                ));
            }
        } else if let Some(t) = self.typed_target(q) {
            let text = match github::parse_link(q, &self.place.host) {
                Some(l) => format!("Browse {}", l.label()),
                None => format!("Open {}", t.slug()),
            };
            out.push(Self::node(
                text,
                String::new(),
                String::new(),
                DIRECT_ID,
                Some(self.intern(t)),
            ));
        }
        let typed = Typed::new(q);
        let mut shown: HashSet<String> = HashSet::new();
        for (i, r) in self.recent.iter().enumerate() {
            if !typed.hits(&r.to_lowercase()) || !shown.insert(r.to_lowercase()) {
                continue;
            }
            if let Some((o, n)) = split_slug(r) {
                out.push(Self::node(
                    r.clone(),
                    String::new(),
                    RECENT_TAG.into(),
                    RECENT_ID | i as u64,
                    Some(self.intern(Target::top(&o, &n))),
                ));
            }
        }
        if let Load::Ready(c) = &self.clones {
            for (i, r) in c.iter().enumerate() {
                if !typed.hits(&r.to_lowercase()) || !shown.insert(r.to_lowercase()) {
                    continue;
                }
                if let Some((o, n)) = split_slug(r) {
                    out.push(Self::node(
                        r.clone(),
                        String::new(),
                        CLONE_TAG.into(),
                        CLONE_ID | i as u64,
                        Some(self.intern(Target::top(&o, &n))),
                    ));
                }
            }
        }
        if self.gh_bin.is_none() {
            out.push(Self::info(&GhError::Missing.row(&self.place.host)));
            return out;
        }
        if q.is_empty() {
            if out.is_empty() {
                out.push(Self::info(TOP_HINT));
            }
            return out;
        }
        if !searchable(q, &self.place.host) {
            if out.is_empty() && q.chars().count() < SEARCH_MIN {
                out.push(Self::info(&format!(
                    "type {SEARCH_MIN} letters or more to search GitHub"
                )));
            }
            return out;
        }
        match &self.found {
            Some((fq, Ok(v))) if fq == q => {
                let now = github::now_secs();
                for (i, f) in v.iter().enumerate() {
                    if !shown.insert(f.full_name.to_lowercase()) {
                        continue;
                    }
                    let Some((o, n)) = split_slug(&f.full_name) else {
                        continue;
                    };
                    out.push(Self::node(
                        f.full_name.clone(),
                        f.description
                            .clone()
                            .map(|d| cut(&d, 60))
                            .unwrap_or_default(),
                        found_tag(f, now),
                        FOUND_ID | i as u64,
                        Some(self.intern(Target::top(&o, &n))),
                    ));
                }
                if v.is_empty() {
                    out.push(Self::info("GitHub found no repositories for that"));
                }
            }
            Some((fq, Err(e))) if fq == q => out.push(Self::info(&e.row(&self.place.host))),
            _ => out.push(Self::info("searching GitHub…")),
        }
        out
    }

    // ── a repository ──

    fn entry_row(t: usize, tree: &Tree, i: usize, marks: &[Mark], full: bool) -> Row {
        let e = &tree.entries[i];
        let id = ENTRY_ID | ((t as u64) << 32) | i as u64;
        let name = if full {
            e.path.clone()
        } else {
            e.name().to_string()
        };
        if let Some(why) = e.why_not() {
            return Row::Node {
                source: SourceId::Repos,
                text: name.clone(),
                hint: format!("{name}  {why} (can't be grabbed)"),
                tag: String::new(),
                id,
                child: None,
                dim: true,
            };
        }
        let marked = marks.iter().any(|m| m.idx == i);
        let mut tag = if e.is_dir() {
            "folder".to_string()
        } else {
            github::size_label(e.size)
        };
        if marked {
            tag.push_str(" · marked");
        }
        let text = if e.is_dir() && !full {
            format!("{name}/")
        } else {
            name
        };
        Self::node(text, String::new(), tag, id, e.is_dir().then_some(i))
    }

    fn repo_rows(&self, path: &[usize], q: &str) -> Vec<Row> {
        let Some((t, folder)) = self.folder_at(path) else {
            return match path.first().and_then(|&t| self.opened.get(&t)) {
                Some(o) => self.stage_rows(path[0], &o.stage),
                None => vec![Self::info("loading…")],
            };
        };
        let Some(o) = self.opened.get(&t) else {
            return vec![Self::info("loading…")];
        };
        let Stage::Ready { tree, .. } = &o.stage else {
            return self.stage_rows(t, &o.stage);
        };
        let q = q.trim();
        // 3.40.0: `/words` searches inside the files.
        if let Some(words) = code_query(q) {
            return self.code_rows(t, tree, words);
        }
        if !q.is_empty() {
            let key = format!("{t}|{}|{q}", self.version);
            if let Some((k, rows)) = &*self.memo.borrow()
                && *k == key
            {
                return rows.clone();
            }
            let rows = search_rows(t, tree, &o.marks, q, index_note(tree, &o.index), None);
            *self.memo.borrow_mut() = Some((key, rows.clone()));
            return rows;
        }
        if !tree.is_listed(&folder) {
            return vec![match o.folder_errors.get(&folder) {
                Some(e) => Self::info(e),
                None => Self::info("loading…"),
            }];
        }
        let kids = tree.children(&folder);
        if kids.is_empty() {
            return vec![Self::info("Empty folder.")];
        }
        kids.iter()
            .map(|&i| Self::entry_row(t, tree, i, &o.marks, false))
            .collect()
    }

    /// Unreleased: how target `t`'s code search is answered: its clone
    /// when there is one (None while the clones are still being looked
    /// for), else a copy fetched for this tree, else GitHub.
    fn way(&self, tree: &Tree) -> Option<Way> {
        if self.tools.git.is_some() {
            if !matches!(self.clones, Load::Ready(_)) {
                return None;
            }
            if let Some(d) = self.clone_dirs.get(&tree.slug().to_ascii_lowercase()) {
                return Some(Way::Clone(d.clone()));
            }
        }
        if self.tools.grep.is_some()
            && let Some(d) = self
                .tools
                .copies()
                .and_then(|c| c.find(&self.place.host, &tree.owner, &tree.repo, &tree.sha))
        {
            return Some(Way::Copy(d));
        }
        Some(Way::GitHub)
    }

    /// 3.40.0: the code search's rows for `typed` (what follows the `/`)
    /// in target `t`: one per file, its path and the line that matched
    /// (`@ <branch>` when GitHub searched another than the open ref; the
    /// line number from a clone or a fetched copy), then what was not
    /// shown and where it looked; or one dim row (too short, searching,
    /// the rate limit, an error). Unreleased: GitHub's answer that it has
    /// not indexed the repository says so and offers the fetch.
    fn code_rows(&self, t: usize, tree: &Tree, typed: &str) -> Vec<Row> {
        let host = &self.place.host;
        let way = self.way(tree);
        if way == Some(Way::GitHub) && self.gh_bin.is_none() {
            return vec![Self::info(&GhError::Missing.row(host))];
        }
        let words = github::scoped_words(typed);
        if words.chars().count() < SEARCH_MIN {
            return vec![Self::info(&format!(
                "type {SEARCH_MIN} letters or more after {CODE_PREFIX} to search inside {}'s files",
                tree.slug()
            ))];
        }
        let held = way == Some(Way::GitHub) && self.code_hold.is_some_and(|h| Instant::now() < h);
        let answer = self
            .code
            .as_ref()
            .filter(|c| c.t == t && c.words == words && Some(&c.way) == way.as_ref())
            .map(|c| &c.r);
        let a = match (answer, &way) {
            (Some(Ok(a)), _) => a,
            (Some(Err(GhError::RateLimited)), _) => return vec![Self::info(CODE_LIMIT_ROW)],
            (Some(Err(GhError::Failed(e))), Some(Way::Clone(_) | Way::Copy(_))) => {
                return vec![Self::info(e)];
            }
            (Some(Err(e)), _) => {
                let mut v = vec![Self::info(&code_error_row(e, host))];
                if matches!(e, GhError::Failed(s) if s.contains("HTTP 422")) {
                    v.extend(self.fetch_rows(t, tree, None));
                }
                return v;
            }
            (None, _) if held => return vec![Self::info(CODE_LIMIT_ROW)],
            (None, Some(Way::Clone(_))) => return vec![Self::info("searching your clone…")],
            (None, Some(Way::Copy(_))) => return vec![Self::info("searching the fetched copy…")],
            (None, None) => return vec![Self::info("looking for a clone of it…")],
            (None, Some(Way::GitHub)) => {
                return vec![Self::info("searching inside the files on GitHub…")];
            }
        };
        if let Searched::GitHub { fork, size_kb, .. } = &a.from
            && a.found.not_indexed(*fork)
        {
            let why = if *fork {
                format!(
                    "GitHub doesn't index the code of forks like {}: its search can't look inside it",
                    tree.slug()
                )
            } else {
                format!(
                    "GitHub hasn't indexed {}'s code: its search can't look inside it",
                    tree.slug()
                )
            };
            let mut v = vec![Self::info(&why)];
            v.extend(self.fetch_rows(t, tree, *size_kb));
            return v;
        }
        let other = a.branch().map(String::as_str).filter(|b| *b != tree.r#ref);
        let at_tag = other.map(|b| format!("@ {b}")).unwrap_or_default();
        let mut rows: Vec<Row> = a
            .found
            .hits
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let hint = match h.first_line() {
                    Some((line, _)) => cut(&line, 160),
                    None => "(its path matched)".into(),
                };
                let tag = match h.first_line_no() {
                    Some(n) => format!("line {n}"),
                    None => at_tag.clone(),
                };
                Self::node(
                    h.path.clone(),
                    hint,
                    tag,
                    CODE_ID | ((t as u64) << 32) | i as u64,
                    None,
                )
            })
            .collect();
        let n = rows.len();
        match &a.from {
            Searched::GitHub { branch, .. } => {
                if n == 0 {
                    rows.push(Self::info(&format!(
                        "GitHub found no files with that in {}",
                        tree.slug()
                    )));
                } else if a.found.total > n as u64 {
                    rows.push(Self::info(&format!(
                        "{n} of {} files shown · type more to narrow it",
                        a.found.total
                    )));
                }
                if a.found.incomplete {
                    rows.push(Self::info(
                        "GitHub's search stopped early: there may be more files",
                    ));
                }
                match (branch, other) {
                    (Some(b), Some(_)) => rows.push(Self::info(&format!(
                        "from {b}, the default branch: GitHub searches only that one, not {}",
                        tree.r#ref
                    ))),
                    (None, _) => rows.push(Self::info(&format!(
                        "GitHub searches only the default branch, which may not be {}",
                        tree.r#ref
                    ))),
                    _ => {}
                }
            }
            Searched::Clone(c) => {
                let place = format!(
                    "your clone at {} ({})",
                    tilde(&c.dir.to_string_lossy(), &self.home),
                    c.label
                );
                rows.push(Self::info(&if n == 0 {
                    format!("no files with that in {place}")
                } else {
                    format!("in {place}")
                }));
                if a.found.incomplete {
                    rows.push(Self::info(
                        "more matched than was read · type more to narrow it",
                    ));
                }
                if let Some(note) = &c.note {
                    rows.push(Self::info(note));
                }
            }
            Searched::Copy { .. } => {
                let place = format!(
                    "the copy of {} fetched from GitHub ({})",
                    tree.slug(),
                    tree.r#ref
                );
                rows.push(Self::info(&if n == 0 {
                    format!("no files with that in {place}")
                } else {
                    format!("in {place}")
                }));
                if a.found.incomplete {
                    rows.push(Self::info(
                        "more matched than was read · type more to narrow it",
                    ));
                }
            }
        }
        rows
    }

    /// Unreleased: what the code search offers when GitHub's index can't
    /// answer for target `t`: `Fetch this repository to search it (26 MB,
    /// once)`, or the fetch under way (Enter stops it), or why it is not
    /// offered (too big; nothing to fetch with: clone it instead).
    fn fetch_rows(&self, t: usize, tree: &Tree, size_kb: Option<u64>) -> Vec<Row> {
        let clone_it = || {
            let root = self
                .place
                .roots
                .first()
                .map(|r| tilde(&r.to_string_lossy(), &self.home))
                .unwrap_or_else(|| github::DEFAULT_ROOT.into());
            Self::info(&format!(
                "clone it under {root} and /word searches your clone instead"
            ))
        };
        if self.tools.copies().is_none() || self.gh_bin.is_none() {
            return vec![clone_it()];
        }
        if let Some(f) = self.fetch.as_ref().filter(|f| f.t == t) {
            let got = f.progress.bytes.load(Ordering::Relaxed);
            let what = if f.progress.unpacking.load(Ordering::Relaxed) {
                format!("unpacking {}…", github::size_label(got))
            } else {
                match f.size_kb {
                    Some(kb) if kb > 0 => {
                        format!("{} of about {}…", github::size_label(got), mb_label(kb))
                    }
                    _ => format!("{}…", github::size_label(got)),
                }
            };
            return vec![Self::node(
                format!("Fetching {}: {what}", tree.slug()),
                "Enter stops it (nothing is kept)".into(),
                String::new(),
                FETCH_ID | t as u64,
                None,
            )];
        }
        let mut v = Vec::new();
        if let Some(kb) = size_kb.filter(|&kb| kb.saturating_mul(1024) > local::FETCH_MAX) {
            v.push(Self::info(&format!(
                "too big to fetch for a search: {} (at most {})",
                mb_label(kb),
                github::size_label(local::FETCH_MAX)
            )));
            v.push(clone_it());
            return v;
        }
        if !github::valid_sha(&tree.sha) {
            v.push(clone_it());
            return v;
        }
        let size = size_kb.map_or_else(
            || "once".to_string(),
            |kb| format!("{}, once", mb_label(kb)),
        );
        v.push(Self::node(
            format!("Fetch this repository to search it ({size})"),
            "downloads it into Pluck's cache; nothing in it is run".into(),
            String::new(),
            FETCH_ID | t as u64,
            None,
        ));
        if let Some(why) = self.fetch_failed.get(&t) {
            v.push(Self::info(&format!("the last fetch failed: {why}")));
        }
        v
    }

    fn stage_rows(&self, t: usize, stage: &Stage) -> Vec<Row> {
        match stage {
            Stage::Idle | Stage::Busy => vec![Self::info("loading…")],
            Stage::Ready { .. } => Vec::new(),
            Stage::Failed { why, default } => {
                let mut v = vec![Self::info(why)];
                if let (Some(b), Some(tg)) = (default, self.target(t)) {
                    v.push(Self::node(
                        format!("Open {} at {b}", tg.slug()),
                        "the default branch".into(),
                        String::new(),
                        DEFAULT_ID | t as u64,
                        Some(self.intern(Target::top(&tg.owner, &tg.repo))),
                    ));
                }
                v
            }
        }
    }

    // ── work ──

    fn receive(&mut self) {
        while let Ok(d) = self.rx.try_recv() {
            // 3.32.0: whatever came in, kept rows are built again.
            self.version += 1;
            match d {
                Done::Clones(c) => {
                    self.clone_dirs = c
                        .iter()
                        .map(|(s, p)| (s.to_ascii_lowercase(), p.clone()))
                        .collect();
                    self.clones = Load::Ready(c.into_iter().map(|(s, _)| s).collect());
                }
                Done::Fetched(t, r) => {
                    self.fetch = None;
                    let slug = self.target(t).map(|x| x.slug()).unwrap_or_default();
                    match r {
                        Ok(_) => {
                            self.fetch_failed.remove(&t);
                            self.status.push(format!("fetched {slug}: searching it"));
                        }
                        Err(e) if e == "cancelled" => {
                            self.status.push("fetch stopped: nothing kept".into());
                        }
                        Err(e) => {
                            self.status.push(format!("fetch failed: {e}"));
                            self.fetch_failed.insert(t, e);
                        }
                    }
                }
                Done::Loaded(t, r) => self.loaded(t, *r),
                Done::Folder(t, folder, r) => {
                    if let Some(o) = self.opened.get_mut(&t) {
                        o.asking.remove(&folder);
                        match r {
                            Ok(es) => {
                                if let Stage::Ready { tree, .. } = &mut o.stage {
                                    Arc::make_mut(tree).add_folder(&folder, es);
                                    let key = Cache::<()>::key(
                                        &self.place.host,
                                        &tree.slug(),
                                        Some(&tree.r#ref),
                                    );
                                    self.trees.put(key, tree.clone(), Instant::now());
                                }
                                self.version += 1;
                            }
                            Err(e) => {
                                o.folder_errors.insert(folder, e);
                            }
                        }
                    }
                }
                Done::Index(t, r) => self.indexed(t, r),
                Done::Found(q, r) => {
                    self.top.ended();
                    let cancelled = matches!(&r, Err(GhError::Failed(e)) if e == "cancelled");
                    if !cancelled {
                        self.found = Some((q, r));
                    }
                }
                Done::Code {
                    t,
                    words,
                    way,
                    r,
                    info,
                    hold,
                } => {
                    self.code_pause.ended();
                    if let Some((slug, i)) = info {
                        let key = Cache::<()>::key(&self.place.host, &slug, None);
                        self.repos.put(key, i, Instant::now());
                    }
                    if hold.is_some() {
                        self.code_hold = hold;
                    }
                    let cancelled =
                        matches!(r.as_ref(), Err(GhError::Failed(e)) if e == "cancelled");
                    if !cancelled {
                        // A hit's row id names its place in the answer: a
                        // new answer's rows are other files.
                        self.previews.retain(|k, _| k & CODE_ID == 0);
                        self.code = Some(Code {
                            t,
                            words,
                            way,
                            r: *r,
                        });
                    }
                }
                Done::Preview(id, r) => {
                    self.previews.insert(id, Load::Ready(r));
                }
                Done::Status(s) => self.status.push(s),
                Done::Pane(p) => {
                    if let Some(f) = &mut self.save
                        && matches!(f.stage, SaveStage::Asking)
                    {
                        let default = p
                            .as_ref()
                            .map(|(_, cwd)| tilde(cwd, &self.home))
                            .unwrap_or_else(|| "~/Downloads".into());
                        f.pane = p;
                        f.stage = SaveStage::Editing {
                            ready: Some(default),
                        };
                    }
                }
                Done::Saved(s) => {
                    if let Some(f) = &mut self.save {
                        f.stage = SaveStage::Done(s.clone());
                    }
                    self.status.push(s.line());
                }
            }
        }
    }

    fn loaded(&mut self, t: usize, r: Result<Loaded, Fail>) {
        let now = Instant::now();
        let host = self.place.host.clone();
        let Some(target) = self.target(t) else {
            return;
        };
        let o = self.opened.entry(t).or_insert_with(Opened::new);
        match r {
            Ok(l) => {
                if let Some(i) = l.info {
                    self.repos
                        .put(Cache::<()>::key(&host, &target.slug(), None), i, now);
                }
                let tree = Arc::new(l.tree);
                let slug = tree.slug();
                self.trees.put(
                    Cache::<()>::key(&host, &slug, Some(&tree.r#ref)),
                    tree.clone(),
                    now,
                );
                o.stage = Stage::Ready { tree, at: now };
                o.marks.clear();
                o.index = Index::Idle;
                self.version += 1;
                if !l.folder.is_empty() || l.file.is_some() {
                    self.jump = Some((t, l.folder, l.file));
                }
                self.remember(&slug);
            }
            Err(f) => {
                if let Some(i) = f.info {
                    self.repos
                        .put(Cache::<()>::key(&host, &target.slug(), None), *i, now);
                }
                o.stage = Stage::Failed {
                    why: f.why,
                    default: f.default,
                };
            }
        }
    }

    /// `slug` first in the recent list (kept in config).
    fn remember(&mut self, slug: &str) {
        self.recent.retain(|r| !r.eq_ignore_ascii_case(slug));
        self.recent.insert(0, slug.to_string());
        self.recent.truncate(RECENT_MAX);
        let v = self.recent.clone();
        crate::config::try_update(|c| c.repos_recent = v.clone());
    }

    /// Forget recent row `id` (Ctrl+Backspace). Some(footer line).
    pub fn forget(&mut self, id: u64) -> Option<String> {
        if id == INFO_ID || id & RECENT_ID == 0 || id & !(RECENT_ID | LOW) != 0 {
            return None;
        }
        let i = (id & LOW) as usize;
        if i >= self.recent.len() {
            return None;
        }
        let gone = self.recent.remove(i);
        let v = self.recent.clone();
        crate::config::try_update(|c| c.repos_recent = v.clone());
        Some(format!("forgot {gone}"))
    }

    /// A tree the daemon kept for `target` (no process), and where a link
    /// pointed.
    fn cached(&self, target: &Target, now: Instant) -> Option<(Arc<Tree>, String, Option<String>)> {
        let host = &self.place.host;
        let slug = target.slug();
        match &target.at {
            At::Default => {
                let i = self.repos.get(&Cache::<()>::key(host, &slug, None), now)?;
                let tree = self
                    .trees
                    .get(&Cache::<()>::key(host, &slug, Some(&i.default_branch)), now)?;
                Some((tree, String::new(), None))
            }
            At::Link { segs, blob } if !github::needs_refs(segs, *blob) => {
                let tree = self
                    .trees
                    .get(&Cache::<()>::key(host, &slug, Some(&segs[0])), now)?;
                let path = segs[1..].join("/");
                Some(if *blob {
                    let parent = path.rsplit_once('/').map_or("", |(p, _)| p).to_string();
                    (tree, parent, Some(path))
                } else {
                    (tree, path, None)
                })
            }
            _ => None,
        }
    }

    fn start_load(&mut self, t: usize, wake: &Waker) {
        let Some(target) = self.target(t) else {
            return;
        };
        let now = Instant::now();
        if let Some((tree, folder, file)) = self.cached(&target, now) {
            say!("repos: {} from the daemon's cache", target.slug());
            let slug = tree.slug();
            let o = self.opened.entry(t).or_insert_with(Opened::new);
            o.stage = Stage::Ready { tree, at: now };
            o.marks.clear();
            o.index = Index::Idle;
            self.version += 1;
            if !folder.is_empty() || file.is_some() {
                self.jump = Some((t, folder, file));
            }
            self.remember(&slug);
            return;
        }
        self.version += 1;
        let o = self.opened.entry(t).or_insert_with(Opened::new);
        let Some(gh) = self.gh_bin.clone().map(|bin| Gh {
            bin,
            host: self.place.host.clone(),
        }) else {
            o.stage = Stage::Failed {
                why: GhError::Missing.row(&self.place.host),
                default: None,
            };
            return;
        };
        o.stage = Stage::Busy;
        let default = self
            .repos
            .get(
                &Cache::<()>::key(&self.place.host, &target.slug(), None),
                now,
            )
            .map(|i| i.default_branch);
        let tx = self.tx.clone();
        let wake = wake.clone();
        std::thread::spawn(move || {
            let r = load(&gh, &target, default);
            let _ = tx.send(Done::Loaded(t, Box::new(r)));
            wake();
        });
    }

    fn ask_folder(&mut self, t: usize, folder: &str, wake: &Waker) {
        let Some(gh) = self.gh() else {
            return;
        };
        let Some(o) = self.opened.get_mut(&t) else {
            return;
        };
        let Stage::Ready { tree, .. } = &o.stage else {
            return;
        };
        if tree.is_listed(folder)
            || o.asking.contains(folder)
            || o.folder_errors.contains_key(folder)
        {
            return;
        }
        o.asking.insert(folder.to_string());
        self.version += 1;
        // 3.32.0: a folder by its tree's sha (`git/trees/<sha>`, no cap on
        // its entries); one a link made, whose sha is not known, by its
        // `contents`.
        let sha = tree
            .find(folder)
            .map(|i| tree.entries[i].sha.clone())
            .filter(|s| github::valid_sha(s));
        let (verb, p) = match &sha {
            Some(sha) => ("tree", github::folder_path(&tree.owner, &tree.repo, sha)),
            None => (
                "contents",
                github::contents_path(&tree.owner, &tree.repo, folder, &tree.r#ref),
            ),
        };
        let (tx, wake, folder) = (self.tx.clone(), wake.clone(), folder.to_string());
        std::thread::spawn(move || {
            let r = gh
                .api_json(verb, &p, None)
                .map_err(|e| e.row(&gh.host))
                .and_then(|j| match sha {
                    Some(_) => github::parse_folder_tree(&j, &folder),
                    None => github::parse_contents_dir(&j),
                });
            let _ = tx.send(Done::Folder(t, folder, r));
            wake();
        });
    }

    /// 3.32.0: the first text typed in target `t` asks for every path
    /// (`git/trees/<ref>?recursive=1`), once, on a thread.
    fn ask_index(&mut self, t: usize, wake: &Waker) {
        let Some(gh) = self.gh() else {
            return;
        };
        let Some(o) = self.opened.get_mut(&t) else {
            return;
        };
        let Stage::Ready { tree, .. } = &o.stage else {
            return;
        };
        if tree.whole() || tree.truncated || o.index != Index::Idle {
            return;
        }
        o.index = Index::Loading;
        self.version += 1;
        let p = github::tree_path(&tree.owner, &tree.repo, &tree.r#ref);
        let (tx, wake) = (self.tx.clone(), wake.clone());
        std::thread::spawn(move || {
            let r = gh
                .api_json("tree", &p, None)
                .map_err(|e| e.row(&gh.host))
                .and_then(|j| github::parse_tree(&j));
            let _ = tx.send(Done::Index(t, r));
            wake();
        });
    }

    /// Every path of target `t` came back: kept with its tree (and the
    /// daemon's copy), or why not.
    fn indexed(&mut self, t: usize, r: Result<(Vec<Entry>, bool), String>) {
        let Some(o) = self.opened.get_mut(&t) else {
            return;
        };
        let Stage::Ready { tree, .. } = &mut o.stage else {
            return;
        };
        match r {
            Ok((entries, truncated)) => {
                o.index = Index::Idle;
                let n = entries.len();
                Arc::make_mut(tree).add_paths(entries, truncated);
                say!(
                    "repos: {n} paths{}",
                    if truncated {
                        ", cut short by GitHub"
                    } else {
                        ""
                    }
                );
                let key = Cache::<()>::key(&self.place.host, &tree.slug(), Some(&tree.r#ref));
                self.trees.put(key, tree.clone(), Instant::now());
            }
            Err(e) => o.index = Index::Failed(e),
        }
    }

    fn ask_clones(&mut self, wake: &Waker) {
        if !matches!(self.clones, Load::Idle) {
            return;
        }
        self.clones = Load::Loading;
        let (roots, host) = (self.place.roots.clone(), self.place.host.clone());
        let (tx, wake) = (self.tx.clone(), wake.clone());
        std::thread::spawn(move || {
            let t = Instant::now();
            let found = github::scan_paths(&roots, &host);
            say!(
                "repos: {} clones under {} roots in {} ms",
                found.len(),
                roots.len(),
                t.elapsed().as_millis()
            );
            let _ = tx.send(Done::Clones(found));
            wake();
        });
    }

    /// The top's search: after `PAUSE` with no typing, one `gh search
    /// repos` at a time; a newer text cancels the one running and starts
    /// once it has ended.
    fn drive_search(&mut self, q: &str, wake: &Waker) {
        let q = q.trim().to_string();
        let now = Instant::now();
        let can = searchable(&q, &self.place.host);
        self.top.typed(&q, can, wake, now);
        // 3.40.0: a code search's process still alive is stopped first
        // (one gh at a time).
        if self.code_pause.busy() {
            self.code_pause.stop();
            return;
        }
        let have = self.found.as_ref().is_some_and(|(fq, _)| *fq == q);
        if !self.top.due(&q, can, have, now) {
            return;
        }
        let Some(gh) = self.gh() else {
            return;
        };
        let cancel = self.top.start(&q);
        let (tx, wake) = (self.tx.clone(), wake.clone());
        let (live, peak) = (self.live.clone(), self.peak.clone());
        std::thread::spawn(move || {
            let n = live.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(n, Ordering::SeqCst);
            let r = gh.search_repos(&q, Some(&cancel));
            live.fetch_sub(1, Ordering::SeqCst);
            let _ = tx.send(Done::Found(q, r));
            wake();
        });
    }

    /// 3.40.0: the code search in target `t` for what `query` holds after
    /// its `/` (nothing else typed: none, and one running is cancelled).
    /// As the top's (`Pause`): `PAUSE` after the last key, `SEARCH_MIN`
    /// characters or more, one process at a time, a newer text cancelling
    /// the one running; none while the top's process is alive, none
    /// during `CODE_HOLD` after GitHub's rate limit, and never again for
    /// words that have an answer the same way (Ctrl+r drops it).
    /// Unreleased: answered by the repository's clone, else a copy
    /// fetched for this tree, else GitHub (`way`).
    fn drive_code(&mut self, t: usize, query: &str, wake: &Waker) {
        let typed = code_query(query);
        let words = typed.map(github::scoped_words).unwrap_or_default();
        let key = if typed.is_some() {
            code_key(t, &words)
        } else {
            String::new()
        };
        let now = Instant::now();
        let tree = self.tree_of(t).cloned();
        // A clone is searched first: the clones are looked for once.
        if typed.is_some() && self.tools.git.is_some() {
            self.ask_clones(wake);
        }
        let way = tree.as_deref().and_then(|tr| self.way(tr));
        let typing = typed.is_some() && words.chars().count() >= SEARCH_MIN && tree.is_some();
        let can = typing
            && match &way {
                Some(Way::GitHub) => self.gh_bin.is_some(),
                Some(_) => true,
                None => false,
            };
        self.code_pause.typed(&key, typing, wake, now);
        if self.top.busy() {
            self.top.stop();
            return;
        }
        let held = way == Some(Way::GitHub) && self.code_hold.is_some_and(|h| now < h);
        let have = self
            .code
            .as_ref()
            .is_some_and(|c| c.t == t && c.words == words && Some(&c.way) == way.as_ref());
        if !self.code_pause.due(&key, can && !held, have, now) {
            return;
        }
        let (Some(tree), Some(way)) = (tree, way) else {
            return;
        };
        let cancel = self.code_pause.start(&key);
        self.version += 1;
        let (tx, wake) = (self.tx.clone(), wake.clone());
        let (live, peak) = (self.live.clone(), self.peak.clone());
        // A local search's failure, as the row says it (`cancelled` too).
        let said = |r: Result<CodeAnswer, String>| r.map_err(|e| GhError::Failed(cut(&e, 200)));
        match way.clone() {
            Way::Clone(dir) => {
                let Some(git) = self.tools.git.clone() else {
                    return;
                };
                std::thread::spawn(move || {
                    let n = live.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(n, Ordering::SeqCst);
                    let r = local::search_clone(git.as_ref(), &dir, &tree.r#ref, &words, &cancel)
                        .map(|(found, at)| CodeAnswer {
                            found,
                            from: Searched::Clone(at),
                        });
                    live.fetch_sub(1, Ordering::SeqCst);
                    let r = said(r);
                    let _ = tx.send(Done::Code {
                        t,
                        words,
                        way,
                        r: Box::new(r),
                        info: None,
                        hold: None,
                    });
                    wake();
                });
            }
            Way::Copy(dir) => {
                let Some(grep) = self.tools.grep.clone() else {
                    return;
                };
                if let Some(c) = self.tools.copies() {
                    c.touch(&dir, github::now_secs());
                }
                std::thread::spawn(move || {
                    let n = live.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(n, Ordering::SeqCst);
                    let r = local::search_copy(grep.as_ref(), &dir, &words, &cancel).map(|found| {
                        CodeAnswer {
                            found,
                            from: Searched::Copy { dir: dir.clone() },
                        }
                    });
                    live.fetch_sub(1, Ordering::SeqCst);
                    let r = said(r);
                    let _ = tx.send(Done::Code {
                        t,
                        words,
                        way,
                        r: Box::new(r),
                        info: None,
                        hold: None,
                    });
                    wake();
                });
            }
            Way::GitHub => {
                let Some(gh) = self.gh() else {
                    return;
                };
                let known = self
                    .repos
                    .get(&Cache::<()>::key(&self.place.host, &tree.slug(), None), now);
                // The branch GitHub searches: the open ref when it is the
                // default (a repository opened at its top), else the
                // default if known.
                let branch = match self.target(t).map(|x| x.at) {
                    Some(At::Default) => Some(tree.r#ref.clone()),
                    _ => known.as_ref().map(|i| i.default_branch.clone()),
                };
                std::thread::spawn(move || {
                    let n = live.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(n, Ordering::SeqCst);
                    let mut info = None;
                    // The repository's answer (its default branch, whether
                    // it is a fork, its size), asked when not kept.
                    let asked = match known {
                        Some(i) => Some(i),
                        None => gh
                            .api_json(
                                "repo",
                                &github::repo_path(&tree.owner, &tree.repo),
                                Some(&cancel),
                            )
                            .ok()
                            .and_then(|j| github::parse_repo(&j).ok())
                            .inspect(|i| info = Some((tree.slug(), i.clone()))),
                    };
                    let branch =
                        branch.or_else(|| asked.as_ref().map(|i| i.default_branch.clone()));
                    let from = Searched::GitHub {
                        branch,
                        fork: asked.as_ref().is_some_and(|i| i.fork),
                        size_kb: asked.as_ref().map(|i| i.size),
                    };
                    let r = if cancel.load(Ordering::Relaxed) {
                        Err(GhError::Failed("cancelled".into()))
                    } else {
                        gh.search_code(&tree.owner, &tree.repo, &words, Some(&cancel))
                            .map(|found| CodeAnswer { found, from })
                    };
                    live.fetch_sub(1, Ordering::SeqCst);
                    let limited = matches!(r, Err(GhError::RateLimited));
                    let hold = limited.then(|| Instant::now() + CODE_HOLD);
                    let _ = tx.send(Done::Code {
                        t,
                        words,
                        way,
                        r: Box::new(r),
                        info,
                        hold,
                    });
                    wake();
                    // Woken again once the hold is over, so a search typed
                    // meanwhile then runs (once; nothing retries the one
                    // limited).
                    if let Some(h) = hold {
                        std::thread::sleep(h.saturating_duration_since(Instant::now()) + PAUSE);
                        wake();
                    }
                });
            }
        }
    }

    /// Unreleased: Enter on `Fetch this repository to search it` of
    /// target `t`: its open ref downloaded into the cache on a thread
    /// (one fetch at a time), then searched; Enter on the fetch under way
    /// stops it. The footer line.
    pub fn fetch_op(&mut self, t: usize, wake: &Waker) -> String {
        if let Some(f) = &self.fetch {
            if f.t == t {
                f.cancel.store(true, Ordering::Relaxed);
                return "stopping the fetch…".into();
            }
            let slug = self.target(f.t).map(|x| x.slug()).unwrap_or_default();
            return format!("{slug} is being fetched: Enter on its row stops it");
        }
        let Some(gh) = self.gh() else {
            return GhError::Missing.row(&self.place.host);
        };
        let (Some(tar), Some(copies)) = (self.tools.tar.clone(), self.tools.copies()) else {
            return "can't fetch here: tar or grep is missing".into();
        };
        let Some(tree) = self.tree_of(t).cloned() else {
            return "not loaded yet".into();
        };
        let now = Instant::now();
        let size_kb = self
            .code
            .as_ref()
            .filter(|c| c.t == t)
            .and_then(|c| match &c.r {
                Ok(CodeAnswer {
                    from: Searched::GitHub { size_kb, .. },
                    ..
                }) => *size_kb,
                _ => None,
            })
            .or_else(|| {
                self.repos
                    .get(&Cache::<()>::key(&self.place.host, &tree.slug(), None), now)
                    .map(|i| i.size)
            });
        if let Some(kb) = size_kb.filter(|&kb| kb.saturating_mul(1024) > local::FETCH_MAX) {
            return format!(
                "too big to fetch: {} (at most {})",
                mb_label(kb),
                github::size_label(local::FETCH_MAX)
            );
        }
        if !github::valid_sha(&tree.sha) {
            return "can't fetch it: GitHub gave no sha for this ref".into();
        }
        let progress = Arc::new(local::Progress::default());
        let cancel = Arc::new(AtomicBool::new(false));
        self.fetch = Some(Fetching {
            t,
            progress: progress.clone(),
            cancel: cancel.clone(),
            size_kb,
        });
        self.fetch_failed.remove(&t);
        self.version += 1;
        let job = local::Fetch {
            gh,
            tar,
            copies,
            owner: tree.owner.clone(),
            repo: tree.repo.clone(),
            r#ref: tree.r#ref.clone(),
            sha: tree.sha.clone(),
            max: local::FETCH_MAX,
        };
        let (tx, wake) = (self.tx.clone(), wake.clone());
        std::thread::spawn(move || {
            let r = local::fetch(&job, &cancel, &progress);
            let _ = tx.send(Done::Fetched(t, r));
            wake();
        });
        format!("fetching {}…", tree.slug())
    }

    // ── keys the panel asks about ──

    /// Whether `row` is a file or folder that can be marked, previewed,
    /// copied or saved.
    pub fn is_entry(&self, row: &Row) -> bool {
        match row {
            Row::Node {
                source: SourceId::Repos,
                id,
                ..
            } => self.entry_of(*id).is_some_and(|(_, _, e)| e.grabbable()),
            _ => false,
        }
    }

    /// Space on `row` at `path`: marked or not. Some(footer line).
    pub fn toggle_mark(&mut self, path: &[usize], row: &Row) -> Option<String> {
        let Row::Node { id, .. } = row else {
            return None;
        };
        let (t, i, e) = self.entry_of(*id)?;
        if let Some(why) = e.why_not() {
            return Some(format!("a {why} can't be marked"));
        }
        let base = self.folder_at(path).map(|(_, f)| f).unwrap_or_default();
        let o = self.opened.get_mut(&t)?;
        let on = match o.marks.iter().position(|m| m.idx == i) {
            Some(k) => {
                o.marks.remove(k);
                false
            }
            None => {
                o.marks.push(Mark { idx: i, base });
                true
            }
        };
        self.version += 1;
        let n = o.marks.len();
        Some(format!(
            "{} · {n} marked",
            if on { "marked" } else { "unmarked" }
        ))
    }

    /// How many rows are marked in the repository at `path`.
    pub fn marked(&self, path: &[usize]) -> usize {
        path.first()
            .and_then(|t| self.opened.get(t))
            .map_or(0, |o| o.marks.len())
    }

    /// The footer's keys for `row` at `path`.
    pub fn keys(&self, path: &[usize], row: Option<&Row>) -> Vec<String> {
        let m = crate::platform::MOD_LABEL;
        if path.is_empty() {
            return match row {
                Some(Row::Node {
                    child: Some(_), id, ..
                }) => {
                    let mut v = vec!["Enter open".to_string()];
                    if *id & RECENT_ID != 0 && *id != INFO_ID {
                        v.push(format!("{m}Backspace forget"));
                    }
                    v
                }
                _ => Vec::new(),
            };
        }
        let mut v = Vec::new();
        let n = self.marked(path);
        let entry = row.and_then(|r| match r {
            Row::Node { id, .. } => self.entry_of(*id),
            _ => None,
        });
        match entry {
            Some((_, _, e)) if e.grabbable() => {
                v.push(if e.is_dir() {
                    "Enter open".to_string()
                } else {
                    "Enter preview".to_string()
                });
                v.push("Space mark".into());
                v.push(format!("{m}s save"));
                if !e.is_dir() {
                    v.push(format!("{m}c copy"));
                }
                v.push(format!("{m}p link"));
                v.push("Shift+Enter on GitHub".into());
            }
            // Unreleased: the fetch row, or the fetch under way.
            _ if row.is_some_and(
                |r| matches!(r, Row::Node { id, .. } if *id != INFO_ID && id & !LOW == FETCH_ID),
            ) =>
            {
                let fetching = self
                    .fetch
                    .as_ref()
                    .is_some_and(|f| Some(f.t) == path.first().copied());
                v.push(if fetching {
                    "Enter stop".into()
                } else {
                    "Enter fetch".into()
                });
            }
            // 3.40.0: a code search's file (not marked or saved from here).
            _ if row.is_some_and(
                |r| matches!(r, Row::Node { id, .. } if self.hit_of(*id).is_some()),
            ) =>
            {
                v.extend([
                    "Enter preview".to_string(),
                    format!("{m}c copy"),
                    format!("{m}p link"),
                    "Shift+Enter on GitHub".into(),
                ]);
            }
            _ if n > 0 => v.push(format!("{m}s save")),
            _ => {}
        }
        if n > 0 {
            v.insert(0, format!("{n} marked"));
        }
        v
    }

    /// Ctrl+p on `row` (or in the preview of `id`): the file's raw link,
    /// a folder's page. Some(footer line).
    pub fn copy_link(&self, id: u64) -> Option<String> {
        let link = match self.entry_of(id) {
            Some((t, _, e)) if e.is_dir() => {
                let tree = self.tree_of(t)?;
                github::page_link(
                    &self.place.host,
                    &tree.owner,
                    &tree.repo,
                    &tree.r#ref,
                    &e.path,
                    true,
                )
            }
            // A file of the tree, or (3.40.0) of a code search.
            _ => self.raw_link(id)?,
        };
        Some(match (self.copier)(&link) {
            Ok(()) => format!("copied {link}"),
            Err(e) => e,
        })
    }

    /// The raw link of file `id` (the code view's Ctrl+p).
    pub fn raw_link(&self, id: u64) -> Option<String> {
        let f = self.file_at(id)?;
        Some(github::raw_link(
            &self.place.host,
            &f.owner,
            &f.repo,
            &f.r#ref,
            &f.path,
        ))
    }

    /// Ctrl+c on file `id`: its text to the clipboard (at most 1 MB, text
    /// only), from the preview when it is in, else fetched. Some(footer
    /// line).
    pub fn copy_contents(&mut self, id: u64, wake: &Waker) -> Option<String> {
        if self.entry_of(id).is_some_and(|(_, _, e)| e.is_dir()) {
            return Some(format!(
                "a folder: {}s saves it",
                crate::platform::MOD_LABEL
            ));
        }
        // A file of the tree, or (3.40.0) of a code search.
        let f = self.file_at(id)?;
        if let Some(size) = f.size.filter(|&s| s > github::PREVIEW_MAX) {
            return Some(format!(
                "too big to copy · {} (at most {})",
                github::size_label(size),
                github::size_label(github::PREVIEW_MAX)
            ));
        }
        let name = f.name().to_string();
        if let Some(Load::Ready(Ok(c))) = self.previews.get(&id) {
            return Some(copy_line(&self.copier, c, &name));
        }
        let said = format!("copying {name}…");
        // Unreleased: a file a clone or a fetched copy found is read there.
        if let Some(l) = f.local.clone() {
            let (tx, wake, copier) = (self.tx.clone(), wake.clone(), self.copier.clone());
            let git = self.tools.git.clone();
            std::thread::spawn(move || {
                let line = match local::read_file(git.as_deref(), &l, &f.path) {
                    Ok(c) => copy_line(&copier, &c, &name),
                    Err(e) => e,
                };
                let _ = tx.send(Done::Status(line));
                wake();
            });
            return Some(said);
        }
        let gh = self.gh()?;
        let (tx, wake, copier) = (self.tx.clone(), wake.clone(), self.copier.clone());
        std::thread::spawn(move || {
            let p = github::contents_path(&f.owner, &f.repo, &f.path, &f.r#ref);
            let line = match gh.api(
                "contents",
                &p,
                true,
                github::PREVIEW_MAX as usize + 1,
                github::API_TIMEOUT,
                None,
            ) {
                Ok(b) => copy_line(&copier, &github::content_of(&b), &name),
                Err(e) => e.row(&gh.host),
            };
            let _ = tx.send(Done::Status(line));
            wake();
        });
        Some(said)
    }

    /// Shift+Enter on `row` (or in the preview of `id`): its page, in a
    /// pane of the browser.
    pub fn page_op(&self, id: u64, path: &[usize]) -> Option<browser::Op> {
        let host = &self.place.host;
        if let Some((t, _, e)) = self.entry_of(id) {
            let tree = self.tree_of(t)?;
            let url = github::page_link(
                host,
                &tree.owner,
                &tree.repo,
                &tree.r#ref,
                &e.path,
                e.is_dir(),
            );
            return Some(browser::Op::Page {
                url,
                to: Where::Pane,
            });
        }
        // 3.40.0: a code search's file, at its line once its preview is in
        // (unreleased: at once when the search gave its line).
        if let Some(f) = self.file_at(id) {
            let mut url = github::page_link(host, &f.owner, &f.repo, &f.r#ref, &f.path, false);
            if let Some(n) = f.line {
                url.push_str(&format!("#L{n}"));
            } else if let (Some(m), Some(Load::Ready(Ok(Content::Text(text))))) =
                (f.find.as_deref(), self.previews.get(&id))
                && let Some(n) = line_of(text, m)
            {
                url.push_str(&format!("#L{n}"));
            }
            return Some(browser::Op::Page {
                url,
                to: Where::Pane,
            });
        }
        // A repository row at the top, or the open folder.
        if let Some((t, folder)) = self.folder_at(path)
            && id == INFO_ID
        {
            let tree = self.tree_of(t)?;
            let url = github::page_link(host, &tree.owner, &tree.repo, &tree.r#ref, &folder, true);
            return Some(browser::Op::Page {
                url,
                to: Where::Pane,
            });
        }
        None
    }

    /// A link's jump, once its tree is in, when the panel shows target
    /// `t` at its top (`path == [t]`): the levels down to the folder (each
    /// level's highlighted row), and the row to highlight there.
    pub fn take_jump(&mut self, path: &[usize]) -> Option<(Vec<usize>, Vec<usize>, usize)> {
        let (t, _, _) = self.jump.as_ref()?;
        if path != [*t] {
            return None;
        }
        let (t, folder, file) = self.jump.take()?;
        let o = self.opened.get_mut(&t)?;
        let Stage::Ready { tree, .. } = &mut o.stage else {
            return None;
        };
        if !folder.is_empty() && tree.find(&folder).is_none() {
            Arc::make_mut(tree).ensure_dirs(&folder);
            self.version += 1;
        }
        let tree = self.tree_of(t)?;
        let mut levels = vec![t];
        let mut picks = Vec::new();
        let mut at = String::new();
        for seg in folder.split('/').filter(|s| !s.is_empty()) {
            let parent = at.clone();
            if !at.is_empty() {
                at.push('/');
            }
            at.push_str(seg);
            let i = tree.find(&at)?;
            picks.push(
                tree.children(&parent)
                    .iter()
                    .position(|&k| k == i)
                    .unwrap_or(0),
            );
            levels.push(i);
        }
        let row = file
            .and_then(|f| tree.find(&f))
            .and_then(|i| tree.children(&folder).iter().position(|&k| k == i))
            .unwrap_or(0);
        Some((levels, picks, row))
    }

    // ── the save form ──

    /// Ctrl+s at `path` on `row`: what is marked, or the row. Err: why
    /// there is nothing to save.
    pub fn begin_save(
        &mut self,
        path: &[usize],
        row: Option<&Row>,
        wake: &Waker,
    ) -> Result<String, String> {
        let Some(&t) = path.first() else {
            return Err("open a repository first".into());
        };
        if self.save_running() {
            return Err("a save is under way (Esc in its form stops it)".into());
        }
        let tree = self.tree_of(t).ok_or("not loaded yet")?.clone();
        let mut marks = self
            .opened
            .get(&t)
            .map(|o| o.marks.clone())
            .unwrap_or_default();
        if marks.is_empty() {
            let base = self.folder_at(path).map(|(_, f)| f).unwrap_or_default();
            match row {
                Some(Row::Node { id, .. }) => match self.entry_of(*id) {
                    Some((_, i, e)) if e.grabbable() => marks.push(Mark { idx: i, base }),
                    Some((_, _, e)) => {
                        return Err(format!("a {} can't be saved", e.why_not().unwrap_or("row")));
                    }
                    None => return Err("mark files or folders (Space), or pick one".into()),
                },
                _ => return Err("mark files or folders (Space), or pick one".into()),
            }
        }
        let plan = plan(&tree, &marks);
        if plan.files.is_empty() && plan.unlisted.is_empty() {
            return Err("nothing there to save".into());
        }
        let mut form = SaveForm {
            plan,
            pane: None,
            stage: SaveStage::Asking,
            armed: false,
            dest: None,
        };
        match self.ply.clone() {
            Some(ply) => {
                let (tx, wake) = (self.tx.clone(), wake.clone());
                std::thread::spawn(move || {
                    let pane = crate::ply::list(ply.as_ref(), "repos")
                        .ok()
                        .and_then(|s| focused_pane(&s));
                    let _ = tx.send(Done::Pane(pane));
                    wake();
                });
            }
            None => {
                form.stage = SaveStage::Editing {
                    ready: Some("~/Downloads".into()),
                };
            }
        }
        self.save = Some(form);
        Ok("finding your terminal's folder…".into())
    }

    /// The destination to start the field at, once (the panel then edits
    /// it in its field).
    pub fn take_form(&mut self) -> Option<String> {
        self.receive();
        match &mut self.save.as_mut()?.stage {
            SaveStage::Editing { ready } => ready.take(),
            _ => None,
        }
    }

    /// Whether its files are being written now.
    pub fn save_running(&self) -> bool {
        matches!(
            self.save.as_ref().map(|f| &f.stage),
            Some(SaveStage::Running { .. })
        )
    }

    /// Whether it is done (Enter opens the folder).
    pub fn save_done(&self) -> bool {
        matches!(
            self.save.as_ref().map(|f| &f.stage),
            Some(SaveStage::Done(_))
        )
    }

    /// Left (`back`) or Right in the field: the next of the pane's
    /// folder, `~/Downloads/<repo>` and the last destination.
    pub fn cycle(&self, current: &str, back: bool) -> Option<String> {
        let c = self.choices();
        if c.is_empty() {
            return None;
        }
        let n = c.len();
        let next = match c.iter().position(|x| x == current.trim()) {
            Some(i) if back => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None if back => n - 1,
            None => 0,
        };
        Some(c[next].clone())
    }

    /// The field's choices, each once.
    pub fn choices(&self) -> Vec<String> {
        let Some(f) = &self.save else {
            return Vec::new();
        };
        let mut v: Vec<String> = Vec::new();
        if let Some((_, cwd)) = &f.pane {
            v.push(tilde(cwd, &self.home));
        }
        v.push(format!("~/Downloads/{}", f.plan.repo));
        if !self.last_dest.is_empty() {
            v.push(self.last_dest.clone());
        }
        github::each_once(&v)
    }

    /// Enter (`overwrite`: Ctrl+Enter) with `dest` in the field: a big
    /// save asks first; then the files are written on a thread. Ok: the
    /// footer line.
    pub fn save(&mut self, dest: &str, overwrite: bool, wake: &Waker) -> Result<String, String> {
        let gh = self
            .gh()
            .ok_or_else(|| GhError::Missing.row(&self.place.host))?;
        let home = self.home.clone();
        let f = self.save.as_mut().ok_or("nothing to save")?;
        if matches!(f.stage, SaveStage::Running { .. } | SaveStage::Asking) {
            return Err("saving…".into());
        }
        let dest = dest.trim();
        if dest.is_empty() {
            return Err("type where to save".into());
        }
        let root = expand(dest, &home);
        if !root.is_absolute() {
            return Err("type a folder from / or ~".into());
        }
        if f.plan.big() && !f.armed && !matches!(f.stage, SaveStage::Done(_)) {
            f.armed = true;
            return Ok(format!(
                "{} files · {}: Enter again saves them",
                f.plan.files.len(),
                github::size_label(f.plan.bytes())
            ));
        }
        let progress = Arc::new(Progress::default());
        let cancel = Arc::new(AtomicBool::new(false));
        f.stage = SaveStage::Running {
            progress: progress.clone(),
            cancel: cancel.clone(),
        };
        f.dest = Some(root.clone());
        let plan = f.plan.clone();
        let shown = tilde(&root.to_string_lossy(), &home);
        self.last_dest = shown.clone();
        let keep = shown.clone();
        crate::config::try_update(|c| c.repos_last_dest = keep.clone());
        let (tx, wake) = (self.tx.clone(), wake.clone());
        std::thread::spawn(move || {
            let s = run_save(&gh, &plan, &root, &shown, overwrite, &cancel, &progress);
            let _ = tx.send(Done::Saved(s));
            wake();
        });
        Ok(format!("saving to {}…", self.last_dest))
    }

    /// Esc in the form: a running save stops (true: the form stays);
    /// otherwise the form goes (false).
    pub fn cancel_save(&mut self) -> bool {
        if let Some(SaveForm {
            stage: SaveStage::Running { cancel, .. },
            ..
        }) = &self.save
        {
            cancel.store(true, Ordering::Relaxed);
            self.status.push("stopping…".into());
            return true;
        }
        self.save = None;
        false
    }

    /// Enter once it is done: the folder in a new tab of the pane's Ply
    /// session (Finder without one). Some(footer line); the form goes.
    pub fn open_saved(&mut self) -> Option<String> {
        let f = self.save.take()?;
        let dest = f.dest?;
        match (f.pane, self.ply.clone()) {
            (Some((session, _)), Some(ply)) => {
                let shell = std::env::var("SHELL")
                    .ok()
                    .filter(|s| s.starts_with('/'))
                    .unwrap_or_else(|| "/bin/zsh".into());
                let job = crate::ply::Job {
                    place: crate::ply::Place::Tab(session.clone()),
                    cwd: dest,
                    title: f.plan.repo.clone(),
                    keep: false,
                    argv: vec![shell],
                    path: std::env::var("PATH").ok(),
                };
                std::thread::spawn(move || {
                    if let Err(e) = crate::ply::start_noted(ply.as_ref(), "repos", &job) {
                        say!("repos: {e}");
                    }
                });
                Some(format!("opening it in {session}"))
            }
            _ => {
                let start = self.start.clone();
                let p = dest.to_string_lossy().into_owned();
                std::thread::spawn(move || {
                    if let Err(e) = start.start(Path::new(crate::command::OPENER), &[p]) {
                        say!("repos: open: {e}");
                    }
                });
                Some("opening it in Finder".into())
            }
        }
    }

    /// The rows the form shows under the field (`dest`: what it holds).
    pub fn save_rows(&self, dest: &str) -> Vec<Row> {
        let Some(f) = &self.save else {
            return Vec::new();
        };
        let mut v = vec![Self::node(
            format!(
                "Save {} to {}",
                f.plan.summary(),
                if dest.trim().is_empty() {
                    "…"
                } else {
                    dest.trim()
                }
            ),
            String::new(),
            format!("{} @ {}", f.plan.repo, f.plan.r#ref),
            SAVE_ID,
            None,
        )];
        match &f.stage {
            SaveStage::Asking => v.push(Self::info("finding your terminal's folder…")),
            SaveStage::Editing { .. } => {
                for (i, c) in self.choices().iter().enumerate() {
                    let what = if Some(c.as_str())
                        == f.pane
                            .as_ref()
                            .map(|(_, p)| tilde(p, &self.home))
                            .as_deref()
                    {
                        "your terminal's folder"
                    } else if c.starts_with("~/Downloads/") {
                        "Downloads"
                    } else {
                        "last used"
                    };
                    let on = c == dest.trim();
                    v.push(Self::node(
                        c.clone(),
                        what.into(),
                        if on { "chosen".into() } else { String::new() },
                        SAVE_ID | (i as u64 + 1),
                        None,
                    ));
                }
                if f.armed {
                    v.push(Self::info(&format!(
                        "{} files · {}: Enter again saves them",
                        f.plan.files.len(),
                        github::size_label(f.plan.bytes())
                    )));
                }
            }
            SaveStage::Running { progress, .. } => v.push(Self::info(&format!(
                "saving {} of {} · {}",
                progress.done.load(Ordering::Relaxed),
                progress.total.load(Ordering::Relaxed),
                github::size_label(progress.bytes.load(Ordering::Relaxed))
            ))),
            SaveStage::Done(s) => {
                v.push(Self::info(&s.line()));
                for (p, why) in s.refused.iter().chain(&s.failed).take(5) {
                    v.push(Self::info(&format!("{p}: {why}")));
                }
                for p in s.exists.iter().take(5) {
                    v.push(Self::info(&format!("{p}: there already")));
                }
            }
        }
        v
    }

    /// The form's footer.
    pub fn save_keys(&self) -> String {
        let m = crate::platform::MOD_LABEL;
        match self.save.as_ref().map(|f| &f.stage) {
            Some(SaveStage::Running { .. }) => "Esc stop".into(),
            Some(SaveStage::Done(s)) => {
                let mut v = vec!["Enter open the folder".to_string()];
                if !s.exists.is_empty() {
                    v.push(format!("{m}Enter overwrite"));
                }
                v.push("Esc close".into());
                v.join("   ")
            }
            _ => {
                format!("Enter save   Left Right choices   {m}Enter save, overwriting   Esc cancel")
            }
        }
    }
}

/// The whole-repo search's rows for `q` in target `t` (3.32.0: on the
/// frame or a worker): the paths it matches, names first, `HITS_MAX` at
/// most, and `note` last (what the search did not cover). With `stop`
/// set it ends early (its rows are then not used).
fn search_rows(
    t: usize,
    tree: &Tree,
    marks: &[Mark],
    q: &str,
    note: Option<&'static str>,
    stop: Option<&AtomicBool>,
) -> Vec<Row> {
    let typed = Typed::new(q);
    let (hits, n) = tree.search_until(&typed, HITS_MAX, stop);
    let mut rows: Vec<Row> = hits
        .iter()
        .map(|&i| ReposSource::entry_row(t, tree, i, marks, true))
        .collect();
    if rows.is_empty() {
        rows.push(ReposSource::info("No paths match."));
    }
    if n > hits.len() {
        rows.push(ReposSource::info(&format!(
            "{} of {n} shown · type more to narrow it",
            hits.len()
        )));
    }
    if let Some(note) = note {
        rows.push(ReposSource::info(note));
    }
    rows
}

/// What the search of a tree did not cover, said last (3.32.0): GitHub
/// cut the path list short, or it could not be had.
fn index_note(tree: &Tree, index: &Index) -> Option<&'static str> {
    if tree.truncated {
        Some("searched only the folders opened so far: the repo is too big to list at once")
    } else if matches!(index, Index::Failed(_)) && !tree.whole() {
        Some("searched only the folders opened so far: every path could not be listed")
    } else {
        None
    }
}

impl Default for ReposSource {
    fn default() -> Self {
        ReposSource::new()
    }
}

/// Whether typed text searches GitHub: words, `SEARCH_MIN` characters or
/// more, not `owner/repo` or a link.
fn searchable(q: &str, host: &str) -> bool {
    let q = q.trim();
    q.chars().count() >= SEARCH_MIN
        && github::parse_slug(q).is_none()
        && github::parse_link(q, host).is_none()
}

/// 3.40.0: a code search's failure as its row: GitHub refusing the
/// search (HTTP 422: a repository it has not indexed, words it will not
/// take) said so; anything else as every `gh` failure is (no `gh`, no
/// login, not found).
fn code_error_row(e: &GhError, host: &str) -> String {
    match e {
        GhError::Failed(s) if s.contains("HTTP 422") => {
            "GitHub won't search this repository's code (not indexed yet, or the words were refused)"
                .into()
        }
        e => e.row(host),
    }
}

/// 3.40.0: a code search hit in the preview pane: the file's name, its
/// folder, then each fragment GitHub sent, the matched text in the accent
/// and a dim `⋯` between fragments (no line numbers: GitHub gives none;
/// unreleased: a clone's or a fetched copy's lines each with its number,
/// dim, before it).
impl Hits for ReposSource {
    fn is_hit(&self, id: u64) -> bool {
        self.hit_of(id).is_some()
    }

    fn hit_preview(&self, id: u64) -> Option<Preview> {
        let (_, hit, _) = self.hit_of(id)?;
        let f = self.file_at(id)?;
        let mut lines: Vec<Vec<Span>> = Vec::new();
        let width = hit
            .fragments
            .iter()
            .filter_map(|f| f.line)
            .max()
            .map_or(0, |n| n.to_string().len());
        let mut last: Option<u32> = None;
        for (k, frag) in hit.fragments.iter().enumerate() {
            // GitHub's fragments are apart; a local search's lines are
            // when their numbers are not next to each other.
            let apart = match (last, frag.line) {
                (Some(l), Some(n)) => n != l + 1,
                _ => true,
            };
            if k > 0 && apart {
                lines.push(vec![Span::dim("⋯")]);
            }
            last = frag.line;
            let mut at = 0;
            for raw in frag.text.split('\n') {
                let start = at;
                at += raw.len() + 1;
                let line = raw.trim_end_matches('\r');
                let mut spans = Vec::new();
                if let Some(n) = frag.line {
                    spans.push(Span::dim(format!("{n:>width$}  ")));
                }
                let mut from = 0;
                for &(a, b) in &frag.marks {
                    let (a, b) = (a.max(start), b.min(start + line.len()));
                    if a >= b || a < start + from {
                        continue;
                    }
                    let (a, b) = (a - start, b - start);
                    if !line.is_char_boundary(a) || !line.is_char_boundary(b) {
                        continue;
                    }
                    spans.push(Span::plain(&line[from..a]));
                    spans.push(Span::toned(&line[a..b], Tone::Key));
                    from = b;
                }
                spans.push(Span::plain(&line[from..]));
                spans.retain(|s| !s.text.is_empty());
                lines.push(spans);
            }
        }
        if lines.is_empty() {
            lines.push(vec![Span::dim("its path matched: Enter shows the file")]);
        }
        let total = lines.len();
        let (dir, _) = f.path.rsplit_once('/').unwrap_or(("", ""));
        Some(Preview {
            symbol: f.name().to_string(),
            kind: dir.to_string(),
            at: String::new(),
            place: format!("{}/{}", f.slug(), f.path),
            first: 1,
            lines,
            total,
            lit: None,
            bare: true,
        })
    }
}

/// GitHub's size of a repository (KB) as whole MB: `26 MB` (at least 1).
fn mb_label(kb: u64) -> String {
    format!("{} MB", kb.div_ceil(1024).max(1))
}

/// `s` cut to `n` characters with `…`.
fn cut(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut t: String = s.chars().take(n.saturating_sub(1)).collect();
    t.push('…');
    t
}

/// A search hit's tag: `★ 28k · 2d`, `· private`.
fn found_tag(f: &Found, now: i64) -> String {
    let mut v = vec![github::stars(f.stars)];
    let a = github::age(&f.updated, now);
    if !a.is_empty() {
        v.push(a);
    }
    if f.private {
        v.push("private".into());
    }
    v.join(" · ")
}

/// Copy content `c` of `name` (text only): the footer line.
fn copy_line(copier: &Copier, c: &Content, name: &str) -> String {
    match c {
        Content::Text(t) => match copier(t) {
            Ok(()) => format!("copied {name} ({})", github::size_label(t.len() as u64)),
            Err(e) => e,
        },
        other => format!(
            "not copied: {}",
            other.note().unwrap_or_else(|| "not text".into())
        ),
    }
}

impl Source for ReposSource {
    fn id(&self) -> SourceId {
        SourceId::Repos
    }

    fn name(&self) -> &str {
        NAME
    }

    fn sections(&self) -> &[&str] {
        &[]
    }

    /// Root search: none here (Browser's link row opens Repos).
    fn rows(&self, _section: usize, _query: &str) -> Vec<Row> {
        Vec::new()
    }

    fn activate(&self, row: &Row) -> Action {
        match row {
            Row::Node {
                source: SourceId::Repos,
                child: Some(c),
                ..
            } => Action::Descend(*c),
            Row::Node {
                source: SourceId::Repos,
                id,
                ..
            } => match self.entry_of(*id) {
                Some((_, _, e)) if e.grabbable() && !e.is_dir() => Action::Detail(*id),
                // 3.40.0: a code search's file previews as a tree's does.
                None if self.hit_of(*id).is_some() => Action::Detail(*id),
                // Unreleased: fetch the repository (or stop its fetch).
                None if *id != INFO_ID && id & !LOW == FETCH_ID => {
                    Action::Repos(Op::Fetch((id & LOW) as usize))
                }
                _ => Action::Nothing,
            },
            _ => Action::Nothing,
        }
    }

    fn is_tree(&self) -> bool {
        true
    }

    fn rows_at(&self, path: &[usize], _section: usize, query: &str) -> Vec<Row> {
        if path.is_empty() {
            self.top_rows(query)
        } else {
            self.repo_rows(path, query)
        }
    }

    fn crumbs(&self, path: &[usize]) -> Vec<String> {
        let mut v = vec![NAME.to_string()];
        if let Some((&t, _)) = path.split_first() {
            match (self.tree_of(t), self.folder_at(path)) {
                (Some(tree), Some((_, folder))) => {
                    v.push(format!("{} @ {} /{folder}", tree.slug(), tree.r#ref))
                }
                _ => v.push(self.target(t).map(|x| x.label()).unwrap_or_default()),
            }
        }
        v
    }

    fn detail(&self, id: u64) -> Option<Detail> {
        let f = self.file_at(id)?;
        let body = match self.previews.get(&id) {
            None | Some(Load::Idle) | Some(Load::Loading) => Body::Loading,
            Some(Load::Ready(Err(e))) => Body::Failed(e.clone()),
            Some(Load::Ready(Ok(Content::Text(t)))) if t.is_empty() => Body::Text {
                text: "empty file".into(),
                truncated: false,
            },
            Some(Load::Ready(Ok(Content::Text(t)))) => Body::Text {
                text: t.clone(),
                truncated: false,
            },
            Some(Load::Ready(Ok(c))) => Body::Text {
                text: c.note().unwrap_or_default(),
                truncated: false,
            },
        };
        Some(Detail {
            title: f.name().to_string(),
            body,
        })
    }

    /// Entered: trees older than `REPO_FRESH` and failed loads are asked
    /// again when shown.
    fn on_open(&mut self) {
        self.receive();
        let now = Instant::now();
        self.used = now;
        for o in self.opened.values_mut() {
            let stale = match &o.stage {
                Stage::Ready { at, .. } => now.saturating_duration_since(*at) >= github::REPO_FRESH,
                Stage::Failed { .. } => true,
                _ => false,
            };
            if stale {
                o.stage = Stage::Idle;
                o.marks.clear();
                o.index = Index::Idle;
            }
        }
        self.version += 1;
    }

    fn visit(&mut self, path: &[usize], query: &str, wake: &Waker) {
        self.receive();
        self.used = Instant::now();
        // Unreleased: a fetch's rows are built again as it moves (each
        // 256 KB, and once it unpacks).
        if let Some(f) = &self.fetch {
            let seen = (f.progress.bytes.load(Ordering::Relaxed) >> 18)
                + u64::from(f.progress.unpacking.load(Ordering::Relaxed)) * (1 << 40);
            if seen != self.fetch_seen {
                self.fetch_seen = seen;
                self.version += 1;
            }
        }
        let Some(&t) = path.first() else {
            self.from_list = None;
            self.ask_clones(wake);
            // Unreleased: `/words` on the list searches inside the
            // highlighted repository (`list_search_due`), never its names.
            let words = code_query(query).map(github::scoped_words);
            let can = words
                .as_ref()
                .is_some_and(|w| w.chars().count() >= SEARCH_MIN);
            let key = words.unwrap_or_default();
            if key != self.list.typed {
                self.list_went = false;
            }
            self.list.typed(&key, can, wake, Instant::now());
            if code_query(query).is_some() {
                self.top.stop();
                return;
            }
            self.drive_search(query, wake);
            return;
        };
        self.top.stop();
        // Unreleased: Esc goes back to the list only from the search the
        // list started.
        if code_query(query).is_none() {
            self.from_list = None;
        }
        let idle = self
            .opened
            .get(&t)
            .is_none_or(|o| matches!(o.stage, Stage::Idle));
        if idle {
            self.start_load(t, wake);
            return;
        }
        if let Some((_, folder)) = self.folder_at(path)
            && self.tree_of(t).is_some_and(|tr| !tr.is_listed(&folder))
        {
            self.ask_folder(t, &folder, wake);
        }
        // 3.40.0: `/words` searches inside the files on GitHub (and asks
        // for no path list); anything else stops a code search running.
        self.drive_code(t, query, wake);
        // 3.32.0: typing asks for every path.
        if !query.trim().is_empty() && code_query(query).is_none() {
            self.ask_index(t, wake);
        }
    }

    /// 3.32.0: a repository's rows are kept until something changes
    /// (`version`); the top's are built on each call.
    fn rows_gen(&self, path: &[usize], _section: usize) -> Option<u64> {
        (!path.is_empty()).then_some(self.version)
    }

    /// 3.32.0: the paths the search goes over.
    fn search_size(&self, path: &[usize], _section: usize) -> usize {
        path.first()
            .and_then(|&t| self.tree_of(t))
            .map_or(0, |tr| tr.entries.len())
    }

    /// 3.32.0: the search of a big repository, on a worker.
    fn filter_job(&self, path: &[usize], _section: usize, query: &str) -> Option<super::FilterJob> {
        let q = query.trim().to_string();
        let &t = path.first()?;
        let o = self.opened.get(&t)?;
        let Stage::Ready { tree, .. } = &o.stage else {
            return None;
        };
        if q.is_empty() {
            return None;
        }
        // 3.40.0: a code search's rows are few and built already.
        if let Some(words) = code_query(&q) {
            let rows = self.code_rows(t, tree, words);
            return Some(Box::new(move |_: &AtomicBool| rows));
        }
        let (tree, marks) = (tree.clone(), o.marks.clone());
        let note = index_note(&tree, &o.index);
        Some(Box::new(move |stop: &AtomicBool| {
            search_rows(t, &tree, &marks, &q, note, Some(stop))
        }))
    }

    /// 3.32.0: while every path is on its way, what was typed searches
    /// the folders opened so far.
    fn busy_note(&self, path: &[usize], query: &str) -> Option<String> {
        let o = self.opened.get(path.first()?)?;
        (!query.trim().is_empty() && code_query(query).is_none() && o.index == Index::Loading)
            .then(|| "indexing paths…".to_string())
    }

    /// 3.40.0: inside a repository, `/word` searches inside its files;
    /// unreleased: on the list, inside the highlighted repository.
    fn search_tip(&self, path: &[usize]) -> Option<&'static str> {
        Some(if path.is_empty() { LIST_TIP } else { REPO_TIP })
    }

    fn reload(&mut self, path: &[usize]) {
        match path.first() {
            None => {
                self.clones = Load::Idle;
                self.found = None;
                self.top.typed.clear();
            }
            Some(&t) => {
                let host = self.place.host.clone();
                // 3.40.0: a code search is asked again (once); unreleased:
                // the clones are looked for again, a failed fetch forgotten.
                if self.code.as_ref().is_some_and(|c| c.t == t) {
                    self.code = None;
                }
                if !matches!(self.clones, Load::Loading) {
                    self.clones = Load::Idle;
                }
                self.fetch_failed.remove(&t);
                if let Some(target) = self.target(t) {
                    self.repos
                        .drop_key(&Cache::<()>::key(&host, &target.slug(), None));
                }
                if let Some(tree) = self.tree_of(t).cloned() {
                    self.trees
                        .drop_key(&Cache::<()>::key(&host, &tree.slug(), Some(&tree.r#ref)));
                    // Back where it was once the tree is in again.
                    let folder = self.folder_at(path).map(|(_, f)| f).unwrap_or_default();
                    if !folder.is_empty() {
                        self.jump = Some((t, folder, None));
                    }
                }
                if let Some(o) = self.opened.get_mut(&t) {
                    o.stage = Stage::Idle;
                    o.folder_errors.clear();
                    o.index = Index::Idle;
                }
                self.version += 1;
            }
        }
    }

    /// A tree's file at the tree's ref; 3.40.0: a code search hit at the
    /// branch searched (its size not known: the call's cap stops a big
    /// one).
    fn open_detail(&mut self, id: u64, wake: &Waker) {
        let Some(f) = self.file_at(id) else {
            return;
        };
        if matches!(
            self.previews.get(&id),
            Some(Load::Ready(Ok(_))) | Some(Load::Loading)
        ) {
            return;
        }
        if let Some(size) = f.size.filter(|&s| s > github::PREVIEW_MAX) {
            self.previews
                .insert(id, Load::Ready(Ok(Content::TooBig(size))));
            return;
        }
        // Unreleased: a file a clone or a fetched copy found is read there
        // (the lines the search gave are the preview's).
        if let Some(l) = f.local.clone() {
            self.previews.insert(id, Load::Loading);
            let (tx, wake) = (self.tx.clone(), wake.clone());
            let git = self.tools.git.clone();
            std::thread::spawn(move || {
                let r = local::read_file(git.as_deref(), &l, &f.path);
                let _ = tx.send(Done::Preview(id, r));
                wake();
            });
            return;
        }
        let Some(gh) = self.gh() else {
            return;
        };
        let p = github::contents_path(&f.owner, &f.repo, &f.path, &f.r#ref);
        self.previews.insert(id, Load::Loading);
        let (tx, wake) = (self.tx.clone(), wake.clone());
        std::thread::spawn(move || {
            let r = gh
                .api(
                    "contents",
                    &p,
                    true,
                    github::PREVIEW_MAX as usize + 1,
                    github::API_TIMEOUT,
                    None,
                )
                .map(|b| github::content_of(&b))
                .map_err(|e| e.row(&gh.host));
            let _ = tx.send(Done::Preview(id, r));
            wake();
        });
    }

    fn close_detail(&mut self, id: u64) {
        // A failed preview is asked again next time.
        if matches!(self.previews.get(&id), Some(Load::Ready(Err(_)))) {
            self.previews.remove(&id);
        }
        // Kept: at most a few previews (each at most 1 MB).
        if self.previews.len() > 16 {
            self.previews.retain(|k, _| *k == id);
        }
    }

    fn on_hide(&mut self) {
        self.top.stop();
        self.code_pause.stop();
    }

    fn sweep(&mut self, now: Instant, held: &InUse) {
        self.sweep_at(now, held);
    }

    fn copy_detail(&mut self, id: u64, wake: &Waker) -> Option<String> {
        self.copy_contents(id, wake)
    }

    /// 3.40.0: a code search hit's opens at the first line holding what
    /// matched.
    fn code_view(&self, id: u64) -> Option<CodeView> {
        let f = self.file_at(id)?;
        let Some(Load::Ready(Ok(Content::Text(text)))) = self.previews.get(&id) else {
            return None;
        };
        if text.is_empty() {
            return None;
        }
        // Unreleased: the line a clone or a fetched copy gave, exactly.
        let lines = text.lines().count().max(1) as u32;
        let hit = f
            .line
            .filter(|&n| n <= lines)
            .or_else(|| f.find.as_deref().and_then(|m| line_of(text, m)))
            .unwrap_or(1);
        Some(CodeView {
            file: f.path.clone(),
            label: format!("{}/{}", f.slug(), f.path),
            first: 1,
            lines: text.lines().count().max(1),
            hit,
            link: self.raw_link(id),
        })
    }

    fn row_spans(
        &self,
        id: u64,
        _text: &str,
        _hint: &str,
        room: usize,
    ) -> Option<(Vec<Span>, Vec<Span>)> {
        let (_, hit, _) = self.hit_of(id)?;
        let (dir, name) = match hit.path.rsplit_once('/') {
            Some((d, n)) => (format!("{d}/"), n.to_string()),
            None => (String::new(), hit.path.clone()),
        };
        let mut text = Vec::new();
        if !dir.is_empty() {
            text.push(Span::dim(dir));
        }
        text.push(Span::plain(name));
        let hint = match hit.first_line() {
            Some((line, mark)) => marked_spans(&line, mark, room),
            None => vec![Span::dim("(its path matched)")],
        };
        Some((text, hint))
    }

    fn detail_keys(&self, id: u64) -> Vec<String> {
        if self.file_at(id).is_none() {
            return Vec::new();
        }
        vec![
            format!("{}p raw link", crate::platform::MOD_LABEL),
            "Shift+Enter on GitHub".into(),
        ]
    }

    fn take_status(&mut self) -> Option<String> {
        self.receive();
        (!self.status.is_empty()).then(|| self.status.remove(0))
    }

    fn take_preselect(&mut self, _path: &[usize]) -> Option<usize> {
        None
    }
}

#[cfg(test)]
#[path = "repos_tests.rs"]
pub(crate) mod tests;
