//! A GitHub repo read through the user's own `gh`, nothing cloned and
//! nothing written to disk (the user's design, after Pluck's Repos):
//!
//! - `gh api --hostname <host> repos/<o>/<r>`: the default branch, when
//!   the URL named none;
//! - `… repos/<o>/<r>/git/trees/<ref>?recursive=1`: every path, once;
//!   when GitHub says the answer is `truncated`, the folders needed are
//!   listed one by one through `contents/<dir>?ref=<ref>` instead;
//! - `… repos/<o>/<r>/contents/<path>?ref=<ref>`: one file (base64 in
//!   the JSON), only the values files the reader needs.
//!
//! `gh` runs with stdin closed, `GH_PROMPT_DISABLED=1`, a time limit,
//! and is never handed a token (it has its own login). Its failures are
//! one line each ([`GhError::line`]): not installed, not logged in, not
//! found or no access, no answer in time. The log has the call's kind,
//! the exit code and the time, never a path or a repo. Tests use a fake
//! [`Gh`]; under cargo `ISSEI_GH_COMMAND` names a command that is not
//! there, so no test reaches GitHub.

use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    io::Read as _,
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use serde::Deserialize;

use super::{files::Files, input::RepoRef};

/// How long one `gh` call may take.
pub const TIMEOUT: Duration = Duration::from_secs(30);
/// How many folder listings a truncated tree may cost.
pub const LIST_BUDGET: usize = 60;

/// Why `gh` gave no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GhError {
    /// No `gh` found.
    Missing,
    /// `gh` has no login for the host.
    LoggedOut,
    /// HTTP 404: no such repo, branch or path, or no access.
    NotFound,
    /// No answer in [`TIMEOUT`].
    TimedOut,
    /// Anything else: gh's first line (no URL in it).
    Failed(String),
}

impl GhError {
    /// The one line a person reads, about `what` (`acme/gitops`) on
    /// `host`; each ends with what to do instead.
    pub fn line(&self, what: &str, host: &str) -> String {
        let local = "or enter a local folder of the gitops repo instead";
        match self {
            GhError::Missing => format!(
                "{what} cannot be read: gh (GitHub's command line) is not installed. Install it (brew install gh) and run gh auth login --hostname {host}, {local}"
            ),
            GhError::LoggedOut => format!(
                "{what} cannot be read: gh is not logged in to {host}. Run gh auth login --hostname {host}, {local}"
            ),
            GhError::NotFound => format!(
                "{what} on {host}: not found, or no access (check the URL and your gh login), {local}"
            ),
            GhError::TimedOut => format!(
                "{what} on {host}: gh gave no answer in {} s; try again, {local}",
                TIMEOUT.as_secs()
            ),
            GhError::Failed(e) => format!("{what} on {host}: gh: {e}; {local}"),
        }
    }
}

/// `gh api` on a host. A trait so tests answer with canned JSON.
pub trait Gh: Send + Sync {
    /// `gh api --hostname <host> <path>`: stdout.
    fn api(&self, host: &str, path: &str) -> Result<String, GhError>;
}

/// The user's `gh`.
#[derive(Clone, Debug, Default)]
pub struct GhCli {
    /// Found once; `None` = not installed.
    pub bin: Option<PathBuf>,
}

impl GhCli {
    /// `ISSEI_GH_COMMAND` (tests: a name that is not there), else `gh`
    /// on PATH, `/opt/homebrew/bin`, `/usr/local/bin`, `~/.local/bin`.
    pub fn find() -> Self {
        let explicit = std::env::var_os("ISSEI_GH_COMMAND").filter(|v| !v.is_empty());
        let bin = match explicit {
            Some(c) => {
                let p = PathBuf::from(&c);
                if p.is_absolute() {
                    p.is_file().then_some(p)
                } else {
                    on_path(&c.to_string_lossy())
                }
            }
            None => on_path("gh"),
        };
        Self { bin }
    }
}

fn on_path(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    dirs.push("/opt/homebrew/bin".into());
    dirs.push("/usr/local/bin".into());
    if let Some(h) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(h).join(".local/bin"));
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

