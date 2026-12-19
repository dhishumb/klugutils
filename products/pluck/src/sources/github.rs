//! Pull requests (3.28.0, plan `docs/plans/pluck-browser-jump-prs.md`):
//! "the prs should be pr maybe? it has shortcuts for author and all open
//! prs which are the most useful ones. we dont do prs where there is
//! indivudual assignment. there are open prs and the view that is show in
//! ermine is super good. i feel like those options need to be in pluck"
//! (the user).
//!
//! Four lists, each `gh search prs --state=open --json number,title,
//! repository,url,author,updatedAt,isDraft --limit 100` and its own
//! qualifiers (`List`): Mine (`--author=@me`), Waiting on my review
//! (`--review-requested=@me`), My repos (`--repo owner/name` for each
//! local clone) and Orgs (`--owner <org>` for each org in Settings ›
//! Browser). Assigned to me is not offered: the user never uses it.
//!
//! The host and the clone roots are Ermine's extras' (`~/.ermine/
//! extras.toml`, `[github] host` and `[repos] roots`, read only, once per
//! run), unless Settings › Browser names them (`browser_github_host`,
//! `browser_repo_roots`); neither: `github.com` and `~/source`. `gh` is
//! found as the extras find it: `$PATH`, then `/opt/homebrew/bin`,
//! `/usr/local/bin`, `~/.local/bin`. Every call is `gh` with each value
//! its own argument and `GH_HOST` set to the host, never a shell; Pluck
//! never runs `gh auth`. No `gh`, or no login: the list is one dim row
//! saying what to run.
//!
//! A clone (as Ermine's `:term` finds one) is a directory up to four
//! levels below a root whose `.git/config` names `owner/repo` on the host
//! as `origin` (`git@host:o/r.git`, `https://host/o/r(.git)`,
//! `ssh://git@host[:port]/o/r.git`, ignoring case); hidden directories,
//! `node_modules`, `target`, `vendor`, `build`, `dist` and `Library` are
//! skipped, and a clone is not looked into. GitHub's search caps a
//! query's length (`MAX_QUERY`, measured live), so My repos sends its
//! `--repo` qualifiers in batches under it, one after another, and the
//! merged list is deduped by URL.
//!
//! The lists are cached by the daemon for `FRESH` (the Browser's
//! `Prs`); the log has the verb, the list, the exit code and the time,
//! never a URL, a repository or a token.
//!
//! 3.29.0 (plan `docs/plans/pluck-repo-grab.md`, Repos: `repos.rs`): "i do
//! like the idea of not cloning the repo and just seeing what i need
//! quickly like it does without going through the steps of opening a
//! broswer typing url then fiding repo and then looking for file" (the
//! user). The calls Repos makes, each `gh api <path>` (or `gh search
//! repos`) through the same `gh`, host and `GH_HOST` as the lists:
//! `repos/o/r` (the default branch), `repos/o/r/git/trees/<ref>?
//! recursive=1` (every path), `repos/o/r/contents/<path>?ref=<ref>` (a
//! folder of a tree too big for one answer, or with GitHub's raw media
//! type a file's bytes), `repos/o/r/pulls/N` (a pull request's head),
//! `repos/o/r/git/matching-refs/{heads,tags}/<x>` (a link's ref that
//! holds a `/`) and `gh search repos --json … --limit 20 -- <words>`
//! (`--` first, so a typed `-x` is a word, never a flag). The owner, the
//! repository, the ref and the path are checked (`valid_name`,
//! `valid_ref`, `valid_path`) and percent-encoded into the API path, one
//! argument. A 404 is `NotFound` ("not found, or no access on <host>").
//! The log has `api <what>` (repo, tree, contents, pull, refs), the exit
//! code and the time: never a path, a ref or a repository.
//!
//! 3.40.0 (Repos' code search): "the search is mostly going to be on a
//! single repo and a word search is fine" (the user). `gh api -X GET
//! search/code -f q='<words> repo:<o>/<r>' -f per_page=30 -H 'Accept:
//! application/vnd.github.text-match+json'` (`search_code_args`; a typed
//! `repo:`, `org:` or `user:` is dropped so it stays in the repository),
//! one page of 30 files at most, each with its matching fragments
//! (`parse_code`). GitHub limits code search to about 10 a minute; its
//! `rate limit` (or HTTP 429) is `RateLimited`. Logged as `search code`,
//! the exit code and the time, never the words.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use crate::command::{self, Failure};

/// The host without a setting or extras.toml.
pub const DEFAULT_HOST: &str = "github.com";
/// The clone root without a setting or extras.toml.
pub const DEFAULT_ROOT: &str = "~/source";
/// What every list asks `gh` for.
pub const FIELDS: &str = "number,title,repository,url,author,updatedAt,isDraft";
/// At most this many pull requests per call (GitHub's page).
pub const LIMIT: &str = "100";
/// A search: the network, and GitHub's search is slow at times.
pub const SEARCH_TIMEOUT: Duration = Duration::from_secs(20);
/// A list is shown from the cache, and refreshed after this long.
pub const FRESH: Duration = Duration::from_secs(5 * 60);
/// The main menu refreshes Mine and Review when the cache is this old.
pub const ROOT_STALE: Duration = Duration::from_secs(15 * 60);
/// The longest `q` a batch of My repos sends (`query_len`), and the most
/// repositories in one. Measured live on 2026-11-13 (gh 2.92.0,
/// github.com, distinct public repositories): 214 repositories (5760
/// characters) answered; 216 (5816) and more failed with HTTP 502 every
/// time, and from 241 (6534) GitHub refused the URL (HTTP 414). Whether
/// the 502 follows the length or the count is not known, so both are
/// kept at about half.
pub const MAX_QUERY: usize = 3000;
pub const MAX_REPOS: usize = 100;
/// How deep below a root a clone may sit (`~/source/rust/pluck` is 2).
const MAX_DEPTH: usize = 4;
/// Directories visited per scan at most, so a root like `~` stays bounded.
const MAX_DIRS: usize = 20_000;
/// Directories a scan never enters (besides hidden ones).
const SKIP: [&str; 6] = [
    "node_modules",
    "target",
    "vendor",
    "build",
    "dist",
    "Library",
];
/// The qualifiers every search has (`gh search prs --state=open` sends
/// `state:open type:pr`), counted in `query_len`.
const BASE_QUERY: &str = "state:open type:pr";

// ───────────────────────── the lists ─────────────────────────

/// One of Pull requests' four lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum List {
    Mine,
    Review,
    Repos,
    Orgs,
}

impl List {
    pub const ALL: [List; 4] = [List::Mine, List::Review, List::Repos, List::Orgs];

    pub fn index(self) -> usize {
        match self {
            List::Mine => 0,
            List::Review => 1,
            List::Repos => 2,
            List::Orgs => 3,
        }
    }

    pub fn at(i: usize) -> Option<List> {
        List::ALL.get(i).copied()
    }

    /// The row's text.
    pub fn label(self) -> &'static str {
        match self {
            List::Mine => "Mine",
            List::Review => "Waiting on my review",
            List::Repos => "My repos",
            List::Orgs => "Orgs",
        }
    }

    /// The row's hint: what is listed.
    pub fn about(self) -> &'static str {
        match self {
            List::Mine => "open pull requests you opened",
            List::Review => "open pull requests asking for your review",
            List::Repos => "every open pull request in your local clones",
            List::Orgs => "every open pull request in your orgs",
        }
    }

    /// The word the log uses.
    pub fn log_name(self) -> &'static str {
        match self {
            List::Mine => "mine",
            List::Review => "review",
            List::Repos => "my repos",
            List::Orgs => "orgs",
        }
    }
}

/// `gh search prs` with `qualifiers`, each value its own argument.
pub fn search_args(qualifiers: &[String]) -> Vec<String> {
    let mut a: Vec<String> = [
        "search",
        "prs",
        "--state=open",
        "--json",
        FIELDS,
        "--limit",
        LIMIT,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.extend(qualifiers.iter().cloned());
    a
}

/// `gh search prs` with `qualifiers` and typed `words` (3.32.0: a full
/// list's `Search GitHub` row): the words after `--`, each its own
/// argument, so a typed `-x` is a word, never a flag.
pub fn search_text_args(qualifiers: &[String], words: &str) -> Vec<String> {
    let mut a = search_args(qualifiers);
    a.push("--".into());
    a.extend(words.split_whitespace().map(str::to_string));
    a
}

/// The fixed qualifiers of Mine and Review.
pub fn fixed_qualifiers(list: List) -> Vec<String> {
    match list {
        List::Mine => vec!["--author=@me".into()],
        List::Review => vec!["--review-requested=@me".into()],
        List::Repos | List::Orgs => Vec::new(),
    }
}

/// The length of the `q` gh sends for these repositories (`repo:o/r`
/// each, a space between, then `BASE_QUERY`): what `MAX_QUERY` caps.
pub fn query_len(repos: &[String]) -> usize {
    BASE_QUERY.len()
        + repos
            .iter()
            .map(|r| " repo:".len() + r.len())
            .sum::<usize>()
}

/// `repos` in batches whose `query_len` is at most `cap` and that hold
/// `MAX_REPOS` at most, in order, each repository in exactly one (one too
/// long for any batch goes alone).
pub fn batches(repos: &[String], cap: usize) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    for r in repos {
        let mut next = cur.clone();
        next.push(r.clone());
        if !cur.is_empty() && (query_len(&next) > cap || next.len() > MAX_REPOS) {
            out.push(std::mem::take(&mut cur));
            cur.push(r.clone());
        } else {
            cur = next;
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `--repo o/r` for each of `batch`.
pub fn repo_qualifiers(batch: &[String]) -> Vec<String> {
    batch
        .iter()
        .flat_map(|r| ["--repo".to_string(), r.clone()])
        .collect()
}

/// `--owner <org>` for each of `orgs`.
pub fn org_qualifiers(orgs: &[String]) -> Vec<String> {
    orgs.iter()
        .flat_map(|o| ["--owner".to_string(), o.clone()])
        .collect()
}

// ───────────────────────── gh's JSON ─────────────────────────

/// A pull request of `gh search prs --json …`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pr {
    /// `owner/repo`.
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    /// The author's login.
    pub author: String,
    /// RFC 3339 in UTC, as GitHub sends it.
    pub updated: String,
    pub draft: bool,
}

impl Pr {
    /// `owner/repo#812`: the row's label.
    pub fn label(&self) -> String {
        format!("{}#{}", self.repo, self.number)
    }
}

#[derive(Deserialize)]
struct GhPr {
    number: u64,
    #[serde(default)]
    title: String,
    url: String,
    #[serde(rename = "updatedAt", default)]
    updated_at: String,
    #[serde(rename = "isDraft", default)]
    is_draft: bool,
    repository: GhRepo,
    #[serde(default)]
    author: Option<GhAuthor>,
}

#[derive(Deserialize)]
struct GhRepo {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
}

#[derive(Deserialize)]
struct GhAuthor {
    #[serde(default)]
    login: String,
}

/// `gh search prs --json …`'s answer, newest first.
pub fn parse_prs(json: &str) -> Result<Vec<Pr>, String> {
    let rows: Vec<GhPr> =
        serde_json::from_str(json).map_err(|e| format!("couldn't read gh's answer ({e})"))?;
    let mut prs: Vec<Pr> = rows
        .into_iter()
        .map(|r| Pr {
            repo: r.repository.name_with_owner,
            number: r.number,
            title: r.title,
            url: r.url,
            author: r.author.map(|a| a.login).unwrap_or_default(),
            updated: r.updated_at,
            draft: r.is_draft,
        })
        .collect();
    newest_first(&mut prs);
    Ok(prs)
}

/// RFC 3339 in UTC (`…Z`) sorts as text.
pub fn newest_first(prs: &mut [Pr]) {
    prs.sort_by(|a, b| b.updated.cmp(&a.updated));
}

/// `lists` merged: each URL once (the first seen), newest first.
pub fn merge<'a>(lists: impl IntoIterator<Item = &'a [Pr]>) -> Vec<Pr> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<Pr> = lists
        .into_iter()
        .flatten()
        .filter(|p| seen.insert(p.url.clone()))
        .cloned()
        .collect();
    newest_first(&mut out);
    out
}

