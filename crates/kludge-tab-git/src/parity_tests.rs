//! Tab-level tests for the lazygit-parity keys: fixture repos in temp
//! dirs driven through `handle_event` / `poll` like a user would.

use super::*;
use crate::ops::testutil::{commit_line, dir, git, message, repo};
use ratatui::{Terminal, backend::TestBackend};
use review::viewed::mem::MemKv;
use std::path::Path;
use std::sync::OnceLock;

fn rt() -> tokio::runtime::Handle {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Runtime::new().unwrap())
        .handle()
        .clone()
}

fn no_clipboard(_: &str) -> Result<(), String> {
    Ok(())
}

fn tab_on(d: &Path) -> GitTab {
    let mut t = GitTab::new(
        rt(),
        Arc::new(crate::test_config()),
        SessionCtx::new(std::env::temp_dir(), "sh".into()),
        Arc::new(MemKv::default()),
    );
    t.gh_program = "kludge-test-no-such-gh";
    t.clipboard = no_clipboard;
    t.follow_root(d);
    assert!(settle(&mut t, 10), "first refresh");
    t
}

fn wait(t: &mut GitTab, secs: u64, done: impl Fn(&GitTab) -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        t.poll();
        if done(t) {
            return true;
        }
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Poll until nothing is in flight and nothing is queued (the debounced
/// preview load would dispatch a `git diff` a moment later).
///
/// Settle before a key whose git command writes the index (pop, push,
/// stage...): the refresh that follows every write op runs `git status`,
/// which takes `index.lock` opportunistically, and under load the two
/// overlap - "could not write index".
fn settle(t: &mut GitTab, secs: u64) -> bool {
    std::thread::sleep(Duration::from_millis(5));
    wait(t, secs, |t| {
        t.in_flight == 0 && t.pending_auto_diff.is_none() && !t.commits.is_empty()
    })
}

fn key(t: &mut GitTab, code: KeyCode) {
    t.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn press(t: &mut GitTab, c: char) {
    key(t, KeyCode::Char(c));
}

fn typ(t: &mut GitTab, s: &str) {
    for c in s.chars() {
        press(t, c);
    }
}

fn screen(t: &mut GitTab, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| t.render(f, f.area())).unwrap();
    let buf = term.backend().buffer().clone();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                + "\n"
        })
        .collect()
}

fn focus_branch(t: &mut GitTab, name: &str) {
    t.set_focus(Pane::Branches);
    let rows = t.branch_rows();
    let i = rows
        .iter()
        .position(|r| matches!(r, BranchRow::Branch(i) if t.branches[*i].name == name))
        .unwrap_or_else(|| panic!("no branch row {name}: {:?}", t.branches));
    t.branch_cursor = i;
}

