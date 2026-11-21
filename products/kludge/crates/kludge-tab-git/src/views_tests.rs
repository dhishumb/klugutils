//! Tab-level tests for the second lazygit pass (`views.rs`): fixture
//! repos in temp dirs driven through `handle_event` / `poll`, a fake
//! `gh` reached through the session's child env `PATH`. No network.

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

fn tab_with(d: &Path, config: Config, env: Vec<(String, String)>) -> GitTab {
    let ctx = SessionCtx::new(d.to_path_buf(), "sh".into());
    ctx.set_child_env(env);
    let mut t = GitTab::new(rt(), Arc::new(config), ctx, Arc::new(MemKv::default()));
    t.gh_program = "kludge-test-no-such-gh";
    t.clipboard = |_| Ok(());
    t
}

fn tab_on(d: &Path) -> GitTab {
    let mut t = tab_with(d, crate::test_config(), Vec::new());
    assert!(settle(&mut t, 60), "first refresh");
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

/// Nothing in flight, nothing queued (see `parity_tests::settle`).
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

/// Focus Log with the cursor on the commit whose subject is `subject`.
fn log_to(t: &mut GitTab, subject: &str) {
    t.set_focus(Pane::Log);
    let i = t
        .commits
        .iter()
        .position(|c| !c.is_connector() && c.subject == subject)
        .unwrap_or_else(|| panic!("no commit {subject}: {:?}", t.commits));
    t.log_cursor = i;
}

fn msg_has(t: &GitTab, s: &str) -> bool {
    t.last_status_msg.as_deref().is_some_and(|m| m.contains(s))
}

fn script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

// --- Log: cherry-pick, revert, reset ------------------------------------

/// `C` picks one commit, `V` + `C` a range oldest first, and a
/// conflicting pick opens the conflicts review (`N` aborts).
#[test]
fn cherry_pick_clean_range_and_conflicting() {
    let Some(d) = repo("v-pick", 1) else { return };
    git(&d, &["checkout", "-q", "-b", "side"]).unwrap();
    commit_line(&d, "s.txt", "s1", "s1").unwrap();
    commit_line(&d, "s.txt", "s2", "s2").unwrap();
    commit_line(&d, "t.txt", "t", "t").unwrap();
    git(&d, &["checkout", "-q", "-b", "clash", "main"]).unwrap();
    std::fs::write(d.join("f.txt"), "clash\n").unwrap();
    git(&d, &["commit", "-q", "-am", "clash"]).unwrap();
    git(&d, &["checkout", "-q", "main"]).unwrap();
    std::fs::write(d.join("f.txt"), "mine\n").unwrap();
    git(&d, &["commit", "-q", "-am", "mine"]).unwrap();
    let mut t = tab_on(&d);
    // One commit.
    log_to(&mut t, "t");
    press(&mut t, 'C');
    assert!(wait(&mut t, 10, |_| message(&d, "HEAD") == "t"));
    assert!(settle(&mut t, 60));
    // A range: s2 (newer, above) .. s1, picked oldest first.
    log_to(&mut t, "s2");
    press(&mut t, 'V');
    assert!(screen(&mut t, 120, 40).contains("V:1 picked"));
    log_to(&mut t, "s1");
    assert_eq!(
        t.picked_commits()
            .iter()
            .map(|c| c.subject.as_str())
            .collect::<Vec<_>>(),
        ["s1", "s2"]
    );
    press(&mut t, 'C');
    assert!(wait(&mut t, 10, |_| git(&d, &["log", "--format=%s", "-3"])
        .unwrap()
        == "s2\ns1\nt\n"));
    assert!(t.log_anchor.is_none(), "C clears the range");
    assert!(settle(&mut t, 60));
    // Conflicting: the conflicts review opens on f.txt.
    log_to(&mut t, "clash");
    press(&mut t, 'C');
    assert!(
        wait(&mut t, 10, |t| t.review.as_ref().is_some_and(|r| {
            r.target == ReviewTarget::Conflicts && r.phase == review::Phase::Ready
        })),
        "{:?}",
        t.last_status_msg
    );
    let r = t.review.as_ref().unwrap();
    assert_eq!(r.doc.sections[r.list_cursor].entry.path, "f.txt");
    assert!(wait(&mut t, 10, |t| t.in_progress == Some("cherry-pick")));
    press(&mut t, 'q');
    press(&mut t, 'N');
    assert!(wait(&mut t, 10, |t| t.in_progress.is_none()
        && t.status.is_empty()));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn v_reverts_after_confirm() {
    let Some(d) = repo("v-revert", 2) else { return };
    let mut t = tab_on(&d);
    log_to(&mut t, "c2");
    press(&mut t, 'v');
    assert!(matches!(t.pending_confirm, Some(PendingConfirm::Op { .. })));
    press(&mut t, 'n');
    assert_eq!(message(&d, "HEAD"), "c2");
    press(&mut t, 'v');
    press(&mut t, 'y');
    assert!(wait(&mut t, 10, |_| message(&d, "HEAD")
        .starts_with("Revert \"c2\"")));
    assert_eq!(
        std::fs::read_to_string(d.join("f.txt")).unwrap(),
        "line 1\n"
    );
    let _ = std::fs::remove_dir_all(d);
}

/// `g`: soft at once; hard only with `hard` typed.
#[test]
fn g_resets_soft_and_hard_typed() {
    let Some(d) = repo("v-reset", 3) else { return };
    let mut t = tab_on(&d);
    log_to(&mut t, "c2");
    press(&mut t, 'g');
    assert!(matches!(
        t.form.as_ref().map(|f| &f.1),
        Some(FormPurpose::Reset { .. })
    ));
    key(&mut t, KeyCode::Left); // mixed -> soft
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |_| message(&d, "HEAD") == "c2"));
    assert!(
        git(&d, &["status", "--porcelain"])
            .unwrap()
            .contains("M  f.txt")
    );
    assert!(settle(&mut t, 60));
    // Hard: a wrong word cancels, `hard` resets.
    log_to(&mut t, "c1");
    press(&mut t, 'g');
    key(&mut t, KeyCode::Right); // mixed -> hard
    key(&mut t, KeyCode::Enter);
    assert!(matches!(
        t.form.as_ref().map(|f| &f.1),
        Some(FormPurpose::ResetHard { .. })
    ));
    typ(&mut t, "yes");
    key(&mut t, KeyCode::Enter);
    assert!(msg_has(&t, "reset --hard cancelled"));
    assert_eq!(message(&d, "HEAD"), "c2");
    press(&mut t, 'g');
    key(&mut t, KeyCode::Right);
    key(&mut t, KeyCode::Enter);
    typ(&mut t, "hard");
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |_| message(&d, "HEAD") == "c1"));
    assert_eq!(git(&d, &["status", "--porcelain"]).unwrap(), "");
    let _ = std::fs::remove_dir_all(d);
}

