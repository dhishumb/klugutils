//! Repos' search without GitHub's index (unreleased): every `git`, `tar`
//! and `grep` is the in-process `FakeTool` (its arguments recorded), every
//! `gh` the `/bin/sh` fake of `repos_tests.rs`, every folder a temp dir.
//! Two tests run the real `tar`, `grep` and `git` on a tiny repository
//! made in a temp dir (skipped when one is missing); nothing reaches
//! GitHub.

use super::*;
use crate::command::Output;
use crate::sources::repos::tests::{Answer, FakeGh};
use std::sync::Mutex;

/// What a fake answers for these arguments.
pub(crate) type Says = dyn Fn(&[String]) -> (Option<i32>, Result<Output, Failure>) + Send + Sync;

/// A `git`, `tar` or `grep` that records each call's arguments and
/// answers with `says`; a call whose answer is `slow` waits, ending when
/// its cancel flag is set.
pub(crate) struct FakeTool {
    pub calls: Mutex<Vec<Vec<String>>>,
    says: Box<Says>,
    slow: Option<Duration>,
}

impl FakeTool {
    pub(crate) fn new(
        says: impl Fn(&[String]) -> (Option<i32>, Result<Output, Failure>) + Send + Sync + 'static,
    ) -> Arc<FakeTool> {
        Arc::new(FakeTool {
            calls: Mutex::new(Vec::new()),
            says: Box::new(says),
            slow: None,
        })
    }

    pub(crate) fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }
}

