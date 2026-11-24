//! What `Import file…` offers (3.9.0): files and folders in `~/Downloads`
//! and `~/Desktop` that `kludge http import` takes, changed in the last 30
//! days. Shallow (the folder and one level below), hidden entries
//! skipped, capped, newest first. Run on a thread; nothing is read but
//! directory entries, their times and the first 8 KiB of a `.json` or
//! `.yaml` (whether it looks like an export `http import` takes), or
//! (3.37.0) of a `.sh`, `.curl` or `.txt` (whether it is a curl command).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Older than this is not offered.
pub const RECENT: Duration = Duration::from_secs(30 * 24 * 3600);
/// Entries looked at, at most, over all the folders.
const MAX_SEEN: usize = 5000;
/// Candidates kept, at most.
pub const MAX_KEPT: usize = 200;

/// What a candidate looks like it is (from its name, or `bruno.json`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `*.json`: a Postman v2.1 or Insomnia v4 export (or OpenAPI as JSON).
    Json,
    /// `*.yaml` / `*.yml`: OpenAPI 3.
    Yaml,
    Har,
    /// A folder with a `bruno.json`.
    Bruno,
    /// 3.37.0: a `.sh`, `.curl` or `.txt` file holding a curl command
    /// (Kludge 8.9.0 makes a flow of an executeFlow / previewWorkflow one,
    /// never a request; an older Kludge a request in `curl`).
    Curl,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Json => "Postman, Insomnia",
            Kind::Yaml => "OpenAPI",
            Kind::Har => "HAR",
            Kind::Bruno => "Bruno folder",
            Kind::Curl => "curl command",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub path: PathBuf,
    pub kind: Kind,
    pub modified: SystemTime,
}

/// The kind of `path` when `http import` takes it (`is_dir`: it is a
/// folder).
pub fn kind_of(path: &Path, is_dir: bool) -> Option<Kind> {
    if is_dir {
        return path.join("bruno.json").is_file().then_some(Kind::Bruno);
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    // JSON and YAML are everywhere: only those whose start says what
    // `http import` takes.
    match ext.as_str() {
        "json" => sniff(path, &JSON_MARKS).then_some(Kind::Json),
        "yaml" | "yml" => sniff(path, &["openapi:"]).then_some(Kind::Yaml),
        "har" => Some(Kind::Har),
        "sh" | "curl" | "txt" => starts_curl(path).then_some(Kind::Curl),
        _ => None,
    }
}

/// What the start of a Postman v2.1, Insomnia v4, OpenAPI 3 (as JSON) or
/// HAR (as JSON) export has.
const JSON_MARKS: [&str; 4] = [
    "getpostman.com",
    "\"__export_format\"",
    "\"openapi\"",
    "\"log\"",
];

/// Whether `path` starts with a curl command, as Kludge detects one:
/// `curl` then a space, a tab or a line continuation; a leading `$ `
/// allowed.
fn starts_curl(path: &Path) -> bool {
    use std::io::Read;
    let mut head = Vec::new();
    if std::fs::File::open(path)
        .and_then(|f| f.take(SNIFF).read_to_end(&mut head))
        .is_err()
    {
        return false;
    }
    let head = String::from_utf8_lossy(&head);
    let t = head.trim_start();
    let t = t.strip_prefix("$ ").unwrap_or(t);
    t.strip_prefix("curl")
        .is_some_and(|rest| rest.starts_with([' ', '\t', '\\']))
}

/// How much of a file `sniff` reads.
const SNIFF: u64 = 8 * 1024;

/// Whether the first `SNIFF` bytes of `path` have one of `marks`.
fn sniff(path: &Path, marks: &[&str]) -> bool {
    use std::io::Read;
    let mut head = Vec::new();
    let read = std::fs::File::open(path).and_then(|f| f.take(SNIFF).read_to_end(&mut head));
    if read.is_err() {
        return false;
    }
    let head = String::from_utf8_lossy(&head);
    marks.iter().any(|m| head.contains(m))
}

/// The candidates under `roots`, changed after `now - RECENT`, newest
/// first. A Bruno folder is offered as a whole, never what is inside it.
pub fn scan(roots: &[PathBuf], now: SystemTime) -> Vec<Candidate> {
    let since = now.checked_sub(RECENT).unwrap_or(SystemTime::UNIX_EPOCH);
    let mut out = Vec::new();
    let mut seen = 0;
    for root in roots {
        walk(root, 1, since, &mut seen, &mut out);
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.modified));
    out.truncate(MAX_KEPT);
    out
}