fn head(d: &Path) -> String {
    git(d, &["rev-parse", "--abbrev-ref", "HEAD"])
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// A repo with `n` commits through `git fast-import` (fast for big N),
/// checked out on `main`.
fn big_repo(tag: &str, n: usize) -> Option<std::path::PathBuf> {
    let d = dir(tag);
    git(&d, &["init", "-q", "-b", "main"])?;
    let mut stream = String::new();
    for i in 1..=n {
        let msg = format!("commit {i}\n");
        let body = format!("line {i}\n");
        stream.push_str(&format!(
            "commit refs/heads/main\nmark :{i}\ncommitter t <t@example.invalid> {} +0000\ndata {}\n{msg}",
            1_700_000_000 + i,
            msg.len()
        ));
        if i > 1 {
            stream.push_str(&format!("from :{}\n", i - 1));
        }
        stream.push_str(&format!(
            "M 644 inline f.txt\ndata {}\n{body}\n",
            body.len()
        ));
    }
    use std::io::Write;
    let mut child = std::process::Command::new("git")
        .args(["fast-import", "--quiet"])
        .current_dir(&d)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(stream.as_bytes()).ok()?;
    child.wait().ok()?.success().then_some(())?;
    git(&d, &["reset", "-q", "--hard"])?;
    Some(d)
}

// --- 1. commits: amend, reword, planner e / x ---------------------------

#[test]
fn a_amends_with_the_edited_message_and_capital_a_keeps_it() {
    let Some(d) = repo("tab-amend", 2) else {
        return;
    };
    let mut t = tab_on(&d);
    t.set_focus(Pane::Status);
    // `A`: --no-edit, takes the staged file.
    std::fs::write(d.join("new.txt"), "n\n").unwrap();
    git(&d, &["add", "new.txt"]).unwrap();
    press(&mut t, 'A');
    assert!(wait(&mut t, 10, |t| t
        .last_status_msg
        .as_deref()
        .is_some_and(
            |m| m.starts_with("amend:") && !m.contains("checking")
        )));
    assert_eq!(message(&d, "HEAD"), "c2");
    assert!(
        git(&d, &["show", "--stat", "HEAD"])
            .unwrap()
            .contains("new.txt")
    );
    // `a`: the editor opens on HEAD's message; `:wq` amends with it.
    settle(&mut t, 10);
    press(&mut t, 'a');
    assert!(wait(&mut t, 10, |t| t.body_modal.is_some()));
    let path = match &t.body_modal.as_ref().unwrap().kind {
        BodyKind::Amend { msg_path } => msg_path.clone(),
        _ => panic!("not an amend editor"),
    };
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "c2\n");
    std::fs::write(&path, "c2 edited\n# comment\n").unwrap();
    let modal = t.body_modal.take().unwrap();
    t.finalize_body_modal(modal);
    assert!(wait(&mut t, 10, |_| message(&d, "HEAD") == "c2 edited"));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn amending_a_pushed_head_asks_first() {
    let Some(origin) = repo("tab-amend-origin", 1) else {
        return;
    };
    let clone = dir("tab-amend-clone");
    git(&clone, &["clone", "-q", origin.to_str().unwrap(), "."]).unwrap();
    git(&clone, &["config", "user.name", "t"]).unwrap();
    git(&clone, &["config", "user.email", "t@example.invalid"]).unwrap();
    let mut t = tab_on(&clone);
    t.set_focus(Pane::Status);
    press(&mut t, 'A');
    assert!(wait(&mut t, 10, |t| matches!(
        t.pending_confirm,
        Some(PendingConfirm::AmendPushed { edit: false, .. })
    )));
    let before = git(&clone, &["rev-parse", "HEAD"]).unwrap();
    press(&mut t, 'n');
    assert!(t.pending_confirm.is_none());
    assert_eq!(
        git(&clone, &["rev-parse", "HEAD"]).unwrap(),
        before,
        "no amend"
    );
    let _ = std::fs::remove_dir_all(origin);
    let _ = std::fs::remove_dir_all(clone);
}

#[test]
fn r_rewords_an_older_commit_through_the_editor() {
    let Some(d) = repo("tab-reword", 3) else {
        return;
    };
    let mut t = tab_on(&d);
    t.set_focus(Pane::Log);
    t.log_cursor = 1; // c2
    press(&mut t, 'r');
    assert!(wait(&mut t, 10, |t| t.body_modal.is_some()));
    let path = match &t.body_modal.as_ref().unwrap().kind {
        BodyKind::Reword { msg_path, .. } => msg_path.clone(),
        _ => panic!("not a reword editor"),
    };
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "c2\n");
    std::fs::write(&path, "second\n").unwrap();
    let modal = t.body_modal.take().unwrap();
    t.finalize_body_modal(modal);
    assert!(wait(&mut t, 10, |_| git(&d, &["log", "--format=%s"])
        .unwrap_or_default()
        == "c3\nsecond\nc1\n"));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn planner_edit_and_exec_lines() {
    let Some(d) = repo("tab-planner", 4) else {
        return;
    };
    let mut t = tab_on(&d);
    t.set_focus(Pane::Log);
    t.log_cursor = 3; // c1: the planner covers c2..c4
    press(&mut t, 'I');
    assert!(wait(&mut t, 10, |t| t
        .rebase
        .as_ref()
        .is_some_and(|r| !r.loading)));
    assert_eq!(t.rebase.as_ref().unwrap().rows.len(), 3);
    // `e` on c2 (stop to amend), `x` after it runs a command.
    press(&mut t, 'e');
    press(&mut t, 'k');
    press(&mut t, 'x');
    assert!(t.form.is_some());
    typ(&mut t, "touch exec-ran");
    key(&mut t, KeyCode::Enter);
    let rows = &t.rebase.as_ref().unwrap().rows;
    let actions: Vec<RebaseAction> = rows.iter().map(|r| r.action).collect();
    assert_eq!(
        actions,
        [
            RebaseAction::Edit,
            RebaseAction::Exec,
            RebaseAction::Pick,
            RebaseAction::Pick
        ]
    );
    let todo = rebase_todo(rows);
    assert!(todo.starts_with("edit "), "{todo}");
    assert!(todo.contains("\nexec touch exec-ran\n"), "{todo}");
    // `d` on the exec row removes it; put it back for the run.
    t.rebase.as_mut().unwrap().cursor = 1;
    press(&mut t, 'd');
    assert_eq!(t.rebase.as_ref().unwrap().rows.len(), 3);
    press(&mut t, 'k');
    press(&mut t, 'x');
    typ(&mut t, "touch exec-ran");
    key(&mut t, KeyCode::Enter);
    // Execute: the rebase stops at the edit (in progress), before exec.
    key(&mut t, KeyCode::Enter);
    assert!(t.rebase.is_none());
    assert!(wait(&mut t, 10, |t| t.in_progress == Some("rebase")));
    settle(&mut t, 10);
    assert!(!d.join("exec-ran").exists());
    // Amend the stopped commit's message, then continue: exec runs.
    git(&d, &["commit", "-q", "--amend", "-m", "c2 edited"]).unwrap();
    press(&mut t, 'S');
    press(&mut t, 'Y');
    assert!(wait(&mut t, 10, |t| t.in_progress.is_none() && t.in_flight == 0));
    assert!(d.join("exec-ran").exists());
    assert_eq!(
        git(&d, &["log", "--format=%s"]).unwrap(),
        "c4\nc3\nc2 edited\nc1\n"
    );
    let _ = std::fs::remove_dir_all(d);
}

// --- 2. branches ---------------------------------------------------------

#[test]
fn branch_keys_new_rename_delete_merge() {
    let Some(d) = repo("tab-branches", 2) else {
        return;
    };
    let mut t = tab_on(&d);
    // n: new branch from the cursor (main), checked out.
    focus_branch(&mut t, "main");
    press(&mut t, 'n');
    typ(&mut t, "feat");
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |_| head(&d) == "feat"));
    settle(&mut t, 10);
    // D on the checked-out branch is refused.
    focus_branch(&mut t, "feat");
    press(&mut t, 'D');
    assert!(t.form.is_none());
    assert!(
        t.last_status_msg
            .as_deref()
            .unwrap()
            .contains("checked out")
    );
    // R renames.
    press(&mut t, 'R');
    let f = &mut t.form.as_mut().unwrap().0;
    f.set_value(0, "feature");
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |_| head(&d) == "feature"));
    settle(&mut t, 10);
    commit_line(&d, "g.txt", "g", "g1").unwrap();
    git(&d, &["checkout", "-q", "main"]).unwrap();
    t.refresh_all();
    settle(&mut t, 10);
    // m: merge feature into main with --no-ff.
    focus_branch(&mut t, "feature");
    press(&mut t, 'm');
    key(&mut t, KeyCode::Char('t')); // the --no-ff toggle
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |_| git(
        &d,
        &["rev-list", "--parents", "-n1", "HEAD"]
    )
    .unwrap_or_default()
    .split_whitespace()
    .count()
        == 3));
    settle(&mut t, 10);
    // d: -d after y/N; D: -D after the name is typed.
    git(&d, &["branch", "doomed"]).unwrap();
    git(&d, &["branch", "unmerged", "HEAD~1"]).unwrap();
    git(&d, &["checkout", "-q", "unmerged"]).unwrap();
    commit_line(&d, "u.txt", "u", "u1").unwrap();
    git(&d, &["checkout", "-q", "main"]).unwrap();
    t.refresh_all();
    settle(&mut t, 10);
    focus_branch(&mut t, "doomed");
    press(&mut t, 'd');
    assert!(t.pending_confirm.is_some());
    press(&mut t, 'y');
    assert!(wait(&mut t, 10, |_| !crate::ops::testutil::branches(&d)
        .contains(&"doomed".to_string())));
    settle(&mut t, 10);
    focus_branch(&mut t, "unmerged");
    press(&mut t, 'D');
    typ(&mut t, "wrong");
    key(&mut t, KeyCode::Enter);
    assert!(t.last_status_msg.as_deref().unwrap().contains("cancelled"));
    press(&mut t, 'D');
    typ(&mut t, "unmerged");
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |_| !crate::ops::testutil::branches(&d)
        .contains(&"unmerged".to_string())));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn remotes_fold_tracking_checkout_upstream_and_ahead_behind() {
    let Some(origin) = repo("tab-remote-origin", 2) else {
        return;
    };
    git(&origin, &["branch", "topic"]).unwrap();
    let clone = dir("tab-remote-clone");
    git(&clone, &["clone", "-q", origin.to_str().unwrap(), "."]).unwrap();
    git(&clone, &["config", "user.name", "t"]).unwrap();
    git(&clone, &["config", "user.email", "t@example.invalid"]).unwrap();
    let mut t = tab_on(&clone);
    // The remotes are under a closed fold.
    assert!(
        t.branches
            .iter()
            .any(|b| b.remote && b.name == "origin/topic")
    );
    let rows = t.branch_rows();
    assert_eq!(rows.last(), Some(&BranchRow::Remotes));
    t.set_focus(Pane::Branches);
    t.branch_cursor = rows.len() - 1;
    key(&mut t, KeyCode::Enter);
    assert!(t.remotes_open);
    // Enter on origin/topic: a tracking branch.
    focus_branch(&mut t, "origin/topic");
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |_| head(&clone) == "topic"));
    settle(&mut t, 10);
    assert_eq!(
        git(&clone, &["rev-parse", "--abbrev-ref", "topic@{upstream}"])
            .unwrap()
            .trim(),
        "origin/topic"
    );
    // u: a new branch tracks origin/main.
    git(&clone, &["checkout", "-q", "-b", "mine", "HEAD~1"]).unwrap();
    t.refresh_all();
    settle(&mut t, 10);
    focus_branch(&mut t, "origin/main");
    press(&mut t, 'u');
    assert!(wait(&mut t, 10, |t| t.branches.iter().any(|b| b.name
        == "mine"
        && b.upstream.as_deref() == Some("origin/main"))));
    settle(&mut t, 10);
    // ahead 1, behind 1 renders on the row.
    commit_line(&clone, "m.txt", "m", "m1").unwrap();
    t.refresh_all();
    assert!(wait(&mut t, 10, |t| t
        .branches
        .iter()
        .any(|b| b.name == "mine" && (b.ahead, b.behind) == (1, 1))));
    let s = screen(&mut t, 120, 40);
    settle(&mut t, 10);
    assert!(s.contains("mine ^1 v1 -> origin/main"), "{s}");
    // The push popup preselects `-u` only without an upstream.
    press(&mut t, 'P');
    assert_eq!(t.form.as_ref().unwrap().0.value(0), "push");
    key(&mut t, KeyCode::Esc);
    git(&clone, &["checkout", "-q", "-b", "fresh"]).unwrap();
    t.refresh_all();
    settle(&mut t, 10);
    press(&mut t, 'P');
    assert_eq!(t.form.as_ref().unwrap().0.value(0), "-u origin fresh");
    key(&mut t, KeyCode::Esc);
    let _ = std::fs::remove_dir_all(origin);
    let _ = std::fs::remove_dir_all(clone);
}

