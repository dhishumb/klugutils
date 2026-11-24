//! The Artifactory source against a fake Artifactory: a small HTTP server
//! on 127.0.0.1 that answers ping, version, AQL (or 403 to it; a query
//! naming repositories' paths gets only their files), the trash can's
//! file list (whole, or one repository's folder) and properties, a
//! target's storage info and restore (202, 404, 409), and checks that
//! every call but ping carried Basic auth with the fake login. It serves
//! under `/artifactory/` as a JFrog Platform host does, or under another
//! mount (`/` for an API at the root): anything outside it is a 404. The real `/usr/bin/curl` talks to it, so the
//! curl config on stdin is exercised end to end. No real host is ever
//! contacted, and the login is the fake `user1` / `fake-pass`, saved in a
//! scratch dir with a fixed key, never `~/.pluck`.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;

use base64::Engine;

use super::*;

const AQL: &str = include_str!("../testdata/artifactory-aql.json");
const STORAGE_LIST: &str = include_str!("../testdata/artifactory-storage-list.json");
const PROPERTIES: &str = include_str!("../testdata/artifactory-properties.json");
const VERSION: &str = include_str!("../testdata/artifactory-version.json");
const AQL_403: &str = include_str!("../testdata/artifactory-aql-403.json");
const RESTORE_404: &str = include_str!("../testdata/artifactory-restore-404.json");
const UNAUTHORIZED: &str = include_str!("../testdata/artifactory-401.json");

const KEY: [u8; 32] = [3u8; 32];
const ALIAS: &str = "xxx-xxxxxxx-";

/// A request the fake saw.
#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    /// After `/artifactory/`, percent-decoded, with its query.
    pub path: String,
    /// The Basic auth's user ID when it matched the fake login.
    pub authed: bool,
    pub auth_header: Option<String>,
    pub body: String,
}

pub struct FakeState {
    /// What is in the trash can: AQL result items.
    pub items: Vec<serde_json::Value>,
    /// `repo/path` files that exist outside the trash can.
    pub targets: Vec<String>,
    pub aql_refused: bool,
    /// A restore's status by file name, instead of the real behaviour.
    pub statuses: HashMap<String, u16>,
    pub login: (String, String),
    pub seen: Vec<Seen>,
    /// Where the API is served: `/artifactory/`, or `/` at the root.
    pub mount: String,
}

pub struct FakeArtifactory {
    pub base: String,
    pub state: Arc<Mutex<FakeState>>,
}

fn lock(s: &Mutex<FakeState>) -> std::sync::MutexGuard<'_, FakeState> {
    s.lock().unwrap_or_else(|p| p.into_inner())
}

/// `%XX` decoded (the paths a client sends).
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn trash_path(item: &serde_json::Value) -> String {
    format!(
        "{}/{}",
        item["path"].as_str().unwrap_or(""),
        item["name"].as_str().unwrap_or("")
    )
}

impl FakeArtifactory {
    pub fn start() -> FakeArtifactory {
        FakeArtifactory::start_at("/artifactory/")
    }

    /// Served under `mount` (`/artifactory/`, `/`); `base` is the host and
    /// that mount.
    pub fn start_at(mount: &str) -> FakeArtifactory {
        let items = serde_json::from_str::<serde_json::Value>(AQL).unwrap()["results"]
            .as_array()
            .unwrap()
            .clone();
        let state = Arc::new(Mutex::new(FakeState {
            items,
            targets: Vec::new(),
            aql_refused: false,
            statuses: HashMap::new(),
            login: ("user1".into(), "fake-pass".into()),
            seen: Vec::new(),
            mount: mount.to_string(),
        }));
        let l = TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1");
        let port = l.local_addr().unwrap().port();
        let st = state.clone();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let st = st.clone();
                std::thread::spawn(move || serve(c, &st));
            }
        });
        FakeArtifactory {
            base: format!("http://127.0.0.1:{port}{}", mount.trim_end_matches('/')),
            state,
        }
    }

    /// The host alone, `http://127.0.0.1:<port>` (no mount).
    pub fn host(&self) -> String {
        let at = self.base.find("://").map_or(0, |i| i + 3);
        match self.base[at..].find('/') {
            Some(i) => self.base[..at + i].to_string(),
            None => self.base.clone(),
        }
    }

    pub fn seen(&self) -> Vec<Seen> {
        lock(&self.state).seen.clone()
    }

    /// The requests whose path starts with `p`.
    pub fn calls(&self, p: &str) -> Vec<Seen> {
        self.seen()
            .into_iter()
            .filter(|s| s.path.starts_with(p))
            .collect()
    }
}

fn serve(mut c: TcpStream, st: &Mutex<FakeState>) {
    let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        match c.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or("").split_whitespace();
    let method = first.next().unwrap_or("").to_string();
    let target = first.next().unwrap_or("").to_string();
    let mut len = 0;
    let mut auth = None;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => len = v.trim().parse().unwrap_or(0),
                "authorization" => auth = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    let mut body = buf[head_end..].to_vec();
    while body.len() < len {
        match c.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    let body = String::from_utf8_lossy(&body).into_owned();
    let mount = lock(st).mount.clone();
    let (status, answer) = match target.strip_prefix(mount.as_str()) {
        Some(rest) => answer(st, &method, &decode(rest), auth.as_deref(), &body),
        None => {
            // Not under the API's mount: a web server's 404.
            lock(st).seen.push(Seen {
                method: method.clone(),
                path: format!("outside {target}"),
                authed: false,
                auth_header: auth.clone(),
                body: body.clone(),
            });
            (404, "<html><body>Not Found</body></html>".to_string())
        }
    };
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Status",
    };
    let _ = c.write_all(
        format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
            answer.len()
        )
        .as_bytes(),
    );
}

