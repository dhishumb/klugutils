//! Folders (3.55.0; the user: "this change would have a list of those
//! folders and allow me to git commit and create pr and some git
//! operations from pluck on those directories … for some stashes and
//! branch stuff i keep opening kl to do it and sometimes it is
//! cumbersome"), end to end: the real scratch plyd whose panes sit in
//! temp repositories, the real git against local bare remotes, a
//! stand-in `gh`.

use super::common::*;
use std::path::Path;
use std::time::Duration;

/// Code › Folders, from the main menu, as the keys go.
#[track_caller]
fn open_folders(p: &mut Panel) {
    p.summon();
    p.wait_text("Code");
    p.select("Code");
    p.key(Key::Enter);
    p.wait_text("Folders");
    p.select("Folders");
    p.key(Key::Enter);
    p.wait("the Folders list", |s| {
        s.header.iter().any(|h| h.contains("Folders"))
    });
}

/// Folders › `name`, its rows loaded.
#[track_caller]
fn open_repo(p: &mut Panel, name: &str) {
    p.wait_text(name);
    p.select(name);
    p.key(Key::Enter);
    p.wait_text("Stashes");
}

/// A pane of session `work` in `dir` (Folders lists the folders of Ply's
/// panes).
fn pane_in(sc: &Sc, dir: &Path) {
    let linger = sc.linger();
    let pane = sc.ply_run("work", dir, &["--new", "--tab"], &[&linger]);
    // Listed with its folder before the panel reads the list.
    let dir = dir.display().to_string();
    wait_for("the new pane listed in its folder", REACT, || {
        panes(&sc.ls()).iter().any(|x| x.id == pane && x.cwd == dir)
    });
}

/// The commits on `rev`: their subjects, newest first.
fn subjects(sc: &Sc, repo: &Path, rev: &str) -> Vec<String> {
    sc.git(repo, &["log", "--format=%s", rev])
        .lines()
        .map(str::to_string)
        .collect()
}

/// Wait for the run view of `what` (its header: `<repo> · <what>…`) to
/// end with `done`, as its first line says (not the footer: the last
/// run's line stays there 2 s).
#[track_caller]
fn run_done(p: &mut Panel, what: &str) {
    p.wait(&format!("{what}: the run view says done"), |s| {
        s.header.iter().any(|h| h.contains(&format!(" · {what}")))
            && s.body.first().is_some_and(|l| l.starts_with("done"))
    });
}

scenario! {
    /// 3.55.0: Folders lists every folder a Ply pane is in, one row per
    /// repository (two panes in one repository are one row), each with
    /// its branch and state; a folder outside git after them.
    fn folders_lists_the_folders_of_your_ply_panes_with_their_state(sc) {
        sc.start_ply();
        let alpha = sc.repo("src/alpha");
        let beta = sc.repo("src/beta");
        std::fs::write(alpha.join("README"), "changed\n").unwrap();
        std::fs::write(alpha.join("notes.txt"), "new\n").unwrap();
        let plain = sc.path("home/plain");
        std::fs::create_dir_all(&plain).unwrap();
        pane_in(sc, &alpha);
        pane_in(sc, &alpha);
        pane_in(sc, &beta);
        pane_in(sc, &plain);
        let mut p = sc.panel();
        open_folders(&mut p);
        p.wait("alpha's state", |s| {
            s.line("alpha").is_some_and(|l| l.contains("main") && l.contains("1 changed"))
        });
        p.wait("beta's state", |s| s.line("beta").is_some_and(|l| l.contains("clean")));
        p.wait_text("not a git folder");
        let s = p.screen().clone();
        let alpha_rows = s.body.iter().filter(|l| l.contains("alpha  main")).count();
        assert_eq!(alpha_rows, 1, "one row per repository\n{}", s.dump());
        assert!(
            s.line("alpha  main").unwrap().ends_with("work 1, work 2"),
            "where it is open\n{}",
            s.dump()
        );
        let at = |t: &str| s.body.iter().position(|l| l.contains(t));
        assert!(
            at("beta") < at("not a git folder"),
            "repositories first\n{}",
            s.dump()
        );
        assert!(s.line("alpha").unwrap().contains("1 untracked"), "{}", s.dump());
    }
}