#[test]
fn force_push_needs_the_branch_name_typed() {
    let Some(d) = repo("tab-force", 1) else {
        return;
    };
    let mut t = tab_on(&d);
    press(&mut t, 'P');
    // Cycle the choice to --force-with-lease.
    key(&mut t, KeyCode::Left);
    assert_eq!(t.form.as_ref().unwrap().0.value(0), "--force-with-lease");
    key(&mut t, KeyCode::Enter);
    assert!(matches!(
        t.form.as_ref().map(|f| &f.1),
        Some(FormPurpose::ForcePush { branch }) if branch == "main"
    ));
    typ(&mut t, "nope");
    key(&mut t, KeyCode::Enter);
    assert!(t.form.is_none());
    assert!(t.last_status_msg.as_deref().unwrap().contains("cancelled"));
    let _ = std::fs::remove_dir_all(d);
}

// --- 4. log ----------------------------------------------------------------

#[test]
fn log_pages_by_200_and_y_copies_the_sha() {
    let Some(d) = big_repo("tab-log-pages", 450) else {
        return;
    };
    let mut t = tab_on(&d);
    assert_eq!(ops::log::commit_count(&t.commits), 200);
    assert!(t.log_more);
    t.set_focus(Pane::Log);
    press(&mut t, 'G');
    assert!(wait(&mut t, 10, |t| ops::log::commit_count(&t.commits) == 400));
    press(&mut t, 'G');
    assert!(wait(&mut t, 10, |t| ops::log::commit_count(&t.commits) == 450));
    assert!(!t.log_more, "the last page");
    // y / Y copy the short / full SHA of the cursor commit.
    t.log_cursor = 0;
    press(&mut t, 'y');
    let short = git(&d, &["rev-parse", "--short", "HEAD"]).unwrap();
    assert_eq!(t.last_copied.as_deref(), Some(short.trim()));
    assert!(
        t.last_status_msg
            .as_deref()
            .unwrap()
            .starts_with("copied SHA")
    );
    press(&mut t, 'Y');
    let full = git(&d, &["rev-parse", "HEAD"]).unwrap();
    assert_eq!(t.last_copied.as_deref(), Some(full.trim()));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn log_search_path_filter_and_merges_toggle() {
    let Some(d) = repo("tab-log-search", 2) else {
        return;
    };
    git(&d, &["checkout", "-q", "-b", "side"]).unwrap();
    commit_line(&d, "s.txt", "s", "side: needle").unwrap();
    git(&d, &["checkout", "-q", "main"]).unwrap();
    commit_line(&d, "f.txt", "m", "main work").unwrap();
    git(&d, &["merge", "-q", "--no-ff", "--no-edit", "side"]).unwrap();
    let mut t = tab_on(&d);
    let subjects = |t: &GitTab| -> Vec<String> {
        t.commits
            .iter()
            .filter(|c| !c.is_connector())
            .map(|c| c.subject.clone())
            .collect()
    };
    assert!(
        t.commits.iter().any(|c| c.is_connector()),
        "graph connectors"
    );
    assert!(t.commits.iter().all(|c| c.graph.is_ascii()));
    t.set_focus(Pane::Log);
    // Connector rows are skipped by the cursor.
    for _ in 0..t.commits.len() {
        press(&mut t, 'j');
        assert!(t.log_commit().is_some() || t.focus != Pane::Log);
        if t.focus != Pane::Log {
            break;
        }
    }
    t.set_focus(Pane::Log);
    press(&mut t, 'M');
    assert!(wait(&mut t, 10, |t| !subjects(t)
        .iter()
        .any(|s| s.starts_with("Merge"))
        && !t.commits.is_empty()));
    press(&mut t, 'M');
    assert!(wait(&mut t, 10, |t| subjects(t)
        .iter()
        .any(|s| s.starts_with("Merge"))));
    press(&mut t, '/');
    typ(&mut t, "needle");
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |t| subjects(t) == ["side: needle"]));
    let s = screen(&mut t, 120, 40);
    assert!(s.contains(" Log 1 /needle "), "{s}");
    settle(&mut t, 10);
    // Empty search clears; a path filter follows renames.
    press(&mut t, '/');
    t.form.as_mut().unwrap().0.set_value(0, "");
    key(&mut t, KeyCode::Enter);
    git(&d, &["mv", "s.txt", "t.txt"]).unwrap();
    git(&d, &["commit", "-q", "-m", "rename s"]).unwrap();
    press(&mut t, 'f');
    t.form.as_mut().unwrap().0.set_value(0, "t.txt");
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |t| subjects(t) == ["rename s", "side: needle"]));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn c_checks_out_a_commit_detached_after_confirm() {
    let Some(d) = repo("tab-detach", 2) else {
        return;
    };
    let mut t = tab_on(&d);
    t.set_focus(Pane::Log);
    t.log_cursor = 1;
    press(&mut t, 'c');
    assert!(t.pending_confirm.is_some());
    press(&mut t, 'y');
    assert!(wait(&mut t, 10, |_| head(&d) == "HEAD"));
    assert_eq!(message(&d, "HEAD"), "c1");
    let _ = std::fs::remove_dir_all(d);
}