/// Seconds since the epoch of an RFC 3339 time (`2026-11-13T16:04:48Z`,
/// or with an offset). None if it is not one.
pub fn epoch_secs(t: &str) -> Option<i64> {
    let b = t.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    let num = |s: &str| s.parse::<i64>().ok();
    let (y, mo, d) = (num(&t[0..4])?, num(&t[5..7])?, num(&t[8..10])?);
    let (h, mi, s) = (num(&t[11..13])?, num(&t[14..16])?, num(&t[17..19])?);
    // The offset: after any fraction of a second.
    let rest = t[19..].trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match rest {
        "" | "Z" | "z" => 0,
        o if o.len() == 6 && matches!(&o[0..1], "+" | "-") => {
            let sign = if o.starts_with('-') { -1 } else { 1 };
            sign * (num(&o[1..3])? * 3600 + num(&o[4..6])? * 60)
        }
        _ => return None,
    };
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + s - offset)
}

/// Now, in seconds since the epoch.
pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// How long ago `updated` was at `now`: `now`, `12m`, `3h`, `5d`.
pub fn age(updated: &str, now: i64) -> String {
    let Some(t) = epoch_secs(updated) else {
        return String::new();
    };
    let s = (now - t).max(0);
    match s {
        0..60 => "now".into(),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

/// A row's right side: `author · 3h · draft`.
pub fn tag(p: &Pr, now: i64) -> String {
    let mut v: Vec<String> = Vec::new();
    if !p.author.is_empty() {
        v.push(p.author.clone());
    }
    let a = age(&p.updated, now);
    if !a.is_empty() {
        v.push(a);
    }
    if p.draft {
        v.push("draft".into());
    }
    v.join(" · ")
}

/// `updated N min ago` for a list answered at `at`.
pub fn updated_ago(at: Instant, now: Instant) -> String {
    let m = now.saturating_duration_since(at).as_secs() / 60;
    match m {
        0 => "updated just now".into(),
        1..60 => format!("updated {m} min ago"),
        _ => format!("updated {} h ago", m / 60),
    }
}

// ───────────────────────── finding gh ─────────────────────────

/// Where `gh` is looked for, in order: `$PATH`, `/opt/homebrew/bin`,
/// `/usr/local/bin`, `~/.local/bin` (Ermine's extras look there too, so a
/// Dock-started daemon finds Homebrew's).
pub fn gh_dirs(path_var: Option<&std::ffi::OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = path_var
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    v.push(PathBuf::from("/opt/homebrew/bin"));
    v.push(PathBuf::from("/usr/local/bin"));
    if let Some(h) = home {
        v.push(h.join(".local/bin"));
    }
    v
}

/// The first `gh` among `gh_dirs` that `is_exe` accepts.
pub fn find_gh(
    path_var: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
    is_exe: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    gh_dirs(path_var, home)
        .into_iter()
        .map(|d| d.join("gh"))
        .find(|p| is_exe(p))
}

/// `gh`, looked up once per run.
pub fn detect_gh() -> Option<PathBuf> {
    static FOUND: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
            let found = find_gh(
                std::env::var_os("PATH").as_deref(),
                home.as_deref(),
                command::is_executable,
            );
            match &found {
                Some(p) => say!("github: found {}", p.display()),
                None => say!(
                    "github: no gh in PATH, /opt/homebrew/bin, /usr/local/bin or ~/.local/bin; \
                     Pull requests says to install it"
                ),
            }
            found
        })
        .clone()
}

// ───────────────────────── host and roots ─────────────────────────

/// What Ermine's `~/.ermine/extras.toml` says (only what Pluck reads).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Extras {
    /// `[github] host`.
    pub host: Option<String>,
    /// `[repos] roots`.
    pub roots: Option<Vec<String>>,
}

/// `extras.toml`'s `[github] host` and `[repos] roots`. Only these two
/// keys are read (a string, an array of strings, on one line or several);
/// anything else, or a value of another shape, is passed over, so a file
/// Pluck cannot read gives the defaults, as Ermine's extras do.
pub fn parse_extras(text: &str) -> Extras {
    let mut out = Extras::default();
    let mut section = String::new();
    let mut lines = text.lines();
    while let Some(raw) = lines.next() {
        let line = strip_comment(raw).trim().to_string();
        if line.starts_with('[') {
            section = line
                .trim_matches(|c| c == '[' || c == ']')
                .trim()
                .to_string();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, mut v) = (k.trim(), v.trim().to_string());
        match (section.as_str(), k) {
            ("github", "host") => out.host = toml_string(&v).filter(|h| !h.trim().is_empty()),
            ("repos", "roots") => {
                // An array may go on over several lines.
                while v.starts_with('[') && !v.contains(']') {
                    match lines.next() {
                        Some(more) => v.push_str(strip_comment(more).trim()),
                        None => break,
                    }
                }
                out.roots = toml_strings(&v);
            }
            _ => {}
        }
    }
    out
}

/// `line` without a `#` comment (a `#` inside quotes stays).
fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '#' if !quoted => return &line[..i],
            _ => {}
        }
    }
    line
}

/// A basic or literal TOML string (`"a"`, `'a'`), escapes left as they
/// are but `\"` and `\\`.
fn toml_string(v: &str) -> Option<String> {
    let v = v.trim();
    if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        return Some(v[1..v.len() - 1].to_string());
    }
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        return Some(
            v[1..v.len() - 1]
                .replace("\\\"", "\"")
                .replace("\\\\", "\\"),
        );
    }
    None
}

/// An array of strings (`["~/source", '/srv/src']`); None if it is not.
fn toml_strings(v: &str) -> Option<Vec<String>> {
    let inner = v.trim().strip_prefix('[')?.strip_suffix(']')?;
    let mut out = Vec::new();
    for part in inner.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        out.push(toml_string(p)?);
    }
    Some(out)
}

/// Ermine's `extras.toml` (`extras_path`), read only. None when it is not
/// there or not readable.
pub fn read_extras(path: &Path) -> Option<Extras> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(parse_extras(&text))
}

/// Where Ermine's extras keep their settings: `extras.toml` in Ermine's
/// folder (`browser::ermine_dir`: `$ERMINE_DIR`, else
/// `~/.klugutils/data/ermine`).
pub fn extras_path(ermine_dir: &Path) -> PathBuf {
    ermine_dir.join("extras.toml")
}

/// `~` and `~/rest` against `home`; anything else as it is.
pub fn expand_tilde(p: &str, home: &Path) -> PathBuf {
    let p = p.trim();
    if p == "~" {
        home.to_path_buf()
    } else if let Some(rest) = p.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(p)
    }
}

/// A GitHub host as Pluck keeps it: lower case, no scheme, no `/`; "" is
/// unset. Err: why it is refused, for Settings.
pub fn clean_host(h: &str) -> Result<String, String> {
    let low = h.trim().trim_end_matches('/').to_ascii_lowercase();
    let h = low
        .strip_prefix("https://")
        .or(low.strip_prefix("http://"))
        .unwrap_or(&low);
    if h.is_empty() {
        return Ok(String::new());
    }
    if h.contains(['/', ' ', '?', '#', '@']) || !h.contains('.') {
        return Err("type the host only (github.com, github.work.example)".into());
    }
    Ok(h.to_ascii_lowercase())
}

/// Orgs as typed in Settings: words, or comma-separated; each once.
pub fn split_list(s: &str) -> Vec<String> {
    each_once(
        &s.split([',', '\n'])
            .flat_map(str::split_whitespace)
            .map(str::to_string)
            .collect::<Vec<_>>(),
    )
}

/// Roots as typed in Settings: comma-separated (a path may hold a space);
/// each once.
pub fn split_roots(s: &str) -> Vec<String> {
    each_once(&s.split([',', '\n']).map(str::to_string).collect::<Vec<_>>())
}

/// `v` trimmed, the empty ones dropped, each once, in order.
pub fn each_once(v: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in v.iter().map(|w| w.trim()) {
        if !w.is_empty() && !out.iter().any(|o| o == w) {
            out.push(w.to_string());
        }
    }
    out
}

/// The host and the clone roots Pull requests uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub host: String,
    pub roots: Vec<PathBuf>,
}

/// Settings' host and roots, else extras.toml's, else `github.com` and
/// `~/source`.
pub fn resolve(host: &str, roots: &[String], extras: Option<&Extras>, home: &Path) -> Place {
    let host = clean_host(host)
        .ok()
        .filter(|h| !h.is_empty())
        .or_else(|| {
            extras
                .and_then(|e| e.host.as_deref())
                .and_then(|h| clean_host(h).ok())
                .filter(|h| !h.is_empty())
        })
        .unwrap_or_else(|| DEFAULT_HOST.to_string());
    let roots: Vec<String> = if !roots.is_empty() {
        roots.to_vec()
    } else {
        extras
            .and_then(|e| e.roots.clone())
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| vec![DEFAULT_ROOT.to_string()])
    };
    Place {
        host,
        roots: roots.iter().map(|r| expand_tilde(r, home)).collect(),
    }
}

// ───────────────────────── local clones ─────────────────────────

/// The `url` of `[remote "origin"]` in a git config file.
pub fn origin_url(config: &str) -> Option<String> {
    let mut in_origin = false;
    for line in config.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            let section: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            in_origin = section == "[remote\"origin\"]";
            continue;
        }
        if in_origin
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == "url"
        {
            return Some(v.trim().trim_matches('"').to_string());
        }
    }
    None
}

/// A git remote as `(host, owner, repo)`, the host lower case:
/// `git@host:o/r.git`, `https://host/o/r(.git)`,
/// `ssh://git@host[:port]/o/r.git`.
pub fn parse_remote(remote: &str) -> Option<(String, String, String)> {
    let remote = remote.trim();
    let (host, path) = if let Some((_, rest)) = remote.split_once("://") {
        let rest = rest.split(['?', '#']).next().unwrap_or("");
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host = authority.rsplit('@').next().unwrap_or(authority);
        let host = host.split(':').next().unwrap_or(host);
        (host.to_ascii_lowercase(), path)
    } else {
        // scp-like: [user@]host:owner/repo
        let (left, path) = remote.split_once(':')?;
        let host = left.rsplit('@').next().unwrap_or(left);
        if host.is_empty() || host.contains('/') {
            return None;
        }
        (host.to_ascii_lowercase(), path)
    };
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segs.len() != 2 {
        return None;
    }
    let repo = segs[1].strip_suffix(".git").unwrap_or(segs[1]);
    (!host.is_empty() && !repo.is_empty()).then(|| (host, segs[0].to_string(), repo.to_string()))
}

/// Every clone of a repository on `host` under `roots`: `owner/repo` as
/// its origin spells it, each once (ignoring case), sorted.
pub fn scan(roots: &[PathBuf], host: &str) -> Vec<String> {
    scan_paths(roots, host)
        .into_iter()
        .map(|(s, _)| s)
        .collect()
}