scenario! {
    /// 3.55.0: in a repository, Enter on a file stages it (said, no run
    /// view); Commit asks the message's first line, Enter, then the rest,
    /// Enter, and commits exactly that; the state is read again
    /// (`↑1`); Push pushes it to the bare remote.
    fn stage_a_file_commit_with_a_message_and_push(sc) {
        sc.start_ply();
        let repo = sc.repo("src/alpha");
        std::fs::write(repo.join("notes.txt"), "new\n").unwrap();
        pane_in(sc, &repo);
        let mut p = sc.panel();
        open_folders(&mut p);
        open_repo(&mut p, "alpha");
        p.select("notes.txt");
        p.key(Key::Enter);
        p.wait("notes.txt staged", |s| {
            s.line("notes.txt").is_some_and(|l| l.contains("staged"))
        });
        assert_eq!(sc.git(&repo, &["diff", "--cached", "--name-only"]).trim(), "notes.txt");
        // Commit: the first line, Enter, the rest, Enter.
        p.select("Commit");
        p.key(Key::Enter);
        p.type_text("Add the notes");
        p.key(Key::Enter);
        p.type_text("Why they matter.");
        p.key(Key::Enter);
        run_done(&mut p, "commit");
        assert_eq!(subjects(sc, &repo, "HEAD")[0], "Add the notes");
        assert_eq!(
            sc.git(&repo, &["log", "-1", "--format=%b"]).trim(),
            "Why they matter.",
            "the rest of the message"
        );
        // Back in the repository, read again: one to push, nothing staged.
        p.key(Key::Escape);
        p.wait("the repository read again after the commit", |s| {
            s.line("Push").is_some_and(|l| l.contains("↑1"))
        });
        p.select("Push");
        p.key(Key::Enter);
        run_done(&mut p, "push");
        let bare = sc.path("remotes/src/alpha.git");
        assert_eq!(subjects(sc, &bare, "main")[0], "Add the notes", "pushed");
    }
}

scenario! {
    /// 3.55.0: Esc while typing a commit message cancels it: nothing is
    /// committed, the typed text is gone, the repository's rows are back.
    fn esc_cancels_a_commit_message(sc) {
        sc.start_ply();
        let repo = sc.repo("src/alpha");
        std::fs::write(repo.join("README"), "changed\n").unwrap();
        sc.git(&repo, &["add", "README"]);
        pane_in(sc, &repo);
        let mut p = sc.panel();
        open_folders(&mut p);
        open_repo(&mut p, "alpha");
        p.select("Commit");
        p.key(Key::Enter);
        p.type_text("half a thou");
        p.key(Key::Escape);
        p.wait("the repository's rows again", |s| s.has("Stashes"));
        assert_eq!(p.query(), "", "the typed message stayed in the field");
        assert_eq!(subjects(sc, &repo, "HEAD"), vec!["first"], "a commit was made");
        p.pump(Duration::from_millis(500));
        assert_eq!(subjects(sc, &repo, "HEAD"), vec!["first"], "a commit was made");
    }
}

scenario! {
    /// 3.55.0: Branches › New branch from here… (Ctrl+n) asks a name, makes
    /// it from HEAD and switches to it; a name git would not take is
    /// refused before anything runs.
    fn a_new_branch_from_here(sc) {
        sc.start_ply();
        let repo = sc.repo("src/alpha");
        pane_in(sc, &repo);
        let mut p = sc.panel();
        open_folders(&mut p);
        open_repo(&mut p, "alpha");
        p.select("Branches");
        p.key(Key::Enter);
        p.wait_text("current");
        p.ctrl(Key::N);
        p.type_text("bad..name");
        p.key(Key::Enter);
        // git's own check refuses it: nothing done.
        p.wait_text("is not a branch name git takes");
        p.wait_text("nothing done");
        assert_eq!(sc.git(&repo, &["branch", "--show-current"]).trim(), "main");
        assert!(
            !sc.git(&repo, &["branch", "--list"]).contains("bad"),
            "git was asked to make it"
        );
        // A good name, from Branches again.
        p.key(Key::Escape);
        p.wait_text("current");
        p.ctrl(Key::N);
        p.type_text("feat/notes");
        p.key(Key::Enter);
        run_done(&mut p, "new branch");
        assert_eq!(sc.git(&repo, &["branch", "--show-current"]).trim(), "feat/notes");
    }
}

