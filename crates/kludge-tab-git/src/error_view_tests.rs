//! The error view through the tab's keys: fixture repos in temp dirs
//! (`ops::testutil`), a failing `pre-commit` hook, `handle_event` /
//! `poll` like a user. No network: the commit draft is the echo agent's.

use super::*;
use crate::ops::testutil::{failing_pre_commit, git, repo};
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

/// A tab on `d` whose commit draft comes from the echo agent.
fn tab_on(d: &Path) -> GitTab {
    let mut config = Config::default();
    for a in &mut config.agents {
        if a.kind == "echo" {
            a.roles.push("commit".into());
        }
    }
    assert!(config.agent_with_role("commit").is_some(), "echo drafts");
    let ctx = SessionCtx::new(d.to_path_buf(), "sh".into());
    let mut t = GitTab::new(rt(), Arc::new(config), ctx, Arc::new(MemKv::default()));
    t.gh_program = "kludge-test-no-such-gh";
    t.clipboard = |_| Ok(());
    assert!(settle(&mut t), "first refresh");
    t
}

fn wait(t: &mut GitTab, done: impl Fn(&GitTab) -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(60);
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
fn settle(t: &mut GitTab) -> bool {
    std::thread::sleep(Duration::from_millis(5));
    wait(t, |t| {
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

/// An ex command into the open editor modal.
fn ex(t: &mut GitTab, cmd: &str) {
    key(t, KeyCode::Esc);
    typ(t, cmd);
    key(t, KeyCode::Enter);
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

fn footer(t: &GitTab) -> &str {
    t.last_status_msg.as_deref().unwrap_or_default()
}

/// `c`, the body modal, `:wq` against a repo whose pre-commit hook fails
/// with three lines: the view opens on its own, titled with the first
/// line, the hook's lines in it; `j` / `k` move, `V j y` yanks two
/// lines, `Esc` closes, `g e` reopens; the footer counts the lines.
#[test]
fn a_failing_commit_opens_the_error_view_and_ge_reopens_it() {
    let Some(d) = repo("err-commit", 1) else {
        return;
    };
    failing_pre_commit(
        &d,
        &["black....Failed", "- files were modified by this hook"],
        &["reformatted src/a.py"],
    );
    std::fs::write(d.join("a.py"), "x\n").unwrap();
    git(&d, &["add", "a.py"]).unwrap();
    let mut t = tab_on(&d);
    t.set_focus(Pane::Status);
    press(&mut t, 'c');
    assert!(t.body_modal.is_some(), "the commit editor");
    press(&mut t, 'i');
    typ(&mut t, "hooked");
    ex(&mut t, ":wq");
    assert!(t.body_modal.is_none());

    let ui = t.error_ui.as_ref().expect("the view opens by itself");
    assert_eq!(ui.title, "git commit failed (exit 1)");
    assert_eq!(
        ui.lines,
        [
            "black....Failed",
            "- files were modified by this hook",
            "reformatted src/a.py"
        ]
    );
    assert!(t.captures_input() && !t.allows_leader());
    assert_eq!(footer(&t), "git commit failed (exit 1) (4 lines - ge)");
    assert_eq!(t.help_here().title, "Here: git error");
    let s = screen(&mut t, 120, 40);
    assert!(s.contains(" git | git commit failed (exit 1) "), "{s}");
    assert!(s.contains("reformatted src/a.py"), "{s}");
    assert!(s.contains("Esc / q close  y yank  / search"), "{s}");

    // j / k move; V j y yanks two lines through the clipboard hook.
    press(&mut t, 'j');
    press(&mut t, 'j');
    assert_eq!(t.error_ui.as_ref().unwrap().row, 2);
    press(&mut t, 'k');
    press(&mut t, 'k');
    assert_eq!(t.error_ui.as_ref().unwrap().row, 0);
    typ(&mut t, "Vjy");
    assert_eq!(
        t.last_copied.as_deref(),
        Some("black....Failed\n- files were modified by this hook")
    );
    assert_eq!(
        t.error_ui.as_ref().unwrap().message.as_deref(),
        Some("yanked 2 line(s)")
    );
    // `/` finds a line; `n` wraps.
    typ(&mut t, "/reformat");
    key(&mut t, KeyCode::Enter);
    assert_eq!(t.error_ui.as_ref().unwrap().row, 2);
    // Esc drops a selection first, then closes.
    press(&mut t, 'V');
    key(&mut t, KeyCode::Esc);
    assert!(t.error_ui.is_some(), "Esc dropped the selection");
    key(&mut t, KeyCode::Esc);
    assert!(t.error_ui.is_none() && !t.captures_input());
    assert_eq!(footer(&t), "git commit failed (exit 1) (4 lines - ge)");

    // `g e` reopens it from the Status pane; `q` closes.
    press(&mut t, 'g');
    press(&mut t, 'e');
    assert_eq!(
        t.error_ui.as_ref().map(|u| u.title.as_str()),
        Some("git commit failed (exit 1)")
    );
    press(&mut t, 'q');
    assert!(t.error_ui.is_none());
    // `g` then anything else is that key as usual (`j` moves the cursor).
    press(&mut t, 'g');
    press(&mut t, 'j');
    assert!(!t.pending_g && t.error_ui.is_none());
    // The Preview's `ge` is the viewer's chord.
    t.set_focus(Pane::Diff);
    press(&mut t, 'g');
    press(&mut t, 'e');
    assert!(t.error_ui.is_some());
    press(&mut t, 'q');
    let _ = std::fs::remove_dir_all(d);
}

/// An amend whose hook report says `conflicts` below the first line is
/// a failure, not a stop on conflicts: the view opens, no resolve popup.
#[test]
fn a_hook_report_naming_conflicts_is_not_a_conflict() {
    let Some(d) = repo("err-amend", 1) else {
        return;
    };
    failing_pre_commit(
        &d,
        &["check for merge conflicts....Passed", "black....Failed"],
        &["reformatted a.py"],
    );
    let mut t = tab_on(&d);
    t.set_focus(Pane::Status);
    press(&mut t, 'A');
    assert!(wait(&mut t, |t| t.error_ui.is_some()));
    assert_eq!(
        t.error_ui.as_ref().unwrap().title,
        "git commit failed (exit 1)"
    );
    assert!(
        t.review.as_ref().is_none_or(|r| r.target != ReviewTarget::Conflicts)
            && !t.open_conflict_after_refresh
    );
    let _ = std::fs::remove_dir_all(d);
}

/// A one-line failure (a new branch named like an existing one) stays
/// on the footer and opens nothing; `g e` still shows it. With nothing
/// recorded, `g e` says so.
#[test]
fn a_one_line_failure_stays_on_the_footer() {
    let Some(d) = repo("err-oneline", 1) else {
        return;
    };
    let mut t = tab_on(&d);
    t.set_focus(Pane::Status);
    press(&mut t, 'g');
    press(&mut t, 'e');
    assert_eq!(footer(&t), "no git error recorded");
    assert!(t.error_ui.is_none());

    t.set_focus(Pane::Branches);
    t.branch_cursor = 0;
    press(&mut t, 'n');
    typ(&mut t, "main");
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, |t| footer(t).contains("already exists")));
    let msg = footer(&t).to_string();
    assert!(
        msg.starts_with("git checkout failed: fatal: a branch named 'main'"),
        "{msg}"
    );
    assert!(!msg.contains("lines - ge"), "{msg}");
    assert!(t.error_ui.is_none(), "one line opens nothing");
    // `g e` shows it anyway, the whole text as the body.
    assert!(settle(&mut t));
    press(&mut t, 'g');
    press(&mut t, 'e');
    let ui = t.error_ui.as_ref().unwrap();
    assert_eq!(ui.title, msg);
    assert_eq!(ui.lines, std::slice::from_ref(&msg));
    press(&mut t, 'q');

    // Push with no remote: git's report has several lines, so it opens.
    assert!(settle(&mut t));
    press(&mut t, 'P');
    assert!(t.form.is_some(), "the push form");
    key(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, |t| t.error_ui.is_some()));
    assert_eq!(
        t.error_ui.as_ref().unwrap().title,
        "git push failed (exit 128)"
    );
    let _ = std::fs::remove_dir_all(d);
}

/// The custom-command validator treats `g` as taken in every list pane.
#[test]
fn g_is_reserved_for_custom_commands() {
    let all = views::reserved_keys(ops::custom::Needs::default());
    assert!(all.contains('g'));
}