fn answer(
    st: &Mutex<FakeState>,
    method: &str,
    path: &str,
    auth: Option<&str>,
    body: &str,
) -> (u16, String) {
    let mut s = lock(st);
    let want = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", s.login.0, s.login.1))
    );
    let authed = auth == Some(want.as_str());
    s.seen.push(Seen {
        method: method.to_string(),
        path: path.to_string(),
        authed,
        auth_header: auth.map(str::to_string),
        body: body.to_string(),
    });
    let (p, query) = path.split_once('?').unwrap_or((path, ""));
    if (method, p) == ("GET", "api/system/ping") {
        return (200, "OK".into());
    }
    if !authed {
        return (401, UNAUTHORIZED.into());
    }
    match (method, p) {
        ("GET", "api/system/version") => (200, VERSION.into()),
        ("POST", "api/search/aql") if s.aql_refused => (403, AQL_403.into()),
        ("POST", "api/search/aql") => {
            // A query naming `"path":{"$match":"<repo>/*"}` gets only the
            // files under those repositories.
            let repos: Vec<String> = body
                .split("\"path\":{\"$match\":\"")
                .skip(1)
                .filter_map(|s| s.split_once("/*\"").map(|(r, _)| r.to_string()))
                .collect();
            let results: Vec<serde_json::Value> = if body.contains("pluck-connection-test") {
                Vec::new()
            } else {
                s.items
                    .iter()
                    .filter(|i| {
                        let p = i["path"].as_str().unwrap_or("");
                        repos.is_empty()
                            || repos
                                .iter()
                                .any(|r| p == r || p.starts_with(&format!("{r}/")))
                    })
                    .cloned()
                    .collect()
            };
            let n = results.len();
            (
                200,
                serde_json::json!({"results": results, "range": {"start_pos": 0, "end_pos": n, "total": n}})
                    .to_string(),
            )
        }
        ("GET", "api/storage/auto-trashcan") if query.contains("list") => {
            let files: Vec<serde_json::Value> = s
                .items
                .iter()
                .map(|i| {
                    serde_json::json!({
                        "uri": format!("/{}", trash_path(i)),
                        "size": i["size"],
                        "lastModified": i["created"],
                        "folder": false,
                        "sha1": "0000000000000000000000000000000000000000",
                    })
                })
                .collect();
            (
                200,
                serde_json::json!({"uri": "x", "created": "2024-03-12T10:01:13.554Z", "files": files})
                    .to_string(),
            )
        }
        ("GET", "api/storage/auto-trashcan") => (
            200,
            r#"{"repo":"auto-trashcan","path":"/","children":[{"uri":"/pypi-local","folder":true}]}"#
                .into(),
        ),
        ("GET", p) if p.starts_with("api/storage/auto-trashcan/") && query == "properties" => {
            let tp = &p["api/storage/auto-trashcan/".len()..];
            match s.items.iter().find(|i| trash_path(i) == tp) {
                Some(i) => {
                    let props: serde_json::Map<String, serde_json::Value> = i["properties"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|p| {
                            (
                                p["key"].as_str().unwrap_or("").to_string(),
                                serde_json::json!([p["value"]]),
                            )
                        })
                        .collect();
                    if props.is_empty() {
                        (404, RESTORE_404.into())
                    } else {
                        (200, serde_json::json!({"properties": props, "uri": "x"}).to_string())
                    }
                }
                None => (404, RESTORE_404.into()),
            }
        }
        // A repository's folder in the trash can: listed (uris relative to
        // it), or looked at; a 404 when nothing from it is there.
        ("GET", p) if p.starts_with("api/storage/auto-trashcan/") => {
            let repo = &p["api/storage/auto-trashcan/".len()..];
            let under: Vec<&serde_json::Value> = s
                .items
                .iter()
                .filter(|i| {
                    let p = i["path"].as_str().unwrap_or("");
                    p == repo || p.starts_with(&format!("{repo}/"))
                })
                .collect();
            if under.is_empty() {
                return (404, RESTORE_404.into());
            }
            if !query.contains("list") {
                return (200, format!(r#"{{"repo":"auto-trashcan","path":"/{repo}"}}"#));
            }
            let files: Vec<serde_json::Value> = under
                .iter()
                .map(|i| {
                    serde_json::json!({
                        "uri": format!("/{}", &trash_path(i)[repo.len() + 1..]),
                        "size": i["size"],
                        "lastModified": i["created"],
                        "folder": false,
                    })
                })
                .collect();
            (
                200,
                serde_json::json!({"uri": "x", "created": "2024-03-12T10:01:13.554Z", "files": files})
                    .to_string(),
            )
        }
        ("GET", p) if p.starts_with("api/storage/") => {
            let t = &p["api/storage/".len()..];
            if s.targets.iter().any(|x| x == t) {
                (200, format!(r#"{{"path":"/{t}"}}"#))
            } else {
                (404, RESTORE_404.into())
            }
        }
        ("POST", p) if p.starts_with("api/trash/restore/") => {
            let from = p["api/trash/restore/".len()..].to_string();
            let to = query.strip_prefix("to=").unwrap_or("").to_string();
            let name = from.rsplit('/').next().unwrap_or("").to_string();
            if let Some(&code) = s.statuses.get(&name) {
                return (code, format!(r#"{{"errors":[{{"status":{code},"message":"fake {code}"}}]}}"#));
            }
            match s.items.iter().position(|i| trash_path(i) == from) {
                Some(at) => {
                    s.items.remove(at);
                    s.targets.push(to);
                    (202, "Successfully restored trash items".into())
                }
                None => (404, RESTORE_404.into()),
            }
        }
        _ => (404, RESTORE_404.into()),
    }
}

/// `/usr/bin/curl`, which every test here needs (macOS has it).
fn curl() -> Option<PathBuf> {
    let p = PathBuf::from("/usr/bin/curl");
    crate::command::is_executable(&p).then_some(p)
}

pub fn waker() -> Waker {
    Arc::new(|| {})
}

/// A source on `fake` with the alias, its login store in a scratch dir
/// (with the fake login saved when `login`), through `curl`.
pub fn source_on(
    fake: &FakeArtifactory,
    name: &str,
    login: bool,
    curl: PathBuf,
) -> (ArtifactorySource, PathBuf) {
    let dir = crate::paths::test_dir(&format!("artifactory-{name}"));
    let store = Store::at(dir.join(creds::FILE), KEY);
    if login {
        store
            .save(&Creds {
                user: "user1".into(),
                password: "fake-pass".into(),
            })
            .unwrap();
    }
    let mut a = ArtifactorySource::with_parts(Arc::new(api::Curl(curl)), store);
    a.set_config(&fake.base, "", ALIAS);
    (a, dir)
}

/// Visit `path` until `done` holds (5 s at most).
pub fn settle(
    a: &mut ArtifactorySource,
    path: &[usize],
    done: impl Fn(&ArtifactorySource) -> bool,
) {
    let w = waker();
    let t = Instant::now();
    loop {
        a.visit(path, "", &w);
        if done(a) || t.elapsed() > Duration::from_secs(5) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn texts(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| match r {
            Row::Node {
                text, hint, dim, ..
            } => {
                if *dim {
                    format!("({hint})")
                } else {
                    text.clone()
                }
            }
            _ => panic!("artifactory rows are nodes"),
        })
        .collect()
}

/// The row whose text is `text`.
fn named<'a>(rows: &'a [Row], text: &str) -> &'a Row {
    rows.iter()
        .find(|r| matches!(r, Row::Node { text: t, .. } if t == text))
        .unwrap_or_else(|| panic!("no {text:?} row in {:?}", texts(rows)))
}

fn hint(r: &Row) -> &str {
    match r {
        Row::Node { hint, .. } => hint,
        _ => "",
    }
}

fn tag(r: &Row) -> &str {
    match r {
        Row::Node { tag, .. } => tag,
        _ => "",
    }
}

fn id(r: &Row) -> u64 {
    match r {
        Row::Node { id, .. } => *id,
        _ => INFO_ID,
    }
}

fn loaded(a: &ArtifactorySource) -> bool {
    !texts(&a.rows_at(&[], 0, ""))
        .iter()
        .any(|t| t.contains("loading"))
        && a.login != Login::Asking
        && a.login != Login::Unknown
}

/// The top level once listed.
fn top(a: &mut ArtifactorySource) -> Vec<Row> {
    settle(a, &[], loaded);
    a.rows_at(&[], 0, "")
}

/// The status lines until one matches `want`.
fn status_until(a: &mut ArtifactorySource, want: &str) -> String {
    let t = Instant::now();
    let mut all = Vec::new();
    while t.elapsed() < Duration::from_secs(5) {
        a.visit(&[], "", &waker());
        if let Some(s) = a.take_status() {
            if s.contains(want) {
                return s;
            }
            all.push(s);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no status with {want:?}; got {all:?}");
}

#[test]
fn the_fixtures_read_as_trash_files_and_group_by_package_and_version() {
    let files = api::parse_aql(AQL).unwrap();
    assert_eq!(files.len(), 13);
    let whl = &files[1];
    assert_eq!(
        whl.trash_path,
        "pypi-local/xxx-xxxxxxx-billing/2.4.1/xxx_xxxxxxx_billing-2.4.1-py3-none-any.whl"
    );
    assert_eq!(whl.repo, "pypi-local");
    assert_eq!(
        whl.target(),
        "pypi-local/xxx-xxxxxxx-billing/2.4.1/xxx_xxxxxxx_billing-2.4.1-py3-none-any.whl"
    );
    assert_eq!(whl.deleted_ms, Some(1_762_178_532_480));
    assert_eq!(whl.deleted_by.as_deref(), Some("user1"));
    assert_eq!(whl.size, Some(18734));
    // No trash.* properties: the copy's created time, nobody named.
    let legacy = files.iter().find(|f| f.name.contains("legacy")).unwrap();
    assert_eq!(
        legacy.deleted_ms,
        api::parse_time("2025-08-01T10:00:00.000Z")
    );
    assert_eq!(legacy.deleted_by, None);

    let aliases = names::aliases(ALIAS);
    let (kept, skipped) = api::keep_alias(files, &aliases);
    assert_eq!(skipped, 1, "the .asc under the alias");
    assert!(
        !kept.iter().any(|f| f.name.contains("xxxxxxx2")),
        "matched AQL's wildcard, not the alias"
    );
    let packages = group(kept);
    let names: Vec<&str> = packages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "xxx-xxxxxxx-auth-client",
            "xxx-xxxxxxx-billing",
            "xxx-xxxxxxx-legacy",
            "xxx-xxxxxxx-scheduler"
        ],
        "newest deletion first"
    );
    // Deleted from the prereleases repository, and going back there.
    let pre = &packages[3].versions[0];
    assert_eq!(pre.key.repo, "pypi-prereleases-local");
    assert_eq!(
        pre.files[0].0.target(),
        "pypi-prereleases-local/xxx-xxxxxxx-scheduler/0.3.0.dev2/xxx-xxxxxxx-scheduler-0.3.0.dev2.tar.gz"
    );
    let billing = &packages[1];
    let rows: Vec<String> = billing
        .versions
        .iter()
        .map(|v| format!("{} {} {}", v.key.version, v.key.repo, v.files_words()))
        .collect();
    assert_eq!(
        rows,
        [
            "2.4.1 pypi-local tar.gz · whl",
            "2.4.0 pypi-release whl only (no tar.gz)",
            "2.4.0 pypi-local tar.gz · whl",
            "2.3.0rc1 pypi-local whl only (no tar.gz)",
        ]
    );
    assert_eq!(billing.versions[0].deleted_ms, Some(1_762_178_532_480));
    assert_eq!(
        billing.versions[2].deleted_by.as_deref(),
        Some("ci-cleanup")
    );
    // The sdist (dashes) and the wheel (underscores) of the PEP 625 auth
    // client are one version.
    assert_eq!(packages[0].versions.len(), 1);
    assert_eq!(packages[0].versions[0].files.len(), 2);
}

#[test]
fn the_storage_list_and_properties_read_as_trash_files() {
    let files = api::parse_storage_list(STORAGE_LIST, "").unwrap();
    assert_eq!(files.len(), 13, "folders skipped");
    let f = &files[1];
    assert_eq!(f.repo, "pypi-local");
    assert_eq!(
        f.path,
        "xxx-xxxxxxx-billing/2.4.1/xxx_xxxxxxx_billing-2.4.1-py3-none-any.whl"
    );
    assert_eq!(f.deleted_ms, api::parse_time("2025-11-03T14:02:12.480Z"));
    let props = api::parse_properties(PROPERTIES).unwrap();
    let get = |k: &str| props.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    assert_eq!(get("trash.time"), Some("1762178532480"));
    assert_eq!(get("trash.deletedBy"), Some("user1"));
    assert_eq!(get("trash.originalRepository"), Some("pypi-local"));
}

#[test]
fn unconfigured_and_without_a_login_it_says_what_to_set() {
    let Some(curl) = curl() else {
        return;
    };
    let fake = FakeArtifactory::start();
    let (mut a, dir) = source_on(&fake, "unset", false, curl);
    a.set_config("", "", "");
    let rows = top(&mut a);
    assert_eq!(
        texts(&rows),
        [
            "Set the base URL and package prefixes in Settings",
            "Set credentials",
            "Test connection",
            "Refresh",
            "Help"
        ]
    );
    assert!(
        hint(&rows[0])
            .contains("Base URL (artifactory_url) and Package prefixes (artifactory_alias)"),
        "{}",
        hint(&rows[0])
    );
    assert!(hint(&rows[0]).contains("artifactory.example.com, pypi-prereleases-local, xxx-xxxx-"));
    assert_eq!(a.activate(&rows[0]), Action::Artifactory(Op::Settings));
    assert!(hint(&rows[1]).starts_with("Enter: set credentials"));
    assert_eq!(
        a.activate(&rows[1]),
        Action::Artifactory(Op::EditCredentials)
    );
    a.set_config(&fake.base, "", "");
    let rows = top(&mut a);
    assert!(
        hint(&rows[0]).ends_with("Package prefixes (artifactory_alias) (e.g. artifactory.example.com, pypi-prereleases-local, xxx-xxxx-)"),
        "{rows:?}"
    );
    // A repository alone is not enough either.
    a.set_config(&fake.base, "pypi-prereleases-local", "");
    let rows = top(&mut a);
    assert_eq!(a.activate(&rows[0]), Action::Artifactory(Op::Settings));
    // Configured but no login: nothing is asked of the server.
    a.set_config(&fake.base, "", ALIAS);
    let rows = top(&mut a);
    assert_eq!(texts(&rows)[0], "Set credentials");
    assert!(fake.seen().is_empty(), "{:?}", fake.seen());
    // No repository: listed as before, and a row recommends one.
    let repo = named(&rows, "Set the repository in Settings (recommended)");
    assert!(hint(repo).contains("artifactory_repo"), "{}", hint(repo));
    assert_eq!(a.activate(repo), Action::Artifactory(Op::Settings));
    assert_eq!(a.keys(repo), ["Enter open Settings"]);
    // Help says the three settings, in order.
    let help = a.detail(HELP_ID).unwrap();
    let (t, _) = help.body.copy_text().unwrap();
    let at = |k: &str| t.find(k).unwrap_or_else(|| panic!("{k} not in help"));
    assert!(at("Base URL") < at("Repository") && at("Repository") < at("Package prefixes"));
    assert!(
        t.contains("artifactory_url")
            && t.contains("artifactory_repo")
            && t.contains("artifactory_alias")
            && t.contains("pypi-prereleases-local")
            && t.contains("Ctrl+Enter")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn packages_and_versions_list_from_aql_with_basic_auth_and_typing_filters() {
    let Some(curl) = curl() else {
        return;
    };
    let fake = FakeArtifactory::start();
    let (mut a, dir) = source_on(&fake, "list", true, curl);
    let rows = top(&mut a);
    assert_eq!(
        texts(&rows),
        [
            "xxx-xxxxxxx-auth-client",
            "xxx-xxxxxxx-billing",
            "xxx-xxxxxxx-legacy",
            "xxx-xxxxxxx-scheduler",
            "Set the repository in Settings (recommended)",
            "Update credentials",
            "Test connection",
            "Refresh",
            "Help"
        ]
    );
    assert_eq!(tag(&rows[1]), "4");
    assert!(
        hint(&rows[1]).starts_with("4 deleted versions · newest deleted 2025-11-03 14:02 UTC ("),
        "{}",
        hint(&rows[1])
    );
    assert!(
        hint(named(&rows, "Update credentials")).starts_with("user •••••••• · "),
        "the user ID masked"
    );
    let refresh = hint(named(&rows, "Refresh"));
    assert!(refresh.contains("via AQL") && refresh.contains("1 other file under"));
    assert!(
        !refresh.contains(" · in ") && !refresh.contains("answered at"),
        "no repository, and the URL as configured: {refresh}"
    );
    // Every call but ping carried the fake login; AQL asked the trash can.
    let aql = fake.calls("api/search/aql");
    assert_eq!(aql.len(), 1);
    assert!(aql[0].authed, "{:?}", aql[0].auth_header);
    assert!(
        aql[0].body.contains("\"repo\":\"auto-trashcan\"") && aql[0].body.contains("xxx?xxxxxxx?*")
    );
    // Typing filters the packages (the action rows only when they match).
    assert_eq!(texts(&a.rows_at(&[], 0, "BILL")), ["xxx-xxxxxxx-billing"]);
    assert_eq!(texts(&a.rows_at(&[], 0, "test")), ["Test connection"]);
    // Root search: the versions of a package listed.
    assert_eq!(a.rows(0, "auth-client").len(), 1);
    // A package: its versions, newest deletion first.
    let Row::Node { child: Some(c), .. } = rows[1] else {
        panic!("a group");
    };
    assert_eq!(a.activate(&rows[1]), Action::Descend(c));
    assert_eq!(a.crumbs(&[c]), ["Artifacts", "xxx-xxxxxxx-billing"]);
    let vs = a.rows_at(&[c], 0, "");
    assert_eq!(texts(&vs), ["2.4.1", "2.4.0", "2.4.0", "2.3.0rc1"]);
    assert_eq!(
        hint(&vs[0]),
        "tar.gz · whl · deleted 2025-11-03 14:02 UTC by user1 · from pypi-local"
    );
    assert_eq!(
        hint(&vs[1]),
        "whl only (no tar.gz) · deleted 2025-10-28 09:45 UTC by ci-cleanup · from pypi-release"
    );
    assert_eq!(texts(&a.rows_at(&[c], 0, "release")), ["2.4.0"]);
    // Enter: the version's files.
    assert_eq!(a.activate(&vs[0]), Action::Detail(id(&vs[0])));
    a.open_detail(id(&vs[0]), &waker());
    let d = a.detail(id(&vs[0])).unwrap();
    assert_eq!(d.title, "xxx-xxxxxxx-billing 2.4.1");
    let (t, _) = d.body.copy_text().unwrap();
    assert!(
        t.contains(
            "xxx_xxxxxxx_billing-2.4.1-py3-none-any.whl\n  pypi-local/xxx-xxxxxxx-billing/2.4.1/xxx_xxxxxxx_billing-2.4.1-py3-none-any.whl\n  18.3 KB · deleted 2025-11-03 14:02 UTC\n"
        ),
        "{t}"
    );
    assert!(t.contains("xxx-xxxxxxx-billing-2.4.1.tar.gz\n  pypi-local/"));
    assert_eq!(
        a.keys(&vs[0]),
        [
            "Enter details",
            "Ctrl+Enter restore (twice)",
            "Ctrl+r reload"
        ]
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ctrl_enter_twice_restores_that_version_only_and_the_list_is_read_again() {
    let Some(curl) = curl() else {
        return;
    };
    let fake = FakeArtifactory::start();
    let (mut a, dir) = source_on(&fake, "restore", true, curl);
    let rows = top(&mut a);
    let Row::Node { child: Some(c), .. } = rows[1] else {
        panic!("billing");
    };
    let vs = a.rows_at(&[c], 0, "");
    let v241 = id(&vs[0]);
    let w = waker();
    // The first press only says what a second one does.
    let first = a.restore(v241, &w).unwrap();
    assert_eq!(
        first,
        "Ctrl+Enter again within 3 s to restore xxx-xxxxxxx-billing 2.4.1 (tar.gz · whl) to pypi-local"
    );
    assert!(fake.calls("api/trash/restore").is_empty());
    // A press on another version arms that one instead.
    assert!(
        a.restore(id(&vs[3]), &w)
            .unwrap()
            .starts_with("Ctrl+Enter again")
    );
    assert!(a.restore(v241, &w).unwrap().starts_with("Ctrl+Enter again"));
    // An expired first press does not count.
    a.armed.arm_at(
        "restore xxx-xxxxxxx-billing 2.4.1 pypi-local".into(),
        Instant::now() - Duration::from_secs(4),
    );
    assert!(a.restore(v241, &w).unwrap().starts_with("Ctrl+Enter again"));
    assert_eq!(
        a.restore(v241, &w).as_deref(),
        Some("restoring xxx-xxxxxxx-billing 2.4.1…")
    );
    assert_eq!(tag(&a.rows_at(&[c], 0, "")[0]), "restoring…");
    let s = status_until(&mut a, "2.4.1");
    assert_eq!(
        s,
        "xxx-xxxxxxx-billing 2.4.1: restored tar.gz · whl to pypi-local"
    );
    // Exactly its two files, each back to where it was deleted from.
    let restores = fake.calls("api/trash/restore");
    let paths: Vec<&str> = restores.iter().map(|s| s.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "api/trash/restore/pypi-local/xxx-xxxxxxx-billing/2.4.1/xxx-xxxxxxx-billing-2.4.1.tar.gz?to=pypi-local/xxx-xxxxxxx-billing/2.4.1/xxx-xxxxxxx-billing-2.4.1.tar.gz",
            "api/trash/restore/pypi-local/xxx-xxxxxxx-billing/2.4.1/xxx_xxxxxxx_billing-2.4.1-py3-none-any.whl?to=pypi-local/xxx-xxxxxxx-billing/2.4.1/xxx_xxxxxxx_billing-2.4.1-py3-none-any.whl",
        ]
    );
    assert!(restores.iter().all(|r| r.authed && r.method == "POST"));
    // Read again: 2.4.1 is out of the trash can; its detail keeps the
    // outcomes.
    settle(&mut a, &[c], |a| a.rows_at(&[c], 0, "").len() == 3);
    assert_eq!(
        texts(&a.rows_at(&[c], 0, "")),
        ["2.4.0", "2.4.0", "2.3.0rc1"]
    );
    assert_eq!(fake.calls("api/search/aql").len(), 2);
    let (t, _) = a.detail(v241).unwrap().body.copy_text().unwrap();
    assert!(
        t.contains("last restore:") && t.contains("restored to pypi-local/"),
        "{t}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_partial_restore_says_which_file_and_why() {
    let Some(curl) = curl() else {
        return;
    };
    let fake = FakeArtifactory::start();
    {
        let mut s = lock(&fake.state);
        // 2.4.0's wheel is back in pypi-local already; the auth client's
        // wheel answers 409, its sdist 404 (emptied meanwhile).
        s.targets.push(
            "pypi-local/xxx-xxxxxxx-billing/2.4.0/xxx_xxxxxxx_billing-2.4.0-py3-none-any.whl"
                .into(),
        );
        s.statuses
            .insert("xxx_xxxxxxx_auth_client-0.9.2-py3-none-any.whl".into(), 409);
        s.statuses
            .insert("xxx_xxxxxxx_auth_client-0.9.2.tar.gz".into(), 404);
        s.statuses
            .insert("xxx_xxxxxxx_billing-2.3.0rc1-py3-none-any.whl".into(), 400);
    }
    let (mut a, dir) = source_on(&fake, "partial", true, curl);
    let rows = top(&mut a);
    let w = waker();
    let Row::Node { child: Some(b), .. } = rows[1] else {
        panic!("billing");
    };
    let vs = a.rows_at(&[b], 0, "");
    let v240 = id(&vs[2]);
    a.restore(v240, &w);
    a.restore(v240, &w);
    let s = status_until(&mut a, "2.4.0");
    assert_eq!(
        s,
        "xxx-xxxxxxx-billing 2.4.0: 1 of 2 restored · xxx_xxxxxxx_billing-2.4.0-py3-none-any.whl: \
         pypi-local/xxx-xxxxxxx-billing/2.4.0/xxx_xxxxxxx_billing-2.4.0-py3-none-any.whl already exists: left as it is"
    );
    // The file already there was never asked to be restored over.
    assert_eq!(fake.calls("api/trash/restore").len(), 1);
    settle(&mut a, &[b], |a| {
        a.rows_at(&[b], 0, "")
            .get(2)
            .is_some_and(|r| tag(r) == "1 of 2 restored")
    });
    let vs = a.rows_at(&[b], 0, "");
    assert_eq!(
        texts(&vs),
        ["2.4.1", "2.4.0", "2.4.0", "2.3.0rc1"],
        "the wheel is still in the trash"
    );
    assert_eq!(tag(&vs[2]), "1 of 2 restored");
    // 409 and 404 from the restore itself.
    let Row::Node {
        child: Some(ac), ..
    } = rows[0]
    else {
        panic!("auth client");
    };
    let v = id(&a.rows_at(&[ac], 0, "")[0]);
    a.open_detail(v, &w);
    a.restore(v, &w);
    a.restore(v, &w);
    let s = status_until(&mut a, "0.9.2");
    assert_eq!(
        s,
        "xxx-xxxxxxx-auth-client 0.9.2: nothing restored · xxx_xxxxxxx_auth_client-0.9.2.tar.gz: already gone from the trash can"
    );
    let (t, _) = a.detail(v).unwrap().body.copy_text().unwrap();
    assert!(
        t.contains("last restore: already gone from the trash can"),
        "{t}"
    );
    assert!(t.contains("already exists: left as it is"), "{t}");
    // 400: not allowed, said as such.
    top(&mut a);
    let v = id(&vs[3]);
    a.restore(v, &w);
    a.restore(v, &w);
    let s = status_until(&mut a, "2.3.0rc1");
    assert!(
        s.contains("not allowed (400: fake 400): restoring needs Manage permission on pypi-local"),
        "{s}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn when_aql_is_refused_the_trash_cans_file_list_and_properties_stand_in() {
    let Some(curl) = curl() else {
        return;
    };
    let fake = FakeArtifactory::start();
    lock(&fake.state).aql_refused = true;
    let (mut a, dir) = source_on(&fake, "fallback", true, curl);
    let rows = top(&mut a);
    assert_eq!(
        texts(&rows)[..3],
        [
            "xxx-xxxxxxx-auth-client",
            "xxx-xxxxxxx-billing",
            "xxx-xxxxxxx-legacy"
        ]
    );
    let refresh = rows
        .iter()
        .find(|r| texts(std::slice::from_ref(r))[0] == "Refresh")
        .unwrap();
    assert!(
        hint(refresh).contains("via the file list (AQL refused: 403)"),
        "{}",
        hint(refresh)
    );
    assert_eq!(fake.calls("api/storage/auto-trashcan?list").len(), 1);
    // The properties of each alias file (11: the .asc and the other team's
    // are not asked for).
    let props = fake
        .seen()
        .into_iter()
        .filter(|s| s.path.ends_with("?properties"))
        .count();
    assert_eq!(props, 11);
    let Row::Node { child: Some(c), .. } = rows[1] else {
        panic!("billing");
    };
    let vs = a.rows_at(&[c], 0, "");
    assert_eq!(
        hint(&vs[0]),
        "tar.gz · whl · deleted 2025-11-03 14:02 UTC by user1 · from pypi-local"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_refused_login_and_a_dead_server_say_so_never_a_blank_list() {
    let Some(curl) = curl() else {
        return;
    };
    let fake = FakeArtifactory::start();
    lock(&fake.state).login.1 = "another-fake-pass".into();
    let (mut a, dir) = source_on(&fake, "refused", true, curl.clone());
    let rows = top(&mut a);
    assert_eq!(
        texts(&rows)[0],
        "(401: the user ID or password was refused (Update credentials))"
    );
    assert_eq!(a.activate(&rows[0]), Action::Detail(ERROR_ID));
    assert_eq!(a.keys(&rows[0]), ["Enter details", "Ctrl+r retry"]);
    // Nothing listens on the port any more.
    let dead = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!(
            "http://127.0.0.1:{}/artifactory",
            l.local_addr().unwrap().port()
        )
    };
    a.set_config(&dead, "", ALIAS);
    let rows = top(&mut a);
    let first = texts(&rows)[0].clone();
    // curl 8.x on macOS says `127.0.0.1 port N`, newer ones (Arch,
    // 3.38.0) `127.0.0.1:N`.
    assert!(
        first.starts_with("(Failed to connect to 127.0.0.1 port")
            || first.starts_with("(Failed to connect to 127.0.0.1:"),
        "{first}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_connection_reports_ping_login_trash_can_and_aql() {
    let Some(curl) = curl() else {
        return;
    };
    let fake = FakeArtifactory::start();
    let (mut a, dir) = source_on(&fake, "test", true, curl);
    let w = waker();
    a.open_detail(TEST_ID, &w);
    assert_eq!(a.detail(TEST_ID).unwrap().body, Body::Loading);
    let t = Instant::now();
    while a.test.is_none() && t.elapsed() < Duration::from_secs(5) {
        a.visit(&[], "", &w);
        std::thread::sleep(Duration::from_millis(5));
    }
    let (report, _) = a.detail(TEST_ID).unwrap().body.copy_text().unwrap();
    assert_eq!(
        report,
        format!(
            "ping        {}/api/system/ping: OK (200)\nlogin       ok (200): Artifactory 7.104.5\ntrash can   readable (200)\nAQL         allowed (200)",
            fake.base
        )
    );
    a.close_detail(TEST_ID);
    lock(&fake.state).aql_refused = true;
    a.open_detail(TEST_ID, &w);
    let t = Instant::now();
    while a.test.is_none() && t.elapsed() < Duration::from_secs(5) {
        a.visit(&[], "", &w);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(a.test.as_deref().unwrap().ends_with(
        "AQL         refused (403): Pluck lists the trash can's files instead (slower)"
    ));
    let ping = fake.calls("api/system/ping");
    assert!(
        ping.iter().all(|p| p.auth_header.is_none()),
        "ping goes without the login"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_login_is_typed_user_then_password_and_saved_encrypted() {
    let Some(curl) = curl() else {
        return;
    };
    let fake = FakeArtifactory::start();
    let (mut a, dir) = source_on(&fake, "edit", false, curl);
    top(&mut a);
    let w = waker();
    a.begin_edit();
    assert_eq!(a.edit_secret(), Some(false), "the user ID is plain");
    assert!(a.secret_fixed());
    assert_eq!(a.take_edit_value(), Some(Ok(String::new())));
    assert_eq!(
        a.edit_hint(false).as_deref(),
        Some("Artifactory user ID, then Enter (the password next)")
    );
    assert_eq!(
        a.save_edit("  ", &w).as_deref(),
        Some("a user ID is needed")
    );
    a.begin_edit();
    a.take_edit_value();
    assert_eq!(
        a.save_edit(" user1 ", &w).as_deref(),
        Some("now the password, API key or identity token")
    );
    assert_eq!(a.edit_secret(), Some(true), "the password is dots");
    assert_eq!(a.take_edit_value(), Some(Ok(String::new())));
    a.toggle_edit_secret();
    assert_eq!(a.edit_secret(), Some(true), "and stays so");
    assert_eq!(
        a.save_edit("fake-pass", &w).as_deref(),
        Some("saving the credentials…")
    );
    status_until(&mut a, "credentials saved");
    let store = Store::at(dir.join(creds::FILE), KEY);
    assert_eq!(
        store.load().unwrap(),
        Some(Creds {
            user: "user1".into(),
            password: "fake-pass".into()
        })
    );
    // The listing follows with the new login.
    let rows = top(&mut a);
    assert_eq!(texts(&rows)[0], "xxx-xxxxxxx-auth-client");
    // Empty keeps what is saved: only the password changes.
    a.begin_edit();
    a.take_edit_value();
    assert!(a.edit_hint(false).unwrap().contains("empty keeps it"));
    a.save_edit("", &w);
    a.take_edit_value();
    a.save_edit("fake-pass-2", &w);
    status_until(&mut a, "credentials saved");
    assert_eq!(
        store.load().unwrap().map(|c| (c.user, c.password)),
        Some(("user1".into(), "fake-pass-2".into()))
    );
    // Hiding the panel drops a half-typed login.
    a.begin_edit();
    a.take_edit_value();
    a.save_edit("someone-else", &w);
    a.on_hide();
    assert!(a.edit.is_none() && a.pending_user.is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// The login reaches curl on stdin only: a wrapper records curl's argv
/// for every call, which is `-q -K -` and nothing else, and curl gets
/// none of Pluck's environment beyond proxy, CA and locale settings.
#[test]
fn the_login_never_reaches_curls_command_line() {
    let Some(_) = curl() else {
        return;
    };
    let fake = FakeArtifactory::start();
    let wrap_dir = crate::paths::test_dir("artifactory-argv-wrap");
    let wrap = wrap_dir.join("curl");
    std::fs::write(
        &wrap,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$(dirname \"$0\")/argv.log\"\n/usr/bin/env >> \"$(dirname \"$0\")/env.log\"\nexec /usr/bin/curl \"$@\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&wrap, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (mut a, dir) = source_on(&fake, "argv", true, wrap);
    let rows = top(&mut a);
    assert_eq!(
        texts(&rows)[0],
        "xxx-xxxxxxx-auth-client",
        "it ran through the wrapper"
    );
    let log = std::fs::read_to_string(wrap_dir.join("argv.log")).unwrap();
    assert!(!log.is_empty());
    assert!(log.lines().all(|l| l == "-q -K -"), "{log}");
    let env = std::fs::read_to_string(wrap_dir.join("env.log")).unwrap();
    for var in ["HOME=", "USER=", "SSH_AUTH_SOCK=", "PLUCK_"] {
        assert!(
            !env.lines().any(|l| l.starts_with(var)),
            "{var} reached curl"
        );
    }
    assert!(!log.contains("fake-pass") && !log.contains("user1"));
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(wrap_dir);
}

#[test]
fn artifactory_sits_after_issei_and_before_the_menu() {
    let ids = |r: &crate::sources::Registry| r.sources().iter().map(|s| s.id()).collect::<Vec<_>>();
    let mut r = crate::sources::Registry::with_tatami(None);
    let dir = crate::paths::test_dir("artifactory-order");
    r.issei = Some(crate::sources::issei::tests::fake().0);
    r.artifactory = Some(ArtifactorySource::with_parts(
        Arc::new(api::Curl("/usr/bin/curl".into())),
        Store::at(dir.join(creds::FILE), KEY),
    ));
    r.menu = Some(crate::sources::MenuSource::new(1, vec!["x".into()], None));
    let v = ids(&r);
    assert_eq!(
        v[v.len() - 3..],
        [SourceId::Issei, SourceId::Artifactory, SourceId::Menu]
    );
    assert!(r.editor(SourceId::Artifactory).is_some());
    let _ = std::fs::remove_dir_all(dir);
}

/// Test connection's report, once it came (5 s at most).
fn tested(a: &mut ArtifactorySource) -> String {
    let w = waker();
    a.close_detail(TEST_ID);
    a.open_detail(TEST_ID, &w);
    let t = Instant::now();
    while a.test.is_none() && t.elapsed() < Duration::from_secs(5) {
        a.visit(&[], "", &w);
        std::thread::sleep(Duration::from_millis(5));
    }
    a.test.clone().expect("Test connection reported")
}

#[test]
fn a_repository_reads_only_its_part_of_the_trash_can_and_restores_back_to_it() {
    let Some(curl) = curl() else {
        return;
    };
    let fake = FakeArtifactory::start();
    let (mut a, dir) = source_on(&fake, "repo", true, curl);
    a.set_config(&fake.base, " pypi-prereleases-local ", ALIAS);
    let rows = top(&mut a);
    assert_eq!(
        texts(&rows),
        [
            "xxx-xxxxxxx-scheduler",
            "Update credentials",
            "Test connection",
            "Refresh",
            "Help"
        ],
        "only what was deleted from the repository, and no recommendation row"
    );
    let refresh = hint(named(&rows, "Refresh"));
    assert!(
        refresh.contains(" · in auto-trashcan/pypi-prereleases-local · "),
        "{refresh}"
    );
    // The query named the repository's path in the trash can.
    let aql = fake.calls("api/search/aql");
    assert_eq!(aql.len(), 1);
    assert!(
        aql[0].body.contains(
            r#""$and":[{"$or":[{"path":"pypi-prereleases-local"},{"path":{"$match":"pypi-prereleases-local/*"}}]},{"$or":[{"name":"#
        ),
        "{}",
        aql[0].body
    );
    let Row::Node { child: Some(c), .. } = rows[0] else {
        panic!("scheduler");
    };
    let vs = a.rows_at(&[c], 0, "");
    assert_eq!(texts(&vs), ["0.3.0.dev2"]);
    assert_eq!(
        hint(&vs[0]),
        "tar.gz · whl · deleted 2025-07-15 09:30 UTC by ci-prerelease · from pypi-prereleases-local"
    );
    // Restored back where it was deleted from (trash.originalRepository
    // and trash.originalPath).
    let w = waker();
    a.restore(id(&vs[0]), &w);
    a.restore(id(&vs[0]), &w);
    let s = status_until(&mut a, "0.3.0.dev2");
    assert_eq!(
        s,
        "xxx-xxxxxxx-scheduler 0.3.0.dev2: restored tar.gz · whl to pypi-prereleases-local"
    );
    let restores: Vec<String> = fake
        .calls("api/trash/restore")
        .into_iter()
        .map(|s| s.path)
        .collect();
    assert_eq!(
        restores,
        [
            "api/trash/restore/pypi-prereleases-local/xxx-xxxxxxx-scheduler/0.3.0.dev2/xxx-xxxxxxx-scheduler-0.3.0.dev2.tar.gz?to=pypi-prereleases-local/xxx-xxxxxxx-scheduler/0.3.0.dev2/xxx-xxxxxxx-scheduler-0.3.0.dev2.tar.gz",
            "api/trash/restore/pypi-prereleases-local/xxx-xxxxxxx-scheduler/0.3.0.dev2/xxx_xxxxxxx_scheduler-0.3.0.dev2-py3-none-any.whl?to=pypi-prereleases-local/xxx-xxxxxxx-scheduler/0.3.0.dev2/xxx_xxxxxxx_scheduler-0.3.0.dev2-py3-none-any.whl",
        ]
    );
    // Read again: nothing left from the repository.
    settle(&mut a, &[], |a| {
        texts(&a.rows_at(&[], 0, ""))
            .first()
            .is_some_and(|t| t.starts_with("(nothing"))
    });
    assert_eq!(
        texts(&a.rows_at(&[], 0, ""))[0],
        "(nothing under xxx-xxxxxxx- in auto-trashcan/pypi-prereleases-local)"
    );
    // Test connection looks at the repository's folder and asks AQL over it.
    let report = tested(&mut a);
    assert!(
        report
            .contains("repository  pypi-prereleases-local: nothing from it in the trash can (404"),
        "{report}"
    );
    let probe = fake
        .calls("api/search/aql")
        .into_iter()
        .find(|s| s.body.contains("pluck-connection-test"))
        .unwrap();
    assert!(
        probe
            .body
            .contains(r#"{"path":{"$match":"pypi-prereleases-local/*"}}"#),
        "{}",
        probe.body
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn two_repositories_through_the_file_list_read_each_ones_folder_only() {
    let Some(curl) = curl() else {
        return;
    };
    let fake = FakeArtifactory::start();
    lock(&fake.state).aql_refused = true;
    let (mut a, dir) = source_on(&fake, "repos", true, curl);
    // A third with nothing in the trash can holds nothing (not an error).
    a.set_config(
        &fake.base,
        "pypi-prereleases-local, pypi-release,pypi-empty-local, pypi-release",
        ALIAS,
    );
    let rows = top(&mut a);
    assert_eq!(
        texts(&rows)[..2],
        ["xxx-xxxxxxx-billing", "xxx-xxxxxxx-scheduler"],
        "{rows:?}"
    );
    let lists: Vec<String> = fake
        .seen()
        .into_iter()
        .filter(|s| s.path.contains("?list"))
        .map(|s| s.path)
        .collect();
    assert_eq!(
        lists,
        [
            "api/storage/auto-trashcan/pypi-prereleases-local?list&deep=1&listFolders=0",
            "api/storage/auto-trashcan/pypi-release?list&deep=1&listFolders=0",
            "api/storage/auto-trashcan/pypi-empty-local?list&deep=1&listFolders=0",
        ],
        "each repository once, never the whole trash can"
    );
    // Billing from pypi-release only: its 2.4.0 wheel.
    let Row::Node { child: Some(b), .. } = rows[0] else {
        panic!("billing");
    };
    let vs = a.rows_at(&[b], 0, "");
    assert_eq!(texts(&vs), ["2.4.0"]);
    assert_eq!(
        hint(&vs[0]),
        "whl only (no tar.gz) · deleted 2025-10-28 09:45 UTC by ci-cleanup · from pypi-release"
    );
    // The scheduler's properties came (who and when), from its own folder.
    let Row::Node { child: Some(s), .. } = rows[1] else {
        panic!("scheduler");
    };
    assert!(hint(&a.rows_at(&[s], 0, "")[0]).contains("by ci-prerelease"));
    let refresh = hint(named(&rows, "Refresh"));
    assert!(
        refresh.contains(
            " · in auto-trashcan/pypi-prereleases-local, auto-trashcan/pypi-release, auto-trashcan/pypi-empty-local · "
        ),
        "{refresh}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_host_alone_finds_the_api_under_artifactory_and_says_which_url_it_tried() {
    let Some(curl) = curl() else {
        return;
    };
    // A JFrog Platform host: the API only under /artifactory.
    let fake = FakeArtifactory::start_at("/artifactory/");
    let (mut a, dir) = source_on(&fake, "host", true, curl);
    let host = fake.host();
    a.set_config(&host, "", ALIAS);
    let rows = top(&mut a);
    assert_eq!(texts(&rows)[0], "xxx-xxxxxxx-auth-client", "{rows:?}");
    let refresh = hint(named(&rows, "Refresh"));
    assert!(
        refresh.contains(&format!(" · the API answered at {host}/artifactory · ")),
        "{refresh}"
    );
    // The ping as typed (a 404 outside the API), then under /artifactory;
    // the rest went there.
    let seen = fake.seen();
    assert_eq!(seen[0].path, "outside /api/system/ping");
    assert_eq!(seen[1].path, "api/system/ping");
    assert!(seen[2..].iter().all(|s| !s.path.starts_with("outside")));
    // Found once: a second listing does not ask again.
    a.refresh();
    top(&mut a);
    assert_eq!(fake.calls("outside").len(), 1);
    assert_eq!(fake.calls("api/search/aql").len(), 2);
    // A restore goes to the API found.
    let Row::Node { child: Some(c), .. } = rows[0] else {
        panic!("auth client");
    };
    let v = id(&a.rows_at(&[c], 0, "")[0]);
    let w = waker();
    a.restore(v, &w);
    a.restore(v, &w);
    status_until(&mut a, "0.9.2: restored");
    assert_eq!(fake.calls("api/trash/restore").len(), 2);
    // Test connection names both URLs and what it uses.
    let report = tested(&mut a);
    let lines: Vec<&str> = report.lines().collect();
    assert!(
        lines[0].starts_with(&format!(
            "ping        {host}/api/system/ping: 404: not found"
        )),
        "{report}"
    );
    assert_eq!(
        lines[1],
        format!("ping        {host}/artifactory/api/system/ping: OK (200)")
    );
    assert_eq!(
        lines[2],
        format!(
            "base URL    the URL as typed is not Artifactory's; using {host}/artifactory (set it \
             as the Base URL in Settings to skip the first ping)"
        )
    );
    assert!(lines[3].starts_with("login       ok (200)"), "{report}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_api_at_the_root_is_used_as_typed_and_never_moved() {
    let Some(curl) = curl() else {
        return;
    };
    // Artifactory served at the host's root (a reverse proxy).
    let fake = FakeArtifactory::start_at("/");
    let (mut a, dir) = source_on(&fake, "root", true, curl);
    let host = fake.host();
    assert_eq!(fake.base, host);
    a.set_config(&format!("{host}/"), "", ALIAS);
    let rows = top(&mut a);
    assert_eq!(texts(&rows)[0], "xxx-xxxxxxx-auth-client", "{rows:?}");
    assert!(!hint(named(&rows, "Refresh")).contains("answered at"));
    assert!(fake.calls("outside").is_empty());
    assert!(
        !fake.seen().iter().any(|s| s.path.contains("artifactory")),
        "/artifactory never tried"
    );
    let report = tested(&mut a);
    assert!(
        report.starts_with(&format!(
            "ping        {host}/api/system/ping: OK (200)\nlogin       ok (200)"
        )),
        "{report}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn when_neither_form_answers_the_ping_it_says_to_check_the_base_url() {
    let Some(curl) = curl() else {
        return;
    };
    let fake = FakeArtifactory::start_at("/somewhere-else/");
    let (mut a, dir) = source_on(&fake, "neither", true, curl);
    let host = fake.host();
    a.set_config(&host, "", ALIAS);
    let rows = top(&mut a);
    assert_eq!(
        texts(&rows)[0],
        format!(
            "(Artifactory did not answer its ping ({host}/api/system/ping: 404: not found: \
             <html><body>Not Found</body></html>; {host}/artifactory/api/system/ping: 404: not \
             found: <html><body>Not Found</body></html>): check the base URL in Settings (Test \
             connection says more))"
        )
    );
    assert!(
        fake.calls("outside").len() == 2 && fake.seen().len() == 2,
        "nothing but the two pings: {:?}",
        fake.seen()
    );
    let report = tested(&mut a);
    assert!(
        report.ends_with(&format!(
            "\n\nNeither is Artifactory's ping: check the base URL in Settings › Artifactory \
             (on a JFrog Platform host it ends in /artifactory, e.g. {host}/artifactory)."
        )),
        "{report}"
    );
    let _ = std::fs::remove_dir_all(dir);
}