// --- 5. stash --------------------------------------------------------------

/// Every step waits for the tab to go idle (`settle`) before the next key:
/// a write op's follow-up refresh runs `git status`, which holds
/// `index.lock` for a moment, so a pop / push sent while it runs fails
/// with "could not write index" - only under load, where the two overlap.
/// The waits are hang-catchers (60 s), never the thing under test.
#[test]
fn stash_pane_keys_act_on_the_cursor_entry() {
    let Some(d) = repo("tab-stash", 1) else {
        return;
    };
    std::fs::write(d.join("f.txt"), "first\n").unwrap();
    git(&d, &["stash", "push", "-q", "-m", "one"]).unwrap();
    std::fs::write(d.join("f.txt"), "second\n").unwrap();
    git(&d, &["stash", "push", "-q", "-m", "two"]).unwrap();
    let mut t = tab_on(&d);
    assert!(wait(&mut t, 60, |t| t.stash_pane.len() == 2));
    t.set_focus(Pane::Stashes);
    t.stash_cursor = 1;
    // r: rename the second, content kept.
    let before = git(&d, &["stash", "show", "-p", "stash@{1}"]).unwrap();
    press(&mut t, 'r');
    t.form.as_mut().unwrap().0.set_value(0, "renamed");
    key(&mut t, KeyCode::Enter);
    assert!(
        wait(&mut t, 60, |t| t
            .stash_pane
            .first()
            .is_some_and(|s| s.message == "renamed")),
        "{:?}",
        t.last_status_msg
    );
    assert_eq!(
        git(&d, &["stash", "show", "-p", "stash@{0}"]).unwrap(),
        before
    );
    assert!(settle(&mut t, 60), "idle after the rename");
    // p on the second entry ("two" is now stash@{1}) pops it.
    t.stash_cursor = 1;
    press(&mut t, 'p');
    assert!(
        wait(&mut t, 60, |t| t.stash_pane.len() == 1),
        "{:?}",
        t.last_status_msg
    );
    assert_eq!(
        std::fs::read_to_string(d.join("f.txt")).unwrap(),
        "second\n"
    );
    assert!(settle(&mut t, 60), "idle after the pop");
    // d asks first.
    t.stash_cursor = 0;
    press(&mut t, 'd');
    assert!(t.pending_confirm.is_some());
    press(&mut t, 'y');
    assert!(
        wait(&mut t, 60, |t| t.stash_pane.is_empty()),
        "{:?}",
        t.last_status_msg
    );
    assert!(settle(&mut t, 60), "idle after the drop");
    // n: push with --include-untracked from the form.
    std::fs::write(d.join("u.txt"), "u\n").unwrap();
    press(&mut t, 'n');
    typ(&mut t, "wip");
    key(&mut t, KeyCode::Down);
    key(&mut t, KeyCode::Down);
    key(&mut t, KeyCode::Char('t'));
    key(&mut t, KeyCode::Enter);
    assert!(
        wait(&mut t, 60, |t| t.stash_pane.len() == 1),
        "{:?}",
        t.last_status_msg
    );
    assert!(!d.join("u.txt").exists());
    let _ = std::fs::remove_dir_all(d);
}