impl Runner for FakeTool {
    fn run(
        &self,
        args: &[String],
        _timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        self.calls.lock().unwrap().push(args.to_vec());
        if let Some(d) = self.slow {
            let t = Instant::now();
            while t.elapsed() < d {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return (None, Err(Failure::Cancelled));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        (self.says)(args)
    }
}

pub(crate) fn ok(text: &str) -> (Option<i32>, Result<Output, Failure>) {
    (
        Some(0),
        Ok(Output {
            text: text.into(),
            truncated: false,
            stderr: String::new(),
        }),
    )
}

pub(crate) fn exit(code: i32, stderr: &str) -> (Option<i32>, Result<Output, Failure>) {
    (Some(code), Err(Failure::Exit(stderr.into())))
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

pub(crate) const SHA: &str = "3ebdbe686c3d828dd8daff49c1a0d1516f102a02";
const OLD: &str = "b22159d2ecc99eaa47aa4c1e51dee32ecf485357";

// ───────────────────────── reading a search ─────────────────────────

#[test]
fn a_line_of_git_grep_or_grep_is_its_path_line_and_text() {
    // git grep -z at a commit: `<commit>:<path>\0<line>\0<text>`.
    assert_eq!(
        parse_line(
            &format!("{SHA}:src/a b.rs\x0012\x00  let timeout = 3;"),
            &format!("{SHA}:")
        ),
        Some(("src/a b.rs", 12, "  let timeout = 3;"))
    );
    // grep --null: `<dir>/<path>\0<line>:<text>`, a `:` in the text kept.
    assert_eq!(
        parse_line("/c/x/lib.rs\x007:a: timeout\r", "/c/x/"),
        Some(("lib.rs", 7, "a: timeout"))
    );
    // Not the folder's, not a repository's path, no line: none.
    assert_eq!(parse_line("/elsewhere/a\x001:x", "/c/x/"), None);
    assert_eq!(parse_line("/c/x/../a\x001:x", "/c/x/"), None);
    assert_eq!(parse_line("/c/x/a\x000:x", "/c/x/"), None);
    assert_eq!(parse_line("/c/x/a:1:x", "/c/x/"), None);
}

#[test]
fn a_search_is_one_hit_per_file_with_its_line_numbers_and_the_match_marked() {
    let mut out = String::new();
    for n in 1..=7 {
        out.push_str(&format!("/d/a.rs\x00{n}:Timeout {n}\n"));
    }
    out.push_str("/d/b.rs\x0040:let t = TIMEOUT;\n");
    let f = hits_of(&out, "/d/", "timeout", false);
    assert_eq!(f.hits.len(), 2);
    assert_eq!(f.total, 2);
    assert!(!f.incomplete);
    let a = &f.hits[0];
    assert_eq!(a.path, "a.rs");
    assert_eq!(
        a.fragments.len(),
        PER_FILE,
        "at most {PER_FILE} lines a file"
    );
    assert_eq!(a.first_line_no(), Some(1));
    assert_eq!(a.fragments[0].marks, [(0, 7)]);
    let b = &f.hits[1];
    assert_eq!(b.first_line_no(), Some(40));
    assert_eq!(
        b.first_line(),
        Some(("let t = TIMEOUT;".into(), Some((8, 15))))
    );
    assert_eq!(b.first_match().as_deref(), Some("TIMEOUT"));
    // More files than are shown: cut, and said.
    let many: String = (0..40)
        .map(|i| format!("/d/f{i}.rs\x001:timeout\n"))
        .collect();
    let f = hits_of(&many, "/d/", "timeout", false);
    assert_eq!(f.hits.len(), github::CODE_MAX);
    assert!(f.incomplete);
}

#[test]
fn the_phrase_is_marked_ignoring_case_wherever_it_is() {
    assert_eq!(
        marks_in("a TimeOut b timeout", "timeout"),
        [(2, 9), (12, 19)]
    );
    assert_eq!(marks_in("read timeout now", "read timeout"), [(0, 12)]);
    assert!(marks_in("nothing", "timeout").is_empty());
    assert!(marks_in("Größe timeout", "timeout") == [(8, 15)]);
}

/// The commands, exactly: the words one `-e` value, the commit searched
/// (never the working tree), a copy's folder after `--`.
#[test]
fn the_commands_are_as_designed() {
    let d = Path::new("/Users/me/source/pluck");
    assert_eq!(
        git_grep_args(d, SHA, "-rf timeout", true),
        s(&[
            "-C",
            "/Users/me/source/pluck",
            "-c",
            "core.fsmonitor=false",
            "grep",
            "-n",
            "-I",
            "-i",
            "-F",
            "-z",
            "--no-color",
            "--no-column",
            "--full-name",
            "--max-count=5",
            "-e",
            "-rf timeout",
            SHA,
            "--",
        ])
    );
    assert!(
        !git_grep_args(d, SHA, "x", false)
            .iter()
            .any(|a| a.starts_with("--max-count"))
    );
    assert_eq!(
        rev_parse_args(d, "main"),
        s(&[
            "-C",
            "/Users/me/source/pluck",
            "rev-parse",
            "--verify",
            "--quiet",
            "main^{commit}"
        ])
    );
    assert_eq!(
        grep_args(Path::new("/c/repos/x"), "-e"),
        s(&[
            "-r",
            "-n",
            "-I",
            "-i",
            "-F",
            "--null",
            "-m",
            "5",
            "-e",
            "-e",
            "--",
            "/c/repos/x"
        ])
    );
    assert_eq!(
        untar_args(Path::new("/c/.part-x.tar.gz"), Path::new("/c/.part-x")),
        s(&[
            "-x",
            "-z",
            "-f",
            "/c/.part-x.tar.gz",
            "-C",
            "/c/.part-x",
            "--strip-components=1",
            "--no-same-owner",
            "--no-same-permissions",
        ])
    );
}

// ───────────────────────── a clone ─────────────────────────

/// A fake git: `rev-parse` knows `revs` (each answering `SHA`), `grep`
/// answers `out`.
fn fake_git(revs: &'static [&'static str], out: &'static str) -> Arc<FakeTool> {
    FakeTool::new(move |a| match a.get(2).map(String::as_str) {
        Some("rev-parse") => {
            let rev = a[5].trim_end_matches("^{commit}");
            if revs.contains(&rev) {
                ok(&format!("{SHA}\n"))
            } else {
                exit(1, "")
            }
        }
        _ if a.get(4).map(String::as_str) == Some("grep") => ok(out),
        _ => exit(128, "fatal: what?"),
    })
}

#[test]
fn a_clone_is_searched_at_the_open_ref_else_origins_else_its_head() {
    let d = Path::new("/c/pluck");
    let no = AtomicBool::new(false);
    let git = fake_git(&["main"], "");
    let at = clone_at(git.as_ref(), d, "main", &no).unwrap();
    assert_eq!(
        (at.label.as_str(), at.commit.as_str(), at.note.clone()),
        ("main", SHA, None)
    );
    assert_eq!(git.calls().len(), 1);
    let git = fake_git(&["origin/dev"], "");
    let at = clone_at(git.as_ref(), d, "dev", &no).unwrap();
    assert_eq!(at.label, "origin/dev");
    let git = fake_git(&["HEAD"], "");
    let at = clone_at(git.as_ref(), d, "feature/x", &no).unwrap();
    assert_eq!(at.label, "HEAD");
    assert_eq!(
        at.note.as_deref(),
        Some("your clone has no feature/x: searched its HEAD")
    );
    let revs: Vec<String> = git.calls().iter().map(|c| c[5].clone()).collect();
    assert_eq!(
        revs,
        [
            "feature/x^{commit}",
            "origin/feature/x^{commit}",
            "HEAD^{commit}"
        ]
    );
    let git = fake_git(&[], "");
    assert_eq!(
        clone_at(git.as_ref(), d, "main", &no).unwrap_err(),
        "git couldn't read the clone"
    );
}

#[test]
fn a_clone_search_gives_line_numbers_and_an_older_git_is_asked_without_max_count() {
    let d = Path::new("/c/pluck");
    let no = AtomicBool::new(false);
    let out: &'static str = Box::leak(
        format!("{SHA}:src/net.rs\x0042\x00    let timeout = Duration::from_secs(3);\n")
            .into_boxed_str(),
    );
    let git = fake_git(&["main"], out);
    let (f, at) = search_clone(git.as_ref(), d, "main", "timeout", &no).unwrap();
    assert_eq!(at.label, "main");
    assert_eq!(f.hits[0].path, "src/net.rs");
    assert_eq!(f.hits[0].first_line_no(), Some(42));
    assert_eq!(git.calls()[1], git_grep_args(d, SHA, "timeout", true));
    // git before 2.38: `--max-count` refused, asked again without it.
    let old = FakeTool::new(|a| match a.get(2).map(String::as_str) {
        Some("rev-parse") => ok(&format!("{SHA}\n")),
        _ if a.iter().any(|x| x.starts_with("--max-count")) => exit(
            129,
            "error: unknown option `max-count=5'\nusage: git grep …",
        ),
        _ => ok("x:a\x001\x00timeout\n"),
    });
    let r = search_clone(old.as_ref(), d, "main", "timeout", &no).unwrap();
    assert!(r.0.hits.is_empty(), "not the commit's path: dropped");
    assert_eq!(old.calls().len(), 3);
    assert_eq!(old.calls()[2], git_grep_args(d, SHA, "timeout", false));
}

/// What is read is bounded: the process is ended at `LINES_MAX` lines;
/// exit 1 with nothing said is no match; another failure is its first
/// line, without a path.
#[test]
fn a_search_reads_at_most_its_lines_and_says_a_failure_quietly() {
    let no = AtomicBool::new(false);
    let lots: String = (1..=500)
        .map(|i| format!("/d/f{i}.rs\x001:timeout\n"))
        .collect();
    let lots: &'static str = Box::leak(lots.into_boxed_str());
    let grep = FakeTool::new(move |_| ok(lots));
    let (out, cut) = bounded(grep.as_ref(), "grep", &[], &no).unwrap();
    assert!(cut);
    assert_eq!(out.lines().count(), LINES_MAX);
    let none = FakeTool::new(|_| exit(1, ""));
    assert_eq!(
        bounded(none.as_ref(), "grep", &[], &no).unwrap(),
        (String::new(), false)
    );
    let bad = FakeTool::new(|_| exit(2, "grep: /Users/me/x: Permission denied\n"));
    assert_eq!(
        bounded(bad.as_ref(), "grep", &[], &no).unwrap_err(),
        "grep: Permission denied"
    );
    let yes = AtomicBool::new(true);
    assert_eq!(
        bounded(grep.as_ref(), "grep", &[], &yes).unwrap_err(),
        "cancelled"
    );
}

// ───────────────────────── a fetched copy ─────────────────────────

#[test]
fn a_download_whose_names_leave_its_folder_is_refused() {
    assert_eq!(
        check_names(["o-r-abc/", "o-r-abc/a.rs", "pax_global_header"]),
        Ok(2)
    );
    for bad in [
        vec!["/etc/passwd"],
        vec!["o-r-abc/", "o-r-abc/../../x"],
        vec!["../x"],
        vec!["o-r-abc/a", "other/b"],
    ] {
        assert!(check_names(bad.iter().copied()).is_err(), "{bad:?}");
    }
    assert_eq!(check_names([""]).unwrap_err(), "it was empty");
}

#[test]
fn a_copy_lives_under_host_owner_repo_and_sha_and_odd_names_have_none() {
    let c = Copies {
        root: PathBuf::from("/data/cache/repos"),
    };
    assert_eq!(
        c.repo_dir("github.com", "Dhishumb", "Pluck"),
        Some(PathBuf::from("/data/cache/repos/github.com/dhishumb/pluck"))
    );
    assert_eq!(c.repo_dir("github.com", "..", "x"), None);
    assert_eq!(c.repo_dir("github.com", "o", "a/b"), None);
    assert_eq!(c.repo_dir("", "o", "r"), None);
    assert_eq!(c.find("github.com", "o", "r", "not-a-sha"), None);
}

/// A kept copy made by hand: its folder (a file of `bytes` in it, the
/// `.used` saying `claimed`) last used at `used`.
fn kept(root: &Path, repo: &str, sha: &str, used: i64, claimed: u64, r#ref: &str) -> PathBuf {
    let d = root.join("github.com/o").join(repo).join(sha);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("a.rs"), "fn a() {}\n").unwrap();
    write_used(&d, used, claimed, r#ref);
    d
}

#[test]
fn the_least_recently_searched_copies_go_past_five_or_500_mb() {
    let root = crate::paths::test_dir("repos-lru");
    let c = Copies { root: root.clone() };
    let mb = 1024 * 1024;
    let dirs: Vec<PathBuf> = (0..6)
        .map(|i| kept(&root, &format!("r{i}"), SHA, 100 + i, mb, "main"))
        .collect();
    assert_eq!(c.kept().len(), 6);
    // Six: the oldest goes, not the one just made (even when oldest).
    assert_eq!(c.evict(&dirs[0]), 1);
    assert!(dirs[0].is_dir(), "the one just made stays");
    assert!(!dirs[1].exists() && !used_file(&dirs[1]).exists());
    assert_eq!(c.kept().len(), 5);
    // Touched: it is the newest.
    c.touch(&dirs[2], 1000);
    assert_eq!(read_used(&dirs[2]).unwrap().used, 1000);
    assert_eq!(read_used(&dirs[2]).unwrap().r#ref, "main");
    // Over 500 MB in all: the least recently searched go until under.
    kept(&root, "big", OLD, 2000, 300 * mb, "main");
    let big2 = kept(&root, "big2", OLD, 3000, 300 * mb, "main");
    let gone = c.evict(&big2);
    let left: Vec<i64> = {
        let mut v: Vec<i64> = c.kept().iter().map(|k| k.used).collect();
        v.sort();
        v
    };
    assert!(gone >= 3, "{gone}: {left:?}");
    assert_eq!(left, [3000], "only the newest fits under 500 MB with it");
    std::fs::remove_dir_all(&root).unwrap();
}

/// A fake tar: `-t` lists `names`; `-x` makes `a.rs` (with `timeout` on
/// line 2) and a symlink out of the folder in its `-C` folder.
#[cfg(unix)]
pub(crate) fn fake_tar(names: &'static str) -> Arc<FakeTool> {
    FakeTool::new(move |a| match a[0].as_str() {
        "-t" => ok(names),
        "-x" => {
            let dir = PathBuf::from(&a[a.iter().position(|x| x == "-C").unwrap() + 1]);
            std::fs::create_dir_all(dir.join("src")).unwrap();
            std::fs::write(dir.join("src/a.rs"), "fn a() {}\nlet timeout = 3;\n").unwrap();
            std::os::unix::fs::symlink("/etc/passwd", dir.join("evil")).unwrap();
            ok("")
        }
        _ => exit(2, "tar: what?"),
    })
}

pub(crate) const NAMES: &str =
    "o-r-3ebdbe6/\no-r-3ebdbe6/src/\no-r-3ebdbe6/src/a.rs\no-r-3ebdbe6/evil\n";

#[cfg(unix)]
fn job(gh: &FakeGh, tar: Arc<FakeTool>, root: &Path, sha: &str) -> Fetch {
    Fetch {
        gh: Gh {
            bin: gh.bin(),
            host: "github.com".into(),
        },
        tar,
        copies: Copies {
            root: root.to_path_buf(),
        },
        owner: "o".into(),
        repo: "r".into(),
        r#ref: "main".into(),
        sha: sha.into(),
        max: FETCH_MAX,
    }
}

/// The fetch: `gh api repos/o/r/tarball/<ref>` to a `.part-` file, its
/// names listed, unpacked, symlinks out, renamed to `<sha>/` with its
/// `.used`; nothing `.part-` left. A copy of the same ref's older tree
/// goes.
#[cfg(unix)]
#[test]
fn a_fetch_downloads_the_open_ref_checks_unpacks_and_keeps_it_under_its_sha() {
    let root = crate::paths::test_dir("repos-fetch");
    let old = kept(&root, "r", OLD, 5, 10, "main");
    let other_ref = kept(&root, "r", SHA.replace('3', "4").as_str(), 6, 10, "v1");
    let gh = FakeGh::new(
        "repos-fetch-gh",
        vec![(
            "api repos/o/r/tarball/main".into(),
            Answer::Out(vec![0x1f, 0x8b, 1, 2, 3]),
        )],
    );
    let tar = fake_tar(NAMES);
    let p = Progress::default();
    let dir = fetch(
        &job(&gh, tar.clone(), &root, SHA),
        &AtomicBool::new(false),
        &p,
    )
    .unwrap();
    assert_eq!(dir, root.join("github.com/o/r").join(SHA));
    assert_eq!(gh.calls(), ["api repos/o/r/tarball/main"]);
    assert_eq!(p.bytes.load(Ordering::Relaxed), 5);
    let calls = tar.calls();
    assert_eq!(calls.len(), 2);
    let file = root
        .join("github.com/o/r")
        .join(format!(".part-{SHA}.tar.gz"));
    assert_eq!(calls[0], s(&["-t", "-z", "-f", &file.to_string_lossy()]));
    assert_eq!(
        calls[1],
        untar_args(
            &file,
            &root.join("github.com/o/r").join(format!(".part-{SHA}"))
        )
    );
    assert!(dir.join("src/a.rs").is_file());
    assert!(
        std::fs::symlink_metadata(dir.join("evil")).is_err(),
        "symlinks are taken out"
    );
    let k = read_used(&dir).unwrap();
    assert_eq!((k.bytes, k.r#ref.as_str()), (27, "main"));
    let names: Vec<String> = std::fs::read_dir(root.join("github.com/o/r"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!names.iter().any(|n| n.starts_with(".part-")), "{names:?}");
    assert!(!old.exists(), "the ref moved: its older copy went");
    assert!(other_ref.exists(), "another ref's copy stays");
    assert_eq!(
        Copies { root: root.clone() }.find("github.com", "O", "R", SHA),
        Some(dir.clone())
    );
    // Searched with grep, its folder after `--`, lines numbered.
    let grep = FakeTool::new(|a| {
        let d = a.last().unwrap().clone();
        ok(&format!("{d}/src/a.rs\x002:let timeout = 3;\n"))
    });
    let f = search_copy(grep.as_ref(), &dir, "timeout", &AtomicBool::new(false)).unwrap();
    assert_eq!(grep.calls()[0], grep_args(&dir, "timeout"));
    assert_eq!(
        (f.hits[0].path.as_str(), f.hits[0].first_line_no()),
        ("src/a.rs", Some(2))
    );
    // Its file reads from the copy.
    let c = read_file(None, &Local::Copy { dir: dir.clone() }, "src/a.rs").unwrap();
    assert_eq!(c, Content::Text("fn a() {}\nlet timeout = 3;\n".into()));
    assert!(read_file(None, &Local::Copy { dir: dir.clone() }, "../x").is_err());
    std::fs::remove_dir_all(&root).unwrap();
}

/// A download whose names leave its folder is not unpacked; nothing is
/// kept and nothing `.part-` is left.
#[cfg(unix)]
#[test]
fn a_download_trying_to_escape_is_refused_and_nothing_is_kept() {
    let root = crate::paths::test_dir("repos-fetch-escape");
    let gh = FakeGh::new(
        "repos-fetch-escape-gh",
        vec![(
            "api repos/o/r/tarball/main".into(),
            Answer::Out(b"gz".to_vec()),
        )],
    );
    let tar = fake_tar("o-r-1/\no-r-1/../../../../tmp/owned\n");
    let e = fetch(
        &job(&gh, tar.clone(), &root, SHA),
        &AtomicBool::new(false),
        &Progress::default(),
    )
    .unwrap_err();
    assert_eq!(e, "not unpacked: it holds a path outside its folder");
    assert_eq!(tar.calls().len(), 1, "listed, never unpacked");
    let left: Vec<_> = std::fs::read_dir(root.join("github.com/o/r"))
        .unwrap()
        .flatten()
        .collect();
    assert!(left.is_empty(), "{left:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

/// Stopped mid-download: nothing is kept, nothing `.part-` is left, and
/// no copy is found for the sha. Over the cap: the same.
#[cfg(unix)]
#[test]
fn a_fetch_stopped_or_too_big_leaves_nothing_a_later_search_would_trust() {
    let root = crate::paths::test_dir("repos-fetch-stop");
    let gh = FakeGh::new(
        "repos-fetch-stop-gh",
        vec![(
            "api repos/o/r/tarball/main".into(),
            Answer::Slow(5, b"late".to_vec()),
        )],
    );
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        c2.store(true, Ordering::Relaxed);
    });
    let t = Instant::now();
    let tar = fake_tar(NAMES);
    let e = fetch(
        &job(&gh, tar.clone(), &root, SHA),
        &cancel,
        &Progress::default(),
    )
    .unwrap_err();
    assert_eq!(e, "cancelled");
    // Ended long before the download would have (5 s; the pipes are
    // drained for at most 2 s after the process is gone).
    assert!(
        t.elapsed() < Duration::from_secs(4),
        "ended early: {:?}",
        t.elapsed()
    );
    assert!(tar.calls().is_empty());
    let copies = Copies { root: root.clone() };
    assert_eq!(copies.find("github.com", "o", "r", SHA), None);
    let left: Vec<_> = std::fs::read_dir(root.join("github.com/o/r"))
        .unwrap()
        .flatten()
        .collect();
    assert!(left.is_empty(), "{left:?}");
    // A half-made one left by a Pluck that stopped: never found, and gone
    // at the next fetch.
    let half = root.join("github.com/o/r").join(format!(".part-{SHA}"));
    std::fs::create_dir_all(&half).unwrap();
    assert_eq!(copies.find("github.com", "o", "r", SHA), None);
    let gh = FakeGh::new(
        "repos-fetch-big-gh",
        vec![(
            "api repos/o/r/tarball/main".into(),
            Answer::Out(vec![7u8; 4096]),
        )],
    );
    let mut j = job(&gh, tar.clone(), &root, SHA);
    j.max = 1000;
    let e = fetch(&j, &AtomicBool::new(false), &Progress::default()).unwrap_err();
    assert_eq!(e, "over 1000 B · not kept");
    assert!(!half.exists());
    let left: Vec<_> = std::fs::read_dir(root.join("github.com/o/r"))
        .unwrap()
        .flatten()
        .collect();
    assert!(left.is_empty(), "{left:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

// ───────────────────────── the real programs ─────────────────────────

fn real(c: &[&str]) -> Option<PathBuf> {
    c.iter()
        .map(PathBuf::from)
        .find(|p| crate::command::is_executable(p))
}

/// The real `tar` and `grep`: a tarball made like GitHub's (one top
/// folder) is checked, unpacked with its top stripped, and searched; the
/// argument shapes work on this machine's programs.
#[cfg(unix)]
#[test]
fn the_real_tar_and_grep_take_these_arguments() {
    let (Some(tar), Some(grep)) = (
        real(&["/usr/bin/tar", "/bin/tar"]),
        real(&["/usr/bin/grep", "/bin/grep"]),
    ) else {
        eprintln!("no tar or grep: skipped");
        return;
    };
    let root = crate::paths::test_dir("repos-real-tar");
    let src = root.join("src/o-r-3ebdbe6/sub dir");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a b.rs"), "one\nlet Timeout = 3;\nno\n").unwrap();
    std::fs::write(src.join("bin.dat"), b"\0\x01timeout").unwrap();
    let ball = root.join("ball.tar.gz");
    let made = std::process::Command::new(&tar)
        .arg("-czf")
        .arg(&ball)
        .arg("-C")
        .arg(root.join("src"))
        .arg("o-r-3ebdbe6")
        .status()
        .unwrap();
    assert!(made.success());
    let gh = FakeGh::new(
        "repos-real-tar-gh",
        vec![(
            "api repos/o/r/tarball/main".into(),
            Answer::Out(std::fs::read(&ball).unwrap()),
        )],
    );
    let cache = root.join("cache");
    let mut j = job(&gh, fake_tar(""), &cache, SHA);
    j.tar = Arc::new(crate::sources::cli::Bin(tar));
    let dir = fetch(&j, &AtomicBool::new(false), &Progress::default()).unwrap();
    assert!(
        dir.join("sub dir/a b.rs").is_file(),
        "the top folder stripped"
    );
    let grep_r = crate::sources::cli::Bin(grep);
    let f = search_copy(&grep_r, &dir, "timeout", &AtomicBool::new(false)).unwrap();
    let got: Vec<(String, Option<u32>)> = f
        .hits
        .iter()
        .map(|h| (h.path.clone(), h.first_line_no()))
        .collect();
    assert_eq!(
        got,
        [("sub dir/a b.rs".to_string(), Some(2))],
        "binary skipped"
    );
    assert_eq!(f.hits[0].first_line().unwrap().1, Some((4, 11)));
    // Nothing: no match, not a failure.
    let f = search_copy(
        &grep_r,
        &dir,
        "nowhere-to-be-found",
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(f.hits.is_empty());
    std::fs::remove_dir_all(&root).unwrap();
}

/// The real `git`: a tiny repository made in a temp dir (its own config,
/// no signing), searched at its branch with `git grep` through the real
/// `Runner`; its file read with `cat-file`. Skipped without git.
#[cfg(unix)]
#[test]
fn the_real_git_grep_takes_these_arguments() {
    let Some(git) = real(GIT) else {
        eprintln!("no git: skipped");
        return;
    };
    let root = crate::paths::test_dir("repos-real-git");
    let repo = root.join("pluck");
    std::fs::create_dir_all(repo.join("src dir")).unwrap();
    std::fs::write(
        repo.join("src dir/net.rs"),
        "fn a() {}\n\n  let TIMEOUT = 3; // timeout\n",
    )
    .unwrap();
    std::fs::write(repo.join("bin.dat"), b"\0\x01timeout").unwrap();
    let run = |args: &[&str]| {
        let st = std::process::Command::new(&git)
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &root)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(
            st.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&st.stderr)
        );
    };
    run(&["init", "-q", "-b", "main", "."]);
    run(&["add", "-A"]);
    run(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "-m",
        "one",
    ]);
    // Changed after the commit: the working tree is not what is searched.
    std::fs::write(repo.join("src dir/net.rs"), "nothing here\n").unwrap();
    let g = crate::sources::cli::Bin(git);
    let no = AtomicBool::new(false);
    let (f, at) = search_clone(&g, &repo, "main", "timeout", &no).unwrap();
    assert_eq!(at.label, "main");
    let got: Vec<(String, Option<u32>)> = f
        .hits
        .iter()
        .map(|h| (h.path.clone(), h.first_line_no()))
        .collect();
    assert_eq!(got, [("src dir/net.rs".to_string(), Some(3))]);
    assert_eq!(f.hits[0].first_line().unwrap().1, Some((4, 11)));
    // Another ref: HEAD, said.
    let (_, at) = search_clone(&g, &repo, "v9", "timeout", &no).unwrap();
    assert_eq!(at.label, "HEAD");
    let c = read_file(
        Some(&g),
        &Local::Clone {
            dir: repo.clone(),
            commit: at.commit.clone(),
        },
        "src dir/net.rs",
    )
    .unwrap();
    assert_eq!(
        c,
        Content::Text("fn a() {}\n\n  let TIMEOUT = 3; // timeout\n".into())
    );
    std::fs::remove_dir_all(&root).unwrap();
}