/// What a failed call means (gh's exit 4 or its `gh auth login` advice:
/// no login; HTTP 404: not found).
pub fn classify(code: Option<i32>, stderr: &str) -> GhError {
    let low = stderr.to_ascii_lowercase();
    if code == Some(4)
        || low.contains("gh auth login")
        || low.contains("http 401")
        || low.contains("not logged in")
    {
        GhError::LoggedOut
    } else if low.contains("http 404") || low.contains("not found") {
        GhError::NotFound
    } else {
        let line = stderr.lines().map(str::trim).find(|l| !l.is_empty());
        GhError::Failed(without_urls(line.unwrap_or("failed")))
    }
}

/// `line` with any URL taken out (one could carry a token).
fn without_urls(line: &str) -> String {
    let words: Vec<&str> = line
        .split_whitespace()
        .filter(|w| !w.trim_start_matches(['(', '<', '"']).starts_with("http"))
        .collect();
    let s = words.join(" ");
    if s.is_empty() { "failed".into() } else { s }
}

impl Gh for GhCli {
    fn api(&self, host: &str, path: &str) -> Result<String, GhError> {
        let Some(bin) = &self.bin else {
            return Err(GhError::Missing);
        };
        let kind = if path.contains("/git/trees/") {
            "tree"
        } else if path.contains("/contents") {
            "contents"
        } else {
            "repo"
        };
        let t = Instant::now();
        let mut child = Command::new(bin)
            .args(["api", "--hostname", host, path])
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| GhError::Failed(format!("could not start gh ({e})")))?;
        let mut out = child.stdout.take().expect("piped");
        let mut err = child.stderr.take().expect("piped");
        let out_t = std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = out.read_to_end(&mut b);
            b
        });
        let err_t = std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = err.read_to_end(&mut b);
            b
        });
        let deadline = Instant::now() + TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => break None,
            }
        };
        let stdout = out_t.join().unwrap_or_default();
        let stderr = err_t.join().unwrap_or_default();
        tracing::info!(
            "gitops: gh api {kind}: exit {} in {} ms",
            status
                .and_then(|s| s.code())
                .map_or("-".to_string(), |c| c.to_string()),
            t.elapsed().as_millis()
        );
        match status {
            None => Err(GhError::TimedOut),
            Some(s) if s.success() => Ok(String::from_utf8_lossy(&stdout).into_owned()),
            Some(s) => Err(classify(s.code(), &String::from_utf8_lossy(&stderr))),
        }
    }
}

