//! Repos' tests (3.29.0): every `gh` is a fake `/bin/sh` script (as in
//! 3.28.0), every `ply` the in-process `FakePly`, every write a temp dir.

use super::*;
use crate::sources::browser::tests::FakeStart;

/// gh 2.92.0's answers (live shapes from tokio-rs/axum on 2026-11-13;
/// the tree's rows trimmed, with a submodule, a binary, a big file, an
/// LFS pointer and a script added).
const REPO: &str = include_str!("testdata/gh-2.92-api-repo.json");
const TREE: &str = include_str!("testdata/gh-2.92-api-tree.json");
const TRUNCATED: &str = include_str!("testdata/gh-spec-api-tree-truncated.json");
const DIR: &str = include_str!("testdata/gh-2.92-api-contents-dir.json");
const PULL: &str = include_str!("testdata/gh-2.92-api-pull.json");
const REFS: &str = include_str!("testdata/gh-2.92-api-matching-refs.json");
const FOUND: &str = include_str!("testdata/gh-2.92-search-repos.json");
const LS: &str = include_str!("testdata/ply-3.3-ls.json");

const RAW: &str = " -H Accept: application/vnd.github.raw";
const LFS: &[u8] =
    b"version https://git-lfs.github.com/spec/v1\noid sha256:4d7a214614ab\nsize 132000\n";

/// An answer of the fake `gh`.
pub(crate) enum Answer {
    Out(Vec<u8>),
    /// Sleep this many seconds, then print.
    Slow(u32, Vec<u8>),
    /// 3.40.0: say this on stderr and exit with this code (as gh does for
    /// an HTTP error).
    Fail(i32, String),
}

/// A fake `gh`: a `/bin/sh` script that appends `GH_HOST|args` to
/// `calls.log`, then answers the first route whose pattern its arguments
/// match (`case`; a trailing `*` is a glob), else says 404 as gh does.
#[cfg(unix)]
pub(crate) struct FakeGh {
    dir: PathBuf,
}