// --- tags ---------------------------------------------------------------

/// `t` creates (annotated with a message), `T` lists, `p` pushes to a
/// local origin, `d` deletes after `y`.
#[test]
fn tags_create_list_push_delete() {
    let Some(origin) = repo("v-tags-origin", 1) else {
        return;
    };
    let clone = dir("v-tags-clone");
    git(&clone, &["clone", "-q", origin.to_str().unwrap(), "."]).unwrap();
    git(&clone, &["config", "user.name", "t"]).unwrap();
    git(&clone, &["config", "user.email", "t@example.invalid"]).unwrap();
    commit_line(&clone, "f.txt", "two", "c2").unwrap();
    let mut t = tab_on(&clone);
    log_to(&mut t, "c2");
    press(&mut t, 't');
    typ(&mut t, "v1");
    key(&mut t, KeyCode::Tab);
    typ(&mut t, "first release");
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |t| msg_has(t, "annotated tag v1")));
    assert!(settle(&mut t, 60));
    press(&mut t, 'T');
    assert!(wait(&mut t, 10, |t| matches!(
        t.list_popup.as_ref().and_then(|l| l.data.as_ref()),
        Some(views::ListData::Tags(v)) if v.len() == 1
    )));
    let s = screen(&mut t, 120, 40);
    assert!(s.contains("v1") && s.contains("annotated"), "{s}");
    press(&mut t, 'p');
    assert!(wait(&mut t, 10, |_| git(&origin, &["tag", "--list"])
        .unwrap()
        .contains("v1")));
    assert!(settle(&mut t, 60));
    press(&mut t, 'd');
    press(&mut t, 'y');
    assert!(wait(&mut t, 10, |t| matches!(
        t.list_popup.as_ref().and_then(|l| l.data.as_ref()),
        Some(views::ListData::Tags(v)) if v.is_empty()
    )));
    assert_eq!(git(&clone, &["tag", "--list"]).unwrap(), "");
    press(&mut t, 'q');
    assert!(t.list_popup.is_none());
    let _ = std::fs::remove_dir_all(origin);
    let _ = std::fs::remove_dir_all(clone);
}

// --- the reflog ---------------------------------------------------------