fn walk(dir: &Path, depth: usize, since: SystemTime, seen: &mut usize, out: &mut Vec<Candidate>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        *seen += 1;
        if *seen > MAX_SEEN {
            return;
        }
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        // Symlinks are not followed (`file_type` does not).
        let Ok(ft) = e.file_type() else { continue };
        let path = e.path();
        let is_dir = ft.is_dir();
        if !is_dir && !ft.is_file() {
            continue;
        }
        if let Some(kind) = kind_of(&path, is_dir) {
            // A Bruno folder's time is its newest of the folder and bruno.json.
            let modified = [
                e.metadata().and_then(|m| m.modified()).ok(),
                (kind == Kind::Bruno)
                    .then(|| std::fs::metadata(path.join("bruno.json")).and_then(|m| m.modified()))
                    .and_then(Result::ok),
            ]
            .into_iter()
            .flatten()
            .max();
            if let Some(m) = modified
                && m >= since
            {
                out.push(Candidate {
                    path: path.clone(),
                    kind,
                    modified: m,
                });
            }
            continue;
        }
        if is_dir && depth < 2 && !name.ends_with(".app") {
            walk(&path, depth + 1, since, seen, out);
        }
    }
}

/// `~` and `~/…` in what was typed, from `home`.
pub fn expand(typed: &str, home: Option<&Path>) -> PathBuf {
    match (typed.strip_prefix('~'), home) {
        (Some(""), Some(h)) => h.to_path_buf(),
        (Some(rest), Some(h)) if rest.starts_with('/') => h.join(&rest[1..]),
        _ => PathBuf::from(typed),
    }
}

/// `path` with `home` written `~`.
pub fn shorten(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// `today`, `yesterday`, `5 d ago`.
pub fn age_words(modified: SystemTime, now: SystemTime) -> String {
    let days = now
        .duration_since(modified)
        .map_or(0, |d| d.as_secs() / 86_400);
    match days {
        0 => "today".into(),
        1 => "yesterday".into(),
        n => format!("{n} d ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh scratch folder under the system temp dir.
    pub fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pluck-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A file `age_days` old, with a start like what its name says.
    fn touch(p: &Path, age_days: u64) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let name = p.file_name().unwrap().to_string_lossy();
        let body = if name.starts_with("plain") {
            r#"{"just": "data"}"#
        } else if name.ends_with(".json") {
            r#"{"info": {"schema": "https://schema.getpostman.com/json/collection/v2.1.0/"}}"#
        } else if name.ends_with(".yaml") || name.ends_with(".yml") {
            "openapi: 3.0.0\n"
        } else if name.starts_with("flow") {
            "$ curl -X POST https://h.test/api/v1/executeFlow/abc -d '{}'\n"
        } else {
            "{}"
        };
        std::fs::write(p, body).unwrap();
        let t = SystemTime::now() - Duration::from_secs(age_days * 86_400);
        let f = std::fs::File::options().write(true).open(p).unwrap();
        f.set_modified(t).unwrap();
    }

    #[test]
    fn importable_recent_shallow_newest_first() {
        let d = scratch("scan");
        let dl = d.join("Downloads");
        let desk = d.join("Desktop");
        touch(&dl.join("postman.json"), 2);
        touch(&dl.join("api.yaml"), 1);
        touch(&dl.join("old.har"), 40);
        touch(&dl.join("notes.txt"), 0);
        touch(&dl.join("flow.sh"), 4);
        touch(&dl.join("plain.json"), 0);
        touch(&dl.join("plain.yaml"), 0);
        touch(&dl.join(".hidden.json"), 0);
        touch(&dl.join("sub/deep.yml"), 3);
        touch(&dl.join("sub/deeper/too-deep.json"), 0);
        touch(&desk.join("bruno-col/bruno.json"), 0);
        touch(&desk.join("bruno-col/ping.json"), 0);
        touch(&desk.join("x.HAR"), 5);
        let got = scan(
            &[dl.clone(), desk.clone(), d.join("nope")],
            SystemTime::now(),
        );
        let names: Vec<(String, Kind)> = got
            .iter()
            .map(|c| (shorten(&c.path, Some(&d)), c.kind))
            .collect();
        assert_eq!(
            names,
            [
                ("~/Desktop/bruno-col".to_string(), Kind::Bruno),
                ("~/Downloads/api.yaml".to_string(), Kind::Yaml),
                ("~/Downloads/postman.json".to_string(), Kind::Json),
                ("~/Downloads/sub/deep.yml".to_string(), Kind::Yaml),
                ("~/Downloads/flow.sh".to_string(), Kind::Curl),
                ("~/Desktop/x.HAR".to_string(), Kind::Har),
            ]
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn tilde_paths_and_ages() {
        let h = Path::new("/Users/me");
        assert_eq!(expand("~", Some(h)), PathBuf::from("/Users/me"));
        assert_eq!(
            expand("~/Downloads/a.json", Some(h)),
            PathBuf::from("/Users/me/Downloads/a.json")
        );
        assert_eq!(expand("~bob/x", Some(h)), PathBuf::from("~bob/x"));
        assert_eq!(expand("/tmp/x", Some(h)), PathBuf::from("/tmp/x"));
        assert_eq!(
            shorten(Path::new("/Users/me/Desktop/a"), Some(h)),
            "~/Desktop/a"
        );
        assert_eq!(shorten(Path::new("/opt/a"), Some(h)), "/opt/a");
        let now = SystemTime::now();
        assert_eq!(age_words(now, now), "today");
        assert_eq!(
            age_words(now - Duration::from_secs(86_400 * 3), now),
            "3 d ago"
        );
    }
}
