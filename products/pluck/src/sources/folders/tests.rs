//! Folders (Unreleased): git's porcelain read, the folder list from a
//! `ply ls --json` fixture, every operation's argv (hostile names and
//! messages too), the pull request's gh calls; then the source driven on
//! real git repositories made in temp dirs (a bare repository as the
//! remote, `GIT_CONFIG_GLOBAL`/`GIT_CONFIG_SYSTEM` pointed at scratch
//! files, `GIT_ALLOW_PROTOCOL=file`, so nothing reaches a network), a
//! fake `gh` script, a loopback server that asks for a login, and a fake
//! gpg. Nothing touches the user's repositories, Keychain or Ply.

use super::git::*;
use super::list::{self, Place, Resolved};
use super::*;
use crate::command::{Failure, Output};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

// ───────────────────────── fixtures ─────────────────────────

/// A fake `ply`: `ls` prints `ls`; `focus-pane` answers; every call is
/// recorded.
pub struct FakePly {
    pub ls: String,
    pub calls: Mutex<Vec<Vec<String>>>,
}

impl FakePly {
    pub fn new(ls: String) -> Arc<FakePly> {
        Arc::new(FakePly {
            ls,
            calls: Mutex::new(Vec::new()),
        })
    }
}

impl Runner for FakePly {
    fn run(
        &self,
        args: &[String],
        _timeout: Duration,
        _cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        self.calls.lock().unwrap().push(args.to_vec());
        let text = match args.first().map(String::as_str) {
            Some("ls") => self.ls.clone(),
            Some("focus-pane") => format!("{{\"pane\":{}}}", args[1]),
            _ => String::new(),
        };
        (
            Some(0),
            Ok(Output {
                text,
                truncated: false,
                stderr: String::new(),
            }),
        )
    }
}

/// Folders with no git that runs and Ply listing no tab (the panel's
/// tests: nothing starts).
pub fn offline() -> FoldersSource {
    FoldersSource::with(
        "/nonexistent/git".into(),
        Some(FakePly::new("[]".into())),
        None,
        Arc::new(|_: &str| Ok(())),
    )
}

/// `ply ls --json` for these sessions: (name, live, tabs of (index,
/// panes of (id, cwd, focused))).
type Tabs<'a> = &'a [(u32, &'a [(u64, &'a str, bool)])];