/// `Z` lists the reflog in the Log pane's place; `g` on an older entry
/// resets to it (the undo) and the reflog reloads; `Esc` goes back.
#[test]
fn reflog_lists_and_resets_from_it() {
    let Some(d) = repo("v-reflog", 3) else { return };
    let mut t = tab_on(&d);
    t.set_focus(Pane::Log);
    press(&mut t, 'Z');
    assert!(wait(&mut t, 10, |t| t
        .reflog
        .as_ref()
        .is_some_and(|r| !r.loading && r.rows.len() >= 3)));
    assert_eq!(t.reflog.as_ref().unwrap().rows[0].subject, "c3");
    let s = screen(&mut t, 120, 40);
    assert!(s.contains("Reflog") && s.contains("HEAD@{0}"), "{s}");
    assert_eq!(t.help_here().title, "Here: reflog");
    press(&mut t, 'j');
    press(&mut t, 'g');
    key(&mut t, KeyCode::Enter); // mixed
    assert!(wait(&mut t, 10, |_| message(&d, "HEAD") == "c2"));
    assert!(wait(&mut t, 10, |t| t.reflog.as_ref().is_some_and(|r| r
        .rows
        .first()
        .is_some_and(|e| e.action == "reset"))));
    key(&mut t, KeyCode::Esc);
    assert!(t.reflog.is_none());
    let _ = std::fs::remove_dir_all(d);
}

/// Measurement: a 10k-entry reflog draws only its window; the frame
/// time is printed (the plan's bound is 1 ms; the assertion is on the
/// rows built, not the clock).
#[test]
fn a_10k_reflog_renders_windowed() {
    let Some(d) = repo("v-reflog-10k", 1) else {
        return;
    };
    let mut t = tab_on(&d);
    t.set_focus(Pane::Log);
    let rows: Vec<ops::reflog::Entry> = (0..10_000)
        .map(|i| ops::reflog::Entry {
            selector: format!("HEAD@{{{i}}}"),
            sha_short: format!("{i:07x}"),
            sha: format!("{i:040x}"),
            action: "commit".into(),
            subject: format!("subject {i}"),
        })
        .collect();
    t.reflog = Some(views::ReflogView {
        rows,
        cursor: 0,
        top: std::cell::Cell::new(0),
        loading: false,
        error: None,
        built: std::cell::Cell::new(0),
    });
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
    let mut times = Vec::new();
    for i in 0..50 {
        if i == 25 {
            key(&mut t, KeyCode::End);
        }
        let t0 = Instant::now();
        term.draw(|f| t.render(f, f.area())).unwrap();
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
        let r = t.reflog.as_ref().unwrap();
        assert!(
            r.built.get() > 0 && r.built.get() <= 40,
            "{}",
            r.built.get()
        );
    }
    let r = t.reflog.as_ref().unwrap();
    assert_eq!(r.cursor, 9_999);
    assert!(r.top.get() > 9_900, "the window followed the cursor");
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    eprintln!(
        "PROBE reflog 10k: whole-tab frame median {:.3} ms (min {:.3}, max {:.3})",
        times[times.len() / 2],
        times[0],
        times[times.len() - 1]
    );
    let _ = std::fs::remove_dir_all(d);
}