scenario! {
    /// 3.55.0: Stashes: Stash changes… stashes everything (untracked too)
    /// with a message; Enter on a stash applies it (it stays); Ctrl+Enter
    /// pops it; Ctrl+Backspace drops one only on the second press.
    fn stash_apply_pop_and_a_two_press_drop(sc) {
        sc.start_ply();
        let repo = sc.repo("src/alpha");
        std::fs::write(repo.join("README"), "changed\n").unwrap();
        std::fs::write(repo.join("notes.txt"), "new\n").unwrap();
        pane_in(sc, &repo);
        // Read leniently: while git drops one, `stash list` may fail once
        // (no `refs/stash` for a moment); that reads as none.
        let git = crate::sources::folders::detect().expect("a git").display().to_string();
        let stashes = |sc: &Sc| sc.run_in(&git, &["stash", "list", "--format=%s"], &repo).stdout;
        let clean = |sc: &Sc| sc.git(&repo, &["status", "--porcelain"]).trim().is_empty();
        let mut p = sc.panel();
        open_folders(&mut p);
        open_repo(&mut p, "alpha");
        p.select("Stashes");
        p.key(Key::Enter);
        p.wait_text("Stash changes");
        p.select("Stash changes");
        p.key(Key::Enter);
        p.type_text("wip notes");
        p.key(Key::Enter);
        run_done(&mut p, "stash");
        assert!(stashes(sc).contains("wip notes"), "{}", stashes(sc));
        assert!(clean(sc), "untracked files were left");
        // Apply: back, and the stash stays.
        p.key(Key::Escape);
        p.wait_text("wip notes");
        p.select("wip notes");
        p.key(Key::Enter);
        run_done(&mut p, "stash apply");
        assert!(repo.join("notes.txt").exists() && !clean(sc));
        assert!(stashes(sc).contains("wip notes"), "apply dropped it");
        // Pop (with the tree clean again): gone from the list.
        sc.git(&repo, &["checkout", "--", "README"]);
        std::fs::remove_file(repo.join("notes.txt")).unwrap();
        p.key(Key::Escape);
        p.wait_text("wip notes");
        p.select("wip notes");
        p.ctrl(Key::Enter);
        run_done(&mut p, "stash pop");
        assert!(stashes(sc).trim().is_empty(), "pop left it: {}", stashes(sc));
        // Drop: the first press only says so.
        sc.git(&repo, &["stash", "push", "--include-untracked", "-m", "throwaway"]);
        // A stash made in a terminal meanwhile: Ctrl+r reads it.
        p.key(Key::Escape);
        p.wait_text("Stash changes");
        p.ctrl(Key::R);
        p.wait_text("throwaway");
        p.select("throwaway");
        p.ctrl(Key::Backspace);
        p.wait_said("Ctrl+Backspace again drops");
        assert!(stashes(sc).contains("throwaway"), "dropped on the first press");
        p.ctrl(Key::Backspace);
        wait_for("the stash dropped", REACT, || {
            p.frame();
            stashes(sc).trim().is_empty()
        });
    }
}

/// A `gh` that has no pull request for any branch and creates one,
/// printing its address, as gh does.
fn gh(sc: &Sc) {
    sc.stand_in(
        "gh",
        r#"case "$1 $2" in
"pr list") echo '[]';;
"repo view") echo main;;
"pr create") echo "https://github.com/acme/alpha/pull/7";;
*) echo "gh stand-in: not this" >&2; exit 1;;
esac"#,
    );
}

scenario! {
    /// 3.55.0: Create pull request… pushes the branch first (no
    /// upstream), then runs `gh pr create` with the title as ONE argument
    /// (`--title=…`, spaces and all) and the repository named; the run
    /// view shows the new pull request's address.
    fn create_a_pull_request_through_gh_with_the_title_as_one_argument(sc) {
        sc.start_ply();
        gh(sc);
        let repo = sc.repo("src/alpha");
        // On GitHub as far as Pluck reads it; pushes go to the bare one.
        let bare = sc.path("remotes/src/alpha.git").display().to_string();
        sc.git(&repo, &["remote", "set-url", "origin", "https://github.com/acme/alpha.git"]);
        sc.git(&repo, &["remote", "set-url", "--push", "origin", &bare]);
        sc.git(&repo, &["switch", "--quiet", "-c", "feat/notes"]);
        std::fs::write(repo.join("notes.txt"), "new\n").unwrap();
        sc.git(&repo, &["add", "notes.txt"]);
        sc.git(&repo, &["commit", "--quiet", "-m", "Add the notes -- all of them"]);
        pane_in(sc, &repo);
        let mut p = sc.panel();
        open_folders(&mut p);
        open_repo(&mut p, "alpha");
        p.wait_text("Create pull request");
        p.select("Create pull request");
        p.key(Key::Enter);
        // The title is prefilled from the one commit; Enter takes it, then
        // the text, Enter.
        p.wait_text("Add the notes -- all of them");
        p.key(Key::Enter);
        p.type_text("Body text.");
        p.key(Key::Enter);
        p.wait_text("https://github.com/acme/alpha/pull/7");
        let create = sc
            .calls("gh")
            .into_iter()
            .find(|c| c.get(..2) == Some(&["pr".to_string(), "create".to_string()][..]))
            .expect("gh pr create was run");
        assert!(
            create.contains(&"--title=Add the notes -- all of them".to_string()),
            "the title is not one argument: {create:?}"
        );
        assert!(create.contains(&"--repo=github.com/acme/alpha".to_string()), "{create:?}");
        assert!(create.contains(&"--head=feat/notes".to_string()), "{create:?}");
        assert_eq!(
            subjects(sc, Path::new(&bare), "feat/notes")[0],
            "Add the notes -- all of them",
            "the branch was not pushed first"
        );
    }
}