// --- 6. discard ------------------------------------------------------------

fn forty(c: &str) -> Vec<String> {
    (1..=40).map(|i| format!("{c} {i}\n")).collect()
}

fn index_blob(d: &Path, path: &str) -> String {
    git(d, &["rev-parse", &format!(":{path}")]).unwrap()
}

#[test]
fn preview_discards_a_hunk_and_lines_index_untouched() {
    let Some(d) = repo("tab-discard", 0) else {
        return;
    };
    std::fs::write(d.join("a.txt"), forty("l").concat()).unwrap();
    git(&d, &["add", "a.txt"]).unwrap();
    git(&d, &["commit", "-q", "-m", "a"]).unwrap();
    let mut body = forty("l");
    body[2] = "CHANGED 3\n".into();
    body[3] = "CHANGED 4\n".into();
    body[30] = "CHANGED 31\n".into();
    std::fs::write(d.join("a.txt"), body.concat()).unwrap();
    let blob = index_blob(&d, "a.txt");
    let mut t = tab_on(&d);
    t.set_focus(Pane::Status);
    assert!(wait(&mut t, 10, |t| t.diff.label() == "diff: a.txt"
        && t.diff.hunks.len() == 2));
    press(&mut t, 'D');
    // The second hunk, discarded whole.
    press(&mut t, ']');
    press(&mut t, ']');
    press(&mut t, 'd');
    assert!(t.pending_confirm.is_some(), "{:?}", t.last_status_msg);
    press(&mut t, 'y');
    assert!(wait(&mut t, 10, |_| std::fs::read_to_string(
        d.join("a.txt")
    )
    .is_ok_and(|s| !s.contains("CHANGED 31"))));
    settle(&mut t, 10);
    assert_eq!(index_blob(&d, "a.txt"), blob, "index untouched");
    // Lines: select only `+CHANGED 3` / `-l 3` of the first hunk.
    assert!(wait(&mut t, 10, |t| t.diff.hunks.len() == 1));
    press(&mut t, ']');
    let find = |t: &GitTab, s: &str| t.diff.lines.iter().position(|l| l.text == s).unwrap();
    t.diff.cursor = find(&t, "-l 3");
    press(&mut t, 'V');
    t.diff.cursor = find(&t, "+CHANGED 3");
    press(&mut t, 'd');
    press(&mut t, 'y');
    assert!(wait(&mut t, 10, |_| std::fs::read_to_string(
        d.join("a.txt")
    )
    .is_ok_and(|s| !s.contains("CHANGED 3\n"))));
    settle(&mut t, 10);
    let text = std::fs::read_to_string(d.join("a.txt")).unwrap();
    assert!(text.contains("l 2\nl 3\nl 4\nCHANGED 4\n"), "{text}");
    assert_eq!(index_blob(&d, "a.txt"), blob, "index untouched");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn review_discards_a_hunk_index_untouched() {
    let Some(d) = repo("tab-review-discard", 0) else {
        return;
    };
    std::fs::write(d.join("a.txt"), forty("l").concat()).unwrap();
    git(&d, &["add", "a.txt"]).unwrap();
    git(&d, &["commit", "-q", "-m", "a"]).unwrap();
    let mut body = forty("l");
    body[4] = "CHANGED 5\n".into();
    body[34] = "CHANGED 35\n".into();
    std::fs::write(d.join("a.txt"), body.concat()).unwrap();
    let blob = index_blob(&d, "a.txt");
    let mut t = tab_on(&d);
    t.set_focus(Pane::Status);
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |t| t
        .review
        .as_ref()
        .is_some_and(
            |r| r.phase == review::Phase::Ready && r.doc.sections.iter().all(|s| s.diff.is_some())
        )));
    press(&mut t, 'J');
    press(&mut t, 'd');
    assert!(matches!(
        t.pending_confirm,
        Some(PendingConfirm::ReviewDiscard { .. })
    ));
    press(&mut t, 'y');
    assert!(wait(&mut t, 10, |_| std::fs::read_to_string(
        d.join("a.txt")
    )
    .is_ok_and(|s| !s.contains("CHANGED 5"))));
    settle(&mut t, 10);
    assert!(
        std::fs::read_to_string(d.join("a.txt"))
            .unwrap()
            .contains("CHANGED 35")
    );
    assert_eq!(index_blob(&d, "a.txt"), blob, "index untouched");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn untracked_delete_confirms() {
    let Some(d) = repo("tab-untracked", 1) else {
        return;
    };
    std::fs::write(d.join("junk.txt"), "x\n").unwrap();
    let mut t = tab_on(&d);
    assert!(wait(&mut t, 10, |t| t.status.len() == 1));
    t.set_focus(Pane::Status);
    press(&mut t, 'd');
    let prompt = t.pending_confirm.as_ref().unwrap().prompt();
    assert!(prompt.contains("delete untracked `junk.txt`"), "{prompt}");
    press(&mut t, 'n');
    assert!(d.join("junk.txt").exists());
    press(&mut t, 'd');
    press(&mut t, 'y');
    assert!(wait(&mut t, 10, |_| !d.join("junk.txt").exists()));
    let _ = std::fs::remove_dir_all(d);
}