/// Measurement probe: the reflog pane alone (60x38, its share at
/// 160x40) over 10k entries, cursor at the top and at the end. Median
/// of 200 frames each. `--ignored --nocapture`.
#[test]
#[ignore]
fn probe_reflog_10k_pane_frame() {
    let Some(d) = repo("v-reflog-probe", 1) else {
        return;
    };
    let mut t = tab_on(&d);
    t.set_focus(Pane::Log);
    t.reflog = Some(views::ReflogView {
        rows: (0..10_000)
            .map(|i| ops::reflog::Entry {
                selector: format!("HEAD@{{{i}}}"),
                sha_short: format!("{i:07x}"),
                sha: format!("{i:040x}"),
                action: "checkout".into(),
                subject: format!("moving from branch-{i} to branch-{}", i + 1),
            })
            .collect(),
        cursor: 0,
        top: std::cell::Cell::new(0),
        loading: false,
        error: None,
        built: std::cell::Cell::new(0),
    });
    let area = Rect::new(0, 0, 60, 38);
    let mut term = Terminal::new(TestBackend::new(60, 38)).unwrap();
    let mut run = |t: &mut GitTab| {
        let mut v = Vec::new();
        for _ in 0..200 {
            let t0 = Instant::now();
            term.draw(|f| t.render_reflog(f, area, true)).unwrap();
            v.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        (v[v.len() / 2], v[v.len() - 1])
    };
    // Warm up (CPU clocks, allocator) before measuring anything.
    for _ in 0..3 {
        run(&mut t);
    }
    let (top_med, top_max) = run(&mut t);
    t.reflog.as_mut().unwrap().cursor = 9_999;
    let (end_med, end_max) = run(&mut t);
    let built = t.reflog.as_ref().unwrap().built.get();
    // The same pane over the last 36 entries (the same text as at the
    // end): what 10k costs on top of a screenful.
    t.reflog.as_mut().unwrap().rows.drain(..9_964);
    t.reflog.as_mut().unwrap().cursor = 35;
    t.reflog.as_mut().unwrap().top.set(0);
    let (small_med, _) = run(&mut t);
    // And the terminal's own cost for a frame with nothing drawn.
    let mut empty = Vec::new();
    for _ in 0..200 {
        let t0 = Instant::now();
        term.draw(|_| {}).unwrap();
        empty.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    empty.sort_by(|a, b| a.partial_cmp(b).unwrap());
    eprintln!(
        "PROBE reflog 10k pane: median {top_med:.3} ms (max {top_max:.3}) at the top, {end_med:.3} ms (max {end_max:.3}) at the end; rows built {built}; 36 entries {small_med:.3} ms; an empty frame {:.3} ms",
        empty[empty.len() / 2]
    );
    let _ = std::fs::remove_dir_all(d);
}

// --- worktrees and submodules -------------------------------------------

/// `w` lists, `a` adds (a new branch, the default path), `Enter`
/// switches the tab's repo to it, `d` removes after `y`.
#[test]
fn worktree_add_switch_remove() {
    let Some(d) = repo("v-wt", 1) else { return };
    let mut t = tab_on(&d);
    t.set_focus(Pane::Branches);
    press(&mut t, 'w');
    assert!(wait(&mut t, 10, |t| matches!(
        t.list_popup.as_ref().and_then(|l| l.data.as_ref()),
        Some(views::ListData::Worktrees(v)) if v.len() == 1
    )));
    press(&mut t, 'a');
    typ(&mut t, "feat");
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |t| matches!(
        t.list_popup.as_ref().and_then(|l| l.data.as_ref()),
        Some(views::ListData::Worktrees(v)) if v.len() == 2
    )));
    let name = t.current_repo().unwrap().name.clone();
    let wt = d.parent().unwrap().join(format!("{name}-feat"));
    assert!(wt.join("f.txt").exists(), "{}", wt.display());
    assert!(settle(&mut t, 60));
    // Enter on it: the tab's repo is the worktree.
    press(&mut t, 'j');
    key(&mut t, KeyCode::Enter);
    assert!(t.list_popup.is_none());
    assert!(git::same_dir(&t.current_repo().unwrap().path, &wt));
    assert!(wait(&mut t, 10, |t| t
        .head_branch()
        .is_some_and(|b| b.name == "feat")));
    // Back on the main tree, remove it.
    t.follow_root(&d);
    assert!(settle(&mut t, 60));
    t.set_focus(Pane::Branches);
    press(&mut t, 'w');
    assert!(wait(&mut t, 10, |t| t
        .list_popup
        .as_ref()
        .is_some_and(|l| l.data.is_some())));
    press(&mut t, 'd'); // on the main one: refused
    assert!(msg_has(&t, "can't be removed"));
    press(&mut t, 'j');
    press(&mut t, 'd');
    press(&mut t, 'y');
    assert!(wait(&mut t, 10, |t| matches!(
        t.list_popup.as_ref().and_then(|l| l.data.as_ref()),
        Some(views::ListData::Worktrees(v)) if v.len() == 1
    )));
    assert!(!wt.exists());
    let _ = std::fs::remove_dir_all(d);
}

