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

use std::path::{Path, PathBuf};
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

/// `~/.ermine/extras.toml` (Ermine's), read only. None when it is not
/// there or not readable.
pub fn read_extras(path: &Path) -> Option<Extras> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(parse_extras(&text))
}

/// Where Ermine's extras keep their settings.
pub fn extras_path(home: &Path) -> PathBuf {
    home.join(".ermine").join("extras.toml")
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
    let host = host.to_ascii_lowercase();
    let mut found: Vec<String> = Vec::new();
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
                    found.push(format!("{o}/{r}"));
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
    found.sort_by_key(|r| r.to_ascii_lowercase());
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
            } else if low.contains("rate limit") {
                GhError::RateLimited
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
        let args = search_args(qualifiers);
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
        let extras = read_extras(&extras_path(&home));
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
}