// --- 7. keys: Here tables and the `?` modal ------------------------------

#[test]
fn every_new_key_is_in_here_and_the_help_modal() {
    let Some(d) = repo("tab-keys", 1) else { return };
    let mut t = tab_on(&d);
    let all: Vec<&str> = t
        .help_sections()
        .iter()
        .flat_map(|s| s.bindings.iter().map(|(k, _)| *k))
        .collect();
    let cases: &[(Pane, &[&str])] = &[
        (
            Pane::Status,
            &["a", "A", "+/U", "y", "o", "P/p", "m", "*", "Esc"],
        ),
        (
            Pane::Branches,
            &["n", "d", "D", "R", "m", "b", "f", "u", "y", "Enter"],
        ),
        (
            Pane::Log,
            &["r", "/", "f", "M", "Home/G", "y", "Y", "c", "I"],
        ),
        (Pane::Stashes, &["a", "p", "d", "n", "r"]),
        (Pane::Diff, &["d", "V then d", "o"]),
    ];
    for (pane, keys) in cases {
        t.set_focus(*pane);
        let here = t.help_here();
        for k in *keys {
            assert!(
                here.bindings.iter().any(|(hk, _)| hk == k),
                "{k} missing from {}",
                here.title
            );
            assert!(all.contains(k), "{k} ({pane:?}) missing from the ? modal");
        }
    }
    // The planner's e / x and the prompt keys.
    for k in ["e", "x", "Enter"] {
        assert!(REBASE_KEYS.iter().any(|(rk, _)| *rk == k));
    }
    assert!(all.contains(&"t / Left / Right"));
    // No Ctrl / Alt anywhere in the new tables.
    for (k, _) in STATUS_KEYS
        .iter()
        .chain(BRANCH_KEYS)
        .chain(LOG_KEYS)
        .chain(STASH_PANE_KEYS)
        .chain(PREVIEW_KEYS)
        .chain(REBASE_KEYS)
        .chain(FORM_KEYS)
    {
        let l = k.to_lowercase();
        assert!(
            !l.contains("ctrl") && !l.contains("alt") && !l.contains("c-"),
            "{k}"
        );
    }
    // A prompt's Here.
    t.set_focus(Pane::Status);
    press(&mut t, 'p');
    assert_eq!(t.help_here().title, "Here: prompt");
    key(&mut t, KeyCode::Esc);
    let _ = std::fs::remove_dir_all(d);
}