/// `M` lists a local submodule (not initialized in a clone), `u`
/// updates it, `Enter` opens it as the tab's repo.
#[test]
fn submodule_list_update_open() {
    let Some(sub) = repo("v-sm-sub", 1) else {
        return;
    };
    let Some(sup) = repo("v-sm-super", 1) else {
        return;
    };
    git(
        &sup,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            sub.to_str().unwrap(),
            "lib/sub",
        ],
    )
    .expect("submodule add");
    git(&sup, &["commit", "-q", "-m", "add sub"]).unwrap();
    let clone = dir("v-sm-clone");
    git(&clone, &["clone", "-q", sup.to_str().unwrap(), "."]).unwrap();
    // The file transport for the submodule clone, through the child env.
    let env = vec![
        ("GIT_CONFIG_COUNT".to_string(), "1".to_string()),
        (
            "GIT_CONFIG_KEY_0".to_string(),
            "protocol.file.allow".to_string(),
        ),
        ("GIT_CONFIG_VALUE_0".to_string(), "always".to_string()),
    ];
    let mut t = tab_with(&clone, crate::test_config(), env);
    assert!(settle(&mut t, 60));
    t.set_focus(Pane::Branches);
    press(&mut t, 'M');
    assert!(wait(&mut t, 10, |t| matches!(
        t.list_popup.as_ref().and_then(|l| l.data.as_ref()),
        Some(views::ListData::Submodules(v)) if v.len() == 1 && v[0].state == '-'
    )));
    assert!(screen(&mut t, 120, 40).contains("not initialized"));
    key(&mut t, KeyCode::Enter); // not initialized: refused
    assert!(msg_has(&t, "not initialized"));
    press(&mut t, 'u');
    assert!(
        wait(&mut t, 20, |t| matches!(
            t.list_popup.as_ref().and_then(|l| l.data.as_ref()),
            Some(views::ListData::Submodules(v)) if v.len() == 1 && v[0].state == ' '
        )),
        "{:?}",
        t.last_status_msg
    );
    assert!(clone.join("lib/sub/f.txt").exists());
    assert!(settle(&mut t, 60));
    key(&mut t, KeyCode::Enter);
    assert!(git::same_dir(
        &t.current_repo().unwrap().path,
        &clone.join("lib/sub")
    ));
    for p in [sub, sup, clone] {
        let _ = std::fs::remove_dir_all(p);
    }
}

// --- PRs pane: checkout and merge through a fake gh ---------------------

#[test]
fn pr_checkout_and_merge_argv_through_the_fake_gh() {
    let Some(d) = repo("v-pr", 1) else { return };
    let bin = dir("v-pr-bin");
    let log = bin.join("gh.log");
    script(
        &bin.join("gh"),
        &format!(
            "#!/bin/sh\necho \"$*\" >> {}\n\
             case \"$1 $2\" in\n\
             'pr list') echo '[{{\"number\":7,\"title\":\"t\",\"author\":{{\"login\":\"a\"}},\"statusCheckRollup\":[],\"headRefName\":\"feat\",\"baseRefName\":\"main\",\"headRefOid\":\"h\"}}]';;\n\
             *) echo ok;;\n\
             esac\n",
            log.display()
        ),
    );
    let path = std::env::var("PATH").unwrap_or_default();
    let env = vec![("PATH".to_string(), format!("{}:{path}", bin.display()))];
    let mut t = tab_with(&d, crate::test_config(), env);
    // The first `gh pr list` (from `new`) lands before the forced one.
    assert!(wait(&mut t, 10, |t| !t.pr_pane.fetching));
    t.gh_program = "gh";
    t.refresh_all();
    assert!(wait(&mut t, 10, |t| t.pr_pane.list.len() == 1));
    assert!(settle(&mut t, 60));
    let calls = || -> Vec<String> {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.starts_with("pr list"))
            .map(str::to_string)
            .collect()
    };
    t.set_focus(Pane::Prs);
    press(&mut t, 'c');
    assert!(wait(&mut t, 10, |t| msg_has(t, "checked out PR #7")));
    assert_eq!(calls(), ["pr checkout 7"]);
    assert!(settle(&mut t, 60));
    // m: squash, then the number typed (a wrong one cancels).
    press(&mut t, 'm');
    key(&mut t, KeyCode::Right);
    key(&mut t, KeyCode::Enter);
    typ(&mut t, "8");
    key(&mut t, KeyCode::Enter);
    assert!(msg_has(&t, "merge cancelled"));
    press(&mut t, 'm');
    key(&mut t, KeyCode::Right);
    key(&mut t, KeyCode::Enter);
    typ(&mut t, "7");
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |t| msg_has(t, "merged PR #7 (--squash)")));
    assert_eq!(calls(), ["pr checkout 7", "pr merge 7 --squash"]);
    let _ = std::fs::remove_dir_all(d);
    let _ = std::fs::remove_dir_all(bin);
}

// --- bisect -------------------------------------------------------------