/// `scan`, with each clone's folder (the first one found for a
/// repository).
pub fn scan_paths(roots: &[PathBuf], host: &str) -> Vec<(String, PathBuf)> {
    let host = host.to_ascii_lowercase();
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut visited = 0;
    for root in roots {
        let mut stack = vec![(root.clone(), 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            visited += 1;
            if visited > MAX_DIRS {
                break;
            }
            let git = dir.join(".git");
            if git.is_dir() {
                if let Some((h, o, r)) = std::fs::read_to_string(git.join("config"))
                    .ok()
                    .as_deref()
                    .and_then(origin_url)
                    .and_then(|u| parse_remote(&u))
                    && h == host
                    && seen.insert(format!("{o}/{r}").to_ascii_lowercase())
                {
                    found.push((format!("{o}/{r}"), dir.clone()));
                }
                continue;
            }
            if depth >= MAX_DEPTH {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut subdirs: Vec<PathBuf> = entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .filter(|e| {
                    let name = e.file_name();
                    let name = name.to_string_lossy();
                    !name.starts_with('.') && !SKIP.contains(&name.as_ref())
                })
                .map(|e| e.path())
                .collect();
            subdirs.sort();
            subdirs.reverse();
            stack.extend(subdirs.into_iter().map(|d| (d, depth + 1)));
        }
    }
    found.sort_by_key(|(r, _)| r.to_ascii_lowercase());
    found
}

// ───────────────────────── running gh ─────────────────────────

/// Why a list has no answer: each says what to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GhError {
    /// No `gh`.
    Missing,
    /// `gh` has no login for the host.
    LoggedOut,
    /// GitHub's search said to slow down.
    RateLimited,
    /// HTTP 404 (3.29.0): no such repository, ref or path, or no access.
    NotFound,
    /// Anything else: gh's line (no URL in it).
    Failed(String),
}

impl GhError {
    /// The dim row (`host`: the one asked).
    pub fn row(&self, host: &str) -> String {
        match self {
            GhError::Missing => format!(
                "gh isn't installed · brew install gh, then gh auth login --hostname {host}"
            ),
            GhError::LoggedOut => {
                format!("gh isn't logged in to {host} · run gh auth login --hostname {host}")
            }
            GhError::RateLimited => {
                "GitHub's search limit · try again in a few minutes (Ctrl+r)".into()
            }
            GhError::NotFound => format!("not found, or no access on {host}"),
            GhError::Failed(e) => format!("gh: {e}"),
        }
    }
}

/// What a failed call means: no login (gh's exit 4, its `gh auth login`
/// advice, HTTP 401), GitHub's rate limit, or gh's first line (any URL
/// in it cut out).
pub fn classify(code: Option<i32>, f: &Failure) -> GhError {
    match f {
        Failure::Spawn(e) => GhError::Failed(format!("couldn't start gh ({e})")),
        Failure::TimedOut => {
            GhError::Failed(format!("no answer in {} s", SEARCH_TIMEOUT.as_secs()))
        }
        Failure::Cancelled => GhError::Failed("cancelled".into()),
        Failure::Exit(err) => {
            let low = err.to_ascii_lowercase();
            if code == Some(4) || low.contains("gh auth login") || low.contains("http 401") {
                GhError::LoggedOut
            } else if low.contains("rate limit") || low.contains("http 429") {
                GhError::RateLimited
            } else if low.contains("http 404") {
                GhError::NotFound
            } else {
                GhError::Failed(without_urls(f.first_line()))
            }
        }
    }
}

/// `line` with any `(https://…)` or bare URL taken out.
fn without_urls(line: &str) -> String {
    let words: Vec<&str> = line
        .split_whitespace()
        .filter(|w| !w.trim_start_matches('(').starts_with("http"))
        .collect();
    let s = words.join(" ");
    if s.is_empty() { "failed".into() } else { s }
}

/// `gh` for one host: every call has `GH_HOST` set to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gh {
    pub bin: PathBuf,
    pub host: String,
}

impl Gh {
    /// One `gh search prs` with `qualifiers`, logged as its verb, `what`
    /// (the list), the exit code and the time.
    pub fn search(&self, what: &str, qualifiers: &[String]) -> Result<Vec<Pr>, GhError> {
        self.search_with(what, &search_args(qualifiers))
    }

    /// `gh search prs` with these arguments (`search_args`,
    /// `search_text_args`); the log never has the typed words.
    fn search_with(&self, what: &str, args: &[String]) -> Result<Vec<Pr>, GhError> {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let env = [
            ("GH_HOST".to_string(), self.host.clone()),
            ("GH_PROMPT_DISABLED".to_string(), "1".to_string()),
        ];
        let t = Instant::now();
        let (code, out) = command::run_env(&self.bin, &a, &env, SEARCH_TIMEOUT);
        say!(
            "github: search prs ({what}) exit {} in {} ms",
            code.map_or("-".to_string(), |c| c.to_string()),
            t.elapsed().as_millis()
        );
        match out {
            Ok(o) => parse_prs(&o.text).map_err(GhError::Failed),
            Err(f) => Err(classify(code, &f)),
        }
    }
}

/// What a list's refresh needs, taken to its thread.
#[derive(Clone, Debug)]
pub struct Ask {
    pub gh: Option<Gh>,
    pub roots: Vec<PathBuf>,
    pub orgs: Vec<String>,
}

/// `list`'s search on GitHub with typed `words` (3.32.0, on a worker): a
/// list holds 100 at most, so a full one offers this to reach the rest.
/// The list's qualifiers as `fetch` sends them (My repos: each batch of
/// `clones`, merged), and the words.
pub fn search_list(
    ask: &Ask,
    list: List,
    words: &str,
    clones: &[String],
) -> Result<Vec<Pr>, GhError> {
    let Some(gh) = &ask.gh else {
        return Err(GhError::Missing);
    };
    let what = format!("{} search", list.log_name());
    let one = |q: &[String]| gh.search_with(&what, &search_text_args(q, words));
    match list {
        List::Mine | List::Review => one(&fixed_qualifiers(list)),
        List::Orgs => one(&org_qualifiers(&ask.orgs)),
        List::Repos => {
            let mut got: Vec<Vec<Pr>> = Vec::new();
            for b in batches(clones, MAX_QUERY) {
                got.push(one(&repo_qualifiers(&b))?);
            }
            Ok(merge(got.iter().map(Vec::as_slice)))
        }
    }
}

/// List `list` now (on a worker thread). My repos takes `clones`, the
/// scan of the roots (done here first when None).
pub fn fetch(ask: &Ask, list: List, clones: &mut Option<Vec<String>>) -> Result<Vec<Pr>, GhError> {
    let Some(gh) = &ask.gh else {
        return Err(GhError::Missing);
    };
    match list {
        List::Mine | List::Review => gh.search(list.log_name(), &fixed_qualifiers(list)),
        List::Orgs => {
            if ask.orgs.is_empty() {
                return Ok(Vec::new());
            }
            gh.search(list.log_name(), &org_qualifiers(&ask.orgs))
        }
        List::Repos => {
            let repos = clones
                .get_or_insert_with(|| {
                    let t = Instant::now();
                    let found = scan(&ask.roots, &gh.host);
                    say!(
                        "github: {} clones under {} roots in {} ms",
                        found.len(),
                        ask.roots.len(),
                        t.elapsed().as_millis()
                    );
                    found
                })
                .clone();
            let parts = batches(&repos, MAX_QUERY);
            say!(
                "github: my repos in {} batches, longest query {} characters",
                parts.len(),
                parts.iter().map(|b| query_len(b)).max().unwrap_or(0)
            );
            let mut got: Vec<Vec<Pr>> = Vec::new();
            for b in &parts {
                got.push(gh.search(list.log_name(), &repo_qualifiers(b))?);
            }
            Ok(merge(got.iter().map(Vec::as_slice)))
        }
    }
}

// ───────────────────────── Repos (3.29.0) ─────────────────────────

/// A `gh api` call that answers JSON (a repository, a tree, a folder).
pub const API_TIMEOUT: Duration = Duration::from_secs(20);
/// A file's bytes for a save (up to `SAVE_CAP`).
pub const FILE_TIMEOUT: Duration = Duration::from_secs(120);
/// What `gh search repos` asks for.
pub const REPO_FIELDS: &str = "fullName,description,stargazersCount,updatedAt,isPrivate";
/// Repositories a search lists.
pub const REPO_LIMIT: &str = "20";
/// GitHub's raw media type: a file's bytes, not its JSON.
pub const RAW: &str = "Accept: application/vnd.github.raw";
/// The most a preview or a copy reads (1 MB).
pub const PREVIEW_MAX: u64 = 1024 * 1024;
/// The most one saved file may be (GitHub's raw contents limit, 100 MB).
pub const SAVE_CAP: usize = 100 * 1024 * 1024;
/// A repository and a tree are kept this long by the daemon (`Cache`).
pub const REPO_FRESH: Duration = Duration::from_secs(10 * 60);

/// An owner or a repository's name as GitHub allows it: letters, digits,
/// `-`, `_` and `.` (an owner no `.`), at most 100, not `.` or `..`.
pub fn valid_name(s: &str, owner: bool) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || (b == b'.' && !owner))
}

/// A branch or tag name git would take: no control character, space or
/// any of `~^:?*[\`, no `..`, `//` or `@{`, not starting with `-` or `/`,
/// not ending with `/`, `.` or `.lock`; at most 255 bytes.
pub fn valid_ref(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with(['-', '/'])
        && !s.ends_with(['/', '.'])
        && !s.ends_with(".lock")
        && !s.contains("..")
        && !s.contains("//")
        && !s.contains("@{")
        && !s
            .chars()
            .any(|c| c.is_control() || c == ' ' || "~^:?*[\\".contains(c))
}

/// A path inside a repository: `""` (its top) or segments joined by `/`,
/// none empty, `.` or `..`, no NUL or control character; at most 4096.
pub fn valid_path(p: &str) -> bool {
    p.is_empty()
        || (p.len() <= 4096
            && p.split('/').all(|s| {
                !s.is_empty() && s != "." && s != ".." && !s.chars().any(char::is_control)
            }))
}