/// `s` percent-encoded but for unreserved characters: one path segment
/// or query value.
fn encode_segment(s: &str) -> String {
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

fn encode_path(p: &str) -> String {
    p.split('/')
        .map(encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

pub fn repo_path(owner: &str, repo: &str) -> String {
    format!("repos/{}/{}", encode_segment(owner), encode_segment(repo))
}

pub fn tree_path(owner: &str, repo: &str, r#ref: &str) -> String {
    format!(
        "{}/git/trees/{}?recursive=1",
        repo_path(owner, repo),
        encode_segment(r#ref)
    )
}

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

/// Standard base64 (newlines and padding allowed), as GitHub sends a
/// file's content.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[derive(Deserialize)]
struct RepoInfo {
    default_branch: String,
}

#[derive(Deserialize)]
struct Tree {
    #[serde(default)]
    tree: Vec<TreeEntry>,
    #[serde(default)]
    truncated: bool,
}

#[derive(Deserialize)]
struct TreeEntry {
    path: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct ContentEntry {
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct FileContent {
    #[serde(default)]
    content: String,
    #[serde(default)]
    encoding: String,
}

/// A GitHub repo at one ref, as [`Files`]: its paths from one tree call
/// (or folder by folder when the tree is truncated), a file's text
/// fetched when read.
pub struct RemoteFiles<'a> {
    gh: &'a dyn Gh,
    pub repo: RepoRef,
    /// The ref read (the named one, or the default branch).
    pub r#ref: String,
    /// The tree was cut short: folders are listed when asked.
    pub truncated: bool,
    files: RefCell<BTreeSet<String>>,
    dirs: RefCell<BTreeSet<String>>,
    listed: RefCell<BTreeSet<String>>,
    lists: RefCell<usize>,
    cache: RefCell<HashMap<String, String>>,
}

impl<'a> RemoteFiles<'a> {
    /// Open `repo` (its default branch unless it names a ref): one call
    /// for the branch when needed, one for the tree. The error is the
    /// line to show.
    pub fn open(gh: &'a dyn Gh, repo: &RepoRef) -> Result<Self, String> {
        let what = repo.slug();
        let r#ref = match &repo.r#ref {
            Some(r) => r.clone(),
            None => {
                let text = gh
                    .api(&repo.host, &repo_path(&repo.owner, &repo.repo))
                    .map_err(|e| e.line(&what, &repo.host))?;
                serde_json::from_str::<RepoInfo>(&text)
                    .map_err(|e| {
                        format!("{what} on {}: unexpected answer from gh ({e})", repo.host)
                    })?
                    .default_branch
            }
        };
        let tree = match gh.api(&repo.host, &tree_path(&repo.owner, &repo.repo, &r#ref)) {
            Ok(t) => t,
            Err(GhError::NotFound) if repo.r#ref.is_some() => {
                return Err(format!(
                    "{what} on {}: no branch `{}`, or no access (the URL names that branch); give the repo's URL without /tree/…, or enter a local folder of the gitops repo instead",
                    repo.host, r#ref
                ));
            }
            Err(e) => return Err(e.line(&what, &repo.host)),
        };
        let tree: Tree = serde_json::from_str(&tree)
            .map_err(|e| format!("{what} on {}: unexpected answer from gh ({e})", repo.host))?;
        let mut files = BTreeSet::new();
        let mut dirs = BTreeSet::from([String::new()]);
        for e in tree.tree {
            match e.kind.as_str() {
                "blob" => {
                    files.insert(e.path);
                }
                "tree" => {
                    dirs.insert(e.path);
                }
                _ => {}
            }
        }
        // A file's folders are folders, whatever the listing said.
        for f in files.iter() {
            let mut p = f.as_str();
            while let Some((parent, _)) = p.rsplit_once('/') {
                dirs.insert(parent.to_string());
                p = parent;
            }
        }
        Ok(Self {
            gh,
            repo: repo.clone(),
            r#ref,
            truncated: tree.truncated,
            files: RefCell::new(files),
            dirs: RefCell::new(dirs),
            listed: RefCell::new(BTreeSet::new()),
            lists: RefCell::new(0),
            cache: RefCell::new(HashMap::new()),
        })
    }

    /// For a truncated tree: list folder `rel` (and its parents) through
    /// `contents/`, once each, within [`LIST_BUDGET`].
    fn ensure_listed(&self, rel: &str) {
        if !self.truncated {
            return;
        }
        // Its parent first, so a folder the tree missed is known.
        if let Some((parent, _)) = rel.rsplit_once('/') {
            self.ensure_listed(parent);
        } else if !rel.is_empty() {
            self.ensure_listed("");
        }
        if self.listed.borrow().contains(rel) || *self.lists.borrow() >= LIST_BUDGET {
            return;
        }
        if !rel.is_empty() && !self.dirs.borrow().contains(rel) {
            return;
        }
        *self.lists.borrow_mut() += 1;
        self.listed.borrow_mut().insert(rel.to_string());
        let path = contents_path(&self.repo.owner, &self.repo.repo, rel, &self.r#ref);
        let Ok(text) = self.gh.api(&self.repo.host, &path) else {
            return;
        };
        let Ok(entries) = serde_json::from_str::<Vec<ContentEntry>>(&text) else {
            return;
        };
        for e in entries {
            let p = super::files::join(rel, &e.name);
            match e.kind.as_str() {
                "dir" => {
                    self.dirs.borrow_mut().insert(p);
                }
                "file" | "symlink" => {
                    self.files.borrow_mut().insert(p);
                }
                _ => {}
            }
        }
    }

    fn parent_of(rel: &str) -> &str {
        rel.rsplit_once('/').map(|(p, _)| p).unwrap_or("")
    }
}

impl Files for RemoteFiles<'_> {
    fn label(&self, rel: &str) -> String {
        let r = RepoRef {
            r#ref: Some(self.r#ref.clone()),
            sub: rel.to_string(),
            ..self.repo.clone()
        };
        r.typed()
    }

    fn is_file(&self, rel: &str) -> bool {
        self.ensure_listed(Self::parent_of(rel));
        self.files.borrow().contains(rel)
    }

    fn is_dir(&self, rel: &str) -> bool {
        if !rel.is_empty() {
            self.ensure_listed(Self::parent_of(rel));
        }
        self.dirs.borrow().contains(rel)
    }

    fn dirs(&self, rel: &str) -> anyhow::Result<Vec<String>> {
        self.ensure_listed(rel);
        let prefix = if rel.is_empty() {
            String::new()
        } else {
            format!("{rel}/")
        };
        Ok(self
            .dirs
            .borrow()
            .iter()
            .filter_map(|d| d.strip_prefix(&prefix))
            .filter(|d| !d.is_empty() && !d.contains('/'))
            .map(String::from)
            .collect())
    }

    fn read(&self, rel: &str) -> anyhow::Result<String> {
        if let Some(t) = self.cache.borrow().get(rel) {
            return Ok(t.clone());
        }
        let path = contents_path(&self.repo.owner, &self.repo.repo, rel, &self.r#ref);
        let text = self
            .gh
            .api(&self.repo.host, &path)
            .map_err(|e| anyhow::anyhow!("{}", e.line(&self.label(rel), &self.repo.host)))?;
        let c: FileContent = serde_json::from_str(&text)
            .map_err(|e| anyhow::anyhow!("{}: unexpected answer from gh ({e})", self.label(rel)))?;
        let bytes = if c.encoding == "base64" {
            base64_decode(&c.content)
                .ok_or_else(|| anyhow::anyhow!("{}: content is not base64", self.label(rel)))?
        } else {
            c.content.into_bytes()
        };
        let text = String::from_utf8(bytes)
            .map_err(|_| anyhow::anyhow!("{}: not UTF-8 text", self.label(rel)))?;
        self.cache
            .borrow_mut()
            .insert(rel.to_string(), text.clone());
        Ok(text)
    }
}

/// Read a project's values from `repo` (its `sub` folder) through `gh`.
pub fn read(
    gh: &dyn Gh,
    repo: &RepoRef,
    layout: &super::Layout,
) -> Result<(super::Read, String), String> {
    let files = RemoteFiles::open(gh, repo)?;
    let read = super::read_files(&files, &repo.sub, layout).map_err(|e| format!("{e:#}"))?;
    Ok((read, files.r#ref.clone()))
}

/// A stand-in `gh` with canned answers, for tests (unit and view).
pub mod fake {
    use super::*;
    use std::sync::Mutex;

    /// Answers by API path; a path it has no answer for is a 404. Every
    /// call is recorded.
    #[derive(Default)]
    pub struct FakeGh {
        pub answers: HashMap<String, Result<String, GhError>>,
        pub calls: Mutex<Vec<String>>,
    }

    impl FakeGh {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn with(mut self, path: &str, body: &str) -> Self {
            self.answers.insert(path.to_string(), Ok(body.to_string()));
            self
        }

        pub fn failing(mut self, path: &str, e: GhError) -> Self {
            self.answers.insert(path.to_string(), Err(e));
            self
        }

        /// A repo with these files (`path → text`) on branch `main`:
        /// the repo, its tree, and each file's contents (base64 with
        /// newlines, as GitHub sends it).
        pub fn repo(mut self, owner: &str, repo: &str, files: &[(&str, &str)]) -> Self {
            self = self.with(
                &repo_path(owner, repo),
                r#"{"default_branch":"main","private":true}"#,
            );
            let mut entries = Vec::new();
            let mut dirs = BTreeSet::new();
            for (p, text) in files {
                entries.push(serde_json::json!({"path": p, "type": "blob", "mode": "100644"}));
                let mut q = *p;
                while let Some((parent, _)) = q.rsplit_once('/') {
                    dirs.insert(parent.to_string());
                    q = parent;
                }
                let b64 = encode_base64(text.as_bytes());
                let wrapped: Vec<String> = b64
                    .as_bytes()
                    .chunks(60)
                    .map(|c| String::from_utf8_lossy(c).into_owned())
                    .collect();
                self = self.with(
                    &contents_path(owner, repo, p, "main"),
                    &serde_json::json!({
                        "type": "file",
                        "encoding": "base64",
                        "content": format!("{}\n", wrapped.join("\n")),
                    })
                    .to_string(),
                );
            }
            for d in &dirs {
                entries.push(serde_json::json!({"path": d, "type": "tree"}));
            }
            self.with(
                &tree_path(owner, repo, "main"),
                &serde_json::json!({"sha": "0", "tree": entries, "truncated": false}).to_string(),
            )
        }

        pub fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl Gh for FakeGh {
        fn api(&self, _host: &str, path: &str) -> Result<String, GhError> {
            self.calls.lock().unwrap().push(path.to_string());
            self.answers
                .get(path)
                .cloned()
                .unwrap_or(Err(GhError::NotFound))
        }
    }

    /// Standard base64 with padding.
    pub fn encode_base64(b: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in b.chunks(3) {
            let n = chunk.len();
            let v = (u32::from(chunk[0]) << 16)
                | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
                | u32::from(*chunk.get(2).unwrap_or(&0));
            for i in 0..4 {
                if i <= n {
                    out.push(T[((v >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{FakeGh, encode_base64};
    use super::*;
    use crate::config::GitopsConfig;
    use crate::gitops::{Layout, LayoutOverride, files::Found, files::find_folder};

    fn layout() -> Layout {
        Layout::new(&GitopsConfig::default(), &LayoutOverride::default())
    }

    fn acme(sub: &str, rf: Option<&str>) -> RepoRef {
        RepoRef {
            host: "github.com".into(),
            owner: "acme".into(),
            repo: "gitops".into(),
            r#ref: rf.map(String::from),
            sub: sub.into(),
        }
    }

    const FILES: &[(&str, &str)] = &[
        ("README.md", "# ops\n"),
        (
            "apps/svc-a/values.yaml",
            "svc:\n  environmentVars:\n    SVC_A_HOST: base.example.test\n    SHARED: base\n",
        ),
        (
            "apps/svc-a/envs/dit/values.yaml",
            "svc:\n  environmentVars:\n    SHARED: dit-value-that-is-long-enough-to-wrap-the-base64-line-once\n",
        ),
        (
            "apps/svc-a/envs/prod/values.yaml",
            "svc:\n  environmentVars:\n    SHARED: prod\n",
        ),
        ("apps/svc-b/values.yaml", "environmentVars: {B: 1}\n"),
        (
            "apps/svc-b/envs/dit/values.yaml",
            "environmentVars: {B: 2}\n",
        ),
    ];

    #[test]
    fn base64_round_trips_with_newlines() {
        for s in ["", "a", "ab", "abc", "abcd", "héllo: wörld\n"] {
            let e = encode_base64(s.as_bytes());
            let wrapped = e
                .as_bytes()
                .chunks(3)
                .map(|c| String::from_utf8_lossy(c).into_owned())
                .collect::<Vec<_>>()
                .join("\n");
            assert_eq!(base64_decode(&wrapped).unwrap(), s.as_bytes(), "{s}");
        }
        assert_eq!(base64_decode("!!"), None);
    }

    #[test]
    fn a_repo_is_read_from_its_tree_and_only_the_files_needed() {
        let gh = FakeGh::new().repo("acme", "gitops", FILES);
        let files = RemoteFiles::open(&gh, &acme("", None)).unwrap();
        assert_eq!(files.r#ref, "main");
        assert_eq!(
            find_folder(&files, "", &["SVC_A".into()], &layout()),
            Found::Folder("apps/svc-a".into())
        );
        let r = crate::gitops::read_files(&files, "apps/svc-a", &layout()).unwrap();
        assert_eq!(
            r.env("dit").unwrap().vars,
            vec![
                ("SVC_A_HOST".into(), "base.example.test".into()),
                (
                    "SHARED".into(),
                    "dit-value-that-is-long-enough-to-wrap-the-base64-line-once".into()
                )
            ]
        );
        assert_eq!(r.envs.len(), 2);
        assert_eq!(
            r.dir,
            PathBuf::from("https://github.com/acme/gitops/tree/main/apps/svc-a")
        );
        let calls = gh.calls();
        assert_eq!(calls[0], "repos/acme/gitops");
        assert_eq!(calls[1], "repos/acme/gitops/git/trees/main?recursive=1");
        // Then the three values files of svc-a, nothing of svc-b, no
        // README.
        assert_eq!(calls.len(), 5, "{calls:?}");
        assert!(
            calls[2..].iter().all(|c| c.contains("apps/svc-a/")),
            "{calls:?}"
        );
    }

    #[test]
    fn a_truncated_tree_is_listed_folder_by_folder() {
        let full = FakeGh::new().repo("acme", "gitops", FILES);
        let mut gh = FakeGh::new();
        for (k, v) in &full.answers {
            gh.answers.insert(k.clone(), v.clone());
        }
        // The tree is cut short: only the README.
        gh = gh.with(
            &tree_path("acme", "gitops", "main"),
            r#"{"tree":[{"path":"README.md","type":"blob"}],"truncated":true}"#,
        );
        let dir = |p: &str, entries: &[(&str, &str)]| {
            let v: Vec<_> = entries
                .iter()
                .map(|(n, t)| serde_json::json!({"name": n, "path": crate::gitops::files::join(p, n), "type": t}))
                .collect();
            (
                contents_path("acme", "gitops", p, "main"),
                serde_json::Value::Array(v).to_string(),
            )
        };
        for (p, body) in [
            dir("", &[("README.md", "file"), ("apps", "dir")]),
            dir("apps", &[("svc-a", "dir"), ("svc-b", "dir")]),
            dir("apps/svc-a", &[("values.yaml", "file"), ("envs", "dir")]),
            dir("apps/svc-a/envs", &[("dit", "dir"), ("prod", "dir")]),
            dir("apps/svc-a/envs/dit", &[("values.yaml", "file")]),
            dir("apps/svc-a/envs/prod", &[("values.yaml", "file")]),
            dir("apps/svc-b", &[("values.yaml", "file")]),
        ] {
            gh = gh.with(&p, &body);
        }
        let files = RemoteFiles::open(&gh, &acme("", None)).unwrap();
        assert!(files.truncated);
        assert_eq!(
            find_folder(&files, "", &["svc-a".into()], &layout()),
            Found::Folder("apps/svc-a".into())
        );
        let r = crate::gitops::read_files(&files, "apps/svc-a", &layout()).unwrap();
        assert_eq!(
            r.envs.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["dit", "prod"]
        );
    }

    #[test]
    fn each_failure_is_one_line_that_says_what_to_do() {
        let a = acme("", None);
        let missing = GhCli { bin: None };
        let e = RemoteFiles::open(&missing, &a).err().unwrap();
        assert!(
            e.contains("gh (GitHub's command line) is not installed"),
            "{e}"
        );
        assert!(e.contains("local folder"), "{e}");

        let gh = FakeGh::new().failing(&repo_path("acme", "gitops"), GhError::LoggedOut);
        let e = RemoteFiles::open(&gh, &a).err().unwrap();
        assert!(
            e.contains(
                "gh is not logged in to github.com. Run gh auth login --hostname github.com"
            ),
            "{e}"
        );

        let e = RemoteFiles::open(&FakeGh::new(), &a).err().unwrap();
        assert!(
            e.contains("acme/gitops on github.com: not found, or no access"),
            "{e}"
        );

        let gh = FakeGh::new().repo("acme", "gitops", FILES);
        let e = RemoteFiles::open(&gh, &acme("", Some("nope")))
            .err()
            .unwrap();
        assert!(e.contains("no branch `nope`"), "{e}");

        let gh = FakeGh::new().failing(&repo_path("acme", "gitops"), GhError::TimedOut);
        let e = RemoteFiles::open(&gh, &a).err().unwrap();
        assert!(e.contains("no answer in 30 s"), "{e}");

        // gh's own words, any URL cut out.
        assert_eq!(
            classify(
                Some(1),
                "error connecting to https://x:tok@github.example.test\n"
            ),
            GhError::Failed("error connecting to".into())
        );
        assert_eq!(
            classify(
                Some(4),
                "To get started with GitHub CLI, please run:  gh auth login"
            ),
            GhError::LoggedOut
        );
        assert_eq!(
            classify(Some(1), "gh: Not Found (HTTP 404)"),
            GhError::NotFound
        );
    }

    #[test]
    fn api_paths_are_encoded() {
        assert_eq!(
            tree_path("acme", "gitops", "rel/2"),
            "repos/acme/gitops/git/trees/rel%2F2?recursive=1"
        );
        assert_eq!(
            contents_path("acme", "gitops", "apps/svc a/values.yaml", "main"),
            "repos/acme/gitops/contents/apps/svc%20a/values.yaml?ref=main"
        );
        assert_eq!(
            contents_path("acme", "gitops", "", "main"),
            "repos/acme/gitops/contents?ref=main"
        );
    }
}