/// `B` starts (cursor commit bad, the good one prompted), the title says
/// `bisect: testing <sha> (N steps left)`, `b` / `g` / `s` step, `R`
/// resets.
#[test]
fn bisect_start_good_bad_skip_reset() {
    let Some(d) = repo("v-bisect", 8) else { return };
    let mut t = tab_on(&d);
    log_to(&mut t, "c8");
    press(&mut t, 'B');
    typ(&mut t, "HEAD~7");
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |t| t
        .bisect
        .as_ref()
        .is_some_and(|b| b.steps.is_some())));
    assert!(settle(&mut t, 60));
    let st = t.bisect.clone().unwrap();
    let header = format!(
        "bisect: testing {} ({} step",
        st.testing.as_deref().unwrap(),
        st.steps.unwrap()
    );
    let s = screen(&mut t, 160, 40);
    assert!(s.contains(&header), "{header}\n{s}");
    // The cursor followed the commit under test.
    let tested = st.testing.clone().unwrap();
    assert!(
        t.log_commit()
            .is_some_and(|c| c.sha_short.starts_with(&tested) || tested.starts_with(&c.sha_short))
    );
    assert_eq!(t.help_here().title, "Here: Log pane (bisecting)");
    // One step: wait until the report moved the state.
    let step = |t: &mut GitTab, verb: char| {
        let before = t.bisect.clone();
        t.set_focus(Pane::Log);
        press(t, verb);
        assert!(
            wait(t, 10, |t| t.bisect != before && t.in_flight == 0),
            "{verb}: {:?}",
            t.last_status_msg
        );
        assert!(settle(t, 10));
    };
    // `s` tests another commit.
    step(&mut t, 's');
    let after_skip = t.bisect.clone().unwrap();
    assert_ne!(after_skip.testing, st.testing);
    // `R` resets.
    t.set_focus(Pane::Log);
    press(&mut t, 'R');
    assert!(wait(&mut t, 10, |t| t.bisect.is_none()
        && msg_has(t, "bisect reset")));
    assert!(!ops::bisect::active(&d));
    assert!(settle(&mut t, 60));
    // Again, now `g` / `b` by the file's content (c5 adds `line 5`)
    // until git names the first bad commit.
    let c5 = git(&d, &["rev-parse", "--short", "main~3"]).unwrap();
    log_to(&mut t, "c8");
    press(&mut t, 'B');
    typ(&mut t, "main~7");
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, 10, |t| t.bisect.is_some()));
    assert!(settle(&mut t, 60));
    let mut pressed = String::new();
    while t.bisect.as_ref().is_some_and(|b| b.first_bad.is_none()) {
        assert!(pressed.len() < 8, "{pressed} {:?}", t.bisect);
        let text = std::fs::read_to_string(d.join("f.txt")).unwrap();
        let verb = if text.contains("line 5") { 'b' } else { 'g' };
        pressed.push(verb);
        step(&mut t, verb);
    }
    assert!(pressed.contains('g') && pressed.contains('b'), "{pressed}");
    let bad = t.bisect.as_ref().unwrap().first_bad.clone().unwrap();
    assert!(c5.trim().starts_with(&bad[..7]), "{bad} vs {c5}");
    assert!(screen(&mut t, 160, 40).contains("is the first bad commit - R resets"));
    t.set_focus(Pane::Log);
    press(&mut t, 'R');
    assert!(wait(&mut t, 10, |t| t.bisect.is_none()
        && msg_has(t, "bisect reset")));
    assert!(settle(&mut t, 60));
    assert!(!screen(&mut t, 160, 40).contains("bisect:"));
    let _ = std::fs::remove_dir_all(d);
}

// --- custom commands ----------------------------------------------------