scenario! {
    /// 3.55.0: a repository whose `git status` hangs shows `…` and then
    /// its error on its own row; the others' rows and the list appear
    /// meanwhile; the hung git is not left running.
    fn a_repository_whose_git_hangs_shows_its_error_and_never_holds_the_list(sc) {
        sc.start_ply();
        let good = sc.repo("src/good");
        let stuck = sc.repo("src/stuck");
        let real = crate::sources::folders::detect().expect("a git").display().to_string();
        let stuck_s = stuck.display().to_string();
        // A git that hangs on `status` in `stuck` only; any other call is
        // the real git's.
        sc.install(
            "git",
            &format!(
                "#!/bin/sh\ncase \"$PWD $*\" in\n  '{stuck_s}'*status*) exec /bin/sleep 600;;\nesac\nexec '{real}' \"$@\"\n"
            ),
        );
        pane_in(sc, &good);
        pane_in(sc, &stuck);
        let mut p = sc.panel();
        open_folders(&mut p);
        p.wait("good's state, while stuck's git still runs", |s| {
            s.line("good").is_some_and(|l| l.contains("clean"))
                && s.line("stuck").is_some_and(|l| l.contains('…'))
        });
        p.wait("stuck's error on its row", |s| {
            s.line("stuck").is_some_and(|l| !l.contains('…'))
        });
        let line = p.screen().line("stuck").unwrap().to_string();
        assert!(!line.contains("clean"), "{line}");
        // The hung `git status` (our `sleep`) was stopped.
        wait_for("the hung git to be stopped", REACT, || {
            !procs::table().iter().any(|(_, _, c)| c.contains("/bin/sleep 600"))
        });
    }
}

/// A loopback HTTP server that answers every request `401` with a Basic
/// challenge, as a remote that wants a login does; its address.
fn wants_a_login() -> String {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let _ = s.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"scenario\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    format!("http://{addr}/acme/alpha.git")
}

scenario! {
    /// 3.55.0: a push to a remote that wants a login fails at once (no
    /// prompt, no credential helper run: the scratch global config names
    /// a recording one) and the run view says to run it once in a
    /// terminal.
    fn a_remote_that_wants_a_login_fails_fast_and_runs_no_helper(sc) {
        sc.start_ply();
        let helper = sc.stand_in("git-credential-scenario", "exit 0");
        let mut cfg = sc.read("gitconfig");
        cfg.push_str(&format!("[credential]\n\thelper = {}\n", helper.display()));
        sc.write("gitconfig", &cfg);
        let repo = sc.repo("src/alpha");
        let url = wants_a_login();
        sc.git(&repo, &["remote", "set-url", "origin", &url]);
        std::fs::write(repo.join("notes.txt"), "new\n").unwrap();
        sc.git(&repo, &["add", "notes.txt"]);
        sc.git(&repo, &["commit", "--quiet", "-m", "notes"]);
        pane_in(sc, &repo);
        let mut p = sc.panel();
        open_folders(&mut p);
        open_repo(&mut p, "alpha");
        p.select("Push");
        let at = std::time::Instant::now();
        p.key(Key::Enter);
        p.wait_text("run it once in a terminal");
        assert!(at.elapsed() < Duration::from_secs(10), "took {:?}", at.elapsed());
        assert!(
            sc.calls("git-credential-scenario").is_empty(),
            "a credential helper was run: {:?}",
            sc.calls("git-credential-scenario")
        );
    }
}