fn ply_json(sessions: &[(&str, bool, Tabs)]) -> String {
    let v: Vec<serde_json::Value> = sessions
        .iter()
        .map(|(name, live, tabs)| {
            serde_json::json!({
                "name": name,
                "live": live,
                "windows_open": 1,
                "tabs": tabs.iter().map(|(i, panes)| serde_json::json!({
                    "index": i,
                    "name": format!("tab{i}"),
                    "active": *i == 0,
                    "panes": panes.iter().map(|(id, cwd, focused)| serde_json::json!({
                        "id": id, "cwd": cwd, "process": "zsh", "idle": true,
                        "name": "", "focused": focused,
                    })).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    serde_json::Value::Array(v).to_string()
}

/// The fixture the list tests read: two sessions of the user's, a
/// repository open in three panes (its top, a folder in it), a worktree
/// of it, a folder outside git, Pluck's own session and the legacy debug
/// session (both skipped), one on disk only (skipped).
const LS: &str = r#"[
  {"name":"work","live":true,"windows_open":1,"tabs":[
    {"index":0,"name":"code","active":true,"panes":[
      {"id":1,"cwd":"/src/klug","process":"zsh","idle":true,"focused":true},
      {"id":2,"cwd":"/src/klug/products/pluck","process":"cargo","idle":false,"focused":false}]},
    {"index":1,"name":"notes","panes":[
      {"id":3,"cwd":"/home/me/notes","process":"zsh","idle":true,"focused":true}]},
    {"index":2,"name":"wt","panes":[
      {"id":4,"cwd":"/src/klug-wt","process":"zsh","idle":true,"focused":true},
      {"id":9,"cwd":"","process":"zsh","idle":true,"focused":false}]}]},
  {"name":"issei","live":true,"windows_open":0,"tabs":[
    {"index":0,"name":"x","panes":[
      {"id":5,"cwd":"/src/klug","process":"zsh","idle":true,"focused":false},
      {"id":6,"cwd":"/src/alpha","process":"zsh","idle":true,"focused":true}]}]},
  {"name":"pluck-run","live":true,"tabs":[{"index":0,"panes":[{"id":7,"cwd":"/src/secret"}]}]},
  {"name":"debug","live":true,"tabs":[{"index":0,"panes":[{"id":8,"cwd":"/src/dbg"}]}]},
  {"name":"old","live":false,"tabs":[{"index":0,"panes":[{"id":10,"cwd":"/src/old"}]}]}
]"#;

fn fixture_resolve(cwd: &str) -> Resolved {
    match cwd {
        c if c.starts_with("/src/klug-wt") => Resolved::Repo("/src/klug-wt".into()),
        c if c.starts_with("/src/klug") => Resolved::Repo("/src/klug".into()),
        "/src/alpha" => Resolved::Repo("/src/alpha".into()),
        "/home/me/notes" => Resolved::Plain,
        _ => Resolved::Unknown("git did not answer in 4 s".into()),
    }
}

// ───────────────────────── git's output ─────────────────────────

#[test]
fn porcelain_v2_status_is_read_into_three_groups() {
    let raw = concat!(
        "# branch.oid 1234567890abcdef1234567890abcdef12345678\0",
        "# branch.head feat/x\0",
        "# branch.upstream origin/feat/x\0",
        "# branch.ab +2 -1\0",
        "# stash 3\0",
        "1 MM N... 100644 100644 100644 aaa bbb src/a b.rs\0",
        "1 .D N... 100644 100644 000000 aaa aaa gone.txt\0",
        "1 A. N... 000000 100644 100644 000 bbb new.rs\0",
        "2 R. N... 100644 100644 100644 aaa aaa R100 to name.rs\0from name.rs\0",
        "u UU N... 100644 100644 100644 100644 a b c both.rs\0",
        "? -dash file\0",
        "? dir/\0",
        "! ignored.log\0",
    );
    let st = parse_status(raw.as_bytes()).unwrap();
    assert_eq!(st.branch.as_deref(), Some("feat/x"));
    assert_eq!(st.upstream.as_deref(), Some("origin/feat/x"));
    assert_eq!(st.ahead_behind, Some((2, 1)));
    assert_eq!(st.stashes, 3);
    let got: Vec<(Group, &str, &str, Option<&str>)> = st
        .entries
        .iter()
        .map(|e| (e.group, e.path.as_str(), e.what, e.orig.as_deref()))
        .collect();
    assert_eq!(
        got,
        [
            (Group::Staged, "new.rs", "added", None),
            (Group::Staged, "src/a b.rs", "modified", None),
            (Group::Staged, "to name.rs", "renamed", Some("from name.rs")),
            (Group::Changed, "both.rs", "conflict", None),
            (Group::Changed, "gone.txt", "deleted", None),
            (Group::Changed, "src/a b.rs", "modified", None),
            (Group::Untracked, "-dash file", "new", None),
            (Group::Untracked, "dir/", "new", None),
        ]
    );
    assert_eq!(
        st.compact(),
        "3 staged · 3 changed · 2 untracked · ↑2 ↓1 · 3 stashes"
    );
    assert_eq!(st.head_words(), "feat/x");
}

#[test]
fn status_words_for_a_new_repo_a_detached_head_and_a_clean_tree() {
    let st = parse_status(b"# branch.oid (initial)\0# branch.head main\0").unwrap();
    assert_eq!(st.oid, None);
    assert_eq!(st.head_words(), "main (no commits yet)");
    assert_eq!(st.compact(), "clean");
    let st = parse_status(b"# branch.oid abcdef1234\0# branch.head (detached)\0").unwrap();
    assert_eq!(st.head_words(), "detached at abcdef1");
    let st = parse_status(
        b"# branch.oid abcdef1234\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +0 -0\0",
    )
    .unwrap();
    assert_eq!(st.compact(), "clean");
    // An upstream that was deleted: no ab line.
    let st = parse_status(
        b"# branch.oid abcdef1234\0# branch.head main\0# branch.upstream origin/main\0",
    )
    .unwrap();
    assert_eq!(st.compact(), "clean · upstream gone");
    let st = parse_status(b"# branch.oid abcdef1234\0# branch.head main\0# stash 1\0").unwrap();
    assert_eq!(st.compact(), "clean · no upstream · 1 stash");
    assert!(parse_status(b"1 M. short\0").is_err());
}

#[test]
fn branches_current_first_then_the_most_recent() {
    let text = [
        " \0old\0\0\x00100\0old work",
        "*\0main\0origin/main\0ahead 1\x00200\0the tip",
        " \0feat/new\0origin/feat/new\0gone\x00300\0newest",
        "malformed line",
    ]
    .join("\n");
    let b = parse_branches(&text);
    let names: Vec<&str> = b.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["main", "feat/new", "old"]);
    assert!(b[0].current && !b[1].current);
    assert_eq!(b[0].track, "ahead 1");
    assert_eq!(b[1].track, "gone");
    assert_eq!(b[0].subject, "the tip");
}

#[test]
fn stashes_keep_their_name_and_commit() {
    let text = "stash@{0}\0aaaa\x00170\0On main: wip\nstash@{1}\0bbbb\x00160\0WIP on main: 123 x\nnot a stash";
    let s = parse_stashes(text);
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].name, "stash@{0}");
    assert_eq!(s[0].sha, "aaaa");
    assert_eq!(s[1].subject, "WIP on main: 123 x");
}

// ───────────────────────── argv ─────────────────────────

/// Words no operation of Folders may ever pass git (Design 4).
const NEVER: &[&str] = &[
    "--force",
    "-f",
    "--force-with-lease",
    "reset",
    "--hard",
    "clean",
    "--amend",
    "rebase",
    "--rebase",
    "--no-verify",
    "-n",
    "checkout",
    "branch",
    "-D",
    "-d",
    "--delete",
    "--mirror",
    "--prune",
];

fn all_ops(v: &str) -> Vec<Vec<String>> {
    let e = Entry {
        group: Group::Staged,
        path: v.into(),
        orig: Some(v.into()),
        what: "modified",
    };
    vec![
        stage_args(v),
        unstage_args(v, Some(v), false),
        unstage_args(v, None, true),
        stage_all_args(),
        unstage_all_args(false),
        unstage_all_args(true),
        commit_args(v, v),
        push_args(true, "origin"),
        push_args(false, "origin"),
        pull_args(),
        fetch_args(),
        switch_args(v),
        create_args(v),
        check_ref_args(v),
        stash_push_args(v),
        stash_verb_args(StashVerb::Apply, "stash@{0}"),
        stash_verb_args(StashVerb::Pop, "stash@{0}"),
        stash_verb_args(StashVerb::Drop, "stash@{0}"),
        diff_args(&e).unwrap(),
    ]
}

#[test]
fn no_operation_forces_resets_amends_rebases_or_skips_hooks() {
    for v in ["plain", "--force", "-rf", "--amend"] {
        for argv in all_ops(v) {
            for a in &argv {
                // A value the user typed may say anything; it is never a
                // word of its own unless after `--` or as `--opt=value`.
                if a == v || a.ends_with(&format!("={v}")) {
                    continue;
                }
                assert!(!NEVER.contains(&a.as_str()), "{a} in {argv:?}");
            }
        }
    }
    assert_eq!(pull_args(), ["pull", "--ff-only", "--no-rebase"]);
    assert_eq!(push_args(true, "origin"), ["push"]);
    assert_eq!(
        push_args(false, "origin"),
        ["push", "--set-upstream", "origin", "HEAD"]
    );
}

#[test]
fn a_typed_value_can_never_become_an_option() {
    // A message: each `--message=` is one argument.
    assert_eq!(
        commit_args("--amend -n", "--no-verify\nmore"),
        [
            "commit",
            "--message=--amend -n",
            "--message=--no-verify\nmore"
        ]
    );
    assert_eq!(commit_args("  fix  ", "  "), ["commit", "--message=fix"]);
    // A path: after `--`, matched literally.
    assert_eq!(
        stage_args("-rf *"),
        ["--literal-pathspecs", "add", "--", "-rf *"]
    );
    assert_eq!(
        unstage_args("--all", Some("-old"), false),
        [
            "--literal-pathspecs",
            "restore",
            "--staged",
            "--",
            "--all",
            "-old"
        ]
    );
    assert_eq!(
        unstage_args(":(glob)*", None, true),
        [
            "--literal-pathspecs",
            "rm",
            "--cached",
            "-r",
            "-q",
            "--",
            ":(glob)*"
        ]
    );
    // A stash message.
    assert_eq!(
        stash_push_args("--all"),
        ["stash", "push", "--include-untracked", "--message=--all"]
    );
    assert_eq!(
        stash_push_args(""),
        ["stash", "push", "--include-untracked"]
    );
    // A new branch: one `--create=` argument, and a leading `-` refused
    // before git is asked.
    assert_eq!(create_args("feat/x"), ["switch", "--create=feat/x"]);
    for bad in ["", "  ", "-x", " --orphan", "a b", "x@{-1}", "a\tb"] {
        assert!(branch_name_ok(bad).is_err(), "{bad:?}");
    }
    assert!(branch_name_ok("feat/x-1").is_ok());
    // A branch switched to comes from git's own list; `--no-guess` keeps
    // git from making one from a remote's.
    assert_eq!(switch_args("main"), ["switch", "--no-guess", "main"]);
}

#[test]
fn every_call_resets_the_credential_helpers_first() {
    assert_eq!(pre_args(None, "github.com"), ["-c", "credential.helper="]);
    let p = pre_args(Some(Path::new("/opt/my tools/gh")), "github.com");
    assert_eq!(
        p,
        [
            "-c",
            "credential.helper=",
            "-c",
            "credential.https://github.com.helper=!'/opt/my tools/gh' auth git-credential"
        ]
    );
    let g = Git {
        bin: "/x/git".into(),
        env: Vec::new(),
        pre: p.clone(),
        wrapper_dir: None,
    };
    let a = g.argv(&fetch_args());
    assert_eq!(&a[..4], &p[..]);
    assert_eq!(a[4], "fetch");
}

#[test]
fn the_environment_never_lets_git_ask() {
    let env = safe_env("/bin:/usr/bin", "/usr/bin/false");
    let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    assert_eq!(get("GIT_TERMINAL_PROMPT"), Some("0"));
    assert_eq!(get("GIT_ASKPASS"), Some("/usr/bin/false"));
    assert_eq!(get("SSH_ASKPASS"), Some("/usr/bin/false"));
    assert_eq!(get("SSH_ASKPASS_REQUIRE"), Some("force"));
    assert_eq!(get("GCM_INTERACTIVE"), Some("never"));
    assert_eq!(get("GIT_EDITOR"), Some("/usr/bin/false"));
    assert_eq!(get("GIT_OPTIONAL_LOCKS"), Some("0"));
    assert_eq!(get("GH_PROMPT_DISABLED"), Some("1"));
    assert_eq!(get("PATH"), Some("/bin:/usr/bin"));
    assert!(UNSET.contains(&"GPG_TTY"));
    assert!(Path::new(&failing_program()).is_absolute() || failing_program() == "false");
}

#[test]
fn git_is_never_the_macos_shim_without_the_developer_tools() {
    let found = |have: &'static [&'static str]| {
        find_git("/a:/usr/bin", |p: &Path| {
            have.iter().any(|h| Path::new(h) == p)
        })
    };
    assert_eq!(found(&["/a/git", "/usr/bin/git"]), Some("/a/git".into()));
    if cfg!(target_os = "macos") {
        // The shim alone would open Apple's install dialog: no git.
        assert_eq!(found(&["/usr/bin/git"]), None);
        assert_eq!(
            found(&[
                "/usr/bin/git",
                "/Library/Developer/CommandLineTools/usr/bin/git"
            ]),
            Some("/usr/bin/git".into())
        );
        assert_eq!(
            found(&["/opt/homebrew/bin/git", "/usr/bin/git"]),
            Some("/opt/homebrew/bin/git".into())
        );
    } else {
        assert_eq!(found(&["/usr/bin/git"]), Some("/usr/bin/git".into()));
    }
    assert_eq!(found(&[]), None);
}

#[test]
fn urls_lose_their_userinfo_wherever_they_are_shown() {
    assert_eq!(
        strip_userinfo("https://x-access-token:ghp_SECRET@github.com/o/r.git"),
        "https://github.com/o/r.git"
    );
    assert_eq!(
        strip_userinfo("git@github.com:o/r.git"),
        "git@github.com:o/r.git"
    );
    assert_eq!(strip_userinfo("https://h/a@b"), "https://h/a@b");
    assert_eq!(
        redact_line("To https://tok@github.com/o/r.git and http://u:p@h/x"),
        "To https://github.com/o/r.git and http://h/x"
    );
    let s = run::Step::Git(vec!["push".into(), "https://u:SECRET@h/x".into()]);
    assert!(!s.shown().contains("SECRET"), "{}", s.shown());
}

#[test]
fn a_failure_is_said_in_words_with_what_to_do() {
    let login = explain(
        "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
        "github.com",
    )
    .unwrap();
    assert!(login.contains("run it once in a terminal"), "{login}");
    assert!(login.contains("never uses the Keychain"), "{login}");
    assert!(
        explain("fatal: Not possible to fast-forward, aborting.", "")
            .unwrap()
            .contains("cannot fast-forward")
    );
    assert!(
        explain(
            "error: Your local changes to the following files would be overwritten by checkout:",
            ""
        )
        .unwrap()
        .contains("nothing was changed")
    );
    assert!(
        explain("error: gpg failed to sign the data", "")
            .unwrap()
            .contains("passphrase")
    );
    assert!(
        explain(" ! [rejected]        main -> main (fetch first)", "")
            .unwrap()
            .contains("pull first")
    );
    assert!(
        explain("Host key verification failed.", "")
            .unwrap()
            .contains("confirm its key")
    );
    assert_eq!(explain("error: pathspec 'x' did not match", ""), None);
    assert_eq!(
        one_line("fatal: not a git repository\nmore"),
        "not a git repository"
    );
}

#[test]
fn signing_is_seen_and_the_wrapper_never_asks() {
    assert_eq!(signing(None, None), None);
    assert_eq!(signing(Some("false"), Some("ssh")), None);
    assert_eq!(signing(Some("true"), None), Some("openpgp"));
    assert_eq!(signing(Some("TRUE"), Some("ssh")), Some("ssh"));
    assert_eq!(signing(Some("yes"), Some("x509")), Some("x509"));
    let w = wrapper_text("/opt/my gpg/gpg");
    assert_eq!(
        w,
        "#!/bin/sh\nexec '/opt/my gpg/gpg' --batch --no-tty --pinentry-mode error \"$@\"\n"
    );
}

// ───────────────────────── the list ─────────────────────────

#[test]
fn the_list_is_your_tabs_folders_one_row_per_repository() {
    let sessions = crate::ply::sessions(LS).unwrap();
    let cwds = list::cwds(&sessions);
    let names: Vec<&str> = cwds.iter().map(|(c, _)| c.as_str()).collect();
    // Pluck's own session, the debug session, one on disk, an empty cwd:
    // none of them.
    assert_eq!(
        names,
        [
            "/src/klug",
            "/src/klug/products/pluck",
            "/home/me/notes",
            "/src/klug-wt",
            "/src/alpha"
        ]
    );
    // `/src/klug` is open in two sessions.
    assert_eq!(cwds[0].1.len(), 2);
    let rows = list::group(cwds, fixture_resolve);
    let got: Vec<(String, bool, usize)> = rows
        .iter()
        .map(|f| (f.root.display().to_string(), f.repo, f.places.len()))
        .collect();
    // The repository's three panes are one row; the worktree its own;
    // the repositories by name, then the folders outside git.
    assert_eq!(
        got,
        [
            ("/src/alpha".to_string(), true, 1),
            ("/src/klug".to_string(), true, 3),
            ("/src/klug-wt".to_string(), true, 1),
            ("/home/me/notes".to_string(), false, 1),
        ]
    );
    let klug = &rows[1];
    assert_eq!(klug.tabs_words(2), "work 1, issei 1");
    assert_eq!(klug.best_place().unwrap().pane, 1, "the focused pane");
    assert_eq!(klug.name(), "klug");
}

#[test]
fn a_folder_git_could_not_answer_for_is_listed_with_why() {
    let cwds = vec![(
        "/net/slow".to_string(),
        vec![Place {
            session: "s".into(),
            tab: 0,
            tab_name: String::new(),
            pane: 1,
            focused: true,
        }],
    )];
    let rows = list::group(cwds, fixture_resolve);
    assert!(!rows[0].repo);
    assert_eq!(rows[0].note.as_deref(), Some("git did not answer in 4 s"));
}

#[test]
fn paths_are_shown_from_home() {
    let home = Path::new("/home/me");
    assert_eq!(
        list::tilde(Path::new("/home/me/src/x"), Some(home)),
        "~/src/x"
    );
    assert_eq!(list::tilde(Path::new("/home/me"), Some(home)), "~");
    assert_eq!(list::tilde(Path::new("/srv/x"), Some(home)), "/srv/x");
    assert_eq!(
        list::parent_words(Path::new("/home/me/src/x"), Some(home)),
        "~/src"
    );
}

#[test]
fn going_to_a_folder_names_its_pane_and_session_only() {
    let p = Place {
        session: "work".into(),
        tab: 2,
        tab_name: "x".into(),
        pane: 41,
        focused: false,
    };
    let a = focus_args(&p);
    assert_eq!(&a[..4], ["focus-pane", "41", "--session", "work"]);
    assert_eq!(a.last().unwrap(), "--json");
    assert!(!a.iter().any(|x| x == "--title"));
}

#[test]
fn no_ply_or_no_tabs_says_so() {
    let wake: Waker = Arc::new(|| {});
    let mut f = FoldersSource::with("/nonexistent/git".into(), None, None, Arc::new(|_| Ok(())));
    f.visit(&[], "", &wake);
    let rows = f.rows_at(&[], 0, "");
    assert!(
        row_text(&rows[0]).contains("Ply isn't installed"),
        "{rows:?}"
    );
    let mut f = offline();
    wait_for(&mut f, &[], "the list", |s| {
        matches!(s.list, Load::Ready(_))
    });
    let rows = f.rows_at(&[], 0, "");
    assert!(
        row_text(&rows[0]).contains("no tabs open in Ply"),
        "{rows:?}"
    );
}

// ───────────────────────── pull requests ─────────────────────────

#[test]
fn pull_requests_need_gh_and_a_remote_on_the_host() {
    let gh_url = Some("git@github.com:acme/widget.git");
    assert!(
        pr::gh_repo(gh_url, "github.com", false)
            .unwrap_err()
            .contains("need gh")
    );
    assert!(
        pr::gh_repo(None, "github.com", true)
            .unwrap_err()
            .contains("no remote")
    );
    assert!(
        pr::gh_repo(Some("/srv/git/x.git"), "github.com", true)
            .unwrap_err()
            .contains("not a GitHub repository")
    );
    assert!(
        pr::gh_repo(gh_url, "github.work.example", true)
            .unwrap_err()
            .contains("not github.work.example")
    );
    let r = pr::gh_repo(gh_url, "github.com", true).unwrap();
    assert_eq!(r.spec(), "github.com/acme/widget");
}

#[test]
fn gh_arguments_are_one_value_each() {
    let r = pr::GhRepo {
        host: "github.com".into(),
        owner: "acme".into(),
        repo: "widget".into(),
    };
    assert_eq!(
        pr::list_args(&r, "-x"),
        [
            "pr",
            "list",
            "--repo=github.com/acme/widget",
            "--head=-x",
            "--state=open",
            "--json=number,title,url",
            "--limit=1"
        ]
    );
    assert_eq!(
        pr::create_args(&r, "main", "feat", "--web", "--draft\nbody"),
        [
            "pr",
            "create",
            "--repo=github.com/acme/widget",
            "--base=main",
            "--head=feat",
            "--title=--web",
            "--body=--draft\nbody"
        ]
    );
    assert_eq!(
        pr::parse_list(r#"[{"number":7,"title":"T","url":"https://x/7"}]"#).unwrap(),
        Some(pr::OpenPr {
            number: 7,
            title: "T".into(),
            url: "https://x/7".into()
        })
    );
    assert_eq!(pr::parse_list("[]").unwrap(), None);
    assert!(pr::parse_list("nope").is_err());
    assert_eq!(
        pr::created_url("Creating pull request\nhttps://github.com/a/b/pull/3\n"),
        Some("https://github.com/a/b/pull/3".into())
    );
}

#[test]
fn a_pull_request_is_prefilled_from_the_branch_commits() {
    assert_eq!(
        pr::prefill("feat/add-x", &[("Add x".into(), "Why.".into())]),
        ("Add x".into(), "Why.".into())
    );
    assert_eq!(
        pr::prefill(
            "feat/add-x",
            &[
                ("second".into(), String::new()),
                ("first".into(), String::new())
            ]
        ),
        ("Feat/add x".into(), "- first\n- second".into())
    );
    assert_eq!(
        pr::parse_log("one\0body\n\x1e\ntwo\0\x1e\n"),
        [("one".into(), "body".into()), ("two".into(), String::new())]
    );
}

// ───────────────────────── real git ─────────────────────────

fn row_text(r: &Row) -> String {
    match r {
        Row::Node { text, hint, .. } => format!("{text} {hint}"),
        _ => String::new(),
    }
}

fn texts(rows: &[Row]) -> Vec<String> {
    rows.iter().map(row_text).collect()
}

fn wait_for(
    src: &mut FoldersSource,
    path: &[usize],
    what: &str,
    cond: impl Fn(&FoldersSource) -> bool,
) {
    let wake: Waker = Arc::new(|| {});
    let t = Instant::now();
    loop {
        src.visit(path, "", &wake);
        if cond(src) {
            return;
        }
        assert!(t.elapsed() < Duration::from_secs(40), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// A scratch home for git: a global and a system config of its own (the
/// global one has a credential helper that leaves a marker, which no
/// call of Pluck's may run), file transport only.
struct Scratch {
    dir: PathBuf,
    git: Git,
}

impl Scratch {
    fn new(tag: &str) -> Option<Scratch> {
        let path = std::env::var("PATH").unwrap_or_default();
        let bin = find_git(&path, crate::command::is_executable)?;
        let dir = std::env::temp_dir().join(format!(
            "pluck-folders-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("home")).unwrap();
        let dir = std::fs::canonicalize(&dir).unwrap();
        let marker = dir.join("helper-ran");
        std::fs::write(
            dir.join("gitconfig"),
            format!(
                "[user]\n\tname = Pluck Test\n\temail = test@example.invalid\n\
                 [commit]\n\tgpgsign = false\n[init]\n\tdefaultBranch = main\n\
                 [credential]\n\thelper = \"!f() {{ touch '{m}'; }}; f\"\n",
                m = marker.display()
            ),
        )
        .unwrap();
        std::fs::write(dir.join("sysconfig"), "").unwrap();
        let mut env = safe_env(&path, &failing_program());
        for (k, v) in [
            (
                "GIT_CONFIG_GLOBAL",
                dir.join("gitconfig").display().to_string(),
            ),
            (
                "GIT_CONFIG_SYSTEM",
                dir.join("sysconfig").display().to_string(),
            ),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("HOME", dir.join("home").display().to_string()),
            (
                "XDG_CONFIG_HOME",
                dir.join("home/.config").display().to_string(),
            ),
            ("GIT_ALLOW_PROTOCOL", "file".into()),
            ("FAKE_GH_DIR", dir.display().to_string()),
        ] {
            env.push((k.into(), v));
        }
        Some(Scratch {
            dir,
            git: Git {
                bin,
                env,
                pre: Vec::new(),
                wrapper_dir: None,
            },
        })
    }

    /// `git <args>` in `cwd` for the test's own set-up (no `-c` reset):
    /// its stdout; panics when it fails.
    fn git(&self, cwd: &Path, args: &[&str]) -> String {
        self.git
            .read(cwd, args, Duration::from_secs(30))
            .unwrap_or_else(|e| panic!("git {args:?}: {e}"))
    }

    /// A repository at `name` with one commit, and a bare `remote.git`
    /// as its `origin`.
    fn repo(&self, name: &str) -> PathBuf {
        let r = self.dir.join(name);
        std::fs::create_dir_all(&r).unwrap();
        self.git(&r, &["init", "--quiet", "--template=", "-b", "main"]);
        self.git(&r, &["config", "user.name", "Pluck Test"]);
        self.git(&r, &["config", "user.email", "test@example.invalid"]);
        self.git(&r, &["config", "commit.gpgsign", "false"]);
        std::fs::write(r.join("README"), "hello\n").unwrap();
        self.git(&r, &["add", "README"]);
        self.git(&r, &["commit", "--quiet", "--message=first"]);
        let bare = self.dir.join(format!("{name}-remote.git"));
        self.git(
            &self.dir,
            &[
                "init",
                "--quiet",
                "--bare",
                "--template=",
                "-b",
                "main",
                bare.to_str().unwrap(),
            ],
        );
        self.git(&r, &["remote", "add", "origin", bare.to_str().unwrap()]);
        r
    }

    /// Folders over these tools, Ply listing `panes` (session `work`,
    /// tab 0) and `pluck-x` (skipped).
    fn source(&self, panes: &[&Path], gh: Option<PathBuf>) -> (FoldersSource, Arc<FakePly>) {
        let list: Vec<(u64, String, bool)> = panes
            .iter()
            .enumerate()
            .map(|(i, p)| (i as u64 + 1, p.display().to_string(), i == 0))
            .collect();
        let tabs: Vec<(u64, &str, bool)> =
            list.iter().map(|(i, c, f)| (*i, c.as_str(), *f)).collect();
        let secret = self.dir.display().to_string();
        let json = ply_json(&[
            ("work", true, &[(0, &tabs)]),
            ("pluck-x", true, &[(0, &[(99, secret.as_str(), true)])]),
        ]);
        let ply = FakePly::new(json);
        let mut f = FoldersSource::with(
            self.git.bin.clone(),
            Some(ply.clone() as Arc<dyn Runner>),
            gh,
            Arc::new(|_: &str| Ok(())),
        );
        f.set_git_env(self.git.env.clone(), Some(self.dir.join("wrap")));
        (f, ply)
    }

    /// Whether a helper of the scratch config ran (the generic one, or
    /// the one for `http://127.0.0.1`).
    fn marker_ran(&self) -> bool {
        self.dir.join("helper-ran").exists() || self.dir.join("helper-ran-url").exists()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Opened at its top and at repository `f`, read.
fn open_repo(src: &mut FoldersSource, f: usize) {
    wait_for(src, &[], "the list", |s| matches!(s.list, Load::Ready(_)));
    wait_for(src, &[f], "the repository", |s| {
        s.repo_status(f).is_some()
            && s.repos
                .get(&f)
                .is_some_and(|d| d.branches.ready().is_some())
    });
}

/// After an operation: its run (or stage) over, then the repository read
/// again.
fn settle(src: &mut FoldersSource, f: usize) {
    wait_for(src, &[f], "the operation to end", |s| {
        s.run_of(f).is_none_or(|r| !r.running()) && !s.repos.get(&f).is_some_and(|d| d.quick)
    });
    // Its end taken in (`Done::RunEnded`, `Done::Quick`).
    for _ in 0..5 {
        wait_for(src, &[f], "", |_| true);
        std::thread::sleep(Duration::from_millis(10));
    }
    src.reload(&[f]);
    wait_for(src, &[f], "the repository read again", |s| {
        s.repo_status(f).is_some() && s.repos.get(&f).is_some_and(|d| d.stashes.ready().is_some())
    });
}

/// The last run's lines, and whether it went through.
fn run_said(src: &FoldersSource, f: usize) -> (bool, String) {
    let r = src.run_of(f).expect("a run");
    let o = run::lock(&r.out);
    let text = o
        .lines
        .iter()
        .map(|(t, _)| t.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (
        o.ok,
        format!("{text}\n{}", o.end.clone().unwrap_or_default()),
    )
}

fn entry_at(src: &FoldersSource, f: usize, g: Group, path: &str) -> usize {
    src.repo_status(f)
        .unwrap()
        .entries
        .iter()
        .position(|e| e.group == g && e.path == path)
        .unwrap_or_else(|| panic!("no {g:?} {path}: {:?}", src.repo_status(f)))
}

fn typed(src: &mut FoldersSource, text: &str) -> TextNext {
    let wake: Waker = Arc::new(|| {});
    src.text_enter(text, &wake)
}

fn act(src: &mut FoldersSource, op: Op) -> Outcome {
    let wake: Waker = Arc::new(|| {});
    src.act(op, &wake)
}

#[test]
fn stage_commit_push_and_a_pull_that_cannot_fast_forward() {
    let Some(sc) = Scratch::new("flow") else {
        eprintln!("no git: skipped");
        return;
    };
    let repo = sc.repo("app");
    let plain = sc.dir.join("plain");
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    std::fs::create_dir_all(&plain).unwrap();
    let sub = repo.join("sub");
    let (mut src, _) = sc.source(&[&plain, &repo, &sub], None);
    open_repo(&mut src, 0);
    // One row for the repository's two panes, the plain folder after.
    let top = texts(&src.rows_at(&[], 0, ""));
    assert_eq!(top.len(), 2, "{top:?}");
    assert!(
        top[0].starts_with("app main · clean · no upstream"),
        "{top:?}"
    );
    assert!(top[1].starts_with("plain not a git folder"), "{top:?}");
    // Typing filters.
    assert_eq!(texts(&src.rows_at(&[], 0, "plain")).len(), 1);

    // Stage one file, then commit it with a message starting with `--`.
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    std::fs::write(repo.join("b.txt"), "b\n").unwrap();
    settle(&mut src, 0);
    let n = entry_at(&src, 0, Group::Untracked, "a.txt");
    assert_eq!(act(&mut src, Op::Toggle { f: 0, n }), Outcome::Nothing);
    settle(&mut src, 0);
    entry_at(&src, 0, Group::Staged, "a.txt");
    let rows = texts(&src.rows_at(&[0], 0, ""));
    assert!(
        rows.iter().any(|r| r.starts_with("Commit 1 staged…")),
        "{rows:?}"
    );
    assert_eq!(
        act(
            &mut src,
            Op::Commit {
                f: 0,
                stage_all: false
            }
        ),
        Outcome::Typing(String::new())
    );
    assert!(matches!(typed(&mut src, "   "), TextNext::Refused(_)));
    assert_eq!(
        typed(&mut src, "--amend first line"),
        TextNext::Next(String::new())
    );
    assert!(matches!(typed(&mut src, "-n the body"), TextNext::Run(_)));
    settle(&mut src, 0);
    let (ok, said) = run_said(&src, 0);
    assert!(ok, "{said}");
    assert_eq!(
        sc.git(&repo, &["log", "--format=%s|%b", "-1"]).trim(),
        "--amend first line|-n the body"
    );
    assert_eq!(sc.git(&repo, &["rev-list", "--count", "HEAD"]).trim(), "2");
    // b.txt is still untracked: unstaged and untouched.
    entry_at(&src, 0, Group::Untracked, "b.txt");

    // Nothing staged: Stage everything and commit, said so on its row.
    let rows = texts(&src.rows_at(&[0], 0, ""));
    assert!(
        rows.iter()
            .any(|r| r.starts_with("Stage everything and commit…")),
        "{rows:?}"
    );
    assert!(matches!(
        act(&mut src, Op::Commit { f: 0, stage_all: false }),
        Outcome::Say(m) if m.contains("nothing is staged")
    ));
    act(
        &mut src,
        Op::Commit {
            f: 0,
            stage_all: true,
        },
    );
    typed(&mut src, "add b");
    assert!(matches!(typed(&mut src, ""), TextNext::Run(_)));
    settle(&mut src, 0);
    assert!(run_said(&src, 0).0, "{}", run_said(&src, 0).1);
    assert_eq!(src.repo_status(0).unwrap().compact(), "clean · no upstream");

    // The first push sets the upstream.
    assert!(matches!(act(&mut src, Op::Push(0)), Outcome::ShowRun(_)));
    settle(&mut src, 0);
    let (ok, said) = run_said(&src, 0);
    assert!(ok, "{said}");
    assert!(
        said.contains("$ git push --set-upstream origin HEAD"),
        "{said}"
    );
    let st = src.repo_status(0).unwrap();
    assert_eq!(st.upstream.as_deref(), Some("origin/main"));
    assert_eq!(st.ahead_behind, Some((0, 0)));

    // Someone else pushes; we commit too: the pull cannot fast-forward
    // and changes nothing.
    let other = sc.dir.join("other");
    sc.git(
        &sc.dir,
        &[
            "clone",
            "--quiet",
            "--template=",
            sc.dir.join("app-remote.git").to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    std::fs::write(other.join("theirs.txt"), "t\n").unwrap();
    sc.git(&other, &["add", "theirs.txt"]);
    sc.git(&other, &["commit", "--quiet", "--message=theirs"]);
    sc.git(&other, &["push", "--quiet"]);
    std::fs::write(repo.join("mine.txt"), "m\n").unwrap();
    sc.git(&repo, &["add", "mine.txt"]);
    sc.git(&repo, &["commit", "--quiet", "--message=mine"]);
    let head = sc.git(&repo, &["rev-parse", "HEAD"]);
    act(&mut src, Op::Pull(0));
    settle(&mut src, 0);
    let (ok, said) = run_said(&src, 0);
    assert!(!ok, "{said}");
    assert!(said.contains("$ git pull --ff-only --no-rebase"), "{said}");
    assert!(
        said.contains("cannot fast-forward: nothing was changed"),
        "{said}"
    );
    assert_eq!(sc.git(&repo, &["rev-parse", "HEAD"]), head);
    // Fetch brings their commit in: one ahead, one behind.
    act(&mut src, Op::Fetch(0));
    settle(&mut src, 0);
    assert!(run_said(&src, 0).0);
    assert_eq!(src.repo_status(0).unwrap().ahead_behind, Some((1, 1)));
    // A push is refused (never forced).
    act(&mut src, Op::Push(0));
    settle(&mut src, 0);
    let (ok, said) = run_said(&src, 0);
    assert!(
        !ok && said.contains("pull first (nothing pushed)"),
        "{said}"
    );
    assert!(!sc.marker_ran(), "a credential helper ran");
}

#[test]
fn unstage_and_stage_all_change_only_the_index() {
    let Some(sc) = Scratch::new("index") else {
        return;
    };
    let repo = sc.repo("app");
    let (mut src, _) = sc.source(&[&repo], None);
    open_repo(&mut src, 0);
    std::fs::write(repo.join("README"), "changed\n").unwrap();
    std::fs::write(repo.join("-dash.txt"), "d\n").unwrap();
    act(&mut src, Op::StageAll(0));
    settle(&mut src, 0);
    let st = src.repo_status(0).unwrap();
    assert_eq!(st.count(Group::Staged), 2, "{st:?}");
    let n = entry_at(&src, 0, Group::Staged, "-dash.txt");
    act(&mut src, Op::Toggle { f: 0, n });
    settle(&mut src, 0);
    entry_at(&src, 0, Group::Untracked, "-dash.txt");
    act(&mut src, Op::UnstageAll(0));
    settle(&mut src, 0);
    let st = src.repo_status(0).unwrap();
    assert_eq!(st.count(Group::Staged), 0);
    // The work tree is as it was.
    assert_eq!(
        std::fs::read_to_string(repo.join("README")).unwrap(),
        "changed\n"
    );
    assert!(repo.join("-dash.txt").exists());
    // The diff preview of a changed file.
    let n = entry_at(&src, 0, Group::Changed, "README");
    let id = rid(K_FILE, 0, n);
    assert!(src.wants_lines(id));
    let wake: Waker = Arc::new(|| {});
    src.open_detail(id, &wake);
    wait_for(&mut src, &[0], "the diff", |s| s.has_lines(id));
    let p = src.hit_preview(id).unwrap();
    let lines: Vec<String> = p
        .lines
        .iter()
        .map(|l| l.iter().map(|s| s.text.as_str()).collect())
        .collect();
    assert!(lines.contains(&"-hello".to_string()), "{lines:?}");
    assert!(lines.contains(&"+changed".to_string()), "{lines:?}");
}

#[test]
fn branches_are_made_and_switched_and_a_dirty_switch_is_refused() {
    let Some(sc) = Scratch::new("branch") else {
        return;
    };
    let repo = sc.repo("app");
    let (mut src, _) = sc.source(&[&repo], None);
    open_repo(&mut src, 0);
    assert_eq!(
        act(&mut src, Op::NewBranch(0)),
        Outcome::Typing(String::new())
    );
    assert!(matches!(typed(&mut src, "-D"), TextNext::Refused(_)));
    assert!(matches!(typed(&mut src, "main"), TextNext::Refused(m) if m.contains("exists")));
    // A name git refuses (`check-ref-format`): nothing made.
    assert!(matches!(typed(&mut src, "bad..name"), TextNext::Run(_)));
    settle(&mut src, 0);
    let (ok, said) = run_said(&src, 0);
    assert!(
        !ok && said.contains("is not a branch name git takes"),
        "{said}"
    );
    act(&mut src, Op::NewBranch(0));
    assert!(matches!(typed(&mut src, "feat/x"), TextNext::Run(_)));
    settle(&mut src, 0);
    assert!(run_said(&src, 0).0, "{}", run_said(&src, 0).1);
    assert_eq!(
        src.repo_status(0).unwrap().branch.as_deref(),
        Some("feat/x")
    );
    let names: Vec<String> = src.repos[&0]
        .branches
        .ready()
        .unwrap()
        .iter()
        .map(|b| b.name.clone())
        .collect();
    assert_eq!(names, ["feat/x", "main"]);
    // On feat/x the README changes and is committed; then changed again
    // and not committed: switching to main would lose it, so git refuses.
    std::fs::write(repo.join("README"), "on feat\n").unwrap();
    sc.git(&repo, &["commit", "--quiet", "--all", "--message=feat"]);
    std::fs::write(repo.join("README"), "uncommitted\n").unwrap();
    settle(&mut src, 0);
    let rows = texts(&src.rows_at(&[0, BRANCHES], 0, ""));
    assert!(rows[0].starts_with("New branch from here…"), "{rows:?}");
    let main_row = src
        .rows_at(&[0, BRANCHES], 0, "main")
        .into_iter()
        .next()
        .unwrap();
    let Action::Folders(op) = src.activate(&main_row) else {
        panic!("{main_row:?}");
    };
    assert_eq!(
        op,
        Op::Switch {
            f: 0,
            name: "main".into()
        }
    );
    act(&mut src, op.clone());
    settle(&mut src, 0);
    let (ok, said) = run_said(&src, 0);
    assert!(!ok, "{said}");
    assert!(said.contains("$ git switch --no-guess main"), "{said}");
    assert!(said.contains("nothing was changed"), "{said}");
    assert_eq!(
        src.repo_status(0).unwrap().branch.as_deref(),
        Some("feat/x")
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("README")).unwrap(),
        "uncommitted\n"
    );
    // Clean, it switches.
    sc.git(&repo, &["commit", "--quiet", "--all", "--message=more"]);
    act(&mut src, op);
    settle(&mut src, 0);
    assert!(run_said(&src, 0).0, "{}", run_said(&src, 0).1);
    assert_eq!(src.repo_status(0).unwrap().branch.as_deref(), Some("main"));
    assert!(matches!(
        act(&mut src, Op::Switch { f: 0, name: "main".into() }),
        Outcome::Say(m) if m.contains("already on")
    ));
}

#[test]
fn stashes_are_made_applied_popped_and_dropped_after_a_confirm() {
    let Some(sc) = Scratch::new("stash") else {
        return;
    };
    let repo = sc.repo("app");
    let (mut src, _) = sc.source(&[&repo], None);
    open_repo(&mut src, 0);
    assert!(matches!(
        act(&mut src, Op::StashPush(0)),
        Outcome::Say(m) if m.contains("nothing to stash")
    ));
    std::fs::write(repo.join("README"), "wip\n").unwrap();
    std::fs::write(repo.join("new.txt"), "n\n").unwrap();
    settle(&mut src, 0);
    act(&mut src, Op::StashPush(0));
    assert!(matches!(typed(&mut src, "--all of it"), TextNext::Run(_)));
    settle(&mut src, 0);
    assert!(run_said(&src, 0).0, "{}", run_said(&src, 0).1);
    // Untracked files went too.
    assert_eq!(
        src.repo_status(0).unwrap().compact(),
        "clean · no upstream · 1 stash"
    );
    assert!(!repo.join("new.txt").exists());
    let s = &src.repos[&0].stashes.ready().unwrap()[0];
    assert!(s.subject.ends_with("--all of it"), "{s:?}");
    // Enter on it applies (it stays).
    let rows = src.rows_at(&[0, STASHES], 0, "");
    assert!(row_text(&rows[0]).starts_with("Stash changes…"));
    let Action::Folders(op) = src.activate(&rows[1]) else {
        panic!();
    };
    assert_eq!(
        op,
        Op::Stash {
            f: 0,
            verb: StashVerb::Apply,
            n: 0
        }
    );
    act(&mut src, op);
    settle(&mut src, 0);
    assert!(run_said(&src, 0).0, "{}", run_said(&src, 0).1);
    assert!(repo.join("new.txt").exists());
    assert_eq!(src.repos[&0].stashes.ready().unwrap().len(), 1);
    // Stash again, then pop the newest.
    act(&mut src, Op::StashPush(0));
    typed(&mut src, "second");
    settle(&mut src, 0);
    assert_eq!(src.repos[&0].stashes.ready().unwrap().len(), 2);
    let pop = src
        .stash_op(Some(&src.rows_at(&[0, STASHES], 0, "")[1]), StashVerb::Pop)
        .unwrap();
    act(&mut src, pop);
    settle(&mut src, 0);
    let (ok, said) = run_said(&src, 0);
    assert!(ok, "{said}");
    assert!(said.contains("$ git stash pop stash@{0}"), "{said}");
    assert_eq!(src.repos[&0].stashes.ready().unwrap().len(), 1);
    assert!(repo.join("new.txt").exists());
    // Drop: the first press only says what a second does.
    let drop = Op::Stash {
        f: 0,
        verb: StashVerb::Drop,
        n: 0,
    };
    assert!(matches!(
        act(&mut src, drop.clone()),
        Outcome::Say(m) if m.contains("again drops stash@{0}")
    ));
    assert_eq!(sc.git(&repo, &["stash", "list"]).lines().count(), 1);
    // A stash made meanwhile (in a terminal) renumbers them: the drop
    // checks the commit first and does nothing.
    sc.git(
        &repo,
        &[
            "stash",
            "push",
            "--quiet",
            "--include-untracked",
            "--message=theirs",
        ],
    );
    assert!(matches!(act(&mut src, drop.clone()), Outcome::ShowRun(_)));
    settle(&mut src, 0);
    let (ok, said) = run_said(&src, 0);
    assert!(!ok && said.contains("no longer the stash listed"), "{said}");
    assert_eq!(sc.git(&repo, &["stash", "list"]).lines().count(), 2);
    // Read again, the drop goes through (twice).
    assert!(matches!(act(&mut src, drop.clone()), Outcome::Say(_)));
    assert!(matches!(act(&mut src, drop), Outcome::ShowRun(_)));
    settle(&mut src, 0);
    assert!(run_said(&src, 0).0, "{}", run_said(&src, 0).1);
    let left = sc.git(&repo, &["stash", "list"]);
    assert_eq!(left.lines().count(), 1, "{left}");
    assert!(
        !left.contains("theirs"),
        "the newest (theirs) was dropped: {left}"
    );
}

#[test]
fn a_login_the_remote_asks_for_fails_at_once_without_any_helper() {
    let Some(mut sc) = Scratch::new("login") else {
        return;
    };
    // A loopback server that answers every request with 401.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let d = done.clone();
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        while !d.load(std::sync::atomic::Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut s, _)) => {
                    let _ = s.set_nonblocking(false);
                    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf);
                    let _ = s.write_all(
                        b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\n\
                          Content-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    });
    for (k, v) in sc.git.env.iter_mut() {
        if k == "GIT_ALLOW_PROTOCOL" {
            *v = "file:http".into();
        }
    }
    let repo = sc.repo("app");
    let url = format!("http://127.0.0.1:{port}/acme/widget.git");
    // A helper for this address only (git matches its port exactly).
    {
        use std::io::Write;
        let mut cfg = std::fs::OpenOptions::new()
            .append(true)
            .open(sc.dir.join("gitconfig"))
            .unwrap();
        write!(
            cfg,
            "[credential \"http://127.0.0.1:{port}\"]\n\thelper = \"!f() {{ touch '{}'; }}; f\"\n",
            sc.dir.join("helper-ran-url").display()
        )
        .unwrap();
    }
    sc.git(&repo, &["remote", "set-url", "origin", &url]);
    // Control: git as a terminal runs it calls the configured helper.
    let _ = sc.git.read(&repo, &["fetch"], Duration::from_secs(20));
    assert!(
        sc.dir.join("helper-ran").exists(),
        "the scratch helper runs"
    );
    assert!(
        sc.dir.join("helper-ran-url").exists(),
        "and the one for its address"
    );
    std::fs::remove_file(sc.dir.join("helper-ran")).unwrap();
    std::fs::remove_file(sc.dir.join("helper-ran-url")).unwrap();
    // Pluck's fetch: no helper, no prompt; it fails at once and says why.
    let (mut src, _) = sc.source(&[&repo], None);
    open_repo(&mut src, 0);
    let t = Instant::now();
    act(&mut src, Op::Fetch(0));
    settle(&mut src, 0);
    let took = t.elapsed();
    let (ok, said) = run_said(&src, 0);
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = server.join();
    assert!(!ok, "{said}");
    assert!(took < Duration::from_secs(20), "{took:?}");
    assert!(said.contains("run it once in a terminal"), "{said}");
    assert!(!said.contains("@127.0.0.1"), "{said}");
    assert!(!sc.marker_ran(), "Pluck's git ran a credential helper");
}

/// A fake gpg: records its arguments, then signs (or fails).
fn fake_gpg(dir: &Path, fail: bool) -> PathBuf {
    let p = dir.join(if fail { "gpg-fail" } else { "gpg-ok" });
    let body = if fail {
        "echo 'gpg: signing failed: No pinentry' >&2\nexit 2\n".to_string()
    } else {
        "cat >/dev/null\nprintf '\\n[GNUPG:] SIG_CREATED D 1 8 00 1 X\\n' >&2\n\
         printf -- '-----BEGIN PGP SIGNATURE-----\\n\\nx\\n-----END PGP SIGNATURE-----\\n'\n"
            .to_string()
    };
    write_script(
        &p,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n{body}",
            dir.join("gpg-args").display()
        ),
    );
    p
}

fn write_script(p: &Path, text: &str) {
    std::fs::write(p, text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn a_signed_commit_runs_gpg_told_never_to_ask() {
    let Some(sc) = Scratch::new("sign") else {
        return;
    };
    let repo = sc.repo("app");
    let ok_gpg = fake_gpg(&sc.dir, false);
    sc.git(&repo, &["config", "commit.gpgsign", "true"]);
    sc.git(&repo, &["config", "gpg.program", ok_gpg.to_str().unwrap()]);
    let (mut src, _) = sc.source(&[&repo], None);
    open_repo(&mut src, 0);
    std::fs::write(repo.join("README"), "signed\n").unwrap();
    settle(&mut src, 0);
    act(
        &mut src,
        Op::Commit {
            f: 0,
            stage_all: true,
        },
    );
    typed(&mut src, "signed");
    typed(&mut src, "");
    settle(&mut src, 0);
    let (ok, said) = run_said(&src, 0);
    assert!(ok, "{said}");
    let args = std::fs::read_to_string(sc.dir.join("gpg-args")).unwrap();
    assert!(
        args.starts_with("--batch --no-tty --pinentry-mode error"),
        "{args}"
    );
    // The wrapper is private.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let w = std::fs::read_dir(sc.dir.join("wrap"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(w.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    }
    // A key that needs its passphrase: the commit fails and says why.
    let bad = fake_gpg(&sc.dir, true);
    sc.git(&repo, &["config", "gpg.program", bad.to_str().unwrap()]);
    std::fs::write(repo.join("README"), "again\n").unwrap();
    settle(&mut src, 0);
    act(
        &mut src,
        Op::Commit {
            f: 0,
            stage_all: true,
        },
    );
    typed(&mut src, "unsigned");
    typed(&mut src, "");
    settle(&mut src, 0);
    let (ok, said) = run_said(&src, 0);
    assert!(!ok, "{said}");
    assert!(said.contains("signing needs your passphrase"), "{said}");
    assert_eq!(
        sc.git(&repo, &["log", "-1", "--format=%s"]).trim(),
        "signed"
    );
    // X.509 is not run.
    sc.git(&repo, &["config", "gpg.format", "x509"]);
    act(
        &mut src,
        Op::Commit {
            f: 0,
            stage_all: true,
        },
    );
    typed(&mut src, "x");
    typed(&mut src, "");
    settle(&mut src, 0);
    let (ok, said) = run_said(&src, 0);
    assert!(!ok && said.contains("X.509"), "{said}");
    // Nor SSH signing through a signer of its own.
    sc.git(&repo, &["config", "gpg.format", "ssh"]);
    sc.git(
        &repo,
        &["config", "gpg.ssh.program", ok_gpg.to_str().unwrap()],
    );
    let before = std::fs::read_to_string(sc.dir.join("gpg-args")).unwrap();
    act(
        &mut src,
        Op::Commit {
            f: 0,
            stage_all: true,
        },
    );
    typed(&mut src, "x");
    typed(&mut src, "");
    settle(&mut src, 0);
    let (ok, said) = run_said(&src, 0);
    assert!(!ok && said.contains("its own SSH signer"), "{said}");
    assert_eq!(
        std::fs::read_to_string(sc.dir.join("gpg-args")).unwrap(),
        before,
        "the signer never ran"
    );
}

/// A fake `gh` in the scratch dir: records `GH_HOST` and its arguments;
/// `pr list` prints `list.json`, `pr create` a URL (or fails with a
/// `fail` file there), `repo view` `main`.
fn fake_gh(sc: &Scratch) -> PathBuf {
    let p = sc.dir.join("gh");
    write_script(
        &p,
        r#"#!/bin/sh
d="$FAKE_GH_DIR"
printf 'GH_HOST=%s\n' "$GH_HOST" >> "$d/gh-log"
for a in "$@"; do printf 'ARG %s\n' "$a" >> "$d/gh-log"; done
case "$1 $2" in
  "pr list") cat "$d/list.json" ;;
  "pr create")
    if [ -f "$d/fail" ]; then echo 'pull request create failed: GraphQL: No commits between main and x' >&2; exit 1; fi
    echo 'Creating pull request for x into main' >&2
    echo 'https://github.com/acme/widget/pull/42' ;;
  "repo view") echo main ;;
  *) exit 1 ;;
esac
"#,
    );
    p
}

/// A repository whose `origin` is on github.com for gh (`url`) but
/// pushes to a local bare repository (`pushurl`): nothing leaves the
/// machine. On branch `feat/x` with two commits, no upstream.
fn gh_repo(sc: &Scratch) -> PathBuf {
    let repo = sc.repo("widget");
    let bare = sc.dir.join("widget-remote.git");
    sc.git(&repo, &["push", "--quiet", "origin", "main"]);
    sc.git(&repo, &["fetch", "--quiet", "origin"]);
    sc.git(
        &repo,
        &[
            "remote",
            "set-url",
            "origin",
            "git@github.com:acme/widget.git",
        ],
    );
    sc.git(
        &repo,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            bare.to_str().unwrap(),
        ],
    );
    sc.git(
        &repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    sc.git(&repo, &["switch", "--quiet", "--create", "feat/x"]);
    for (f, m) in [("one.txt", "c1"), ("two.txt", "c2")] {
        std::fs::write(repo.join(f), "x\n").unwrap();
        sc.git(&repo, &["add", f]);
        sc.git(&repo, &["commit", "--quiet", "--message", m]);
    }
    repo
}

fn gh_log(sc: &Scratch) -> String {
    std::fs::read_to_string(sc.dir.join("gh-log")).unwrap_or_default()
}

fn pr_known(src: &mut FoldersSource) {
    wait_for(src, &[0], "the pull request", |s| {
        !matches!(
            s.repos.get(&0).map(|d| &d.pr),
            None | Some(PrState::Unknown | PrState::Checking)
        )
    });
}

#[test]
fn an_open_pull_request_is_found_and_opened_in_the_browser() {
    let Some(sc) = Scratch::new("pr-open") else {
        return;
    };
    let repo = gh_repo(&sc);
    std::fs::write(
        sc.dir.join("list.json"),
        r#"[{"number":7,"title":"Add x","url":"https://github.com/acme/widget/pull/7"}]"#,
    )
    .unwrap();
    let (mut src, _) = sc.source(&[&repo], Some(fake_gh(&sc)));
    open_repo(&mut src, 0);
    pr_known(&mut src);
    let rows = texts(&src.rows_at(&[0], 0, ""));
    assert!(
        rows.iter()
            .any(|r| r.starts_with("Pull request #7 · Add x")),
        "{rows:?}"
    );
    assert_eq!(
        act(&mut src, Op::PrCreate(0)),
        Outcome::Browser(browser::Op::Pr {
            url: "https://github.com/acme/widget/pull/7".into(),
            to: Where::Tab
        })
    );
    let log = gh_log(&sc);
    assert!(log.contains("GH_HOST=github.com"), "{log}");
    assert!(log.contains("ARG --repo=github.com/acme/widget"), "{log}");
    assert!(log.contains("ARG --head=feat/x"), "{log}");
}

#[test]
fn a_pull_request_is_created_after_pushing_the_branch() {
    let Some(sc) = Scratch::new("pr-new") else {
        return;
    };
    let repo = gh_repo(&sc);
    std::fs::write(sc.dir.join("list.json"), "[]").unwrap();
    let (mut src, _) = sc.source(&[&repo], Some(fake_gh(&sc)));
    open_repo(&mut src, 0);
    pr_known(&mut src);
    let rows = texts(&src.rows_at(&[0], 0, ""));
    assert!(
        rows.iter()
            .any(|r| r
                .starts_with("Create pull request… feat/x into main · pushes the branch first")),
        "{rows:?}"
    );
    // The title prefilled from the branch, the field editable.
    assert_eq!(
        act(&mut src, Op::PrCreate(0)),
        Outcome::Typing("Feat/x".into())
    );
    assert_eq!(
        typed(&mut src, "--web Add x"),
        TextNext::Next(String::new())
    );
    let TextNext::Run(id) = typed(&mut src, "Why it matters.") else {
        panic!()
    };
    settle(&mut src, 0);
    let (ok, said) = run_said(&src, 0);
    assert!(ok, "{said}");
    assert!(
        said.contains("$ git push --set-upstream origin HEAD"),
        "{said}"
    );
    let log = gh_log(&sc);
    assert!(log.contains("ARG --title=--web Add x"), "{log}");
    assert!(log.contains("ARG --base=main"), "{log}");
    assert!(log.contains("ARG --head=feat/x"), "{log}");
    assert!(
        log.contains("ARG --body=Why it matters.\n\n- c1\n- c2"),
        "{log}"
    );
    // The branch is on the remote now; the run view opens the PR.
    assert_eq!(
        sc.git(&sc.dir.join("widget-remote.git"), &["rev-parse", "feat/x"]),
        sc.git(&repo, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        src.run_url(id),
        Some(Op::PrOpen("https://github.com/acme/widget/pull/42".into()))
    );
    assert!(
        src.detail_keys(id)
            .iter()
            .any(|k| k.contains("open the pull request"))
    );
}

#[test]
fn a_pull_request_gh_refuses_says_so_and_opens_nothing() {
    let Some(sc) = Scratch::new("pr-fail") else {
        return;
    };
    let repo = gh_repo(&sc);
    sc.git(
        &repo,
        &["push", "--quiet", "--set-upstream", "origin", "HEAD"],
    );
    std::fs::write(sc.dir.join("list.json"), "[]").unwrap();
    std::fs::write(sc.dir.join("fail"), "").unwrap();
    let (mut src, _) = sc.source(&[&repo], Some(fake_gh(&sc)));
    open_repo(&mut src, 0);
    pr_known(&mut src);
    act(&mut src, Op::PrCreate(0));
    typed(&mut src, "Add x");
    let TextNext::Run(id) = typed(&mut src, "") else {
        panic!()
    };
    settle(&mut src, 0);
    let (ok, said) = run_said(&src, 0);
    assert!(!ok, "{said}");
    // With an upstream and nothing ahead, no push.
    assert!(!said.contains("$ git push"), "{said}");
    assert!(said.contains("GraphQL: No commits"), "{said}");
    assert_eq!(src.run_url(id), None);
}

#[test]
fn without_gh_or_a_github_remote_there_is_no_pull_request_row() {
    let Some(sc) = Scratch::new("pr-none") else {
        return;
    };
    let repo = gh_repo(&sc);
    let (mut src, _) = sc.source(&[&repo], None);
    open_repo(&mut src, 0);
    pr_known(&mut src);
    let rows = texts(&src.rows_at(&[0], 0, ""));
    assert!(
        rows.iter()
            .any(|r| r.starts_with("no pull request here: pull requests need gh")),
        "{rows:?}"
    );
    assert!(!rows.iter().any(|r| r.contains("Create pull request")));
    // gh found, but the remote is a folder.
    let local = sc.repo("local");
    std::fs::write(sc.dir.join("list.json"), "[]").unwrap();
    let (mut src, _) = sc.source(&[&local], Some(fake_gh(&sc)));
    open_repo(&mut src, 0);
    pr_known(&mut src);
    let rows = texts(&src.rows_at(&[0], 0, ""));
    assert!(
        rows.iter().any(|r| r.contains("not a GitHub repository")),
        "{rows:?}"
    );
    assert!(gh_log(&sc).is_empty(), "gh was called: {}", gh_log(&sc));
}

#[test]
fn a_git_that_hangs_shows_on_its_row_and_never_holds_the_list() {
    let Some(sc) = Scratch::new("slow") else {
        return;
    };
    let fake = sc.dir.join("slow-git");
    write_script(
        &fake,
        "#!/bin/sh\nwhile [ \"$1\" = \"-c\" ]; do shift 2; done\n\
         case \"$1\" in\n  rev-parse) pwd -P ;;\n  status) sleep 30 ;;\n  *) ;;\nesac\n",
    );
    let dir = sc.dir.join("repo");
    std::fs::create_dir_all(&dir).unwrap();
    let ply = FakePly::new(ply_json(&[(
        "work",
        true,
        &[(0, &[(1, dir.to_str().unwrap(), true)])],
    )]));
    let mut src = FoldersSource::with(fake, Some(ply), None, Arc::new(|_| Ok(())));
    src.set_git_env(sc.git.env.clone(), None);
    let t = Instant::now();
    wait_for(&mut src, &[], "the list", |s| {
        matches!(s.list, Load::Ready(_))
    });
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    let rows = texts(&src.rows_at(&[], 0, ""));
    assert!(rows[0].contains("repo …"), "{rows:?}");
    wait_for(&mut src, &[], "the row's error", |s| {
        matches!(s.states.first(), Some(Load::Failed(_)))
    });
    let rows = texts(&src.rows_at(&[], 0, ""));
    assert!(
        rows[0].contains("git status did not answer in 4 s"),
        "{rows:?}"
    );
    assert!(t.elapsed() < Duration::from_secs(12), "{:?}", t.elapsed());
}

#[test]
fn go_to_and_copy_act_on_the_folder_row() {
    let wake: Waker = Arc::new(|| {});
    let ply = FakePly::new(ply_json(&[(
        "work",
        true,
        &[(3, &[(41, "/nonexistent/folder", true)])],
    )]));
    let copied = Arc::new(Mutex::new(String::new()));
    let c = copied.clone();
    let mut src = FoldersSource::with(
        "/nonexistent/git".into(),
        Some(ply.clone()),
        None,
        Arc::new(move |t: &str| {
            *c.lock().unwrap() = t.to_string();
            Ok(())
        }),
    );
    wait_for(&mut src, &[], "the list", |s| {
        matches!(s.list, Load::Ready(_))
    });
    let rows = src.rows_at(&[], 0, "");
    assert!(
        row_text(&rows[0]).contains("not there any more"),
        "{rows:?}"
    );
    // A folder outside git: Enter goes to its tab.
    assert_eq!(src.activate(&rows[0]), Action::Folders(Op::GoTo(0)));
    let out = src.act(Op::GoTo(0), &wake);
    assert_eq!(out, Outcome::Say("going to work tab 4…".into()));
    wait_for(&mut src, &[], "the handoff", |s| s.handoff);
    assert!(src.take_handoff());
    assert!(
        ply.calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.len() >= 4 && c[..4] == ["focus-pane", "41", "--session", "work"])
    );
    let op = src.copy_op(&[], Some(&rows[0])).unwrap();
    src.act(op, &wake);
    assert_eq!(*copied.lock().unwrap(), "/nonexistent/folder");
}

#[test]
fn the_footer_keys_are_the_help_s() {
    let h = crate::keys::help(&crate::config::Config::default());
    let src = offline();
    let row = |id: u64, child: Option<usize>| Row::Node {
        source: SourceId::Folders,
        text: "x".into(),
        hint: String::new(),
        tag: String::new(),
        id,
        child,
        dim: false,
    };
    let mut entries: Vec<String> = Vec::new();
    entries.extend(src.keys(&[], Some(&row(rid(K_FOLDER, 0, 0), Some(0)))));
    entries.extend(src.keys(&[], Some(&row(rid(K_FOLDER, 0, 0), None))));
    entries.extend(src.keys(&[0], Some(&row(rid(K_FILE, 0, 0), None))));
    entries.extend(src.keys(&[0], Some(&row(rid(K_ACT, 0, 3), None))));
    entries.extend(src.keys(&[0, BRANCHES], Some(&row(rid(K_BRANCH, 0, 0), None))));
    entries.extend(src.keys(&[0, STASHES], Some(&row(rid(K_STASH, 0, 0), None))));
    entries.extend(src.keys(&[0, STASHES], None));
    entries.push("Ctrl+k stop".into());
    entries.push("Ctrl+Enter open the pull request".into());
    let missing = crate::keys::missing_rows(&h, &[crate::keys::topic::FOLDERS], &entries);
    assert!(missing.is_empty(), "{missing:?}");
}

/// A real-data check, run by hand: the rows Folders would show for the
/// tabs open now, read from the running Ply and the real repositories.
/// Reads only (`ply ls --json`, `git rev-parse`, `git status` with
/// `GIT_OPTIONAL_LOCKS=0`); prints, asserts nothing but "it answered".
/// `PLUCK_LIVE_LS=<file holding ply ls --json> cargo test live_real_tabs
/// -- --ignored --nocapture`.
#[test]
#[ignore = "reads the user's real tabs and repositories; run by hand"]
fn live_real_tabs() {
    let file = std::env::var("PLUCK_LIVE_LS").expect("PLUCK_LIVE_LS");
    let out = std::fs::read_to_string(file).unwrap();
    let sessions: Vec<_> = crate::ply::sessions(&out)
        .unwrap()
        .into_iter()
        .filter(crate::sources::issei::debug::ours)
        .collect();
    let path = std::env::var("PATH").unwrap_or_default();
    let bin = find_git(&path, |p| p.is_file()).expect("git");
    let git = Git {
        bin,
        env: safe_env(&path, &failing_program()),
        pre: pre_args(None, "github.com"),
        wrapper_dir: None,
    };
    let folders = super::resolve_all(&git, list::cwds(&sessions));
    assert!(!folders.is_empty(), "no folders from the real tabs");
    for f in &folders {
        let state = if f.repo {
            match git.read_bytes(&f.root, &status_args(), READ_LIMIT, 4 << 20) {
                Ok(raw) => match parse_status(&raw) {
                    Ok(s) => format!("{} · {}", s.head_words(), s.compact()),
                    Err(e) => format!("PARSE ERROR {e}"),
                },
                Err(e) => format!("READ ERROR {e}"),
            }
        } else {
            f.note.clone().unwrap_or_else(|| "not a git folder".into())
        };
        println!("{:<28} {:<60} {}", f.name(), state, f.tabs_words(3));
        assert!(!state.contains("ERROR"), "{state}");
    }
}