#[cfg(unix)]
impl FakeGh {
    pub(crate) fn new(name: &str, routes: Vec<(String, Answer)>) -> FakeGh {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::paths::test_dir(name);
        let mut arms = String::new();
        for (i, (pat, a)) in routes.iter().enumerate() {
            let (sleep, bytes, fail) = match a {
                Answer::Out(b) => (0, b.clone(), None),
                Answer::Slow(s, b) => (*s, b.clone(), None),
                Answer::Fail(code, e) => (0, e.as_bytes().to_vec(), Some(*code)),
            };
            std::fs::write(dir.join(format!("a{i}")), bytes).unwrap();
            let pat = match pat.strip_suffix('*') {
                Some(p) => format!("'{p}'*"),
                None => format!("'{pat}'"),
            };
            let wait = if sleep > 0 {
                format!("sleep {sleep}; ")
            } else {
                String::new()
            };
            let answer = match fail {
                Some(code) => format!("cat \"$d/a{i}\" >&2; exit {code}"),
                None => format!("cat \"$d/a{i}\"; exit 0"),
            };
            arms.push_str(&format!("  {pat}) {wait}{answer};;\n"));
        }
        let gh = dir.join("gh");
        std::fs::write(
            &gh,
            format!(
                "#!/bin/sh\nd='{}'\nprintf '%s|%s\\n' \"$GH_HOST\" \"$*\" >> \"$d/calls.log\"\n\
                 case \"$*\" in\n{arms}  *) printf 'gh: Not Found (HTTP 404)\\n' >&2; exit 1;;\nesac\n",
                dir.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        FakeGh { dir }
    }

    pub(crate) fn bin(&self) -> PathBuf {
        self.dir.join("gh")
    }

    /// Each call's arguments (the host checked: github.com).
    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls_on()
            .into_iter()
            .map(|(host, args)| {
                assert_eq!(host, "github.com", "GH_HOST on every call");
                args
            })
            .collect()
    }

    /// Each call's `GH_HOST` and arguments.
    pub(crate) fn calls_on(&self) -> Vec<(String, String)> {
        std::fs::read_to_string(self.dir.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(|l| {
                let (host, args) = l.split_once('|').unwrap();
                (host.to_string(), args.to_string())
            })
            .collect()
    }
}

#[cfg(unix)]
impl Drop for FakeGh {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn out(s: &str) -> Answer {
    Answer::Out(s.as_bytes().to_vec())
}

/// 3.32.0: `tree`'s folders one at a time, as GitHub answers
/// `git/trees/<at>` (the top, `at` its ref as sent) and `git/trees/<sha>`
/// (a folder, by its sha): each entry named below its folder.
pub(crate) fn folder_routes(slug: &str, at: &str, tree: &str) -> Vec<(String, Answer)> {
    let v: serde_json::Value = serde_json::from_str(tree).unwrap();
    let all = v["tree"].as_array().unwrap();
    // The top answers with the tree's own sha (unreleased: a fetched copy
    // is kept under it); a folder's is not read.
    let top_sha = v["sha"].as_str().unwrap_or("0").to_string();
    let below = |folder: &str| -> String {
        let kids: Vec<serde_json::Value> = all
            .iter()
            .filter(|e| {
                let p = e["path"].as_str().unwrap();
                p.rsplit_once('/').map_or("", |(a, _)| a) == folder
            })
            .map(|e| {
                let mut e = e.clone();
                let name = e["path"].as_str().unwrap().rsplit('/').next().unwrap();
                e["path"] = name.into();
                e
            })
            .collect();
        let sha = if folder.is_empty() {
            top_sha.as_str()
        } else {
            "0"
        };
        serde_json::json!({ "sha": sha, "tree": kids, "truncated": false }).to_string()
    };
    let mut v = vec![(format!("api repos/{slug}/git/trees/{at}"), out(&below("")))];
    for e in all.iter().filter(|e| e["type"] == "tree") {
        v.push((
            format!("api repos/{slug}/git/trees/{}", e["sha"].as_str().unwrap()),
            out(&below(e["path"].as_str().unwrap())),
        ));
    }
    v
}

/// The `gh` calls that list a tree: (the top and folders, every path).
pub(crate) fn tree_calls(calls: &[String]) -> (usize, usize) {
    let trees = calls.iter().filter(|c| c.contains("/git/trees/"));
    let (all, one): (Vec<&String>, Vec<&String>) = trees.partition(|c| c.ends_with("?recursive=1"));
    (one.len(), all.len())
}

/// The routes of tokio-rs/axum at main.
pub(crate) fn axum_routes() -> Vec<(String, Answer)> {
    let raw = |p: &str| format!("api repos/tokio-rs/axum/contents/{p}?ref=main{RAW}");
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(vec![0u8; 64]);
    let mut v = folder_routes("tokio-rs/axum", "main", TREE);
    v.extend(vec![
        ("api repos/tokio-rs/axum".into(), out(REPO)),
        (
            "api repos/tokio-rs/axum/git/trees/main?recursive=1".into(),
            out(TREE),
        ),
        (
            raw("axum/src/routing/mod.rs"),
            out("//! Routing between [`Service`]s and handlers.\n\nmod future;\n"),
        ),
        (
            raw("Cargo.toml"),
            out("[workspace]\nmembers = [\"axum\"]\n"),
        ),
        (raw("axum/Cargo.toml"), out("[package]\nname = \"axum\"\n")),
        (raw("axum/src/lib.rs"), out("pub mod routing;\n")),
        (raw("axum/src/routing/future.rs"), out("// future\n")),
        (
            raw("axum/src/routing/method_routing.rs"),
            out("// method\n"),
        ),
        (raw("axum/src/routing/tests/mod.rs"), out("// tests\n")),
        (raw("assets/logo.png"), Answer::Out(png)),
        (raw("assets/model.onnx"), Answer::Out(LFS.to_vec())),
        (raw("bin/run.sh"), out("#!/bin/sh\necho hi\n")),
    ]);
    v
}

/// What the copier was handed.
pub(crate) type Copies = Arc<Mutex<Vec<String>>>;

pub(crate) fn source(gh: Option<&FakeGh>, ply: Option<Arc<dyn Runner>>) -> (ReposSource, Copies) {
    let copies: Copies = Arc::default();
    let c = copies.clone();
    let r = ReposSource::with(
        gh.map(FakeGh::bin),
        ply,
        Arc::new(FakeStart::default()),
        Arc::new(move |t: &str| {
            c.lock().unwrap().push(t.to_string());
            Ok(())
        }),
    );
    (r, copies)
}

fn wake() -> Waker {
    Arc::new(|| {})
}

/// Visit `path` until nothing at it is loading (5 s at most).
fn settle(r: &mut ReposSource, path: &[usize]) {
    let t = Instant::now();
    loop {
        r.visit(path, "", &wake());
        let rows = r.rows_at(path, 0, "");
        let loading = rows
            .iter()
            .any(|x| matches!(x, Row::Node { hint, dim: true, .. } if hint == "loading…"));
        if !loading || t.elapsed() > Duration::from_secs(5) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The rows' texts; a dim row as `(hint)`.
fn texts(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| match r {
            Row::Node {
                hint, dim: true, ..
            } => format!("({hint})"),
            Row::Node { text, .. } => text.clone(),
            _ => String::new(),
        })
        .collect()
}

fn tags(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| match r {
            Row::Node { tag, .. } => tag.clone(),
            _ => String::new(),
        })
        .collect()
}

/// The row whose text is `t`.
fn row(rows: &[Row], t: &str) -> Row {
    rows.iter()
        .find(|r| matches!(r, Row::Node { text, .. } if text == t))
        .unwrap_or_else(|| panic!("no row {t:?} in {:?}", texts(rows)))
        .clone()
}

fn child(r: &Row) -> usize {
    match r {
        Row::Node { child: Some(c), .. } => *c,
        _ => panic!("not a folder: {r:?}"),
    }
}

fn id(r: &Row) -> u64 {
    match r {
        Row::Node { id, .. } => *id,
        _ => panic!("not a node"),
    }
}

/// tokio-rs/axum opened and loaded: the source, its target and gh.
#[cfg(unix)]
fn axum(name: &str) -> (ReposSource, usize, FakeGh, Copies) {
    let gh = FakeGh::new(name, axum_routes());
    let (mut r, copies) = source(Some(&gh), None);
    let t = r.intern(Target::top("tokio-rs", "axum"));
    settle(&mut r, &[t]);
    (r, t, gh, copies)
}

/// Text typed at target `t` until every path is in (3.32.0: the first
/// text typed asks for them; 5 s at most).
fn index(r: &mut ReposSource, t: usize) {
    let start = Instant::now();
    loop {
        r.visit(&[t], "x", &wake());
        let done = r.tree_of(t).is_some_and(|tr| tr.whole() || tr.truncated);
        if done || start.elapsed() > Duration::from_secs(5) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// tokio-rs/axum opened, and every path in.
#[cfg(unix)]
fn axum_whole(name: &str) -> (ReposSource, usize, FakeGh, Copies) {
    let (mut r, t, gh, copies) = axum(name);
    index(&mut r, t);
    (r, t, gh, copies)
}

/// Wait until the preview of `id` is in (5 s at most).
fn preview(r: &mut ReposSource, id: u64) -> Detail {
    r.open_detail(id, &wake());
    let t = Instant::now();
    loop {
        r.receive();
        let d = r.detail(id).unwrap();
        if d.body != Body::Loading || t.elapsed() > Duration::from_secs(5) {
            return d;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
#[test]
fn the_listing_is_folders_first_and_goes_in_and_back_up() {
    let (mut r, t, gh, _) = axum("repos-listing");
    // 3.32.0: the top folder only, not every path.
    assert_eq!(
        gh.calls(),
        [
            "api repos/tokio-rs/axum",
            "api repos/tokio-rs/axum/git/trees/main"
        ],
        "one repo call (the default branch), one call for the top folder"
    );
    let top = r.rows_at(&[t], 0, "");
    assert_eq!(
        texts(&top),
        [
            "assets/",
            "axum/",
            "axum-core/",
            "bin/",
            "examples/",
            "vendor/",
            ".clippy.toml",
            "Cargo.toml",
            "(README.md  symlink (can't be grabbed))",
        ]
    );
    assert_eq!(tags(&top)[0], "folder");
    assert_eq!(r.crumbs(&[t]), ["Repos", "tokio-rs/axum @ main /"]);
    // In: axum › src › routing, each folder one call as it opens (by its
    // sha); the crumb follows.
    let axum = child(&row(&top, "axum/"));
    assert_eq!(texts(&r.rows_at(&[t, axum], 0, "")), ["(loading…)"]);
    settle(&mut r, &[t, axum]);
    let src = child(&row(&r.rows_at(&[t, axum], 0, ""), "src/"));
    settle(&mut r, &[t, axum, src]);
    let routing = child(&row(&r.rows_at(&[t, axum, src], 0, ""), "routing/"));
    let at = [t, axum, src, routing];
    settle(&mut r, &at);
    assert_eq!(
        texts(&r.rows_at(&at, 0, "")),
        ["tests/", "future.rs", "method_routing.rs", "mod.rs"]
    );
    assert_eq!(
        r.crumbs(&at),
        ["Repos", "tokio-rs/axum @ main /axum/src/routing"]
    );
    // Back up: the path is the panel's; each level lists as before.
    assert_eq!(texts(&r.rows_at(&at[..3], 0, ""))[0], "routing/");
    // A submodule is dim, can't be marked or opened.
    let vendor = child(&row(&top, "vendor/"));
    settle(&mut r, &[t, vendor]);
    let rows = r.rows_at(&[t, vendor], 0, "");
    assert_eq!(texts(&rows), ["(fixtures  submodule (can't be grabbed))"]);
    assert!(!r.is_entry(&rows[0]));
    assert_eq!(
        r.toggle_mark(&[t, vendor], &rows[0]).as_deref(),
        Some("a submodule can't be marked")
    );
    assert_eq!(r.activate(&rows[0]), Action::Nothing);
    let link = top.last().unwrap();
    assert_eq!(
        r.toggle_mark(&[t], link).as_deref(),
        Some("a symlink can't be marked")
    );
    assert_eq!(r.marked(&[t]), 0);
    let folders = gh.calls()[2..].to_vec();
    assert_eq!(folders.len(), 4, "axum, src, routing, vendor: {folders:?}");
    assert!(folders.iter().all(|c| {
        c.strip_prefix("api repos/tokio-rs/axum/git/trees/")
            .is_some_and(github::valid_sha)
    }));
    // Opened again (as going back down does): no call.
    for p in [&at[..2], &at[..3], &at[..], &[t, vendor][..]] {
        settle(&mut r, p);
    }
    assert_eq!(gh.calls().len(), 6, "a folder opened is kept");
    // Entered again within REPO_FRESH: the tree, its folders too.
    r.on_open();
    for p in [&[t][..], &at[..2], &at[..3], &at[..]] {
        settle(&mut r, p);
    }
    assert_eq!(gh.calls().len(), 6, "reopened: no call");
    assert_eq!(
        tree_calls(&gh.calls()),
        (5, 0),
        "no path list: nothing typed"
    );
}

#[cfg(unix)]
#[test]
fn typing_searches_every_path_names_first_at_most_two_hundred() {
    // 3.32.0: every path is asked for by the first text typed (held here
    // a second, as a big repository's takes a few).
    let mut routes = axum_routes();
    routes.insert(
        0,
        (
            "api repos/tokio-rs/axum/git/trees/main?recursive=1".into(),
            Answer::Slow(1, TREE.as_bytes().to_vec()),
        ),
    );
    let gh = FakeGh::new("repos-search", routes);
    let (mut r, _) = source(Some(&gh), None);
    let t = r.intern(Target::top("tokio-rs", "axum"));
    settle(&mut r, &[t]);
    assert_eq!(
        tree_calls(&gh.calls()),
        (1, 0),
        "nothing typed: no path list"
    );
    assert_eq!(r.busy_note(&[t], "cargo"), None);
    r.visit(&[t], "cargo", &wake());
    // Meanwhile: the folders opened so far, and the footer says so.
    assert_eq!(texts(&r.rows_at(&[t], 0, "cargo")), ["Cargo.toml"]);
    assert_eq!(
        r.busy_note(&[t], "cargo").as_deref(),
        Some("indexing paths…")
    );
    assert_eq!(r.busy_note(&[t], ""), None);
    index(&mut r, t);
    assert_eq!(r.busy_note(&[t], "cargo"), None);
    assert_eq!(tree_calls(&gh.calls()), (1, 1), "one path list");
    let hits = texts(&r.rows_at(&[t], 0, "rout mod"));
    assert_eq!(hits[0], "axum/src/routing/mod.rs");
    assert!(hits.contains(&"axum/src/routing/tests/mod.rs".to_string()));
    assert_eq!(
        texts(&r.rows_at(&[t], 0, "mod")),
        [
            "assets/model.onnx",
            "axum/src/routing/mod.rs",
            "axum/src/routing/tests/mod.rs",
        ]
    );
    // A name that starts with the text first, then the other matches.
    let e = |p: &str, kind: Kind| Entry {
        path: p.into(),
        kind,
        mode: "100644".into(),
        size: 1,
        sha: String::new(),
    };
    let small = Tree::new(
        "o",
        "r",
        "main",
        vec![
            e("a", Kind::Tree),
            e("a/mod", Kind::Tree),
            e("a/mod/x.rs", Kind::Blob),
            e("b", Kind::Tree),
            e("b/mod.rs", Kind::Blob),
        ],
        false,
    );
    let (v, _) = small.search(&Typed::new("mod"), HITS_MAX);
    let paths: Vec<&str> = v.iter().map(|&i| small.entries[i].path.as_str()).collect();
    assert_eq!(paths, ["a/mod", "b/mod.rs", "a/mod/x.rs"]);
    // From any folder, the whole repository.
    let vendor = child(&row(&r.rows_at(&[t], 0, ""), "vendor/"));
    assert_eq!(
        texts(&r.rows_at(&[t, vendor], 0, "lib.rs")),
        ["axum-core/src/lib.rs", "axum/src/lib.rs"]
    );
    r.visit(&[t, vendor], "lib.rs", &wake());
    assert_eq!(gh.calls().len(), 3, "typing runs nothing more");
    // The listing is as it was, every folder now listed.
    assert_eq!(texts(&r.rows_at(&[t], 0, ""))[0], "assets/");
    let axum = child(&row(&r.rows_at(&[t], 0, ""), "axum/"));
    assert_eq!(texts(&r.rows_at(&[t, axum], 0, ""))[0], "src/");
    // At most 200 rows, and how many more.
    let many: Vec<Entry> = (0..500)
        .map(|i| Entry {
            path: format!("src/file{i:03}.rs"),
            kind: Kind::Blob,
            mode: "100644".into(),
            size: 10,
            sha: String::new(),
        })
        .collect();
    let tree = Tree::new("o", "r", "main", many, false);
    let (v, n) = tree.search(&Typed::new("file"), HITS_MAX);
    assert_eq!((v.len(), n), (200, 500));
    let (v, _) = tree.search(&Typed::new("src fi 49"), HITS_MAX);
    assert_eq!(v.len(), 15, "file049 … file449, file490–499");
}

#[cfg(unix)]
#[test]
fn a_tree_cut_short_lists_each_folder_as_it_opens() {
    let gh = FakeGh::new(
        "repos-truncated",
        vec![
            ("api repos/tokio-rs/axum".into(), out(REPO)),
            // 3.32.0: the top folder too big for one answer (its
            // `contents` then), and every path cut short.
            (
                "api repos/tokio-rs/axum/git/trees/main".into(),
                out(TRUNCATED),
            ),
            (
                "api repos/tokio-rs/axum/git/trees/main?recursive=1".into(),
                out(TRUNCATED),
            ),
            (
                "api repos/tokio-rs/axum/contents?ref=main".into(),
                out(
                    r#"[{"name":"axum","path":"axum","sha":"a","size":0,"type":"dir"},
                       {"name":"README.md","path":"README.md","sha":"b","size":9,"type":"symlink"},
                       {"name":"Cargo.toml","path":"Cargo.toml","sha":"c","size":12,"type":"file"}]"#,
                ),
            ),
            (
                "api repos/tokio-rs/axum/contents/axum?ref=main".into(),
                out(r#"[{"name":"src","path":"axum/src","sha":"d","size":0,"type":"dir"}]"#),
            ),
            (
                "api repos/tokio-rs/axum/contents/axum/src?ref=main".into(),
                out(
                    r#"[{"name":"routing","path":"axum/src/routing","sha":"e","size":0,"type":"dir"}]"#,
                ),
            ),
            (
                "api repos/tokio-rs/axum/contents/axum/src/routing?ref=main".into(),
                out(DIR),
            ),
        ],
    );
    let (mut r, _) = source(Some(&gh), None);
    let t = r.intern(Target::top("tokio-rs", "axum"));
    settle(&mut r, &[t]);
    let top = r.rows_at(&[t], 0, "");
    assert_eq!(
        texts(&top),
        [
            "axum/",
            "Cargo.toml",
            "(README.md  symlink (can't be grabbed))"
        ]
    );
    let axum = child(&top[0]);
    settle(&mut r, &[t, axum]);
    let src = child(&r.rows_at(&[t, axum], 0, "")[0]);
    settle(&mut r, &[t, axum, src]);
    let routing = child(&r.rows_at(&[t, axum, src], 0, "")[0]);
    settle(&mut r, &[t, axum, src, routing]);
    let rows = texts(&r.rows_at(&[t, axum, src, routing], 0, ""));
    assert!(rows.contains(&"mod.rs".to_string()), "{rows:?}");
    // The search covers what was opened, and says so.
    index(&mut r, t);
    let hits = texts(&r.rows_at(&[t], 0, "mod.rs"));
    assert_eq!(hits[0], "axum/src/routing/mod.rs");
    assert!(
        hits.last()
            .unwrap()
            .contains("searched only the folders opened so far")
    );
    assert_eq!(
        gh.calls().len(),
        7,
        "repo, top, then one contents call per folder (no sha), then every \
         path: {:?}",
        gh.calls()
    );
    // Cut short: not asked again.
    r.visit(&[t], "more", &wake());
    assert_eq!(gh.calls().len(), 7);
}

#[cfg(unix)]
#[test]
fn a_preview_is_code_and_binary_lfs_and_big_files_say_what_they_are() {
    let (mut r, t, gh, _) = axum_whole("repos-preview");
    let find = |r: &ReposSource, p: &str| -> u64 { id(&r.rows_at(&[t], 0, p)[0]) };
    let m = find(&r, "routing/mod.rs");
    assert_eq!(
        r.activate(&r.rows_at(&[t], 0, "routing/mod.rs")[0]),
        Action::Detail(m)
    );
    let d = preview(&mut r, m);
    assert_eq!(d.title, "mod.rs");
    assert!(matches!(&d.body, Body::Text { text, .. } if text.starts_with("//! Routing")));
    let cv = r.code_view(m).expect("text is code");
    assert_eq!(cv.file, "axum/src/routing/mod.rs");
    assert_eq!(cv.label, "tokio-rs/axum/axum/src/routing/mod.rs");
    assert_eq!((cv.first, cv.lines), (1, 3));
    assert_eq!(
        cv.link.as_deref(),
        Some("https://raw.githubusercontent.com/tokio-rs/axum/main/axum/src/routing/mod.rs")
    );
    let note = |r: &mut ReposSource, p: &str| -> String {
        let i = find(r, p);
        let d = preview(r, i);
        assert!(r.code_view(i).is_none(), "{p}: not code");
        match d.body {
            Body::Text { text, .. } => text,
            b => panic!("{b:?}"),
        }
    };
    assert_eq!(note(&mut r, "logo.png"), "binary · 80 B");
    assert_eq!(note(&mut r, "model.onnx"), "LFS pointer · 128.9 KB");
    let n = gh.calls().len();
    assert!(note(&mut r, "big.bin").starts_with("too big to preview · 3.2 MB"));
    assert_eq!(gh.calls().len(), n, "a file over 1 MB is not fetched");
    // Opening the same preview again asks nothing.
    preview(&mut r, m);
    assert_eq!(gh.calls().len(), n);
}

#[cfg(unix)]
#[test]
fn copy_takes_text_up_to_a_megabyte_and_the_raw_link() {
    let (mut r, t, _gh, copies) = axum_whole("repos-copy");
    let rows = r.rows_at(&[t], 0, "routing/mod.rs");
    let m = id(&rows[0]);
    // In the listing: fetched, then copied (a clip like any other).
    assert_eq!(
        r.copy_contents(m, &wake()).as_deref(),
        Some("copying mod.rs…")
    );
    let t0 = Instant::now();
    let mut said = None;
    while said.is_none() && t0.elapsed() < Duration::from_secs(5) {
        said = r.take_status();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(said.as_deref(), Some("copied mod.rs (60 B)"));
    assert!(copies.lock().unwrap()[0].starts_with("//! Routing"));
    // Binary and big: nothing copied, and why.
    let png = id(&r.rows_at(&[t], 0, "logo.png")[0]);
    preview(&mut r, png);
    assert_eq!(
        r.copy_contents(png, &wake()).as_deref(),
        Some("not copied: binary · 80 B")
    );
    let big = id(&r.rows_at(&[t], 0, "big.bin")[0]);
    assert_eq!(
        r.copy_contents(big, &wake()).as_deref(),
        Some("too big to copy · 3.2 MB (at most 1.0 MB)")
    );
    // Ctrl+p: a file's raw link, a folder's page.
    r.copy_link(m);
    let routing = id(&row(&r.rows_at(&[t], 0, "routing"), "axum/src/routing"));
    r.copy_link(routing);
    let c = copies.lock().unwrap().clone();
    assert_eq!(
        &c[1..],
        [
            "https://raw.githubusercontent.com/tokio-rs/axum/main/axum/src/routing/mod.rs",
            "https://github.com/tokio-rs/axum/tree/main/axum/src/routing",
        ]
    );
    assert_eq!(c.len(), 3, "binary and big copied nothing");
    // Shift+Enter: the file's page, in a pane.
    assert_eq!(
        r.page_op(m, &[t]),
        Some(browser::Op::Page {
            url: "https://github.com/tokio-rs/axum/blob/main/axum/src/routing/mod.rs".into(),
            to: Where::Pane
        })
    );
}

#[cfg(unix)]
#[test]
fn reopening_the_same_repo_at_the_same_ref_runs_no_gh_for_ten_minutes() {
    let (mut r, t, gh, _) = axum("repos-cache");
    assert_eq!(gh.calls().len(), 2);
    // Entered again: the tree is kept.
    r.on_open();
    settle(&mut r, &[t]);
    // Another way in to the same repository at the same ref: a link.
    let l = r
        .open_typed("https://github.com/tokio-rs/axum/blob/main/Cargo.toml")
        .unwrap();
    settle(&mut r, &[l]);
    assert_eq!(texts(&r.rows_at(&[l], 0, ""))[0], "assets/");
    assert_eq!(gh.calls().len(), 2, "no gh: {:?}", gh.calls());
    // The link's file is highlighted at its folder (the top).
    assert_eq!(r.take_jump(&[l]), Some((vec![l], vec![], 7)));
    // Ctrl+r asks again.
    r.reload(&[t]);
    settle(&mut r, &[t]);
    assert_eq!(gh.calls().len(), 4);
}

#[cfg(unix)]
#[test]
fn a_link_with_a_slash_in_its_ref_opens_its_folder_after_the_branch_lookup() {
    let mut routes = axum_routes();
    routes.push((
        "api repos/tokio-rs/axum/git/matching-refs/heads/dm".into(),
        out(REFS),
    ));
    routes.extend(folder_routes("tokio-rs/axum", "dm%2Fci-docs", TREE));
    let gh = FakeGh::new("repos-slash-ref", routes);
    let (mut r, _) = source(Some(&gh), None);
    let l = r
        .open_typed("https://github.com/tokio-rs/axum/tree/dm/ci-docs/axum/src")
        .unwrap();
    settle(&mut r, &[l]);
    // 3.32.0: the top folder, then each folder down to the link's (by
    // its sha), not every path.
    let calls = gh.calls();
    assert_eq!(
        calls[..3],
        [
            "api repos/tokio-rs/axum/git/matching-refs/heads/dm",
            "api repos/tokio-rs/axum/git/matching-refs/tags/dm",
            "api repos/tokio-rs/axum/git/trees/dm%2Fci-docs",
        ]
    );
    assert_eq!(calls.len(), 5, "axum, axum/src: {calls:?}");
    assert_eq!(tree_calls(&calls), (3, 0));
    let (levels, picks, row) = r.take_jump(&[l]).expect("the link's folder");
    assert_eq!(levels.len(), 3, "the repo, axum, src");
    assert_eq!(picks, [1, 0], "axum is the second folder; src axum's first");
    assert_eq!(row, 0);
    assert_eq!(
        r.crumbs(&levels),
        ["Repos", "tokio-rs/axum @ dm/ci-docs /axum/src"]
    );
    assert_eq!(r.take_jump(&[l]), None, "taken once");
}

#[cfg(unix)]
#[test]
fn a_ref_github_lacks_says_so_and_offers_the_default_branch() {
    let gh = FakeGh::new(
        "repos-bad-ref",
        vec![("api repos/tokio-rs/axum".into(), out(REPO))],
    );
    let (mut r, _) = source(Some(&gh), None);
    let l = r
        .open_typed("https://github.com/tokio-rs/axum/tree/nope")
        .unwrap();
    settle(&mut r, &[l]);
    let rows = r.rows_at(&[l], 0, "");
    assert_eq!(
        texts(&rows),
        [
            "(no branch or tag nope in tokio-rs/axum)",
            "Open tokio-rs/axum at main"
        ]
    );
    let top = r.intern(Target::top("tokio-rs", "axum"));
    assert_eq!(r.activate(&rows[1]), Action::Descend(top));
    // A repository that is not there (or not for this login).
    let gone = r.open_typed("tokio-rs/nothing-here").unwrap();
    settle(&mut r, &[gone]);
    assert_eq!(
        texts(&r.rows_at(&[gone], 0, "")),
        ["(not found, or no access on github.com)"]
    );
}

#[cfg(unix)]
#[test]
fn ctrl_g_on_a_pull_request_opens_its_head_so_a_fork_opens_the_fork() {
    let gh = FakeGh::new(
        "repos-pr",
        vec![("api repos/tokio-rs/axum/pulls/3993".into(), out(PULL))]
            .into_iter()
            .chain(folder_routes("dana/axum", "skip-empty-url-params", TREE))
            .collect(),
    );
    let (mut r, _) = source(Some(&gh), None);
    let t = r.open_pr("tokio-rs/axum", 3993).unwrap();
    assert_eq!(r.crumbs(&[t]), ["Repos", "tokio-rs/axum#3993"]);
    settle(&mut r, &[t]);
    assert_eq!(
        gh.calls(),
        [
            "api repos/tokio-rs/axum/pulls/3993",
            "api repos/dana/axum/git/trees/skip-empty-url-params"
        ]
    );
    assert_eq!(
        r.crumbs(&[t]),
        ["Repos", "dana/axum @ skip-empty-url-params /"]
    );
    // Browser's pull request row names it.
    let (b, _, _) = crate::sources::browser::tests::fake(false);
    let pr = Row::Node {
        source: SourceId::Browser,
        text: "tokio-rs/axum#3993  skip empty url params".into(),
        hint: String::new(),
        tag: String::new(),
        id: 1 << 62 | 3993,
        child: None,
        dim: false,
    };
    assert_eq!(b.pr_of(&pr), Some(("tokio-rs/axum".into(), 3993)));
    assert!(
        b.keys(Some(&pr))
            .contains(&"Ctrl+g browse its code".to_string())
    );
}

#[cfg(unix)]
#[test]
fn the_top_lists_the_clip_recent_and_clones_and_a_typed_repo_first() {
    let gh = FakeGh::new("repos-top", vec![]);
    let (mut r, _) = source(Some(&gh), None);
    let roots = crate::paths::test_dir("repos-top-roots");
    let git = roots.join("rust/pluck/.git");
    std::fs::create_dir_all(&git).unwrap();
    std::fs::write(
        git.join("config"),
        "[remote \"origin\"]\n\turl = git@github.com:dhishumb/pluck.git\n",
    )
    .unwrap();
    r.set_github("", &[roots.display().to_string()]);
    r.set_state(&["tokio-rs/axum".into(), "rust-lang/cargo".into()], "");
    r.set_clip(Some(
        "https://github.com/rust-lang/cargo/tree/master/src/cargo/core",
    ));
    settle(&mut r, &[]);
    let t0 = Instant::now();
    while matches!(r.clones, Load::Loading) && t0.elapsed() < Duration::from_secs(5) {
        r.visit(&[], "", &wake());
        std::thread::sleep(Duration::from_millis(5));
    }
    let top = r.rows_at(&[], 0, "");
    assert_eq!(
        texts(&top),
        [
            "From clipboard: rust-lang/cargo/src/cargo/core",
            "tokio-rs/axum",
            "rust-lang/cargo",
            "dhishumb/pluck",
        ]
    );
    assert_eq!(tags(&top)[1..], ["recent", "recent", "clone"]);
    // A clip on another host, or not a link: no row.
    r.set_clip(Some("https://gitlab.com/o/r"));
    assert!(!texts(&r.rows_at(&[], 0, ""))[0].starts_with("From clipboard"));
    // Typed `owner/repo` or a link: its row first.
    assert_eq!(
        texts(&r.rows_at(&[], 0, "serde-rs/serde"))[0],
        "Open serde-rs/serde"
    );
    assert_eq!(
        texts(&r.rows_at(&[], 0, "https://github.com/o/r/blob/main/a/b.rs"))[0],
        "Browse o/r/a/b.rs"
    );
    // Ctrl+Backspace forgets a recent row.
    let first = id(&top[1]);
    assert_eq!(r.forget(first).as_deref(), Some("forgot tokio-rs/axum"));
    assert_eq!(texts(&r.rows_at(&[], 0, ""))[0], "rust-lang/cargo");
    assert_eq!(r.forget(id(&top[3])), None, "a clone is not forgotten");
    std::fs::remove_dir_all(&roots).unwrap();
}

#[cfg(unix)]
#[test]
fn search_waits_for_a_pause_and_never_runs_two_gh_at_once() {
    let gh = FakeGh::new(
        "repos-search-gh",
        vec![(
            "search repos --json *".into(),
            Answer::Slow(1, FOUND.as_bytes().to_vec()),
        )],
    );
    let (mut r, _) = source(Some(&gh), None);
    let w = wake();
    // Under 3 characters: nothing, however long.
    r.visit(&[], "ax", &w);
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    r.visit(&[], "ax", &w);
    assert!(gh.calls().is_empty());
    assert_eq!(
        texts(&r.rows_at(&[], 0, "ax")),
        ["(type 3 letters or more to search GitHub)"]
    );
    // Typed on: still nothing before the pause.
    r.visit(&[], "axu", &w);
    r.visit(&[], "axu", &w);
    assert!(gh.calls().is_empty(), "no search before the pause");
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    r.visit(&[], "axu", &w);
    assert_eq!(texts(&r.rows_at(&[], 0, "axu")), ["(searching GitHub…)"]);
    let t0 = Instant::now();
    while gh.calls().is_empty() && t0.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    // A newer text while it runs: the old one is cancelled, and the new
    // one starts only once it has ended.
    r.visit(&[], "axum", &w);
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(5) {
        r.visit(&[], "axum", &w);
        if r.found.as_ref().is_some_and(|(q, _)| q == "axum") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let calls = gh.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].ends_with("-- axu"));
    assert!(calls[1].ends_with("-- axum"));
    assert_eq!(r.peak.load(Ordering::SeqCst), 1, "never two gh at once");
    let rows = r.rows_at(&[], 0, "axum");
    assert_eq!(texts(&rows)[0], "tokio-rs/axum");
    assert!(tags(&rows)[0].starts_with("★ 28k · "));
    assert!(tags(&rows).last().unwrap().ends_with("private"));
}

// ───────── 3.40.0: `/words` searches inside the files (GitHub's code search) ─────────

/// GitHub's documented `search/code` answer with text matches (spec, not
/// a live read: no real GitHub from tests).
const CODE: &str = include_str!("testdata/gh-spec-api-search-code.json");
/// The code search the fake `gh` answers (any words).
const CODE_ROUTE: &str = "api -X GET search/code *";
/// axum/src/routing/mod.rs with `route_layer` on line 5.
const MOD_RS: &str = "//! Routing\n\nuse x;\n\npub fn route_layer() {}\n";

/// tokio-rs/axum at main, loaded, GitHub's code search answering `code`
/// (and mod.rs holding `route_layer` on line 5).
#[cfg(unix)]
fn axum_code(name: &str, code: Answer) -> (ReposSource, usize, FakeGh) {
    let mut routes = vec![
        (CODE_ROUTE.to_string(), code),
        (
            format!("api repos/tokio-rs/axum/contents/axum/src/routing/mod.rs?ref=main{RAW}"),
            out(MOD_RS),
        ),
    ];
    routes.extend(axum_routes());
    let gh = FakeGh::new(name, routes);
    let (mut r, _) = source(Some(&gh), None);
    let t = r.intern(Target::top("tokio-rs", "axum"));
    settle(&mut r, &[t]);
    (r, t, gh)
}

/// The code searches `gh` was asked for.
#[cfg(unix)]
fn code_calls(gh: &FakeGh) -> Vec<String> {
    gh.calls_on()
        .into_iter()
        .map(|(_, a)| a)
        .filter(|c| c.contains("search/code"))
        .collect()
}

/// Visit `path` with `q` until `done` (5 s at most).
fn visit_until(
    r: &mut ReposSource,
    path: &[usize],
    q: &str,
    mut done: impl FnMut(&ReposSource) -> bool,
) {
    let t = Instant::now();
    while !done(r) && t.elapsed() < Duration::from_secs(5) {
        r.visit(path, q, &wake());
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Visit `path` with `q` for `PAUSE` and a little more: long enough for
/// a search that would start to have started (its `gh` logged).
fn linger(r: &mut ReposSource, path: &[usize], q: &str) {
    let t = Instant::now();
    while t.elapsed() < PAUSE + Duration::from_millis(300) {
        r.visit(path, q, &wake());
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Whether the code search's answer for `words` is in.
fn answered(words: &str) -> impl Fn(&ReposSource) -> bool + '_ {
    move |r: &ReposSource| r.code.as_ref().is_some_and(|c| c.words == words)
}

fn hints(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| match r {
            Row::Node { hint, .. } => hint.clone(),
            _ => String::new(),
        })
        .collect()
}

/// `/words` in a repository: nothing under 3 characters or before the
/// pause; then one `gh api -X GET search/code` with the repository's
/// qualifier and the text-match type, a row per file with the line that
/// matched, the preview pane's fragments; no path list; clearing the
/// field gives the tree back and runs nothing.
#[cfg(unix)]
#[test]
fn a_slash_searches_inside_the_files_on_github_after_a_pause() {
    let (mut r, t, gh) = axum_code("repos-code", out(CODE));
    let w = wake();
    let before = gh.calls().len();
    assert_eq!(r.search_tip(&[t]), Some(REPO_TIP));
    assert_eq!(
        r.search_tip(&[]),
        Some(LIST_TIP),
        "unreleased: on the list, inside the highlighted repository"
    );
    // Under 3 characters after the `/` (a `repo:` typed not counted):
    // nothing, however long.
    for q in ["/ro", "/", "/ repo:other/x"] {
        linger(&mut r, &[t], q);
        assert_eq!(
            texts(&r.rows_at(&[t], 0, q)),
            ["(type 3 letters or more after / to search inside tokio-rs/axum's files)"],
            "{q}"
        );
    }
    assert!(code_calls(&gh).is_empty());
    // Typed on: still nothing before the pause (watched for half of it).
    let t0 = Instant::now();
    while t0.elapsed() < PAUSE / 2 {
        r.visit(&[t], "/route_layer", &w);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(code_calls(&gh).is_empty(), "no search before the pause");
    assert_eq!(
        texts(&r.rows_at(&[t], 0, "/route_layer")),
        ["(searching inside the files on GitHub…)"]
    );
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    visit_until(&mut r, &[t], "/route_layer", answered("route_layer"));
    assert_eq!(
        code_calls(&gh),
        [
            "api -X GET search/code -f q=route_layer repo:tokio-rs/axum -f per_page=30 \
          -H Accept: application/vnd.github.text-match+json"
        ]
    );
    assert_eq!(
        gh.calls().len(),
        before + 1,
        "the code search only: the open ref is the default branch, and no path list"
    );
    assert_eq!(tree_calls(&gh.calls()).1, 0, "nothing indexed");
    assert_eq!(r.busy_note(&[t], "/route_layer"), None);
    let rows = r.rows_at(&[t], 0, "/route_layer");
    assert_eq!(
        texts(&rows),
        [
            "axum/src/routing/mod.rs",
            "axum/src/docs/routing/route_layer.md",
            "axum/src/routing/tests/route_layer_tests.rs",
            "(3 of 41 files shown · type more to narrow it)",
        ]
    );
    assert_eq!(
        hints(&rows)[..3],
        [
            "pub fn route_layer<L>(self, layer: L) -> Self",
            "Use `Router::Route_Layer` to add middleware",
            "(its path matched)",
        ]
    );
    assert_eq!(tags(&rows)[..3], ["", "", ""], "from the open ref");
    // The row: its folder dim, the match in the accent.
    let m = id(&rows[0]);
    let (text, hint) = r.row_spans(m, "", "", 80).unwrap();
    assert_eq!(
        (text[0].text.as_str(), text[0].dim, text[1].text.as_str()),
        ("axum/src/routing/", true, "mod.rs")
    );
    assert!(
        hint.iter()
            .any(|s| s.text == "route_layer" && s.tone == Tone::Key)
    );
    // The preview pane: every fragment, the matches in the accent, `⋯`
    // between them, no line numbers.
    assert!(r.is_hit(m) && !r.is_hit(id(&rows[3])) && !r.is_hit(INFO_ID));
    let p = r.hit_preview(m).unwrap();
    assert!(p.bare);
    assert_eq!(
        (p.symbol.as_str(), p.kind.as_str()),
        ("mod.rs", "axum/src/routing")
    );
    let lines: Vec<String> = p
        .lines
        .iter()
        .map(|l| l.iter().map(|s| s.text.as_str()).collect())
        .collect();
    assert_eq!(
        lines,
        [
            "    #[track_caller]",
            "    pub fn route_layer<L>(self, layer: L) -> Self",
            "    where",
            "⋯",
            "/// Größe: route_layer wraps only the routes",
            "fn wrap() {}",
        ]
    );
    let lit = p
        .lines
        .iter()
        .flatten()
        .filter(|s| s.tone == Tone::Key)
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>();
    assert_eq!(lit, ["route_layer", "route_layer"]);
    let m = crate::platform::MOD_LABEL;
    assert_eq!(
        r.keys(&[t], Some(&rows[0])),
        [
            "Enter preview".to_string(),
            format!("{m}c copy"),
            format!("{m}p link"),
            "Shift+Enter on GitHub".into()
        ]
    );
    // The same words again: asked nothing.
    linger(&mut r, &[t], "/route_layer");
    assert_eq!(code_calls(&gh).len(), 1);
    // Cleared: the tree as it was, and nothing runs.
    linger(&mut r, &[t], "");
    assert_eq!(texts(&r.rows_at(&[t], 0, ""))[0], "assets/");
    assert_eq!(gh.calls().len(), before + 1);
    // Ctrl+r asks again, once.
    r.reload(&[t]);
    settle(&mut r, &[t]);
    visit_until(&mut r, &[t], "/route_layer", answered("route_layer"));
    assert_eq!(code_calls(&gh).len(), 2);
}

/// Enter on a file found previews it as the tree's file does, at the
/// first line holding the match; Ctrl+c, Ctrl+p and Shift+Enter (at that
/// line) work on it.
#[cfg(unix)]
#[test]
fn enter_on_a_code_search_file_previews_it_at_the_line_that_matched() {
    let (mut r, t, gh) = axum_code("repos-code-enter", out(CODE));
    r.visit(&[t], "/route_layer", &wake());
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    visit_until(&mut r, &[t], "/route_layer", answered("route_layer"));
    let rows = r.rows_at(&[t], 0, "/route_layer");
    let m = id(&rows[0]);
    assert_eq!(r.activate(&rows[0]), Action::Detail(m));
    assert_eq!(r.activate(&rows[3]), Action::Nothing, "a note");
    let d = preview(&mut r, m);
    assert_eq!(d.title, "mod.rs");
    assert!(matches!(&d.body, Body::Text { text, .. } if text == MOD_RS));
    assert!(
        gh.calls().contains(&format!(
            "api repos/tokio-rs/axum/contents/axum/src/routing/mod.rs?ref=main{RAW}"
        )),
        "fetched as the tree's file is"
    );
    let cv = r.code_view(m).expect("text is code");
    assert_eq!(
        (cv.file.as_str(), cv.hit, cv.lines),
        ("axum/src/routing/mod.rs", 5, 5)
    );
    assert_eq!(cv.label, "tokio-rs/axum/axum/src/routing/mod.rs");
    assert_eq!(
        cv.link.as_deref(),
        Some("https://raw.githubusercontent.com/tokio-rs/axum/main/axum/src/routing/mod.rs")
    );
    assert_eq!(r.detail_keys(m).len(), 2);
    assert_eq!(
        r.page_op(m, &[t]),
        Some(browser::Op::Page {
            url: "https://github.com/tokio-rs/axum/blob/main/axum/src/routing/mod.rs#L5".into(),
            to: Where::Pane
        })
    );
    // Its text, from the preview (no call).
    let n = gh.calls().len();
    assert_eq!(
        r.copy_contents(m, &wake()),
        Some(format!("copied mod.rs ({} B)", MOD_RS.len()))
    );
    assert_eq!(gh.calls().len(), n);
    assert_eq!(
        r.copy_link(m).as_deref(),
        Some("copied https://raw.githubusercontent.com/tokio-rs/axum/main/axum/src/routing/mod.rs")
    );
    // A file found by its path only opens at its top.
    let only = id(&rows[2]);
    assert_eq!(r.activate(&rows[2]), Action::Detail(only));
    assert!(r.hit_preview(only).is_some());
    // Not marked or saved from here.
    assert!(!r.is_entry(&rows[0]));
}

/// A newer text cancels the code search running and starts once it has
/// ended; the top's search waits for a code search's process too: never
/// two `gh` at once.
#[cfg(unix)]
#[test]
fn a_newer_code_search_cancels_the_one_running_and_never_two_gh_run() {
    let mut routes = vec![
        (
            CODE_ROUTE.to_string(),
            Answer::Slow(1, CODE.as_bytes().to_vec()),
        ),
        (
            "search repos --json *".into(),
            Answer::Out(FOUND.as_bytes().to_vec()),
        ),
    ];
    routes.extend(axum_routes());
    let gh = FakeGh::new("repos-code-newer", routes);
    let (mut r, _) = source(Some(&gh), None);
    let t = r.intern(Target::top("tokio-rs", "axum"));
    settle(&mut r, &[t]);
    let w = wake();
    r.visit(&[t], "/route", &w);
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    r.visit(&[t], "/route", &w);
    let t0 = Instant::now();
    while code_calls(&gh).is_empty() && t0.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    // A newer text while it runs: cancelled, and the new one starts only
    // once it has ended.
    r.visit(&[t], "/route_layer", &w);
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    let mut saw_older = false;
    visit_until(&mut r, &[t], "/route_layer", |r| {
        let words = r.code.as_ref().map(|c| c.words.as_str());
        saw_older |= words == Some("route");
        words == Some("route_layer")
    });
    assert!(
        !saw_older,
        "the older search was cancelled: its answer is dropped"
    );
    let calls = code_calls(&gh);
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].contains("q=route repo:tokio-rs/axum"));
    assert!(calls[1].contains("q=route_layer repo:tokio-rs/axum"));
    assert_eq!(r.code.as_ref().unwrap().words, "route_layer");
    // A code search running, then the top's: it waits for it to end.
    r.visit(&[t], "/router", &w);
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    r.visit(&[t], "/router", &w);
    let t0 = Instant::now();
    while code_calls(&gh).len() < 3 && t0.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    r.visit(&[], "axum", &w);
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(5) {
        r.visit(&[], "axum", &w);
        if r.found.as_ref().is_some_and(|(q, _)| q == "axum") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(r.found.as_ref().is_some_and(|(q, _)| q == "axum"));
    assert_eq!(r.peak.load(Ordering::SeqCst), 1, "never two gh at once");
    // Left with nothing typed: nothing more runs.
    let n = gh.calls().len();
    linger(&mut r, &[t], "");
    assert_eq!(gh.calls().len(), n);
}

/// GitHub's rate limit is one quiet row; nothing retries by itself, and
/// no other code search starts for `CODE_HOLD`; then what was typed runs
/// once. The tree stays usable throughout.
#[cfg(unix)]
#[test]
fn githubs_rate_limit_is_one_quiet_row_and_nothing_retries() {
    let limit = "gh: API rate limit exceeded for user ID 1. (HTTP 403)\n".to_string();
    let (mut r, t, gh) = axum_code("repos-code-limit", Answer::Fail(1, limit));
    let w = wake();
    r.visit(&[t], "/route_layer", &w);
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    visit_until(&mut r, &[t], "/route_layer", answered("route_layer"));
    let row = format!("({CODE_LIMIT_ROW})");
    assert_eq!(
        texts(&r.rows_at(&[t], 0, "/route_layer")),
        std::slice::from_ref(&row)
    );
    assert!(r.code_hold.is_some_and(|h| h > Instant::now()));
    linger(&mut r, &[t], "/route_layer");
    assert_eq!(code_calls(&gh).len(), 1, "nothing retries");
    // Other words while held: none runs, the same row.
    linger(&mut r, &[t], "/router");
    assert_eq!(code_calls(&gh).len(), 1, "held");
    assert_eq!(texts(&r.rows_at(&[t], 0, "/router")), [row]);
    // The tree is as it was.
    assert_eq!(texts(&r.rows_at(&[t], 0, ""))[0], "assets/");
    // The hold over: what was typed runs, once.
    r.code_hold = Some(Instant::now());
    visit_until(&mut r, &[t], "/router", answered("router"));
    r.visit(&[t], "/router", &w);
    assert_eq!(code_calls(&gh).len(), 2);
}

/// Any other failure is one dim row too: no `gh`, no login, a search
/// GitHub refuses; the tree stays.
#[cfg(unix)]
#[test]
fn a_failed_code_search_is_one_quiet_row_and_the_tree_stays() {
    let logged_out = include_str!("testdata/gh-spec-not-logged-in-stderr.txt").to_string();
    for (name, answer, want) in [
        (
            "repos-code-login",
            Answer::Fail(4, logged_out),
            "gh isn't logged in to github.com · run gh auth login --hostname github.com",
        ),
        (
            "repos-code-422",
            Answer::Fail(1, "gh: Validation Failed (HTTP 422)\n".into()),
            "GitHub won't search this repository's code (not indexed yet, or the words were refused)",
        ),
        (
            "repos-code-junk",
            Answer::Out(b"<html>".to_vec()),
            "gh: couldn't read gh's answer (expected value at line 1 column 1)",
        ),
    ] {
        let (mut r, t, _gh) = axum_code(name, answer);
        r.visit(&[t], "/route_layer", &wake());
        std::thread::sleep(PAUSE + Duration::from_millis(50));
        visit_until(&mut r, &[t], "/route_layer", answered("route_layer"));
        let mut rows = vec![format!("({want})")];
        if name == "repos-code-422" {
            // Unreleased: what GitHub won't search can be searched in a
            // clone (no fetch here: no cache).
            rows.push("(clone it under ~/source and /word searches your clone instead)".into());
        }
        assert_eq!(texts(&r.rows_at(&[t], 0, "/route_layer")), rows, "{name}");
        assert_eq!(texts(&r.rows_at(&[t], 0, ""))[0], "assets/", "{name}");
    }
    // No `gh` at all: the row that says what to run, and no search.
    let (mut r, _) = source(None, None);
    let t = r.intern(Target::top("tokio-rs", "axum"));
    let (entries, _) = github::parse_tree(TREE).unwrap();
    r.opened.insert(
        t,
        Opened {
            stage: Stage::Ready {
                tree: Arc::new(Tree::new("tokio-rs", "axum", "main", entries, false)),
                at: Instant::now(),
            },
            ..Opened::new()
        },
    );
    r.visit(&[t], "/route_layer", &wake());
    assert_eq!(
        texts(&r.rows_at(&[t], 0, "/route_layer")),
        ["(gh isn't installed · brew install gh, then gh auth login --hostname github.com)"]
    );
}

/// GitHub searches the default branch only: at another ref the rows say
/// where they are from (the default branch asked once, then kept) and the
/// file opens there; when the default branch can't be had, a note says
/// it may not be the open ref.
#[cfg(unix)]
#[test]
fn at_another_ref_the_results_say_they_are_from_the_default_branch() {
    let mut routes = vec![(CODE_ROUTE.to_string(), out(CODE))];
    routes.extend(folder_routes("tokio-rs/axum", "v0.8.0", TREE));
    routes.extend(axum_routes());
    let gh = FakeGh::new("repos-code-ref", routes);
    let (mut r, _) = source(Some(&gh), None);
    let l = r
        .open_typed("https://github.com/tokio-rs/axum/tree/v0.8.0")
        .unwrap();
    settle(&mut r, &[l]);
    assert_eq!(r.crumbs(&[l]), ["Repos", "tokio-rs/axum @ v0.8.0 /"]);
    r.visit(&[l], "/route_layer", &wake());
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    visit_until(&mut r, &[l], "/route_layer", answered("route_layer"));
    let rows = r.rows_at(&[l], 0, "/route_layer");
    assert_eq!(tags(&rows)[..3], ["@ main", "@ main", "@ main"]);
    assert_eq!(
        texts(&rows).last().unwrap(),
        "(from main, the default branch: GitHub searches only that one, not v0.8.0)"
    );
    // The file opens at the branch searched.
    preview(&mut r, id(&rows[0]));
    assert!(
        gh.calls().contains(
            &"api repos/tokio-rs/axum/contents/axum/src/routing/mod.rs?ref=main -H Accept: \
              application/vnd.github.raw"
                .to_string()
        ),
        "{:?}",
        gh.calls()
    );
    // Another search: the default branch is not asked again.
    r.visit(&[l], "/routing", &wake());
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    visit_until(&mut r, &[l], "/routing", answered("routing"));
    let asked = gh
        .calls()
        .iter()
        .filter(|c| *c == "api repos/tokio-rs/axum")
        .count();
    assert_eq!(asked, 1, "{:?}", gh.calls());
    // The default branch not to be had: the note says it may not be this.
    let mut routes = vec![
        (
            "api repos/tokio-rs/axum".to_string(),
            Answer::Fail(1, "gh: Server Error (HTTP 502)\n".into()),
        ),
        (CODE_ROUTE.to_string(), out(CODE)),
    ];
    routes.extend(folder_routes("tokio-rs/axum", "v0.8.0", TREE));
    let gh = FakeGh::new("repos-code-ref-unknown", routes);
    let (mut r, _) = source(Some(&gh), None);
    let l = r
        .open_typed("https://github.com/tokio-rs/axum/tree/v0.8.0")
        .unwrap();
    settle(&mut r, &[l]);
    r.visit(&[l], "/route_layer", &wake());
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    visit_until(&mut r, &[l], "/route_layer", answered("route_layer"));
    let rows = r.rows_at(&[l], 0, "/route_layer");
    assert_eq!(tags(&rows)[0], "");
    assert_eq!(
        texts(&rows).last().unwrap(),
        "(GitHub searches only the default branch, which may not be v0.8.0)"
    );
}

/// An Enterprise host: the code search goes to it as every call does
/// (`GH_HOST`), with the same arguments.
#[cfg(unix)]
#[test]
fn a_code_search_goes_to_the_settings_host() {
    let mut routes = vec![(CODE_ROUTE.to_string(), out(CODE))];
    routes.extend(axum_routes());
    let gh = FakeGh::new("repos-code-host", routes);
    let (mut r, _) = source(Some(&gh), None);
    r.set_github("github.work.example", &[]);
    let t = r.intern(Target::top("tokio-rs", "axum"));
    settle(&mut r, &[t]);
    r.visit(&[t], "/route_layer", &wake());
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    visit_until(&mut r, &[t], "/route_layer", answered("route_layer"));
    let calls = gh.calls_on();
    assert!(calls.len() >= 3, "{calls:?}");
    assert!(
        calls.iter().all(|(h, _)| h == "github.work.example"),
        "GH_HOST on every call: {calls:?}"
    );
    assert_eq!(
        calls.last().unwrap().1,
        "api -X GET search/code -f q=route_layer repo:tokio-rs/axum -f per_page=30 \
         -H Accept: application/vnd.github.text-match+json"
    );
    assert_eq!(
        texts(&r.rows_at(&[t], 0, "/route_layer"))[0],
        "axum/src/routing/mod.rs"
    );
}

/// tokio-rs/axum with `marks` (paths, each marked in the folder `base`).
#[cfg(unix)]
fn marked(r: &mut ReposSource, t: usize, marks: &[(&str, &str)]) -> Plan {
    let tree = r.tree_of(t).unwrap().clone();
    let v: Vec<Mark> = marks
        .iter()
        .map(|(p, base)| Mark {
            idx: tree.find(p).unwrap(),
            base: base.to_string(),
        })
        .collect();
    plan(&tree, &v)
}

#[cfg(unix)]
#[test]
fn a_save_keeps_paths_below_the_folder_marked_in_and_a_lone_file_goes_straight_in() {
    let (mut r, t, _gh, _) = axum_whole("repos-plan");
    let p = marked(&mut r, t, &[("axum/src/routing", "axum/src")]);
    let rels: Vec<&str> = p.files.iter().map(|f| f.rel.as_str()).collect();
    assert_eq!(
        rels,
        [
            "routing/future.rs",
            "routing/method_routing.rs",
            "routing/mod.rs",
            "routing/tests/mod.rs"
        ]
    );
    assert_eq!(p.summary(), "1 folder (4 files) · 121.0 KB");
    let p = marked(&mut r, t, &[("axum/src/lib.rs", "axum/src")]);
    assert_eq!(p.files[0].rel, "lib.rs", "a lone file: straight in");
    let p = marked(
        &mut r,
        t,
        &[("Cargo.toml", ""), ("axum/Cargo.toml", ""), ("vendor", "")],
    );
    let rels: Vec<&str> = p.files.iter().map(|f| f.rel.as_str()).collect();
    assert_eq!(
        rels,
        ["Cargo.toml", "axum/Cargo.toml"],
        "the submodule is skipped"
    );
    // Over 500 files (or 100 MB) asks first.
    let mut big = p.clone();
    big.files = (0..501)
        .map(|i| Want {
            path: format!("f{i}"),
            rel: format!("f{i}"),
            size: 1,
        })
        .collect();
    assert!(big.big());
    assert!(!p.big());
}

#[cfg(unix)]
#[test]
fn the_destination_starts_at_the_focused_pane_and_left_right_cycle_three_choices() {
    let (mut r, t, _gh, _) = axum("repos-dest");
    let ply = Arc::new(crate::ply::tests::FakePly::new("ply 3.3.0", LS));
    r.ply = Some(ply.clone() as Arc<dyn Runner>);
    r.set_state(&[], "~/work/grabbed");
    let rows = r.rows_at(&[t], 0, "");
    let w = wake();
    r.begin_save(&[t], Some(&row(&rows, "Cargo.toml")), &w)
        .unwrap();
    let t0 = Instant::now();
    let mut dest = None;
    while dest.is_none() && t0.elapsed() < Duration::from_secs(5) {
        dest = r.take_form();
        std::thread::sleep(Duration::from_millis(5));
    }
    // `work` is the most recently used live session; its focused pane's.
    assert_eq!(dest.as_deref(), Some("/Users/me/src/demo"));
    assert_eq!(ply.calls(), [["ls", "--json"]]);
    assert_eq!(
        r.choices(),
        ["/Users/me/src/demo", "~/Downloads/axum", "~/work/grabbed"]
    );
    assert_eq!(
        r.cycle("/Users/me/src/demo", false).unwrap(),
        "~/Downloads/axum"
    );
    assert_eq!(
        r.cycle("~/Downloads/axum", false).unwrap(),
        "~/work/grabbed"
    );
    assert_eq!(
        r.cycle("~/work/grabbed", false).unwrap(),
        "/Users/me/src/demo"
    );
    assert_eq!(
        r.cycle("/Users/me/src/demo", true).unwrap(),
        "~/work/grabbed"
    );
    assert_eq!(
        r.cycle("/somewhere/typed", false).unwrap(),
        "/Users/me/src/demo"
    );
    let rows = texts(&r.save_rows("/Users/me/src/demo"));
    assert_eq!(rows[0], "Save 1 file · 1.6 KB to /Users/me/src/demo");
    assert!(!r.cancel_save(), "Esc closes the form");
    // No Ply (or no pane): ~/Downloads.
    r.ply = None;
    r.begin_save(&[t], Some(&row(&r.rows_at(&[t], 0, ""), "Cargo.toml")), &w)
        .unwrap();
    assert_eq!(r.take_form().as_deref(), Some("~/Downloads"));
    let none: Vec<crate::ply::Session> = Vec::new();
    assert_eq!(focused_pane(&none), None);
}

#[cfg(unix)]
#[test]
fn saving_skips_what_exists_ctrl_enter_overwrites_and_files_are_not_executable() {
    let (mut r, t, gh, _) = axum_whole("repos-save");
    let dest = crate::paths::test_dir("repos-save-dest");
    let p = marked(
        &mut r,
        t,
        &[("axum/src/routing", "axum/src"), ("bin/run.sh", "bin")],
    );
    std::fs::create_dir_all(dest.join("routing")).unwrap();
    std::fs::write(dest.join("routing/mod.rs"), "mine").unwrap();
    let g = Gh {
        bin: gh.bin(),
        host: "github.com".into(),
    };
    let (cancel, progress) = (AtomicBool::new(false), Progress::default());
    let s = run_save(&g, &p, &dest, "~/x", false, &cancel, &progress);
    assert_eq!(s.written, 4);
    assert_eq!(s.exists, ["routing/mod.rs"]);
    assert_eq!(
        s.line(),
        "Saved 4 files to ~/x · 1 exists, skipped · Ctrl+Enter overwrites"
    );
    assert_eq!(
        std::fs::read_to_string(dest.join("routing/mod.rs")).unwrap(),
        "mine"
    );
    assert_eq!(
        std::fs::read_to_string(dest.join("routing/tests/mod.rs")).unwrap(),
        "// tests\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dest.join("run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0, "never executable");
    }
    // An existing file is not fetched at all.
    assert!(!gh.calls().iter().any(|c| c.contains("routing/mod.rs?ref")));
    let s = run_save(&g, &p, &dest, "~/x", true, &cancel, &progress);
    assert_eq!((s.written, s.exists.len()), (5, 0));
    assert!(
        std::fs::read_to_string(dest.join("routing/mod.rs"))
            .unwrap()
            .starts_with("//! Routing")
    );
    // Stopped before it starts: nothing more is written.
    let stop = AtomicBool::new(true);
    let s = run_save(&g, &p, &dest.join("later"), "~/y", false, &stop, &progress);
    assert!(s.cancelled && s.written == 0);
    std::fs::remove_dir_all(&dest).unwrap();
}

#[cfg(unix)]
#[test]
fn a_path_with_dots_an_absolute_one_or_a_symlink_writes_nothing_outside() {
    let root = crate::paths::test_dir("repos-safe");
    let outside = crate::paths::test_dir("repos-safe-outside");
    let root = std::fs::canonicalize(&root).unwrap();
    for bad in [
        "../x",
        "a/../../x",
        "/etc/x",
        "a//b",
        "",
        "a\\b",
        "c:x",
        "a\0b",
    ] {
        assert!(safe_target(&root, bad).is_err(), "{bad:?}");
    }
    // A folder on the way that is a symlink out: refused, not followed.
    std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
    assert!(safe_target(&root, "link/x.rs").is_err());
    // The file's own place a symlink: refused, and never written through.
    std::os::unix::fs::symlink(outside.join("victim"), root.join("f.rs")).unwrap();
    assert!(safe_target(&root, "f.rs").is_err());
    assert!(write_file(&root.join("f.rs"), b"x", true).is_err());
    assert!(write_file(&root.join("f.rs"), b"x", false).is_ok_and(|w| w == Wrote::Exists));
    // A good one: folders made below the root.
    let ok = safe_target(&root, "a/b/c.rs").unwrap();
    assert!(ok.starts_with(&root));
    assert_eq!(write_file(&ok, b"fn x() {}", false), Ok(Wrote::Written));
    assert_eq!(write_file(&ok, b"again", false), Ok(Wrote::Exists));
    // Downloads making the same folder at once: each finds it made.
    std::thread::scope(|sc| {
        for k in 0..8 {
            let root = &root;
            sc.spawn(move || {
                safe_target(root, &format!("same/deep/f{k}.rs")).unwrap();
            });
        }
    });
    assert_eq!(
        std::fs::read_dir(&outside).unwrap().count(),
        0,
        "nothing outside"
    );
    std::fs::remove_dir_all(&root).unwrap();
    std::fs::remove_dir_all(&outside).unwrap();
}

#[test]
fn without_gh_the_top_says_what_to_run() {
    let (r, _) = source(None, None);
    assert_eq!(
        texts(&r.rows_at(&[], 0, "")),
        ["(gh isn't installed · brew install gh, then gh auth login --hostname github.com)"]
    );
}

#[cfg(unix)]
#[test]
fn a_big_save_asks_first_and_the_second_enter_saves() {
    let (mut r, t, _gh, _) = axum("repos-big");
    let w = wake();
    let rows = r.rows_at(&[t], 0, "");
    r.begin_save(&[t], Some(&row(&rows, "Cargo.toml")), &w)
        .unwrap();
    assert_eq!(r.take_form().as_deref(), Some("~/Downloads"));
    let f = r.save.as_mut().unwrap();
    f.plan.files = (0..501)
        .map(|i| Want {
            path: format!("f{i}"),
            rel: format!("f{i}"),
            size: 1,
        })
        .collect();
    let dest = crate::paths::test_dir("repos-big-dest");
    let d = dest.display().to_string();
    assert_eq!(
        r.save(&d, false, &w).as_deref(),
        Ok("501 files · 501 B: Enter again saves them")
    );
    assert!(!r.save_running(), "nothing yet");
    assert!(
        texts(&r.save_rows(&d))
            .last()
            .unwrap()
            .contains("Enter again saves them")
    );
    assert!(r.save(&d, false, &w).unwrap().starts_with("saving to "));
    assert!(r.save_running() || r.save_done());
    assert!(
        r.begin_save(&[t], Some(&row(&rows, "Cargo.toml")), &w)
            .is_err()
            || r.save_done()
    );
    let t0 = Instant::now();
    while !r.save_done() && t0.elapsed() < Duration::from_secs(10) {
        r.receive();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(r.save_done());
    std::fs::remove_dir_all(&dest).unwrap();
}

/// Live and read-only, on this Mac's `gh` (github.com, a public
/// repository): `PLUCK_LIVE_REPOS=<scratch dir> cargo test --release
/// --bin pluck live_repos -- --ignored --nocapture`. Prints counts and
/// times only (no file's contents); the one save goes into the scratch
/// dir, which the caller deletes.
#[test]
#[ignore]
fn live_repos_tokio_axum() {
    let Some(scratch) = std::env::var_os("PLUCK_LIVE_REPOS").map(PathBuf::from) else {
        return;
    };
    let gh = Gh {
        bin: github::detect_gh().expect("gh"),
        host: "github.com".into(),
    };
    let t = Instant::now();
    let info = github::parse_repo(
        &gh.api_json("repo", &github::repo_path("tokio-rs", "axum"), None)
            .unwrap(),
    )
    .unwrap();
    let repo_ms = t.elapsed().as_millis();
    let t = Instant::now();
    let json = gh
        .api_json(
            "tree",
            &github::tree_path("tokio-rs", "axum", &info.default_branch),
            None,
        )
        .unwrap();
    let tree_ms = t.elapsed().as_millis();
    let t = Instant::now();
    let (entries, cut) = github::parse_tree(&json).unwrap();
    let tree = Tree::new("tokio-rs", "axum", &info.default_branch, entries, cut);
    eprintln!(
        "live: repo call {repo_ms} ms; tree call {tree_ms} ms ({} KB JSON, {} entries, \
         truncated {cut}); parsed and indexed in {} ms",
        json.len() / 1024,
        tree.entries.len(),
        t.elapsed().as_millis()
    );
    // The whole-repo search, each keystroke of "rout mod", as rows.
    let (mut r, _) = source(None, None);
    let ti = r.intern(Target::top("tokio-rs", "axum"));
    r.opened.insert(
        ti,
        Opened {
            stage: Stage::Ready {
                tree: Arc::new(tree.clone()),
                at: Instant::now(),
            },
            ..Opened::new()
        },
    );
    let q = "rout mod";
    let mut worst = Duration::ZERO;
    let mut each = Vec::new();
    for n in 1..=q.len() {
        r.version += 1;
        let t = Instant::now();
        let rows = r.rows_at(&[ti], 0, &q[..n]);
        let d = t.elapsed();
        worst = worst.max(d);
        each.push(format!("{:.2}", d.as_secs_f64() * 1000.0));
        assert!(!rows.is_empty());
    }
    let hits = texts(&r.rows_at(&[ti], 0, q));
    eprintln!(
        "live: search per keystroke ms [{}], worst {:.2} ms; \"{q}\" first hit {}",
        each.join(", "),
        worst.as_secs_f64() * 1000.0,
        hits[0]
    );
    // The same on a tree as big as GitHub answers whole (100,000 paths),
    // made up: the worst a keystroke costs.
    let big: Vec<Entry> = (0..100_000)
        .map(|i| Entry {
            path: format!("pkg{:03}/src/module{:03}/file{i}.rs", i % 500, i % 97),
            kind: Kind::Blob,
            mode: "100644".into(),
            size: 1,
            sha: String::new(),
        })
        .collect();
    let bt = Tree::new("o", "big", "main", big, false);
    let bi = r.intern(Target::top("o", "big"));
    r.opened.insert(
        bi,
        Opened {
            stage: Stage::Ready {
                tree: Arc::new(bt),
                at: Instant::now(),
            },
            ..Opened::new()
        },
    );
    let mut worst = Duration::ZERO;
    for n in 1..=q.len() {
        r.version += 1;
        let t = Instant::now();
        r.rows_at(&[bi], 0, &q[..n]);
        worst = worst.max(t.elapsed());
    }
    eprintln!(
        "live: the same keystrokes on a made-up 100,000-path tree: worst {:.2} ms",
        worst.as_secs_f64() * 1000.0
    );
    // A preview: one raw contents call.
    let t = Instant::now();
    let b = gh
        .api(
            "contents",
            &github::contents_path(
                "tokio-rs",
                "axum",
                "axum/src/routing/mod.rs",
                &info.default_branch,
            ),
            true,
            github::PREVIEW_MAX as usize + 1,
            github::API_TIMEOUT,
            None,
        )
        .unwrap();
    let kind = match github::content_of(&b) {
        Content::Text(t) => format!("text, {} lines", t.lines().count()),
        c => c.note().unwrap_or_default(),
    };
    eprintln!(
        "live: preview of a {} file in {} ms ({kind})",
        github::size_label(b.len() as u64),
        t.elapsed().as_millis()
    );
    // A save of one folder into the scratch dir.
    let folder = "axum/src/routing";
    let p = plan(
        &tree,
        &[Mark {
            idx: tree.find(folder).unwrap(),
            base: "axum/src".into(),
        }],
    );
    let dest = scratch.join("save");
    let (cancel, progress) = (AtomicBool::new(false), Progress::default());
    let t = Instant::now();
    let s = run_save(&gh, &p, &dest, "scratch", false, &cancel, &progress);
    let ms = t.elapsed().as_millis();
    let on_disk: usize = walk_count(&dest);
    eprintln!(
        "live: save of {folder} ({}): {} written, {} there, {} refused, {} failed, {} in {ms} ms; \
         {on_disk} files on disk",
        p.summary(),
        s.written,
        s.exists.len(),
        s.refused.len(),
        s.failed.len(),
        github::size_label(s.bytes),
    );
    assert_eq!(s.written, p.files.len());
    // Again: every file there, nothing fetched.
    let t = Instant::now();
    let again = run_save(&gh, &p, &dest, "scratch", false, &cancel, &progress);
    eprintln!(
        "live: the same save again: {} written, {} there, in {} ms",
        again.written,
        again.exists.len(),
        t.elapsed().as_millis()
    );
}

/// Files below `dir`.
fn walk_count(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| {
                    if e.path().is_dir() {
                        walk_count(&e.path())
                    } else {
                        1
                    }
                })
                .sum()
        })
        .unwrap_or(0)
}

#[cfg(unix)]
#[test]
fn done_enter_opens_the_folder_in_a_new_tab_of_the_panes_session() {
    let (mut r, t, _gh, _) = axum("repos-open-saved");
    let ply = Arc::new(crate::ply::tests::FakePly::new("ply 3.3.0", LS));
    r.ply = Some(ply.clone() as Arc<dyn Runner>);
    let w = wake();
    let rows = r.rows_at(&[t], 0, "");
    r.begin_save(&[t], Some(&row(&rows, "Cargo.toml")), &w)
        .unwrap();
    let t0 = Instant::now();
    while r.take_form().is_none() && t0.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let dest = crate::paths::test_dir("repos-open-saved-dest");
    let d = dest.display().to_string();
    r.save(&d, false, &w).unwrap();
    while !r.save_done() && t0.elapsed() < Duration::from_secs(10) {
        r.receive();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        std::fs::read_to_string(dest.join("Cargo.toml")).unwrap(),
        "[workspace]\nmembers = [\"axum\"]\n"
    );
    assert_eq!(r.open_saved().as_deref(), Some("opening it in work"));
    let t1 = Instant::now();
    let run = loop {
        let c = ply.calls();
        if let Some(run) = c.into_iter().find(|a| a[0] == "run") {
            break run;
        }
        assert!(t1.elapsed() < Duration::from_secs(5), "no ply run");
        std::thread::sleep(Duration::from_millis(5));
    };
    let canon = std::fs::canonicalize(&dest).unwrap();
    assert_eq!(&run[..3], ["run", "work", "--tab"]);
    let cwd = run[run.iter().position(|a| a == "--cwd").unwrap() + 1].clone();
    assert!(
        cwd == d || std::path::Path::new(&cwd) == canon,
        "{cwd} is the destination"
    );
    assert!(r.save.is_none(), "the form went");
    std::fs::remove_dir_all(&dest).unwrap();
}

// ───────── unreleased: searching where the files are ─────────

use crate::sources::repos::local::tests::{FakeTool, NAMES, SHA, exit as tool_exit, fake_tar, ok};

/// GitHub's answer for the user's own repository on their first real
/// use: nothing, and its search gave up (any word).
const NOT_INDEXED: &str = r#"{"total_count":0,"incomplete_results":true,"items":[]}"#;

/// A grep that finds `route_layer` on line 5 of mod.rs in whatever folder
/// it is given.
fn fake_grep() -> Arc<FakeTool> {
    FakeTool::new(|a| {
        let d = a.last().unwrap().clone();
        ok(&format!(
            "{d}/axum/src/routing/mod.rs\x005:pub fn route_layer() {{}}\n"
        ))
    })
}

/// The tools: `git` (None: no clone is searched), the fake tar, `grep`,
/// the cache below `root`.
#[cfg(unix)]
fn tools(git: Option<Arc<FakeTool>>, grep: Arc<FakeTool>, root: &Path) -> Tools {
    Tools {
        git: git.map(|g| g as Arc<dyn Runner>),
        tar: Some(fake_tar(NAMES)),
        grep: Some(grep),
        cache: Some(root.join("cache")),
    }
}

/// `words` searched in target `t` until its answer is in.
fn search(r: &mut ReposSource, t: usize, words: &str) -> Vec<Row> {
    let q = format!("/{words}");
    r.visit(&[t], &q, &wake());
    std::thread::sleep(PAUSE + Duration::from_millis(50));
    visit_until(r, &[t], &q, answered(words));
    r.rows_at(&[t], 0, &q)
}

/// GitHub's empty answer that gave up early is not "nothing found": the
/// row says GitHub has not indexed the code and offers the fetch, its
/// size from the repository's answer. A fork's empty answer says the
/// same; one too big to fetch says so.
#[cfg(unix)]
#[test]
fn githubs_not_indexed_answer_says_so_and_offers_the_fetch() {
    let root = crate::paths::test_dir("repos-noindex");
    let (mut r, t, _gh) = axum_code("repos-noindex-gh", out(NOT_INDEXED));
    r.set_tools(tools(None, fake_grep(), &root));
    let rows = search(&mut r, t, "timeout");
    assert_eq!(
        texts(&rows),
        [
            "(GitHub hasn't indexed tokio-rs/axum's code: its search can't look inside it)",
            "Fetch this repository to search it (7 MB, once)",
        ]
    );
    assert_eq!(r.activate(&rows[1]), Action::Repos(Op::Fetch(t)));
    assert!(
        r.keys(&[t], Some(&rows[1]))
            .contains(&"Enter fetch".to_string())
    );
    // A fork: GitHub's search leaves it out, so nothing found says nothing.
    for (name, repo, want) in [
        (
            "repos-noindex-fork",
            REPO.replace("\"fork\":false", "\"fork\":true"),
            vec![
                "(GitHub doesn't index the code of forks like tokio-rs/axum: its search can't look inside it)",
                "Fetch this repository to search it (7 MB, once)",
            ],
        ),
        (
            "repos-noindex-big",
            REPO.replace("\"size\":6451", "\"size\":300000"),
            vec![
                "(GitHub hasn't indexed tokio-rs/axum's code: its search can't look inside it)",
                "(too big to fetch for a search: 293 MB (at most 200.0 MB))",
                "(clone it under ~/source and /word searches your clone instead)",
            ],
        ),
    ] {
        let answer = if name.ends_with("fork") {
            r#"{"total_count":0,"incomplete_results":false,"items":[]}"#
        } else {
            NOT_INDEXED
        };
        let mut routes = vec![
            ("api repos/tokio-rs/axum".to_string(), out(&repo)),
            (CODE_ROUTE.to_string(), out(answer)),
        ];
        routes.extend(axum_routes());
        let gh = FakeGh::new(name, routes);
        let (mut r, _) = source(Some(&gh), None);
        r.set_tools(tools(None, fake_grep(), &root));
        let t = r.intern(Target::top("tokio-rs", "axum"));
        settle(&mut r, &[t]);
        assert_eq!(texts(&search(&mut r, t, "timeout")), want, "{name}");
        if name.ends_with("big") {
            assert_eq!(
                r.fetch_op(t, &wake()),
                "too big to fetch: 293 MB (at most 200.0 MB)"
            );
            assert!(!gh.calls().iter().any(|c| c.contains("tarball")));
        }
    }
    std::fs::remove_dir_all(&root).unwrap();
}

/// A clone on disk is searched first: `git rev-parse` of the open ref,
/// then `git grep` at that commit, exactly; GitHub's search is not asked.
/// Each file's row has its line; Enter reads it from the clone and opens
/// at that line (not the first line holding the words).
#[cfg(unix)]
#[test]
fn a_clone_is_searched_first_with_line_numbers_and_github_is_not_asked() {
    let roots = crate::paths::test_dir("repos-clone-roots");
    let clone = roots.join("axum");
    std::fs::create_dir_all(clone.join(".git")).unwrap();
    std::fs::write(
        clone.join(".git/config"),
        "[remote \"origin\"]\n\turl = git@github.com:tokio-rs/axum.git\n",
    )
    .unwrap();
    const DOC: &str = "//! route_layer docs\n\nuse x;\n\npub fn route_layer() {}\n";
    let git =
        FakeTool::new(
            |a| match (a.get(2).map(String::as_str), a.get(4).map(String::as_str)) {
                (Some("rev-parse"), _) => ok(&format!("{SHA}\n")),
                (_, Some("grep")) => ok(&format!(
                    "{SHA}:axum/src/routing/mod.rs\x005\x00pub fn route_layer() {{}}\n"
                )),
                (Some("cat-file"), _) => ok(DOC),
                _ => tool_exit(128, "fatal: what?"),
            },
        );
    let (mut r, t, gh) = axum_code("repos-clone-gh", out(CODE));
    r.set_github("", &[roots.display().to_string()]);
    r.set_tools(tools(Some(git.clone()), fake_grep(), &roots));
    let rows = search(&mut r, t, "route_layer");
    assert!(code_calls(&gh).is_empty(), "GitHub's search is not asked");
    let calls = git.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(calls[0], local::rev_parse_args(&clone, "main"));
    assert_eq!(
        calls[1],
        local::git_grep_args(&clone, SHA, "route_layer", true)
    );
    assert_eq!(
        texts(&rows),
        [
            "axum/src/routing/mod.rs".to_string(),
            format!("(in your clone at {} (main))", clone.display()),
        ]
    );
    assert_eq!(tags(&rows)[0], "line 5");
    assert_eq!(hints(&rows)[0], "pub fn route_layer() {}");
    let m = id(&rows[0]);
    let p = r.hit_preview(m).unwrap();
    assert_eq!(p.lines[0][0].text, "5  ");
    assert!(p.lines[0][0].dim);
    // Shift+Enter goes to the line at once.
    assert_eq!(
        r.page_op(m, &[t]),
        Some(browser::Op::Page {
            url: "https://github.com/tokio-rs/axum/blob/main/axum/src/routing/mod.rs#L5".into(),
            to: Where::Pane
        })
    );
    // Enter: the file from the clone (`git cat-file`), at line 5.
    assert_eq!(r.activate(&rows[0]), Action::Detail(m));
    let d = preview(&mut r, m);
    assert!(matches!(&d.body, Body::Text { text, .. } if text == DOC));
    let cat = git.calls().last().unwrap().clone();
    assert_eq!(
        cat,
        [
            "-C".to_string(),
            clone.display().to_string(),
            "cat-file".into(),
            "blob".into(),
            format!("{SHA}:axum/src/routing/mod.rs"),
        ]
    );
    assert_eq!(r.code_view(m).unwrap().hit, 5, "the line the search gave");
    assert!(code_calls(&gh).is_empty());
    assert!(
        !gh.calls().iter().any(|c| c.contains("contents/")),
        "{:?}",
        gh.calls()
    );
    std::fs::remove_dir_all(&roots).unwrap();
}

/// No clone of it: GitHub's search, as before (git is never run).
#[cfg(unix)]
#[test]
fn without_a_clone_an_indexed_repository_is_searched_on_github_as_before() {
    let root = crate::paths::test_dir("repos-noclone");
    let git = FakeTool::new(|_| tool_exit(128, "fatal: what?"));
    let (mut r, t, gh) = axum_code("repos-noclone-gh", out(CODE));
    r.set_tools(tools(Some(git.clone()), fake_grep(), &root));
    let rows = search(&mut r, t, "route_layer");
    assert_eq!(code_calls(&gh).len(), 1);
    assert!(git.calls().is_empty());
    assert_eq!(texts(&rows)[0], "axum/src/routing/mod.rs");
    assert_eq!(tags(&rows)[0], "", "no line number from GitHub");
    std::fs::remove_dir_all(&root).unwrap();
}

/// Enter on the fetch row: one `gh api …/tarball/<ref>`, listed and
/// unpacked into the cache under the tree's sha, then searched with
/// grep (line numbers); another search uses the same copy (no second
/// download), and so does a new Pluck. Enter on a fetch under way stops
/// it: nothing is kept and the row is offered again.
#[cfg(unix)]
#[test]
fn enter_fetches_the_repository_once_and_searches_the_copy() {
    let root = crate::paths::test_dir("repos-fetchflow");
    let mut routes = vec![
        (CODE_ROUTE.to_string(), out(NOT_INDEXED)),
        (
            "api repos/tokio-rs/axum/tarball/main".to_string(),
            Answer::Out(vec![0x1f, 0x8b, 8, 0]),
        ),
    ];
    routes.extend(axum_routes());
    let gh = FakeGh::new("repos-fetchflow-gh", routes);
    let (mut r, _) = source(Some(&gh), None);
    let grep = fake_grep();
    r.set_tools(tools(None, grep.clone(), &root));
    let t = r.intern(Target::top("tokio-rs", "axum"));
    settle(&mut r, &[t]);
    let rows = search(&mut r, t, "route_layer");
    assert_eq!(
        texts(&rows)[1],
        "Fetch this repository to search it (7 MB, once)"
    );
    assert!(grep.calls().is_empty());
    let Action::Repos(Op::Fetch(ft)) = r.activate(&rows[1]) else {
        panic!("not the fetch");
    };
    assert_eq!(r.fetch_op(ft, &wake()), "fetching tokio-rs/axum…");
    let q = "/route_layer";
    visit_until(&mut r, &[t], q, |r| {
        r.code
            .as_ref()
            .is_some_and(|c| matches!(c.way, Way::Copy(_)) && c.r.is_ok())
    });
    let copy = root.join("cache/github.com/tokio-rs/axum").join(SHA);
    assert!(copy.is_dir());
    let tarballs = |gh: &FakeGh| {
        gh.calls()
            .iter()
            .filter(|c| c.contains("/tarball/"))
            .count()
    };
    assert_eq!(tarballs(&gh), 1);
    assert_eq!(grep.calls()[0], local::grep_args(&copy, "route_layer"));
    let rows = r.rows_at(&[t], 0, q);
    assert_eq!(
        texts(&rows),
        [
            "axum/src/routing/mod.rs",
            "(in the copy of tokio-rs/axum fetched from GitHub (main))"
        ]
    );
    assert_eq!(tags(&rows)[0], "line 5");
    assert_eq!(
        code_calls(&gh).len(),
        1,
        "GitHub's search is not asked again"
    );
    // Another search: the same copy, no download.
    let rows = search(&mut r, t, "routing");
    assert_eq!(texts(&rows)[0], "axum/src/routing/mod.rs");
    assert_eq!(grep.calls().len(), 2);
    assert_eq!(tarballs(&gh), 1);
    // A new Pluck: the copy is found under the tree's sha.
    let (mut r2, _) = source(Some(&gh), None);
    r2.set_tools(tools(None, grep.clone(), &root));
    let t2 = r2.intern(Target::top("tokio-rs", "axum"));
    settle(&mut r2, &[t2]);
    let rows = search(&mut r2, t2, "route_layer");
    assert_eq!(texts(&rows)[0], "axum/src/routing/mod.rs");
    assert_eq!(tarballs(&gh), 1, "kept: not fetched again");
    assert_eq!(code_calls(&gh).len(), 1, "nor GitHub searched");
    std::fs::remove_dir_all(&root).unwrap();

    // Stopped mid-way: nothing kept, the row offered again.
    let root = crate::paths::test_dir("repos-fetchstop");
    let mut routes = vec![
        (CODE_ROUTE.to_string(), out(NOT_INDEXED)),
        (
            "api repos/tokio-rs/axum/tarball/main".to_string(),
            Answer::Slow(5, b"late".to_vec()),
        ),
    ];
    routes.extend(axum_routes());
    let gh = FakeGh::new("repos-fetchstop-gh", routes);
    let (mut r, _) = source(Some(&gh), None);
    r.set_tools(tools(None, fake_grep(), &root));
    let t = r.intern(Target::top("tokio-rs", "axum"));
    settle(&mut r, &[t]);
    search(&mut r, t, "route_layer");
    assert_eq!(r.fetch_op(t, &wake()), "fetching tokio-rs/axum…");
    visit_until(&mut r, &[t], q, |_| {
        gh.calls().iter().any(|c| c.contains("/tarball/"))
    });
    let rows = r.rows_at(&[t], 0, q);
    assert!(
        texts(&rows)[1].starts_with("Fetching tokio-rs/axum: "),
        "{:?}",
        texts(&rows)
    );
    assert_eq!(r.keys(&[t], Some(&rows[1])), ["Enter stop"]);
    assert_eq!(r.fetch_op(t, &wake()), "stopping the fetch…");
    visit_until(&mut r, &[t], q, |r| r.fetch.is_none());
    assert!(r.fetch.is_none());
    let mut said = Vec::new();
    while let Some(s) = r.take_status() {
        said.push(s);
    }
    assert!(
        said.contains(&"fetch stopped: nothing kept".to_string()),
        "{said:?}"
    );
    let left: Vec<_> = std::fs::read_dir(root.join("cache/github.com/tokio-rs/axum"))
        .unwrap()
        .flatten()
        .collect();
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(
        texts(&r.rows_at(&[t], 0, q))[1],
        "Fetch this repository to search it (7 MB, once)"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// On the list, `/word` does not search repository names or filter the
/// list; once the pause is over it is due (once), and the repository it
/// goes into searches at once (the pause was had); Esc's way back is
/// known until the search is cleared. With no repository, one dim row.
#[cfg(unix)]
#[test]
fn slash_on_the_list_searches_inside_the_highlighted_repository() {
    let (mut r, t, gh) = axum_code("repos-list", out(CODE));
    r.set_state(&["rust-lang/cargo".into(), "tokio-rs/axum".into()], "");
    let q = "/route_layer";
    let list = texts(&r.rows_at(&[], 0, ""));
    assert_eq!(list, ["rust-lang/cargo", "tokio-rs/axum"]);
    linger(&mut r, &[], q);
    assert!(
        !gh.calls().iter().any(|c| c.starts_with("search repos")),
        "{:?}",
        gh.calls()
    );
    assert_eq!(texts(&r.rows_at(&[], 0, q)), list, "the list as it is");
    assert!(r.list_search_due(q));
    assert!(!r.list_search_due(q), "once");
    // Too short: never due.
    linger(&mut r, &[], "/ro");
    assert!(!r.list_search_due("/ro"));
    // Into the repository: the search runs at once.
    r.enter_from_list(t, q);
    r.visit(&[t], q, &wake());
    assert!(r.code_pause.busy(), "no second pause");
    visit_until(&mut r, &[t], q, answered("route_layer"));
    assert_eq!(texts(&r.rows_at(&[t], 0, q))[0], "axum/src/routing/mod.rs");
    assert!(r.came_from_list(&[t]));
    r.visit(&[t], "", &wake());
    assert!(!r.came_from_list(&[t]), "a cleared search is the tree's");
    // Nothing to search in.
    let (mut e, _) = source(Some(&gh), None);
    e.visit(&[], q, &wake());
    assert_eq!(texts(&e.rows_at(&[], 0, q)), [format!("({LIST_NONE})")]);
}

/// Unreleased: "we should not be holding on for things more than a day"
/// (the user). A repository's tree stays while the panel holds it or for
/// a day after it loaded; then it goes, with the targets nothing names
/// any more and GitHub's answers past their 10 minutes, also while the
/// panel stays hidden. A target opened again loads again.
#[cfg(unix)]
#[test]
fn repos_trees_and_targets_go_a_day_on_unless_held() {
    use crate::sources::sweep::{InUse, UNUSED};
    let (mut r, t, gh, _) = axum("repos-sweep");
    let shown = texts(&r.rows_at(&[t], 0, ""));
    // Targets each row of a long list named once, never opened.
    for i in 0..100 {
        r.intern(Target::top("someone", &format!("repo-{i}")));
    }
    assert_eq!(r.targets.borrow().len(), 101);
    let held = InUse {
        paths: vec![vec![t]],
        ..InUse::default()
    };
    // An hour on, the tree shown stays; the unnamed targets go; GitHub's
    // answers are past their freshness.
    let hour = Instant::now() + Duration::from_secs(3600);
    Source::sweep(&mut r, hour, &held);
    assert_eq!(r.targets.borrow().len(), 1);
    assert!(r.opened.contains_key(&t));
    assert!(r.trees.is_empty() && r.repos.is_empty(), "past 10 minutes");
    assert_eq!(texts(&r.rows_at(&[t], 0, "")), shown);
    // A day on, still held: it stays.
    let day = Instant::now() + UNUSED + Duration::from_secs(60);
    Source::sweep(&mut r, day, &held);
    assert_eq!(texts(&r.rows_at(&[t], 0, "")), shown);
    // A day on, nothing held: the tree and its target go.
    Source::sweep(&mut r, day, &InUse::default());
    assert!(r.opened.is_empty());
    assert_eq!(r.targets.borrow().len(), 0);
    let gone = texts(&r.rows_at(&[t], 0, ""));
    assert!(
        gone.len() <= 1 && gone != shown,
        "the old index names nothing: {gone:?}"
    );
    // Opened again: a new index, loaded again.
    let calls = gh.calls().len();
    let t2 = r.intern(Target::top("tokio-rs", "axum"));
    assert_ne!(t2, t);
    settle(&mut r, &[t2]);
    assert_eq!(texts(&r.rows_at(&[t2], 0, "")), shown);
    assert!(gh.calls().len() > calls);
}