/// Every placeholder filled from its pane's cursor, the output in the
/// viewer popup, `confirm` asks first, and a collision is reported and
/// skipped.
#[test]
fn custom_commands_placeholders_confirm_and_collisions() {
    let Some(d) = repo("v-custom", 2) else { return };
    std::fs::write(d.join("new.txt"), "n\n").unwrap();
    let mut config = crate::test_config();
    config.git.commands = vec![
        kludge_config::GitCommand {
            key: "x".into(),
            name: "all three".into(),
            command: "echo sha={sha} branch={branch} file={file}".into(),
            confirm: false,
        },
        kludge_config::GitCommand {
            key: "c".into(),
            name: "clash".into(),
            command: "echo {sha}".into(),
            confirm: false,
        },
        kludge_config::GitCommand {
            key: "e".into(),
            name: "careful".into(),
            command: "echo careful".into(),
            confirm: true,
        },
    ];
    let mut t = tab_with(&d, config, Vec::new());
    assert!(
        msg_has(&t, "`c` (clash) collides with a built-in key - skipped"),
        "{:?}",
        t.last_status_msg
    );
    assert!(settle(&mut t, 60));
    assert_eq!(
        t.customs.iter().map(|c| c.key).collect::<Vec<_>>(),
        ['x', 'e']
    );
    // In Log (the command names {sha}): every placeholder filled.
    log_to(&mut t, "c2");
    let sha = t.log_commit().unwrap().sha.clone();
    press(&mut t, 'x');
    assert!(wait(&mut t, 10, |t| t.custom_out.is_some()));
    let text = t.custom_out.as_ref().unwrap().buffer.text();
    assert_eq!(text.trim(), format!("sha={sha} branch=main file=new.txt"));
    assert_eq!(t.help_here().title, "Here: custom command output");
    let s = screen(&mut t, 120, 40);
    assert!(s.contains("all three - ok"), "{s}");
    // The viewer: `V y` copies, `i` is inert, `q` closes.
    press(&mut t, 'i');
    assert_eq!(t.custom_out.as_ref().unwrap().buffer.text(), text);
    press(&mut t, 'q');
    assert!(t.custom_out.is_none());
    // Not live in Stashes (no placeholder for it).
    t.set_focus(Pane::Stashes);
    press(&mut t, 'x');
    assert!(t.custom_out.is_none() && t.pending_confirm.is_none());
    // `e` (no placeholders: every list pane) confirms first.
    press(&mut t, 'e');
    assert!(matches!(t.pending_confirm, Some(PendingConfirm::Op { .. })));
    press(&mut t, 'y');
    assert!(wait(&mut t, 10, |t| t.custom_out.is_some()));
    assert_eq!(
        t.custom_out.as_ref().unwrap().buffer.text().trim(),
        "careful"
    );
    key(&mut t, KeyCode::Esc);
    assert!(t.custom_out.is_none());
    // Here and the `?` modal list them.
    t.set_focus(Pane::Log);
    assert!(
        t.help_here()
            .bindings
            .iter()
            .any(|(k, d)| *k == "x" && d.contains("all three"))
    );
    let all: Vec<&str> = t
        .help_sections()
        .iter()
        .flat_map(|s| s.bindings.iter().map(|(k, _)| *k))
        .collect();
    assert!(all.contains(&"x") && all.contains(&"e") && all.contains(&"[git] commands"));
    let _ = std::fs::remove_dir_all(d);
}

// --- help and glyphs ----------------------------------------------------

/// One source: the reference sections are the tables (`help.rs`), every
/// Here is one of them (same keys, same words), and the "most used"
/// list is the Status table's head - nothing written twice.
#[test]
fn the_help_is_derived_from_the_tables() {
    use crate::help::{self, GIT_TABLES};
    let Some(d) = repo("v-help-derived", 1) else {
        return;
    };
    let mut t = tab_on(&d);
    let sections = t.help_sections();
    let titles: Vec<&str> = sections.iter().map(|s| s.title).collect();
    let want: Vec<&str> = GIT_TABLES.iter().map(|t| t.title).collect();
    assert_eq!(titles, want);
    for tb in GIT_TABLES {
        let sec = sections.iter().find(|s| s.title == tb.title).unwrap();
        assert_eq!(sec.bindings, tb.here_section().bindings, "{}", tb.title);
        assert!(tb.here.starts_with("Here: "), "{}", tb.here);
        assert!(tb.title.starts_with("Git - "), "{}", tb.title);
        // A key is written once per table.
        let mut keys: Vec<&str> = tb.keys.iter().map(|(k, _, _)| *k).collect();
        keys.sort();
        let n = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), n, "{} repeats a key", tb.title);
    }
    let mut heres: Vec<&str> = GIT_TABLES.iter().map(|t| t.here).collect();
    heres.sort();
    let n = heres.len();
    heres.dedup();
    assert_eq!(heres.len(), n, "two tables share a Here title");
    let hints = t.hints();
    assert!(!hints.is_empty() && hints.len() <= kludge_tab_api::MOST_USED);
    assert_eq!(hints, help::STATUS.hints()[..hints.len()].to_vec());
    t.set_focus(Pane::Status);
    assert_eq!(t.hint_row(), help::STATUS.hints());
    assert_eq!(t.help_here().title, help::STATUS.here);
    // Each pane's Here is its table.
    for (pane, table) in [
        (Pane::Branches, &help::BRANCHES),
        (Pane::Log, &help::LOG),
        (Pane::Stashes, &help::STASHES),
        (Pane::Prs, &help::PRS),
        (Pane::Diff, &help::PREVIEW),
    ] {
        t.set_focus(pane);
        assert_eq!(t.help_here().bindings, table.here_section().bindings);
    }
    // The planner, the Preview, the reflog and the prompts take Y / N
    // for themselves (or drop them): only the list panes list them.
    for tb in [&help::REBASE, &help::PREVIEW, &help::REFLOG, &help::FORM] {
        assert!(
            !tb.keys
                .iter()
                .any(|(k, _, _)| matches!(*k, "Y / N" | "Y" | "N")),
            "{}",
            tb.title
        );
    }
    let _ = std::fs::remove_dir_all(d);
}