/// The new screens draw only ASCII and box drawing: the graph log with
/// a merge, the branches pane with remotes open, and each popup.
#[test]
fn new_screens_draw_ascii_only() {
    let Some(d) = repo("tab-glyphs", 2) else {
        return;
    };
    git(&d, &["checkout", "-q", "-b", "side"]).unwrap();
    commit_line(&d, "s.txt", "s", "side").unwrap();
    git(&d, &["checkout", "-q", "main"]).unwrap();
    commit_line(&d, "f.txt", "m", "main").unwrap();
    git(&d, &["merge", "-q", "--no-ff", "--no-edit", "side"]).unwrap();
    let mut t = tab_on(&d);
    let ok = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii() || ('\u{2500}'..='\u{259f}').contains(&c))
    };
    let mut shots = vec![screen(&mut t, 120, 40)];
    press(&mut t, 'P');
    shots.push(screen(&mut t, 120, 40));
    key(&mut t, KeyCode::Esc);
    t.set_focus(Pane::Stashes);
    press(&mut t, 'n');
    shots.push(screen(&mut t, 120, 40));
    key(&mut t, KeyCode::Esc);
    t.set_focus(Pane::Log);
    press(&mut t, '/');
    shots.push(screen(&mut t, 120, 40));
    key(&mut t, KeyCode::Esc);
    for s in &shots {
        assert!(ok(s), "{s}");
    }
    assert!(
        shots[0].contains("|\\") || shots[0].contains("|/"),
        "{}",
        shots[0]
    );
    let _ = std::fs::remove_dir_all(d);
}

// --- safety: conflicts land in the conflicts review -------------------------

#[test]
fn a_conflicted_merge_opens_the_conflicts_review_and_n_aborts() {
    let Some(d) = repo("tab-conflict", 1) else {
        return;
    };
    git(&d, &["checkout", "-q", "-b", "side"]).unwrap();
    std::fs::write(d.join("f.txt"), "side\n").unwrap();
    git(&d, &["commit", "-q", "-am", "side"]).unwrap();
    git(&d, &["checkout", "-q", "main"]).unwrap();
    std::fs::write(d.join("f.txt"), "main\n").unwrap();
    git(&d, &["commit", "-q", "-am", "main"]).unwrap();
    let mut t = tab_on(&d);
    focus_branch(&mut t, "side");
    press(&mut t, 'm');
    key(&mut t, KeyCode::Enter);
    assert!(
        wait(&mut t, 10, |t| t.review.as_ref().is_some_and(|r| {
            r.target == ReviewTarget::Conflicts && r.phase == review::Phase::Ready
        })),
        "{:?}",
        t.last_status_msg
    );
    let r = t.review.as_ref().unwrap();
    assert_eq!(r.doc.sections[r.list_cursor].entry.path, "f.txt");
    assert!(wait(&mut t, 10, |t| t.in_progress == Some("merge")));
    // Close the review; N aborts the merge.
    press(&mut t, 'q');
    press(&mut t, 'N');
    assert!(wait(&mut t, 10, |t| t.in_progress.is_none()
        && t.status.is_empty()));
    assert_eq!(std::fs::read_to_string(d.join("f.txt")).unwrap(), "main\n");
    let _ = std::fs::remove_dir_all(d);
}