/// `s` percent-encoded but for RFC 3986's unreserved characters, so it is
/// one segment of an API path or a query value (a `/` too: `%2F`).
pub fn encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A path's segments each encoded, the `/` between them kept.
pub fn encode_path(p: &str) -> String {
    p.split('/')
        .map(encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

/// `%XX` decoded (a link's path); None when the result is not UTF-8.
pub fn decode_segment(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A GitHub link Repos opens (`parse_link`): the repository, and what
/// follows `tree/` or `blob/` (the ref and the path, not yet told apart:
/// a ref may hold a `/`, `pick_ref`), or a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub owner: String,
    pub repo: String,
    /// The segments after `tree/` or `blob/`, decoded.
    pub rest: Vec<String>,
    /// `blob/`: the last segment is a file.
    pub blob: bool,
    /// `pull/N`.
    pub pr: Option<u64>,
}

impl Link {
    /// `owner/repo`.
    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// What a row says: `owner/repo/path…` (the ref dropped when the
    /// path is known to follow it), `owner/repo#N` for a pull request.
    pub fn label(&self) -> String {
        if let Some(n) = self.pr {
            return format!("{}#{n}", self.slug());
        }
        match self.rest.len() {
            0 => self.slug(),
            1 if !self.blob => format!("{} @ {}", self.slug(), self.rest[0]),
            _ => format!("{}/{}", self.slug(), self.rest[1..].join("/")),
        }
    }
}

/// A link to a repository on `host` (any case, `www.` allowed, the scheme
/// optional, `.git`, a query and a fragment dropped): `host/o/r`,
/// `host/o/r/tree/<ref>/<path>`, `host/o/r/blob/<ref>/<path>`,
/// `host/o/r/pull/N`; any other page of the repository is its top. None:
/// not one word, another host, or names GitHub would not take.
pub fn parse_link(text: &str, host: &str) -> Option<Link> {
    let t = text.trim();
    if t.is_empty() || t.contains(char::is_whitespace) {
        return None;
    }
    let low = t.to_ascii_lowercase();
    let cut = if low.starts_with("https://") {
        8
    } else if low.starts_with("http://") {
        7
    } else {
        0
    };
    let rest = &t[cut..];
    let (authority, path) = rest.split_once('/')?;
    let authority = authority.to_ascii_lowercase();
    let authority = authority.strip_prefix("www.").unwrap_or(&authority);
    if authority != host.to_ascii_lowercase() {
        return None;
    }
    let path = path.split(['?', '#']).next().unwrap_or("");
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segs.len() < 2 {
        return None;
    }
    let owner = segs[0].to_string();
    let repo = segs[1].strip_suffix(".git").unwrap_or(segs[1]).to_string();
    if !valid_name(&owner, true) || !valid_name(&repo, false) {
        return None;
    }
    let mut link = Link {
        owner,
        repo,
        rest: Vec::new(),
        blob: false,
        pr: None,
    };
    match segs.get(2).copied() {
        Some(kind @ ("tree" | "blob")) if segs.len() >= 4 => {
            let rest: Option<Vec<String>> = segs[3..].iter().map(|s| decode_segment(s)).collect();
            let rest = rest?;
            if !valid_path(&rest.join("/")) {
                return None;
            }
            link.blob = kind == "blob";
            link.rest = rest;
        }
        Some("pull") => link.pr = segs.get(3).and_then(|n| n.parse().ok()),
        _ => {}
    }
    Some(link)
}

/// `owner/repo` typed as it is (an owner has no `.`, so `docs.rs/serde`
/// is an address, not a repository).
pub fn parse_slug(text: &str) -> Option<(String, String)> {
    let (o, r) = text.trim().split_once('/')?;
    let r = r.strip_suffix(".git").unwrap_or(r);
    (valid_name(o, true) && valid_name(r, false)).then(|| (o.to_string(), r.to_string()))
}

/// A link's ref and path (`segs`: what follows `tree/` or `blob/`; `blob`:
/// the last is a file, never part of the ref) given `names`, the
/// branches and tags that begin with its first segment: the longest name
/// the segments start with, else the first segment. The rule a ref
/// holding a `/` is read by (`feature/x/src` with a branch `feature/x`).
pub fn pick_ref(segs: &[String], blob: bool, names: &[String]) -> (String, String) {
    let most = if blob {
        segs.len().saturating_sub(1)
    } else {
        segs.len()
    };
    let best = (1..=most)
        .rev()
        .find(|&n| names.iter().any(|x| *x == segs[..n].join("/")));
    let n = best.unwrap_or(1).min(segs.len());
    (segs[..n].join("/"), segs[n..].join("/"))
}

/// Whether a link needs `pick_ref`'s branch and tag lookup: a `/` may be
/// in the ref only when more than its one segment (and the file) follow.
pub fn needs_refs(segs: &[String], blob: bool) -> bool {
    segs.len() > if blob { 2 } else { 1 }
}

/// `repos/o/r`.
pub fn repo_path(owner: &str, repo: &str) -> String {
    format!("repos/{}/{}", encode_segment(owner), encode_segment(repo))
}

/// `repos/o/r/git/trees/<ref>?recursive=1` (a `/` in the ref encoded:
/// GitHub takes `dm%2Fci-docs`, checked live).
pub fn tree_path(owner: &str, repo: &str, r#ref: &str) -> String {
    format!(
        "{}/git/trees/{}?recursive=1",
        repo_path(owner, repo),
        encode_segment(r#ref)
    )
}

/// `repos/o/r/git/trees/<tree>` without `recursive` (3.32.0): one
/// folder's entries, the top at a ref or a folder by its tree's sha.
pub fn folder_path(owner: &str, repo: &str, tree: &str) -> String {
    format!(
        "{}/git/trees/{}",
        repo_path(owner, repo),
        encode_segment(tree)
    )
}

/// A git object's sha as GitHub writes it: 40 (or 64) hex digits.
pub fn valid_sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `repos/o/r/contents/<path>?ref=<ref>`: a folder's entries, or (raw) a
/// file's bytes.
pub fn contents_path(owner: &str, repo: &str, path: &str, r#ref: &str) -> String {
    let p = if path.is_empty() {
        String::new()
    } else {
        format!("/{}", encode_path(path))
    };
    format!(
        "{}/contents{p}?ref={}",
        repo_path(owner, repo),
        encode_segment(r#ref)
    )
}

/// `repos/o/r/pulls/N`.
pub fn pull_path(owner: &str, repo: &str, n: u64) -> String {
    format!("{}/pulls/{n}", repo_path(owner, repo))
}

/// `repos/o/r/git/matching-refs/<heads|tags>/<prefix>`.
pub fn refs_path(owner: &str, repo: &str, kind: &str, prefix: &str) -> String {
    format!(
        "{}/git/matching-refs/{kind}/{}",
        repo_path(owner, repo),
        encode_segment(prefix)
    )
}

/// `gh search repos` for `words`, after `--`.
pub fn search_repos_args(words: &str) -> Vec<String> {
    let mut a: Vec<String> = [
        "search",
        "repos",
        "--json",
        REPO_FIELDS,
        "--limit",
        REPO_LIMIT,
        "--",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.extend(words.split_whitespace().map(str::to_string));
    a
}

// ───────────────────────── code search (3.40.0) ─────────────────────────

/// A code search lists at most this many files (one page; no paging).
pub const CODE_MAX: usize = 30;
/// GitHub's text-match media type: each file comes with its matching
/// fragments.
pub const TEXT_MATCH: &str = "Accept: application/vnd.github.text-match+json";
/// The most a code search's answer may be (30 files' fragments are tens
/// of KB).
const CODE_CAP: usize = 4 * 1024 * 1024;

/// The words a code search sends: what was typed, without a `repo:`,
/// `org:` or `user:` qualifier, so the search stays in the open
/// repository (GitHub ORs a second `repo:`).
pub fn scoped_words(words: &str) -> String {
    words
        .split_whitespace()
        .filter(|w| {
            let l = w.to_ascii_lowercase();
            !["repo:", "org:", "user:"].iter().any(|q| l.starts_with(q))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `gh api -X GET search/code -f q=<words> repo:<o>/<r> -f per_page=30
/// -H <TEXT_MATCH>`: the words and the qualifier one `-f` value (a raw
/// field: an `@` is not a file), never a flag of gh's.
pub fn search_code_args(owner: &str, repo: &str, words: &str) -> Vec<String> {
    vec![
        "api".into(),
        "-X".into(),
        "GET".into(),
        "search/code".into(),
        "-f".into(),
        format!("q={} repo:{owner}/{repo}", scoped_words(words)),
        "-f".into(),
        format!("per_page={CODE_MAX}"),
        "-H".into(),
        TEXT_MATCH.into(),
    ]
}

/// A piece of a file around what matched: its text (lines of the file),
/// and where each match is in it (byte ranges).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fragment {
    pub text: String,
    pub marks: Vec<(usize, usize)>,
    /// The number of its first line in the file: known for a search of a
    /// clone or a fetched copy (one line each), None from GitHub, which
    /// gives none.
    pub line: Option<u32>,
}

/// A file a code search found: its path and its fragments (none when it
/// matched by its path only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeHit {
    pub path: String,
    pub fragments: Vec<Fragment>,
}

impl CodeHit {
    /// The line of its first fragment that holds the first match, trimmed,
    /// and where the match is in that line. None: it matched by its path
    /// only.
    pub fn first_line(&self) -> Option<(String, Option<(usize, usize)>)> {
        let f = self.fragments.first()?;
        let at = f.marks.first().map_or(0, |m| m.0);
        let start = f.text[..at].rfind('\n').map_or(0, |i| i + 1);
        let end = f.text[at..].find('\n').map_or(f.text.len(), |i| at + i);
        let raw = f.text[start..end].trim_end_matches('\r');
        let lead = raw.len() - raw.trim_start().len();
        let line = raw.trim().to_string();
        let mark = f.marks.first().and_then(|&(a, b)| {
            let (a, b) = (a.checked_sub(start + lead)?, b.checked_sub(start + lead)?);
            (b <= line.len()).then_some((a, b))
        });
        Some((line, mark))
    }

    /// The text of its first match (what the preview's line is found by).
    pub fn first_match(&self) -> Option<String> {
        let f = self.fragments.first()?;
        let &(a, b) = f.marks.first()?;
        Some(f.text[a..b].to_string())
    }

    /// The line number of its first match, when the search gave one (a
    /// clone's or a fetched copy's).
    pub fn first_line_no(&self) -> Option<u32> {
        self.fragments.first()?.line
    }
}

/// What a code search found: at most `CODE_MAX` files, how many GitHub
/// counted in all, and whether it gave up early (`incomplete_results`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CodeFound {
    pub hits: Vec<CodeHit>,
    pub total: u64,
    pub incomplete: bool,
}

impl CodeFound {
    /// Whether GitHub's answer means it has not indexed the repository's
    /// code rather than that nothing matched (found on the user's first
    /// real use: `{"total_count":0,"incomplete_results":true}` for any
    /// word in their own public repository). The REST API searches
    /// GitHub's legacy index, which leaves many repositories out, and
    /// forks with it (`fork`): nothing found there says nothing.
    pub fn not_indexed(&self, fork: bool) -> bool {
        self.hits.is_empty() && self.total == 0 && (self.incomplete || fork)
    }
}

#[derive(Deserialize)]
struct RawCode {
    #[serde(default)]
    total_count: u64,
    #[serde(default)]
    incomplete_results: bool,
    #[serde(default)]
    items: Vec<RawCodeItem>,
}

#[derive(Deserialize)]
struct RawCodeItem {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    text_matches: Vec<RawTextMatch>,
}

#[derive(Deserialize)]
struct RawTextMatch {
    #[serde(default)]
    property: Option<String>,
    #[serde(default)]
    fragment: Option<String>,
    #[serde(default)]
    matches: Vec<RawMatch>,
}

#[derive(Deserialize)]
struct RawMatch {
    #[serde(default)]
    text: String,
    #[serde(default)]
    indices: Vec<usize>,
}

/// `search/code`'s answer with text matches: each file's path and its
/// `content` fragments (a `path` match is not a fragment of the file).
/// Only `items[].path`, `items[].text_matches[].{property, fragment,
/// matches[].text, matches[].indices}`, `total_count` and
/// `incomplete_results` are read.
pub fn parse_code(json: &str) -> Result<CodeFound, String> {
    let raw: RawCode =
        serde_json::from_str(json).map_err(|e| format!("couldn't read gh's answer ({e})"))?;
    let hits = raw
        .items
        .into_iter()
        .filter_map(|it| {
            let path = it.path.filter(|p| !p.is_empty())?;
            let fragments = it
                .text_matches
                .into_iter()
                .filter(|m| m.property.as_deref().is_none_or(|p| p == "content"))
                .filter_map(|m| {
                    let text = m.fragment.filter(|f| !f.trim().is_empty())?;
                    let marks = marks_of(&text, &m.matches);
                    Some(Fragment {
                        text,
                        marks,
                        line: None,
                    })
                })
                .collect();
            Some(CodeHit { path, fragments })
        })
        .take(CODE_MAX)
        .collect();
    Ok(CodeFound {
        hits,
        total: raw.total_count,
        incomplete: raw.incomplete_results,
    })
}

/// Where `matches` are in `fragment`, as byte ranges, in order and not
/// overlapping. GitHub's `indices` are taken as characters, then as
/// bytes, and kept only when the text there is the match's; otherwise
/// the match's text is looked for (ignoring ASCII case).
fn marks_of(fragment: &str, matches: &[RawMatch]) -> Vec<(usize, usize)> {
    let lower = fragment.to_ascii_lowercase();
    let same = |a: usize, b: usize, text: &str| {
        a < b
            && b <= fragment.len()
            && fragment.is_char_boundary(a)
            && fragment.is_char_boundary(b)
            && (text.is_empty() || fragment[a..b].eq_ignore_ascii_case(text))
    };
    let byte_of = |c: usize| {
        fragment
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(fragment.len()))
            .nth(c)
    };
    let mut out: Vec<(usize, usize)> = Vec::new();
    for m in matches {
        let by_index = match m.indices[..] {
            [a, b, ..] => match (byte_of(a), byte_of(b)) {
                (Some(x), Some(y)) if same(x, y, &m.text) => Some((x, y)),
                _ if same(a, b, &m.text) => Some((a, b)),
                _ => None,
            },
            _ => None,
        };
        let found = by_index.or_else(|| {
            if m.text.is_empty() {
                return None;
            }
            let t = m.text.to_ascii_lowercase();
            let from = out.last().map_or(0, |l| l.1);
            let at = lower
                .get(from..)
                .and_then(|s| s.find(&t))
                .map(|i| i + from)
                .or_else(|| lower.find(&t))?;
            Some((at, at + t.len()))
        });
        if let Some(r) = found {
            out.push(r);
        }
    }
    out.sort();
    out.dedup();
    let mut kept: Vec<(usize, usize)> = Vec::new();
    for r in out {
        if kept.last().is_none_or(|l| r.0 >= l.1) {
            kept.push(r);
        }
    }
    kept
}

/// A file's raw link: `raw.githubusercontent.com/o/r/<ref>/<path>` on
/// github.com, `<host>/o/r/raw/<ref>/<path>` on an Enterprise host.
pub fn raw_link(host: &str, owner: &str, repo: &str, r#ref: &str, path: &str) -> String {
    let (o, r, rf, p) = (
        encode_segment(owner),
        encode_segment(repo),
        encode_path(r#ref),
        encode_path(path),
    );
    if host == DEFAULT_HOST {
        format!("https://raw.githubusercontent.com/{o}/{r}/{rf}/{p}")
    } else {
        format!("https://{host}/{o}/{r}/raw/{rf}/{p}")
    }
}

/// A file's (`blob/`) or a folder's (`tree/`) page on `host`; the top
/// (`path` empty) is `tree/<ref>`.
pub fn page_link(
    host: &str,
    owner: &str,
    repo: &str,
    r#ref: &str,
    path: &str,
    folder: bool,
) -> String {
    let kind = if folder || path.is_empty() {
        "tree"
    } else {
        "blob"
    };
    let mut u = format!(
        "https://{host}/{}/{}/{kind}/{}",
        encode_segment(owner),
        encode_segment(repo),
        encode_path(r#ref)
    );
    if !path.is_empty() {
        u.push('/');
        u.push_str(&encode_path(path));
    }
    u
}

/// `812 B`, `1.2 KB`, `3.4 MB`, `1.1 GB` (1024 to the K).
pub fn size_label(n: u64) -> String {
    const K: f64 = 1024.0;
    let f = n as f64;
    if f < K {
        format!("{n} B")
    } else if f < K * K {
        format!("{:.1} KB", f / K)
    } else if f < K * K * K {
        format!("{:.1} MB", f / K / K)
    } else {
        format!("{:.1} GB", f / K / K / K)
    }
}

/// `★ 28k`, `★ 1.0k`, `★ 812`.
pub fn stars(n: u64) -> String {
    match n {
        0..1000 => format!("★ {n}"),
        1000..10_000 => format!("★ {:.1}k", n as f64 / 1000.0),
        _ => format!("★ {}k", (n + 500) / 1000),
    }
}

/// `gh api repos/o/r`: what Repos reads of it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct RepoInfo {
    pub full_name: String,
    pub default_branch: String,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub description: Option<String>,
    /// A fork (GitHub's code search leaves most of them out).
    #[serde(default)]
    pub fork: bool,
    /// Its size as GitHub counts it, in KB (what fetching it costs,
    /// roughly).
    #[serde(default)]
    pub size: u64,
}

pub fn parse_repo(json: &str) -> Result<RepoInfo, String> {
    serde_json::from_str(json).map_err(|e| format!("couldn't read gh's answer ({e})"))
}

/// The tree's own sha in a `git/trees/<ref>` answer: it changes exactly
/// when the content at the ref does (a fetched copy is kept under it).
pub fn tree_sha(json: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Top {
        #[serde(default)]
        sha: String,
    }
    serde_json::from_str::<Top>(json)
        .ok()
        .map(|t| t.sha.to_ascii_lowercase())
        .filter(|s| valid_sha(s))
}

/// `repos/o/r/tarball/<ref>`: the repository's files at the ref, one
/// gzipped tar (GitHub redirects it to its archive host; gh follows).
pub fn tarball_path(owner: &str, repo: &str, r#ref: &str) -> String {
    format!(
        "repos/{}/{}/tarball/{}",
        encode_segment(owner),
        encode_segment(repo),
        encode_path(r#ref)
    )
}

/// What a tree entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Blob,
    Tree,
    /// A submodule (git's gitlink): another repository at a commit.
    Commit,
}

/// One path of a tree (or of a folder's `contents`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub kind: Kind,
    /// Git's mode: `100644`, `100755`, `120000` (a symlink), `040000`,
    /// `160000` (a submodule).
    pub mode: String,
    pub size: u64,
    pub sha: String,
}

impl Entry {
    /// Its last segment.
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// The folder it is in (`""`: the top).
    pub fn parent(&self) -> &str {
        self.path.rsplit_once('/').map_or("", |(p, _)| p)
    }

    pub fn is_dir(&self) -> bool {
        self.kind == Kind::Tree
    }

    pub fn is_link(&self) -> bool {
        self.mode == "120000"
    }

    /// A file or a folder (not a submodule, not a symlink): what can be
    /// previewed, copied, marked and saved.
    pub fn grabbable(&self) -> bool {
        self.kind != Kind::Commit && !self.is_link()
    }

    /// Why it can't be grabbed (a dim row's words).
    pub fn why_not(&self) -> Option<&'static str> {
        if self.kind == Kind::Commit {
            Some("submodule")
        } else if self.is_link() {
            Some("symlink")
        } else {
            None
        }
    }
}

#[derive(Deserialize)]
struct GhTree {
    #[serde(default)]
    tree: Vec<GhTreeEntry>,
    #[serde(default)]
    truncated: bool,
}

#[derive(Deserialize)]
struct GhTreeEntry {
    path: String,
    #[serde(default)]
    mode: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    sha: String,
    #[serde(default)]
    size: u64,
}

fn kind_of(t: &str) -> Option<Kind> {
    match t {
        "blob" | "file" | "symlink" => Some(Kind::Blob),
        "tree" | "dir" => Some(Kind::Tree),
        "commit" | "submodule" => Some(Kind::Commit),
        _ => None,
    }
}

/// `git/trees/<ref>?recursive=1`: its entries (a path Repos would not take,
/// `valid_path`, is dropped) and whether GitHub cut it short.
pub fn parse_tree(json: &str) -> Result<(Vec<Entry>, bool), String> {
    let t: GhTree =
        serde_json::from_str(json).map_err(|e| format!("couldn't read gh's answer ({e})"))?;
    let entries = t
        .tree
        .into_iter()
        .filter(|e| valid_path(&e.path) && !e.path.is_empty())
        .filter_map(|e| {
            Some(Entry {
                kind: kind_of(&e.kind)?,
                path: e.path,
                mode: e.mode,
                size: e.size,
                sha: e.sha,
            })
        })
        .collect();
    Ok((entries, t.truncated))
}

/// `git/trees/<sha>` of `folder` (3.32.0, not recursive): its entries,
/// whose paths GitHub gives below the folder, as paths from the top.
pub fn parse_folder_tree(json: &str, folder: &str) -> Result<Vec<Entry>, String> {
    let (entries, _) = parse_tree(json)?;
    Ok(entries
        .into_iter()
        .filter(|e| !e.path.contains('/'))
        .map(|mut e| {
            if !folder.is_empty() {
                e.path = format!("{folder}/{}", e.path);
            }
            e
        })
        .collect())
}

#[derive(Deserialize)]
struct GhContent {
    path: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    sha: String,
    #[serde(default)]
    size: u64,
}

/// `contents/<folder>` (a tree too big for one answer): the folder's
/// entries, as a tree's (`symlink` is mode `120000`, `submodule` a
/// commit). A file's object (not a list) is refused.
pub fn parse_contents_dir(json: &str) -> Result<Vec<Entry>, String> {
    let rows: Vec<GhContent> =
        serde_json::from_str(json).map_err(|_| "not a folder".to_string())?;
    Ok(rows
        .into_iter()
        .filter(|c| valid_path(&c.path) && !c.path.is_empty())
        .filter_map(|c| {
            let kind = kind_of(&c.kind)?;
            let mode = match c.kind.as_str() {
                "symlink" => "120000",
                "dir" => "040000",
                "submodule" => "160000",
                _ => "100644",
            };
            Some(Entry {
                path: c.path,
                kind,
                mode: mode.into(),
                size: c.size,
                sha: c.sha,
            })
        })
        .collect())
}

/// A pull request's head: where its branch lives (a fork's own repository).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub repo: String,
    pub branch: String,
}

/// `gh api repos/o/r/pulls/N`: `head.repo.full_name` and `head.ref`. A
/// head whose repository is gone (a deleted fork) says so.
pub fn parse_pull(json: &str) -> Result<Head, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("couldn't read gh's answer ({e})"))?;
    let head = v.get("head").ok_or("no head in gh's answer")?;
    let branch = head
        .get("ref")
        .and_then(|r| r.as_str())
        .ok_or("no head branch in gh's answer")?;
    let repo = head
        .get("repo")
        .and_then(|r| r.get("full_name"))
        .and_then(|n| n.as_str())
        .ok_or("the pull request's branch is gone (its fork was deleted)")?;
    Ok(Head {
        repo: repo.to_string(),
        branch: branch.to_string(),
    })
}

/// The names under `refs/heads/` and `refs/tags/` of a `matching-refs`
/// answer.
pub fn parse_refs(json: &str) -> Vec<String> {
    let v: Vec<serde_json::Value> = serde_json::from_str(json).unwrap_or_default();
    v.iter()
        .filter_map(|r| r.get("ref")?.as_str())
        .filter_map(|r| {
            r.strip_prefix("refs/heads/")
                .or_else(|| r.strip_prefix("refs/tags/"))
        })
        .map(str::to_string)
        .collect()
}

/// A repository `gh search repos` found.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Found {
    #[serde(rename = "fullName")]
    pub full_name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(rename = "stargazersCount", default)]
    pub stars: u64,
    #[serde(rename = "updatedAt", default)]
    pub updated: String,
    #[serde(rename = "isPrivate", default)]
    pub private: bool,
}