/// Every new key is in its pane's Here and in the `?` modal.
#[test]
fn help_lists_every_new_key() {
    let Some(d) = repo("v-help", 1) else { return };
    let mut t = tab_on(&d);
    let all: Vec<&str> = t
        .help_sections()
        .iter()
        .flat_map(|s| s.bindings.iter().map(|(k, _)| *k))
        .collect();
    let cases: &[(Pane, &[&str])] = &[
        (
            Pane::Log,
            &["C", "V", "v", "g", "t", "T", "Z", "B", "Home / G / End"],
        ),
        (Pane::Branches, &["w", "M"]),
        (Pane::Prs, &["c", "m", "o", "Enter"]),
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
    // The states: reflog, bisect, the list popups, the output viewer.
    use crate::help;
    let tables: &[(&HelpTable, &[&str])] = &[
        (&help::REFLOG, &["Enter", "g", "y", "Z / Esc"]),
        (&help::BISECT, &["g", "b", "s", "R"]),
        (&help::TAGS, &["d", "p", "y"]),
        (&help::WORKTREES, &["Enter", "a", "d"]),
        (&help::SUBMODULES, &["Enter", "u"]),
        (&help::CUSTOM_OUT, &["q / Esc"]),
    ];
    for (table, keys) in tables {
        for k in *keys {
            assert!(table.keys.iter().any(|(tk, _, _)| tk == k), "{k}");
            assert!(all.contains(k), "{k} missing from the ? modal");
        }
    }
    // Each popup's Here is its table.
    t.set_focus(Pane::Log);
    t.list_popup = Some(views::ListPopup {
        kind: views::ListKind::Tags,
        data: None,
        cursor: 0,
        error: None,
    });
    assert_eq!(t.help_here().title, "Here: tags");
    assert_eq!(t.hint_row(), help::TAGS.hints());
    t.list_popup = None;
    let _ = std::fs::remove_dir_all(d);
}

/// The new screens draw only ASCII and box drawing.
#[test]
fn pass2_screens_draw_ascii_only() {
    let Some(d) = repo("v-glyphs", 3) else { return };
    let mut config = crate::test_config();
    config.git.commands = vec![kludge_config::GitCommand {
        key: "x".into(),
        name: "stat".into(),
        command: "git show --stat {sha}".into(),
        confirm: false,
    }];
    let mut t = tab_with(&d, config, Vec::new());
    assert!(settle(&mut t, 60));
    let ok = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii() || ('\u{2500}'..='\u{259f}').contains(&c))
    };
    let mut shots = Vec::new();
    // Log with a range and the reset / tag forms.
    log_to(&mut t, "c3");
    press(&mut t, 'V');
    press(&mut t, 'j');
    shots.push(("range", screen(&mut t, 120, 40)));
    key(&mut t, KeyCode::Esc);
    press(&mut t, 'g');
    shots.push(("reset form", screen(&mut t, 120, 40)));
    key(&mut t, KeyCode::Esc);
    press(&mut t, 't');
    shots.push(("tag form", screen(&mut t, 120, 40)));
    key(&mut t, KeyCode::Esc);
    // The reflog.
    press(&mut t, 'Z');
    assert!(wait(&mut t, 10, |t| t
        .reflog
        .as_ref()
        .is_some_and(|r| !r.loading)));
    shots.push(("reflog", screen(&mut t, 120, 40)));
    key(&mut t, KeyCode::Esc);
    // The list popups.
    for (pane, k, kind) in [
        (Pane::Log, 'T', "tags"),
        (Pane::Branches, 'w', "worktrees"),
        (Pane::Branches, 'M', "submodules"),
    ] {
        t.set_focus(pane);
        press(&mut t, k);
        assert!(wait(&mut t, 10, |t| t
            .list_popup
            .as_ref()
            .is_some_and(|l| l.data.is_some())));
        shots.push((kind, screen(&mut t, 120, 40)));
        press(&mut t, 'q');
    }
    // A bisect title.
    t.bisect = Some(ops::bisect::State {
        testing: Some("abc1234".into()),
        steps: Some(3),
        first_bad: None,
    });
    t.set_focus(Pane::Log);
    shots.push(("bisect", screen(&mut t, 160, 40)));
    t.bisect = None;
    // A custom command's output.
    press(&mut t, 'x');
    assert!(wait(&mut t, 10, |t| t.custom_out.is_some()));
    shots.push(("custom output", screen(&mut t, 120, 40)));
    press(&mut t, 'q');
    for (name, s) in shots {
        assert!(ok(&s), "{name}:\n{s}");
    }
    let _ = std::fs::remove_dir_all(d);
}