/// Measurement: the first page of `--graph --all` on a 10k-commit repo
/// (git's own time through `ops::log::load`, then the tab's refresh to
/// merged rows and a drawn frame). Median of 7.
#[test]
#[ignore]
fn probe_graph_first_page_10k_commits() {
    let Some(d) = big_repo("probe-10k", 10_000) else {
        return;
    };
    // A side branch merged near the top, so the graph has connectors.
    git(&d, &["checkout", "-q", "-b", "side", "HEAD~50"]).unwrap();
    commit_line(&d, "s.txt", "s", "side").unwrap();
    git(&d, &["checkout", "-q", "main"]).unwrap();
    git(&d, &["merge", "-q", "--no-ff", "--no-edit", "side"]).unwrap();
    let rt = rt();
    let median = |mut v: Vec<f64>| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[v.len() / 2]
    };
    let mut load = Vec::new();
    for _ in 0..7 {
        let t0 = Instant::now();
        let rows = rt
            .block_on(ops::log::load(&d, &LogQuery::default(), ops::log::PAGE))
            .unwrap();
        load.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(ops::log::commit_count(&rows), ops::log::PAGE);
    }
    let mut t = tab_on(&d);
    let mut tab = Vec::new();
    let idx = t.repo_idx.unwrap();
    for _ in 0..7 {
        let t0 = Instant::now();
        t.select_repo(idx);
        while t.commits.is_empty() {
            t.poll();
            std::thread::sleep(Duration::from_micros(200));
        }
        let _ = screen(&mut t, 120, 40);
        tab.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    eprintln!(
        "PROBE graph 10k: git log --graph --all -n200 median {:.1} ms; tab refresh to first frame median {:.1} ms",
        median(load),
        median(tab)
    );
    let _ = std::fs::remove_dir_all(d);
}

/// Plan test 7: the Preview is a read-only vim viewer - `V j y` copies
/// two diff lines, `i` does nothing, `/` and `?` search the diff, motions
/// move a column cursor, digits are counts; `h` at column 0 leaves.
#[test]
fn the_preview_is_a_vim_viewer() {
    let Some(d) = repo("tab-preview-viewer", 0) else {
        return;
    };
    std::fs::write(d.join("a.txt"), forty("l").concat()).unwrap();
    git(&d, &["add", "a.txt"]).unwrap();
    git(&d, &["commit", "-q", "-m", "a"]).unwrap();
    let mut body = forty("l");
    body[2] = "CHANGED 3\n".into();
    std::fs::write(d.join("a.txt"), body.concat()).unwrap();
    let mut t = tab_on(&d);
    t.set_focus(Pane::Status);
    assert!(wait(&mut t, 10, |t| t.diff.label() == "diff: a.txt"
        && t.diff.hunks.len() == 1));
    press(&mut t, 'D');
    assert!(t.claims_digit_key('3') && t.claims_help_key());
    let lines: Vec<String> = t.diff.lines.iter().map(|l| l.text.clone()).collect();
    typ(&mut t, "ggVjy");
    assert_eq!(
        t.last_copied.as_deref(),
        Some(format!("{}\n{}", lines[0], lines[1]).as_str())
    );
    assert_eq!(t.last_status_msg.as_deref(), Some("yanked 2 line(s)"));
    typ(&mut t, "i");
    assert!(!t.captures_input() && t.focus == Pane::Diff, "i is inert");
    // `/` finds the change, `v e y` copies a word.
    typ(&mut t, "/");
    assert!(
        t.diff.typing() && t.captures_input(),
        "/ opens the search line"
    );
    typ(&mut t, "CHANGED");
    key(&mut t, KeyCode::Enter);
    assert_eq!(
        t.diff.lines[t.diff.cursor].text, "+CHANGED 3",
        "{:?}",
        t.last_status_msg
    );
    assert_eq!(t.diff.keys.col, 1);
    typ(&mut t, "vey");
    assert_eq!(t.last_copied.as_deref(), Some("CHANGED"));
    typ(&mut t, "gg?index");
    key(&mut t, KeyCode::Enter);
    assert!(t.diff.lines[t.diff.cursor].text.starts_with("index "));
    typ(&mut t, "2j");
    assert!(t.diff.lines[t.diff.cursor].text.starts_with("+++ "));
    let s = screen(&mut t, 160, 30);
    assert!(s.contains("+++ b/a.txt"), "{s}");
    // `h` at column 0 goes back to the left column.
    typ(&mut t, "0h");
    assert_ne!(t.focus, Pane::Diff);
    let _ = std::fs::remove_dir_all(d);
}