pub fn parse_found(json: &str) -> Result<Vec<Found>, String> {
    serde_json::from_str(json).map_err(|e| format!("couldn't read gh's answer ({e})"))
}

/// What a file's bytes are, for the preview and a copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Text(String),
    /// A NUL in its first 8 KB: its size.
    Binary(u64),
    /// A Git LFS pointer: the real file's size (not fetched).
    Lfs(u64),
    /// Over `PREVIEW_MAX`: its size (not fetched).
    TooBig(u64),
}

impl Content {
    /// What the preview says instead of the text.
    pub fn note(&self) -> Option<String> {
        match self {
            Content::Text(_) => None,
            Content::Binary(n) => Some(format!("binary · {}", size_label(*n))),
            Content::Lfs(n) => Some(format!("LFS pointer · {}", size_label(*n))),
            Content::TooBig(n) => Some(format!(
                "too big to preview · {} (at most {}) · Ctrl+s saves it",
                size_label(*n),
                size_label(PREVIEW_MAX)
            )),
        }
    }
}

/// A Git LFS pointer's `size` (the pointer is the small text git stores
/// in place of the file).
pub fn lfs_size(bytes: &[u8]) -> Option<u64> {
    if bytes.len() > 1024 || !bytes.starts_with(b"version https://git-lfs.github.com/spec/") {
        return None;
    }
    std::str::from_utf8(bytes)
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("size ")?.trim().parse().ok())
}

/// `bytes` as a preview or a copy takes them: an LFS pointer, binary (a
/// NUL in the first 8 KB), over `PREVIEW_MAX`, or the text.
pub fn content_of(bytes: &[u8]) -> Content {
    if let Some(n) = lfs_size(bytes) {
        return Content::Lfs(n);
    }
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return Content::Binary(bytes.len() as u64);
    }
    if bytes.len() as u64 > PREVIEW_MAX {
        return Content::TooBig(bytes.len() as u64);
    }
    Content::Text(String::from_utf8_lossy(bytes).into_owned())
}

/// What the daemon keeps for `REPO_FRESH`: a repository's answer or a
/// tree, by `host owner/repo@ref` (ignoring case).
#[derive(Debug)]
pub struct Cache<T> {
    map: HashMap<String, (Instant, T)>,
    fresh: Duration,
}

impl<T: Clone> Cache<T> {
    pub fn new(fresh: Duration) -> Cache<T> {
        Cache {
            map: HashMap::new(),
            fresh,
        }
    }

    /// The key of `owner/repo` (and `@ref`) on `host`.
    pub fn key(host: &str, slug: &str, r#ref: Option<&str>) -> String {
        format!(
            "{host} {}@{}",
            slug.to_ascii_lowercase(),
            r#ref.unwrap_or("")
        )
    }

    /// What was kept for `key` less than `fresh` ago.
    pub fn get(&self, key: &str, now: Instant) -> Option<T> {
        self.map
            .get(key)
            .filter(|(at, _)| now.saturating_duration_since(*at) < self.fresh)
            .map(|(_, v)| v.clone())
    }

    pub fn put(&mut self, key: String, v: T, at: Instant) {
        self.map
            .retain(|_, (t, _)| at.saturating_duration_since(*t) < self.fresh);
        self.map.insert(key, (at, v));
    }

    /// Unreleased (`sweep`): what is past `fresh` at `now` goes (`put`
    /// did this only when something new came in).
    pub fn prune(&mut self, now: Instant) {
        self.map
            .retain(|_, (t, _)| now.saturating_duration_since(*t) < self.fresh);
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Forget `key` (Ctrl+r).
    pub fn drop_key(&mut self, key: &str) {
        self.map.remove(key);
    }
}

impl Gh {
    /// `gh api <path>` (with `raw`, GitHub's raw media type), stdout as
    /// bytes, at most `cap`; logged as `api <what>`, the exit code and the
    /// time, never the path.
    pub fn api(
        &self,
        what: &str,
        path: &str,
        raw: bool,
        cap: usize,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<u8>, GhError> {
        let mut a: Vec<&str> = vec!["api", path];
        if raw {
            a.extend(["-H", RAW]);
        }
        let env = [
            ("GH_HOST".to_string(), self.host.clone()),
            ("GH_PROMPT_DISABLED".to_string(), "1".to_string()),
        ];
        let t = Instant::now();
        let (code, out) = command::run_bytes(&self.bin, &a, &env, timeout, cancel, cap);
        if what != "contents raw" {
            say!(
                "github: api {what} exit {} in {} ms",
                code.map_or("-".to_string(), |c| c.to_string()),
                t.elapsed().as_millis()
            );
        }
        match out {
            Ok(o) => Ok(o.bytes),
            Err(f) => Err(classify(code, &f)),
        }
    }

    /// `api` for JSON, as text.
    pub fn api_json(
        &self,
        what: &str,
        path: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<String, GhError> {
        self.api(what, path, false, usize::MAX, API_TIMEOUT, cancel)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// `gh search repos … -- <words>`, logged as its verb, the exit code
    /// and the time (never the words).
    pub fn search_repos(
        &self,
        words: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<Found>, GhError> {
        let args = search_repos_args(words);
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let env = [
            ("GH_HOST".to_string(), self.host.clone()),
            ("GH_PROMPT_DISABLED".to_string(), "1".to_string()),
        ];
        let t = Instant::now();
        let (code, out) =
            command::run_bytes(&self.bin, &a, &env, SEARCH_TIMEOUT, cancel, usize::MAX);
        say!(
            "github: search repos exit {} in {} ms",
            code.map_or("-".to_string(), |c| c.to_string()),
            t.elapsed().as_millis()
        );
        match out {
            Ok(o) => parse_found(&String::from_utf8_lossy(&o.bytes)).map_err(GhError::Failed),
            Err(f) => Err(classify(code, &f)),
        }
    }

    /// 3.40.0: GitHub's code search for `words` in `owner/repo`
    /// (`search_code_args`), logged as its verb, the exit code and the
    /// time (never the words or the repository).
    pub fn search_code(
        &self,
        owner: &str,
        repo: &str,
        words: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<CodeFound, GhError> {
        let args = search_code_args(owner, repo, words);
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let env = [
            ("GH_HOST".to_string(), self.host.clone()),
            ("GH_PROMPT_DISABLED".to_string(), "1".to_string()),
        ];
        let t = Instant::now();
        let (code, out) = command::run_bytes(&self.bin, &a, &env, SEARCH_TIMEOUT, cancel, CODE_CAP);
        say!(
            "github: search code exit {} in {} ms",
            code.map_or("-".to_string(), |c| c.to_string()),
            t.elapsed().as_millis()
        );
        match out {
            Ok(o) if o.truncated => Err(GhError::Failed("GitHub's answer was too big".into())),
            Ok(o) => parse_code(&String::from_utf8_lossy(&o.bytes)).map_err(GhError::Failed),
            Err(f) => Err(classify(code, &f)),
        }
    }

    /// `gh api <path>` written to `file` (made new, owner-only, never
    /// through a symlink) as it comes: at most `cap` bytes (past it the
    /// call is ended and it fails), `progress` counting what is written.
    /// `cancel` ends it. Logged as `api download`, the exit code, the
    /// bytes and the time, never the path. What is written stays on a failure:
    /// the caller removes it.
    pub fn download(
        &self,
        path: &str,
        file: &Path,
        cap: u64,
        timeout: Duration,
        cancel: &AtomicBool,
        progress: &std::sync::atomic::AtomicU64,
    ) -> Result<u64, GhError> {
        use std::io::Write;
        use std::sync::atomic::Ordering;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.custom_flags(libc::O_NOFOLLOW).mode(0o600);
        }
        let mut f = o
            .open(file)
            .map_err(|e| GhError::Failed(format!("couldn't write the download ({e})")))?;
        let env = [
            ("GH_HOST".to_string(), self.host.clone()),
            ("GH_PROMPT_DISABLED".to_string(), "1".to_string()),
        ];
        let t = Instant::now();
        // The call ends when `cancel` is set, or once it is over the cap
        // or the file can't be written (`stop`, which `cancel` is copied
        // into while it runs).
        let stop = AtomicBool::new(false);
        let done = AtomicBool::new(false);
        let (mut n, mut over, mut werr, mut err) = (0u64, false, None, Vec::new());
        let (code, r) = std::thread::scope(|s| {
            s.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    if cancel.load(Ordering::Relaxed) {
                        stop.store(true, Ordering::Relaxed);
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            });
            let r = command::stream_env(
                &self.bin,
                &["api", path],
                &env,
                timeout,
                Some(&stop),
                &mut |pipe, b| match pipe {
                    command::Pipe::Out if !over && werr.is_none() => {
                        if n + b.len() as u64 > cap {
                            over = true;
                            stop.store(true, Ordering::Relaxed);
                            return;
                        }
                        match f.write_all(b) {
                            Ok(()) => {
                                n += b.len() as u64;
                                progress.store(n, Ordering::Relaxed);
                            }
                            Err(e) => {
                                werr = Some(e.to_string());
                                stop.store(true, Ordering::Relaxed);
                            }
                        }
                    }
                    command::Pipe::Out => {}
                    command::Pipe::Err => {
                        let room = (64 * 1024usize).saturating_sub(err.len());
                        err.extend_from_slice(&b[..b.len().min(room)]);
                    }
                },
            );
            done.store(true, Ordering::Relaxed);
            r
        });
        let flushed = f.flush();
        say!(
            "github: api download exit {} · {} in {} ms",
            code.map_or("-".to_string(), |c| c.to_string()),
            size_label(n),
            t.elapsed().as_millis()
        );
        if over {
            return Err(GhError::Failed(format!(
                "over {} · not kept",
                size_label(cap)
            )));
        }
        if let Some(e) = werr {
            return Err(GhError::Failed(format!(
                "couldn't write the download ({e})"
            )));
        }
        match r {
            _ if cancel.load(Ordering::Relaxed) => Err(GhError::Failed("cancelled".into())),
            Ok(()) => flushed
                .map(|_| n)
                .map_err(|e| GhError::Failed(format!("couldn't write the download ({e})"))),
            Err(command::Failure::TimedOut) => Err(GhError::Failed(format!(
                "no answer in {} s",
                timeout.as_secs()
            ))),
            Err(command::Failure::Exit(_)) => Err(classify(
                code,
                &command::Failure::Exit(String::from_utf8_lossy(&err).into_owned()),
            )),
            Err(f) => Err(classify(code, &f)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// gh 2.92.0's answer shape (the fields `gh search prs --json` gave
    /// live for a public repository on 2026-11-13); the rows are made up.
    pub const PRS: &str = include_str!("testdata/gh-2.92-search-prs.json");

    #[test]
    fn a_search_is_newest_first_with_its_author_age_and_draft() {
        let prs = parse_prs(PRS).unwrap();
        let labels: Vec<String> = prs.iter().map(Pr::label).collect();
        assert_eq!(
            labels,
            [
                "acme/api#812",
                "acme/web#77",
                "octo/tools#3",
                "acme/api#790"
            ]
        );
        let now = epoch_secs("2026-11-13T19:00:00Z").unwrap();
        assert_eq!(prs[0].title, "fix retry on 502");
        assert_eq!(prs[0].url, "https://github.com/acme/api/pull/812");
        assert_eq!(tag(&prs[0], now), "dana · 25m");
        assert_eq!(tag(&prs[1], now), "lee · 3h · draft");
        assert_eq!(tag(&prs[2], now), "dependabot[bot] · 2d");
        assert_eq!(tag(&prs[3], now), "sam · 24d");
        assert!(parse_prs("[]").unwrap().is_empty());
        assert!(parse_prs("not json").is_err());
        assert_eq!(epoch_secs("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(epoch_secs("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(
            epoch_secs("2026-11-13T21:00:00+02:00"),
            epoch_secs("2026-11-13T19:00:00Z")
        );
        assert_eq!(epoch_secs("2026-11-13T19:00:00.123Z"), Some(now));
        assert_eq!(epoch_secs("yesterday"), None);
        assert_eq!(age("2026-11-13T18:59:30Z", now), "now");
    }

    #[test]
    fn a_missing_gh_or_no_login_says_what_to_run() {
        let ask = Ask {
            gh: None,
            roots: Vec::new(),
            orgs: Vec::new(),
        };
        let e = fetch(&ask, List::Mine, &mut None).unwrap_err();
        assert_eq!(e, GhError::Missing);
        assert!(e.row("github.com").contains("brew install gh"));
        // gh's own words when it has no token (its `authHelp`, exit 4):
        // spec, not a live read (this Mac's gh is logged in).
        let stderr = include_str!("testdata/gh-spec-not-logged-in-stderr.txt");
        let e = classify(Some(4), &Failure::Exit(stderr.into()));
        assert_eq!(e, GhError::LoggedOut);
        assert_eq!(
            e.row("github.work.example"),
            "gh isn't logged in to github.work.example · run gh auth login --hostname \
             github.work.example"
        );
        // The same words with another exit code, or a token GitHub refused.
        assert_eq!(
            classify(Some(1), &Failure::Exit(stderr.into())),
            GhError::LoggedOut
        );
        assert_eq!(
            classify(
                Some(1),
                &Failure::Exit(
                    "HTTP 401: Bad credentials (https://api.github.com/search/issues?q=x)".into()
                )
            ),
            GhError::LoggedOut
        );
        // GitHub's secondary limit (read live while measuring the cap).
        let limit = "HTTP 403: You have exceeded a secondary rate limit. Please wait a few \
                     minutes before you try again. (https://api.github.com/search/issues?q=x)";
        assert_eq!(
            classify(Some(1), &Failure::Exit(limit.into())),
            GhError::RateLimited
        );
        // Anything else: gh's line, never a URL.
        let e = classify(
            Some(1),
            &Failure::Exit("HTTP 422: Validation Failed (https://api.github.com/x?q=y)\n".into()),
        );
        assert_eq!(e, GhError::Failed("HTTP 422: Validation Failed".into()));
        assert!(!e.row("github.com").contains("https://"));
    }

    #[test]
    fn my_repos_batches_stay_under_the_cap_and_cover_each_repo_once() {
        let repos: Vec<String> = (0..97)
            .map(|i| format!("owner-{i}/repository-number-{i}"))
            .collect();
        for cap in [MAX_QUERY, 300, 120] {
            let parts = batches(&repos, cap);
            assert!(parts.len() > 1, "{cap}");
            for b in &parts {
                assert!(query_len(b) <= cap, "{cap}: {}", query_len(b));
            }
            let flat: Vec<String> = parts.concat();
            assert_eq!(flat, repos, "every repo once, in order");
        }
        // Short names: the count caps a batch too.
        let short: Vec<String> = (0..250).map(|i| format!("o/r{i}")).collect();
        let parts = batches(&short, MAX_QUERY);
        assert!(parts.iter().all(|b| b.len() <= MAX_REPOS));
        assert_eq!(parts.concat(), short);
        // One repository longer than the cap goes alone; none: no batch.
        let long = vec!["a/b".to_string(), "x".repeat(200), "c/d".into()];
        assert_eq!(batches(&long, 60).len(), 3);
        assert!(batches(&[], MAX_QUERY).is_empty());
        assert_eq!(
            repo_qualifiers(&["a/b".into(), "c/d".into()]),
            ["--repo", "a/b", "--repo", "c/d"]
        );
        assert_eq!(
            query_len(&["a/b".into()]),
            "state:open type:pr repo:a/b".len()
        );
        // The merged answer: each URL once, newest first.
        let prs = parse_prs(PRS).unwrap();
        let merged = merge([&prs[..2], &prs[1..], &prs[..1]]);
        assert_eq!(merged, prs);
    }

    #[test]
    fn the_clone_scan_finds_the_three_remote_forms_and_skips_hidden_and_deep() {
        let base = crate::paths::test_dir("github-scan");
        let write = |rel: &str, remote: &str| {
            let git = base.join(rel).join(".git");
            std::fs::create_dir_all(&git).unwrap();
            std::fs::write(
                git.join("config"),
                format!(
                    "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = git@github.com:up/x.git\n\
                     [remote \"origin\"]\n\turl = {remote}\n"
                ),
            )
            .unwrap();
        };
        write("rust/pluck", "git@github.com:Dhishumb/Pluck.git");
        write("go/svc", "https://github.com/team/svc");
        write("py/tool", "ssh://git@GitHub.com:22/team/tool.git");
        write("again/pluck", "https://github.com/dhishumb/pluck.git");
        write("work/api", "git@github.work.example:corp/api.git");
        write("a/b/c/d/too-deep", "git@github.com:o/deep.git");
        write("a/b/c/four", "git@github.com:o/four.git");
        write("node_modules/x", "git@github.com:o/x.git");
        write("target/y", "git@github.com:o/y.git");
        write(".hidden/z", "git@github.com:o/z.git");
        // A clone inside a clone is not looked for.
        write("rust/pluck/inner", "git@github.com:o/inner.git");
        let found = scan(std::slice::from_ref(&base), "GitHub.com");
        // `again/pluck` is visited first: its spelling is kept, once.
        assert_eq!(found, ["dhishumb/pluck", "o/four", "team/svc", "team/tool"]);
        assert_eq!(
            scan(std::slice::from_ref(&base), "github.work.example"),
            ["corp/api"]
        );
        assert!(scan(&[base.join("nowhere")], "github.com").is_empty());
        for (r, want) in [
            ("git@github.com:o/r.git", Some(("github.com", "o", "r"))),
            ("https://github.com/o/r", Some(("github.com", "o", "r"))),
            (
                "https://user@github.com/o/r.git",
                Some(("github.com", "o", "r")),
            ),
            (
                "ssh://git@github.com:22/o/r.git",
                Some(("github.com", "o", "r")),
            ),
            ("/local/path/repo", None),
            ("https://gitlab.com/group/sub/r.git", None),
        ] {
            let got = parse_remote(r);
            assert_eq!(
                got.as_ref()
                    .map(|(h, o, r)| (h.as_str(), o.as_str(), r.as_str())),
                want,
                "{r}"
            );
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn settings_override_extras_toml_and_its_absence_is_github_com_and_source() {
        let home = Path::new("/h");
        let text = "# ermine-extras\n[github]\nhost = \"GitHub.Work.Example\"  # GHE\n\n\
                    [repos]\nroots = [\n  \"~/work\",   # mine\n  '/srv/src',\n]\n\
                    clone_root = \"~/work\"\n[terminal]\ncommand = \"\"\n";
        let e = parse_extras(text);
        assert_eq!(e.host.as_deref(), Some("GitHub.Work.Example"));
        assert_eq!(
            e.roots.as_deref(),
            Some(&["~/work".to_string(), "/srv/src".to_string()][..])
        );
        let p = resolve("", &[], Some(&e), home);
        assert_eq!(p.host, "github.work.example");
        assert_eq!(
            p.roots,
            [PathBuf::from("/h/work"), PathBuf::from("/srv/src")]
        );
        // Settings win.
        let p = resolve("https://github.com/", &["~/code".into()], Some(&e), home);
        assert_eq!(p.host, "github.com");
        assert_eq!(p.roots, [PathBuf::from("/h/code")]);
        // No extras.toml (or everything in it commented out, as shipped):
        // github.com and ~/source.
        let dir = crate::paths::test_dir("github-extras");
        assert_eq!(read_extras(&dir.join("extras.toml")), None);
        let shipped = "# [github]\n# host = \"github.com\"\n# [repos]\n# roots = [\"~/source\"]\n";
        std::fs::write(dir.join("extras.toml"), shipped).unwrap();
        let none = read_extras(&dir.join("extras.toml")).unwrap();
        assert_eq!(none, Extras::default());
        for e in [None, Some(&none)] {
            let p = resolve("", &[], e, home);
            assert_eq!(p.host, "github.com");
            assert_eq!(p.roots, [PathBuf::from("/h/source")]);
        }
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            clean_host(" HTTPS://GHE.Example/ "),
            Ok("ghe.example".into())
        );
        assert!(clean_host("github.com/o").is_err());
        assert!(clean_host("localhost").is_err());
        assert_eq!(
            split_list("acme, octo  acme\nzeta"),
            ["acme", "octo", "zeta"]
        );
        assert_eq!(
            split_roots(" ~/source, ~/My Projects ,,~/source"),
            ["~/source", "~/My Projects"]
        );
    }

    #[test]
    fn gh_is_found_on_path_then_homebrew_then_usr_local_then_local_bin() {
        let home = Path::new("/h");
        let path = std::ffi::OsString::from("/p1:/p2");
        let all = |p: &Path| {
            [
                "/p2/gh",
                "/opt/homebrew/bin/gh",
                "/usr/local/bin/gh",
                "/h/.local/bin/gh",
            ]
            .contains(&p.to_str().unwrap())
        };
        assert_eq!(
            find_gh(Some(&path), Some(home), all),
            Some(PathBuf::from("/p2/gh"))
        );
        assert_eq!(
            find_gh(None, Some(home), all),
            Some(PathBuf::from("/opt/homebrew/bin/gh"))
        );
        let local = |p: &Path| p == Path::new("/h/.local/bin/gh");
        assert_eq!(
            find_gh(None, Some(home), local),
            Some(PathBuf::from("/h/.local/bin/gh"))
        );
        assert_eq!(find_gh(None, Some(home), |_| false), None);
    }

    // ───────── 3.29.0: Repos ─────────

    fn link(t: &str, host: &str) -> Option<(String, Vec<String>, bool, Option<u64>)> {
        parse_link(t, host).map(|l| (l.slug(), l.rest, l.blob, l.pr))
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn links_on_the_host_name_a_repo_a_folder_a_file_or_a_pull_request() {
        let gh = "github.com";
        assert_eq!(
            link("https://github.com/tokio-rs/axum", gh),
            Some(("tokio-rs/axum".into(), vec![], false, None))
        );
        assert_eq!(
            link("https://github.com/tokio-rs/axum/tree/main/axum/src", gh),
            Some((
                "tokio-rs/axum".into(),
                strs(&["main", "axum", "src"]),
                false,
                None
            ))
        );
        assert_eq!(
            link("github.com/o/r/blob/v1.2/README.md#L10", gh),
            Some(("o/r".into(), strs(&["v1.2", "README.md"]), true, None))
        );
        // `.git`, `www.`, any case, a trailing slash, a query.
        for t in [
            "https://github.com/o/r.git",
            "HTTPS://WWW.GitHub.com/o/r/",
            "http://github.com/o/r?tab=readme",
            "https://github.com/o/r/issues/4",
        ] {
            assert_eq!(
                link(t, gh),
                Some(("o/r".into(), vec![], false, None)),
                "{t}"
            );
        }
        assert_eq!(
            link("https://github.com/o/r/pull/812/files", gh),
            Some(("o/r".into(), vec![], false, Some(812)))
        );
        // An Enterprise host: its links, never github.com's.
        let ghe = "github.work.example";
        assert_eq!(
            link("https://github.work.example/corp/api/tree/dev/src", ghe),
            Some(("corp/api".into(), strs(&["dev", "src"]), false, None))
        );
        assert_eq!(link("https://github.com/o/r", ghe), None);
        assert_eq!(link("https://gitlab.com/o/r", gh), None);
        assert_eq!(link("https://github.com/o", gh), None);
        assert_eq!(link("https://github.com/o/r/tree/main/../../etc", gh), None);
        assert_eq!(link("https://github.com/o/r more words", gh), None);
        // A path is decoded.
        assert_eq!(
            parse_link("https://github.com/o/r/blob/main/My%20Notes.md", gh)
                .unwrap()
                .rest,
            strs(&["main", "My Notes.md"])
        );
        assert_eq!(
            parse_slug("tokio-rs/axum"),
            Some(("tokio-rs".into(), "axum".into()))
        );
        assert_eq!(parse_slug("docs.rs/serde"), None, "an address, not a repo");
        assert_eq!(parse_slug("o/r/x"), None);
        let l = parse_link(
            "https://github.com/rust-lang/cargo/tree/master/src/cargo/core",
            gh,
        );
        assert_eq!(l.unwrap().label(), "rust-lang/cargo/src/cargo/core");
    }

    #[test]
    fn a_ref_with_a_slash_is_the_longest_branch_or_tag_the_link_starts_with() {
        // gh 2.92.0's `git/matching-refs/heads/dm` on tokio-rs/axum, live.
        let names = parse_refs(include_str!("testdata/gh-2.92-api-matching-refs.json"));
        assert!(names.contains(&"dm/ci-docs".to_string()));
        let segs = strs(&["dm", "ci-docs", "axum", "src"]);
        assert!(needs_refs(&segs, false));
        assert_eq!(
            pick_ref(&segs, false, &names),
            ("dm/ci-docs".into(), "axum/src".into())
        );
        // A blob's last segment is the file, never the ref.
        assert_eq!(
            pick_ref(&strs(&["dm", "ci-docs"]), true, &names),
            ("dm".into(), "ci-docs".into())
        );
        // No branch or tag matches: the first segment.
        assert_eq!(
            pick_ref(&strs(&["v9", "src", "x"]), false, &[]),
            ("v9".into(), "src/x".into())
        );
        // One segment (or a blob's ref and file) needs no lookup.
        assert!(!needs_refs(&strs(&["main"]), false));
        assert!(!needs_refs(&strs(&["v1.2", "README.md"]), true));
        assert!(valid_ref("dm/ci-docs"));
        for bad in ["-x", "a..b", "a b", "x.lock", "/a", "a/", "a~1", "a:b", ""] {
            assert!(!valid_ref(bad), "{bad}");
        }
    }

    #[test]
    fn api_paths_encode_every_value_and_raw_links_follow_the_host() {
        assert_eq!(
            tree_path("tokio-rs", "axum", "dm/ci-docs"),
            "repos/tokio-rs/axum/git/trees/dm%2Fci-docs?recursive=1"
        );
        assert_eq!(
            contents_path("o", "r", "src/my file?.rs", "feat/x"),
            "repos/o/r/contents/src/my%20file%3F.rs?ref=feat%2Fx"
        );
        assert_eq!(
            contents_path("o", "r", "", "main"),
            "repos/o/r/contents?ref=main"
        );
        assert_eq!(pull_path("o", "r", 7), "repos/o/r/pulls/7");
        assert_eq!(
            refs_path("o", "r", "heads", "dm"),
            "repos/o/r/git/matching-refs/heads/dm"
        );
        // Typed words come after `--`: `-x` is a word, never a flag.
        assert_eq!(
            search_repos_args("axum  -x"),
            [
                "search",
                "repos",
                "--json",
                REPO_FIELDS,
                "--limit",
                "20",
                "--",
                "axum",
                "-x"
            ]
        );
        assert_eq!(
            raw_link("github.com", "o", "r", "main", "src/a b.rs"),
            "https://raw.githubusercontent.com/o/r/main/src/a%20b.rs"
        );
        assert_eq!(
            raw_link("github.work.example", "corp", "api", "feat/x", "README.md"),
            "https://github.work.example/corp/api/raw/feat/x/README.md"
        );
        assert_eq!(
            page_link("github.com", "o", "r", "main", "src", true),
            "https://github.com/o/r/tree/main/src"
        );
        assert_eq!(
            page_link("github.com", "o", "r", "main", "src/lib.rs", false),
            "https://github.com/o/r/blob/main/src/lib.rs"
        );
        assert_eq!(size_label(812), "812 B");
        assert_eq!(size_label(1229), "1.2 KB");
        assert_eq!(size_label(3_565_158), "3.4 MB");
        assert_eq!(stars(27_816), "★ 28k");
        assert_eq!(stars(1026), "★ 1.0k");
        assert_eq!(stars(3), "★ 3");
    }

    #[test]
    fn gh_api_answers_parse_and_a_404_says_not_found_or_no_access() {
        let r = parse_repo(include_str!("testdata/gh-2.92-api-repo.json")).unwrap();
        assert_eq!(
            (r.full_name.as_str(), r.default_branch.as_str()),
            ("tokio-rs/axum", "main")
        );
        let (es, cut) = parse_tree(include_str!("testdata/gh-2.92-api-tree.json")).unwrap();
        assert!(!cut);
        let by = |p: &str| es.iter().find(|e| e.path == p).unwrap();
        assert_eq!(by("README.md").why_not(), Some("symlink"));
        assert_eq!(by("vendor/fixtures").why_not(), Some("submodule"));
        assert!(by("axum/src/routing/mod.rs").grabbable());
        assert!(by("axum/src").is_dir());
        let (_, cut) =
            parse_tree(include_str!("testdata/gh-spec-api-tree-truncated.json")).unwrap();
        assert!(cut);
        // A path Repos would not take is dropped.
        let evil = r#"{"tree":[{"path":"../x","mode":"100644","type":"blob","sha":"a","size":1},
            {"path":"ok","mode":"100644","type":"blob","sha":"b","size":1}],"truncated":false}"#;
        assert_eq!(parse_tree(evil).unwrap().0.len(), 1);
        let dir =
            parse_contents_dir(include_str!("testdata/gh-2.92-api-contents-dir.json")).unwrap();
        assert!(
            dir.iter()
                .any(|e| e.path == "axum/src/routing/mod.rs" && !e.is_dir())
        );
        assert!(dir.iter().all(|e| e.parent() == "axum/src/routing"));
        assert!(parse_contents_dir(r#"{"type":"file","path":"a"}"#).is_err());
        let head = parse_pull(include_str!("testdata/gh-2.92-api-pull.json")).unwrap();
        assert_eq!(
            head,
            Head {
                repo: "dana/axum".into(),
                branch: "skip-empty-url-params".into()
            }
        );
        assert!(parse_pull(r#"{"head":{"ref":"x","repo":null}}"#).is_err());
        let found = parse_found(include_str!("testdata/gh-2.92-search-repos.json")).unwrap();
        assert_eq!(found[0].full_name, "tokio-rs/axum");
        assert!(found.last().unwrap().private);
        // gh's 404 (read live): not found, or no access.
        let e = classify(Some(1), &Failure::Exit("gh: Not Found (HTTP 404)\n".into()));
        assert_eq!(e, GhError::NotFound);
        assert_eq!(e.row("github.com"), "not found, or no access on github.com");
        // Content: LFS, binary, too big, text.
        let lfs = b"version https://git-lfs.github.com/spec/v1\noid sha256:4d7a\nsize 12345\n";
        assert_eq!(content_of(lfs), Content::Lfs(12345));
        assert_eq!(content_of(b"PNG\0\x01"), Content::Binary(5));
        let big = vec![b'a'; PREVIEW_MAX as usize + 1];
        assert_eq!(content_of(&big), Content::TooBig(PREVIEW_MAX + 1));
        assert_eq!(
            content_of(b"fn main() {}\n"),
            Content::Text("fn main() {}\n".into())
        );
        assert_eq!(Content::Binary(48213).note().unwrap(), "binary · 47.1 KB");
        assert_eq!(Content::Lfs(12345).note().unwrap(), "LFS pointer · 12.1 KB");
    }

    #[test]
    fn the_cache_keeps_a_value_ten_minutes() {
        let mut c: Cache<u32> = Cache::new(REPO_FRESH);
        let t0 = Instant::now();
        let k = Cache::<u32>::key("github.com", "Tokio-rs/Axum", Some("main"));
        assert_eq!(k, "github.com tokio-rs/axum@main");
        c.put(k.clone(), 7, t0);
        assert_eq!(c.get(&k, t0 + Duration::from_secs(599)), Some(7));
        assert_eq!(c.get(&k, t0 + REPO_FRESH), None);
        c.drop_key(&k);
        assert_eq!(c.get(&k, t0), None);
    }

    /// Live and read-only, on this Mac's `gh` (its login, its clones):
    /// `PLUCK_LIVE_GH=1 cargo test --bin pluck live_gh -- --ignored
    /// --nocapture`. Prints counts, times and lengths only (no repository,
    /// title or URL).
    #[test]
    #[ignore]
    fn live_gh_mine_review_and_my_repos() {
        if std::env::var_os("PLUCK_LIVE_GH").is_none() {
            return;
        }
        let home = directories::BaseDirs::new()
            .unwrap()
            .home_dir()
            .to_path_buf();
        let extras =
            crate::sources::browser::ermine_dir().and_then(|d| read_extras(&extras_path(&d)));
        let place = resolve("", &[], extras.as_ref(), &home);
        let gh = detect_gh().expect("gh");
        eprintln!(
            "live: host {} ({} roots), extras.toml {}",
            place.host,
            place.roots.len(),
            if extras.is_some() { "read" } else { "absent" }
        );
        let ask = Ask {
            gh: Some(Gh {
                bin: gh,
                host: place.host.clone(),
            }),
            roots: place.roots.clone(),
            orgs: Vec::new(),
        };
        for list in [List::Mine, List::Review] {
            let t = Instant::now();
            let r = fetch(&ask, list, &mut None);
            eprintln!(
                "live: {}: {} in {} ms",
                list.log_name(),
                match &r {
                    Ok(v) => format!("{} pull requests", v.len()),
                    Err(e) => format!("{e:?}"),
                },
                t.elapsed().as_millis()
            );
        }
        let t = Instant::now();
        let clones = scan(&place.roots, &place.host);
        let parts = batches(&clones, MAX_QUERY);
        eprintln!(
            "live: my repos: {} clones in {} ms, {} batches, query lengths {:?} (cap {MAX_QUERY}, \
             {MAX_REPOS} repos)",
            clones.len(),
            t.elapsed().as_millis(),
            parts.len(),
            parts.iter().map(|b| query_len(b)).collect::<Vec<_>>()
        );
        let t = Instant::now();
        let r = fetch(&ask, List::Repos, &mut Some(clones));
        eprintln!(
            "live: my repos: {} in {} ms",
            match &r {
                Ok(v) => format!("{} pull requests", v.len()),
                Err(e) => format!("{e:?}"),
            },
            t.elapsed().as_millis()
        );
    }

    /// 3.40.0: GitHub's documented `search/code` answer with text matches
    /// (`Accept: application/vnd.github.text-match+json`): spec, not a
    /// live read (no real GitHub from tests). The rows are made up.
    const CODE: &str = include_str!("testdata/gh-spec-api-search-code.json");

    #[test]
    fn a_code_search_reads_each_files_fragments_and_where_they_matched() {
        let f = parse_code(CODE).unwrap();
        assert_eq!((f.total, f.incomplete), (41, false));
        let paths: Vec<&str> = f.hits.iter().map(|h| h.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "axum/src/routing/mod.rs",
                "axum/src/docs/routing/route_layer.md",
                "axum/src/routing/tests/route_layer_tests.rs"
            ]
        );
        // Indices as characters (ASCII: the same as bytes).
        let m = &f.hits[0].fragments[0];
        assert_eq!(m.marks, [(31, 42)]);
        assert_eq!(&m.text[31..42], "route_layer");
        // After `ö` and `ß` (two bytes each) GitHub's 11..22 are
        // characters: bytes 13..24.
        let m = &f.hits[0].fragments[1];
        assert_eq!(m.marks, [(13, 24)]);
        assert_eq!(&m.text[13..24], "route_layer");
        // A `path` match is not a fragment of the file; indices that do
        // not hold the match: the text is looked for, ignoring case.
        let md = &f.hits[1];
        assert_eq!(md.fragments.len(), 1);
        let (a, b) = md.fragments[0].marks[0];
        assert_eq!(&md.fragments[0].text[a..b], "Route_Layer");
        assert!(f.hits[2].fragments.is_empty(), "matched by its path only");
        // A row's line: the one holding the first match, trimmed, the
        // mark moved with it; the text the preview looks for.
        let (line, mark) = f.hits[0].first_line().unwrap();
        assert_eq!(line, "pub fn route_layer<L>(self, layer: L) -> Self");
        let (a, b) = mark.unwrap();
        assert_eq!(&line[a..b], "route_layer");
        assert_eq!(f.hits[0].first_match().as_deref(), Some("route_layer"));
        assert_eq!(
            f.hits[1].first_line().unwrap().0,
            "Use `Router::Route_Layer` to add middleware"
        );
        assert_eq!(f.hits[2].first_line(), None);
        // One page at most; nothing at all; not JSON.
        let many = serde_json::json!({
            "total_count": 500,
            "items": (0..40)
                .map(|i| serde_json::json!({ "path": format!("f{i}.rs") }))
                .collect::<Vec<_>>()
        });
        let f = parse_code(&many.to_string()).unwrap();
        assert_eq!((f.hits.len(), f.total), (CODE_MAX, 500));
        assert!(
            parse_code(r#"{"total_count":0,"items":[]}"#)
                .unwrap()
                .hits
                .is_empty()
        );
        assert!(parse_code("<html>").is_err());
    }

    #[test]
    fn a_code_search_stays_in_the_repository_and_is_one_raw_field() {
        assert_eq!(
            search_code_args("tokio-rs", "axum", "  route_layer   Router "),
            [
                "api",
                "-X",
                "GET",
                "search/code",
                "-f",
                "q=route_layer Router repo:tokio-rs/axum",
                "-f",
                "per_page=30",
                "-H",
                "Accept: application/vnd.github.text-match+json",
            ]
        );
        // Another repository, an org or a user typed: dropped (GitHub ORs
        // a second `repo:`); other qualifiers stay; `-x` and `@file` are
        // words inside the one value.
        assert_eq!(
            scoped_words("fn Repo:other/x org:acme user:me path:src -x @etc/passwd"),
            "fn path:src -x @etc/passwd"
        );
        // GitHub's limits: the documented 403 messages, and HTTP 429.
        for err in [
            "gh: API rate limit exceeded for user ID 1. (HTTP 403)",
            "gh: You have exceeded a secondary rate limit. (HTTP 403)",
            "gh: Too Many Requests (HTTP 429)",
        ] {
            assert_eq!(
                classify(Some(1), &Failure::Exit(err.into())),
                GhError::RateLimited,
                "{err}"
            );
        }
    }
}
