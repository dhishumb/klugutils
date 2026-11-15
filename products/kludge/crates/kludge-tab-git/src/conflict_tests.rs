//! Tab-level tests for syncing with the base branch (the pull form's
//! `merge <base>` / `rebase onto <base>`, the Branches title) and for
//! resolving conflicts in the review view: fixture repos with a local
//! bare `origin`, driven through `handle_event` / `poll`.

use super::*;
use crate::ops::testutil::{commit_line, dir, git, message, repo};
use ratatui::{Terminal, backend::TestBackend};
use review::viewed::mem::MemKv;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn rt() -> tokio::runtime::Handle {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Runtime::new().unwrap())
        .handle()
        .clone()
}

fn tab_on(d: &Path) -> GitTab {
    let mut t = GitTab::new(
        rt(),
        Arc::new(crate::test_config()),
        SessionCtx::new(std::env::temp_dir(), "sh".into()),
        Arc::new(MemKv::default()),
    );
    t.gh_program = "kludge-test-no-such-gh";
    t.clipboard = |_| Ok(());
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

fn msg_has(t: &GitTab, s: &str) -> bool {
    t.last_status_msg.as_deref().is_some_and(|m| m.contains(s))
}

/// The conflicts review is open, listed, and its file `path` diffed.
fn conflicts_loaded(t: &GitTab, path: &str) -> bool {
    t.review.as_ref().is_some_and(|r| {
        r.target == ReviewTarget::Conflicts
            && r.phase == review::Phase::Ready
            && r.doc
                .sections
                .iter()
                .any(|s| s.entry.path == path && s.diff.is_some())
    })
}

/// The conflict blocks the review shows for `path` (None until diffed).
fn blocks_shown(t: &GitTab, path: &str) -> Option<usize> {
    let r = t.review.as_ref()?;
    let s = r.doc.sections.iter().find(|s| s.entry.path == path)?;
    s.diff.as_ref()?;
    Some(s.shape.as_ref()?.conflict.as_ref()?.spans.len())
}

fn lines(n: usize, edit: &[(usize, &str)]) -> String {
    (1..=n)
        .map(|i| match edit.iter().find(|(at, _)| *at == i) {
            Some((_, l)) => format!("{l}\n"),
            None => format!("{i}\n"),
        })
        .collect()
}

/// `work` on `feature` (from `main`), a bare `origin` whose `main` is one
/// commit ahead (`two (main)` on a.txt's line 2, plus `main.txt`),
/// fetched; `origin/HEAD` -> `origin/main`. Returns `(work, origin,
/// other)` or `None` without git.
fn base_fixture(tag: &str) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let work = repo(&format!("{tag}-work"), 1)?;
    std::fs::write(work.join("a.txt"), lines(10, &[])).unwrap();
    git(&work, &["add", "a.txt"]).unwrap();
    git(&work, &["commit", "-q", "-m", "base"]).unwrap();
    let origin = dir(&format!("{tag}-origin"));
    git(
        &origin,
        &["clone", "-q", "--bare", work.to_str().unwrap(), "."],
    )
    .unwrap();
    git(
        &work,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    )
    .unwrap();
    git(&work, &["fetch", "-q", "origin"]).unwrap();
    git(&work, &["remote", "set-head", "origin", "main"]).unwrap();
    let other = dir(&format!("{tag}-other"));
    git(&other, &["clone", "-q", origin.to_str().unwrap(), "."]).unwrap();
    git(&other, &["config", "user.name", "t"]).unwrap();
    git(&other, &["config", "user.email", "t@example.invalid"]).unwrap();
    std::fs::write(other.join("a.txt"), lines(10, &[(2, "two (main)")])).unwrap();
    git(&other, &["add", "a.txt"]).unwrap();
    commit_line(&other, "main.txt", "main side", "main edits a").unwrap();
    git(&other, &["push", "-q", "origin", "main"]).unwrap();
    git(&work, &["checkout", "-q", "-b", "feature"]).unwrap();
    git(&work, &["fetch", "-q", "origin"]).unwrap();
    Some((work, origin, other))
}

/// The Branches title says how far HEAD is from `origin/main`; the pull
/// form's `merge origin/main` stops on the conflict and opens the
/// conflicts review on it (ours removed, theirs added, the labels
/// noted); `r t` takes theirs; `s` stages it and closes the review with
/// the `Y` hint; `Y` finishes the merge.
#[test]
fn merging_the_base_from_the_pull_form_resolves_in_the_review() {
    let Some((work, origin, other)) = base_fixture("cf-merge") else {
        return;
    };
    let mut t = tab_on(&work);
    assert!(wait(&mut t, 10, |t| t.base_sync.is_some()));
    assert_eq!(t.branches_title(), " Branches | vs origin/main: v1 ");
    assert!(screen(&mut t, 160, 40).contains("vs origin/main: v1"));

    // Feature edits the same line, plus a clean file of its own.
    std::fs::write(work.join("a.txt"), lines(10, &[(2, "two (feature)")])).unwrap();
    git(&work, &["add", "a.txt"]).unwrap();
    commit_line(&work, "feat.txt", "feature side", "feature edits a").unwrap();
    t.dispatch(GitOp::Refresh);
    assert!(settle(&mut t, 10));
    assert!(wait(&mut t, 10, |t| t.branches_title()
        == " Branches | vs origin/main: ^1 v1 "));

    // `p`: the base choices follow the pulls.
    press(&mut t, 'p');
    for _ in 0..3 {
        key(&mut t, KeyCode::Right);
    }
    assert_eq!(t.form.as_ref().unwrap().0.value(0), "merge origin/main");
    key(&mut t, KeyCode::Enter);
    assert!(
        wait(&mut t, 15, |t| conflicts_loaded(t, "a.txt")),
        "{:?}",
        t.last_status_msg
    );
    assert!(wait(&mut t, 10, |t| t.in_progress == Some("merge")));
    {
        let r = t.review.as_ref().unwrap();
        assert_eq!(r.doc.sections.len(), 1, "only the conflicted file");
        assert_eq!(r.title_label(), "conflicts (1 file)");
        let s = &r.doc.sections[0];
        let d = s.diff.as_ref().unwrap();
        let rows: Vec<review::model::RowKind> = (0..s.rows()).map(|l| s.row(l)).collect();
        let del = rows.iter().find_map(|k| match k {
            review::model::RowKind::Line {
                tag: review::model::Tag::Del,
                old: Some(o),
                ..
            } => Some(d.old.line(*o).to_string()),
            _ => None,
        });
        let add = rows.iter().find_map(|k| match k {
            review::model::RowKind::Line {
                tag: review::model::Tag::Add,
                new: Some(n),
                ..
            } => Some(d.new.line(*n).to_string()),
            _ => None,
        });
        assert_eq!(del.as_deref(), Some("two (feature)"));
        assert_eq!(add.as_deref(), Some("two (main)"));
    }
    let shot = screen(&mut t, 160, 40);
    assert!(shot.contains("ours: HEAD | theirs: origin/main"), "{shot}");
    assert!(shot.contains("review: conflicts (1 file)"), "{shot}");

    // `r t` on the hunk: theirs, no markers, the note says what's next.
    press(&mut t, 'J');
    press(&mut t, 'r');
    assert_eq!(t.review.as_ref().unwrap().pending(), Some('r'));
    press(&mut t, 't');
    assert!(
        wait(&mut t, 10, |t| blocks_shown(t, "a.txt") == Some(0)),
        "{:?}",
        t.review.as_ref().and_then(|r| r.message.clone())
    );
    let text = std::fs::read_to_string(work.join("a.txt")).unwrap();
    assert_eq!(text, lines(10, &[(2, "two (main)")]));
    assert!(screen(&mut t, 160, 40).contains("no conflicts left - s marks it resolved"));
    let unmerged = git(&work, &["ls-files", "-u"]).unwrap();
    assert!(!unmerged.is_empty(), "r t stages nothing");

    // `s`: staged, the review closes, the footer says how to go on.
    assert!(settle(&mut t, 10));
    press(&mut t, 's');
    assert!(
        wait(&mut t, 10, |t| t.review.is_none()),
        "{:?}",
        t.review.as_ref().and_then(|r| r.message.clone())
    );
    assert!(
        msg_has(
            &t,
            "all conflicts resolved - Y continues the merge, N aborts"
        ),
        "{:?}",
        t.last_status_msg
    );
    assert_eq!(git(&work, &["ls-files", "-u"]).unwrap(), "");

    // `Y`: merge --continue.
    assert!(settle(&mut t, 10));
    press(&mut t, 'Y');
    assert!(wait(&mut t, 10, |t| t.in_progress.is_none()
        && t.status.is_empty()));
    assert!(
        message(&work, "HEAD").starts_with("Merge"),
        "{}",
        message(&work, "HEAD")
    );
    assert!(work.join("main.txt").exists() && work.join("feat.txt").exists());
    assert!(settle(&mut t, 10));
    press(&mut t, 'Y');
    assert!(msg_has(&t, "nothing in progress"));
    for d in [work, origin, other] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// `rebase onto origin/main` stops on the same conflict: the review
/// opens on it, and `N` aborts the rebase (by what is in progress).
#[test]
fn rebasing_onto_the_base_opens_the_review_and_n_aborts() {
    let Some((work, origin, other)) = base_fixture("cf-rebase") else {
        return;
    };
    std::fs::write(work.join("a.txt"), lines(10, &[(2, "two (feature)")])).unwrap();
    git(&work, &["commit", "-q", "-am", "feature edits a"]).unwrap();
    let mut t = tab_on(&work);
    assert!(wait(&mut t, 10, |t| t.base_sync.is_some()));
    press(&mut t, 'p');
    key(&mut t, KeyCode::Left);
    assert_eq!(
        t.form.as_ref().unwrap().0.value(0),
        "rebase onto origin/main"
    );
    key(&mut t, KeyCode::Enter);
    assert!(
        wait(&mut t, 15, |t| conflicts_loaded(t, "a.txt")),
        "{:?}",
        t.last_status_msg
    );
    assert!(wait(&mut t, 10, |t| t.in_progress == Some("rebase")));
    press(&mut t, 'q');
    assert!(settle(&mut t, 10));
    press(&mut t, 'N');
    assert!(wait(&mut t, 10, |t| t.in_progress.is_none()
        && t.status.is_empty()));
    assert_eq!(message(&work, "HEAD"), "feature edits a");
    for d in [work, origin, other] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// Two blocks in one file: `r o` on the second hunk resolves only that
/// block, `s` refuses while one is left, `r u` puts the markers back.
#[test]
fn a_hunk_resolves_only_its_block_and_r_u_restores_the_markers() {
    let Some(d) = repo("cf-two", 1) else { return };
    std::fs::write(d.join("f.txt"), lines(20, &[])).unwrap();
    git(&d, &["commit", "-q", "-am", "twenty"]).unwrap();
    git(&d, &["checkout", "-q", "-b", "side"]).unwrap();
    std::fs::write(
        d.join("f.txt"),
        lines(20, &[(3, "three side"), (15, "fifteen side")]),
    )
    .unwrap();
    git(&d, &["commit", "-q", "-am", "side"]).unwrap();
    git(&d, &["checkout", "-q", "main"]).unwrap();
    std::fs::write(
        d.join("f.txt"),
        lines(20, &[(3, "three main"), (15, "fifteen main")]),
    )
    .unwrap();
    git(&d, &["commit", "-q", "-am", "main"]).unwrap();
    assert!(git(&d, &["merge", "side"]).is_none(), "the merge conflicts");
    let mut t = tab_on(&d);
    press(&mut t, 'M');
    assert!(wait(&mut t, 10, |t| conflicts_loaded(t, "f.txt")));
    assert_eq!(blocks_shown(&t, "f.txt"), Some(2));
    // Header -> first hunk -> second hunk; `r o` there.
    press(&mut t, 'J');
    press(&mut t, 'J');
    press(&mut t, 'r');
    press(&mut t, 'o');
    assert!(wait(&mut t, 10, |t| blocks_shown(t, "f.txt") == Some(1)));
    let text = std::fs::read_to_string(d.join("f.txt")).unwrap();
    assert!(
        text.contains("fifteen main\n") && !text.contains("fifteen side"),
        "{text}"
    );
    assert!(
        text.contains("<<<<<<< HEAD\nthree main\n=======\nthree side\n>>>>>>> side\n"),
        "{text}"
    );
    // A block left: `s` says so and stages nothing.
    press(&mut t, 's');
    assert_eq!(
        t.review.as_ref().unwrap().message.as_deref(),
        Some("1 conflict left in f.txt")
    );
    // `r u`: the markers are back, both blocks shown again.
    assert!(settle(&mut t, 10));
    press(&mut t, 'r');
    press(&mut t, 'u');
    assert!(wait(&mut t, 10, |t| blocks_shown(t, "f.txt") == Some(2)));
    let text = std::fs::read_to_string(d.join("f.txt")).unwrap();
    assert_eq!(crate::conflict::parse(&text).blocks(), 2);
    // The staging keys don't apply here.
    press(&mut t, 'd');
    assert!(
        t.review
            .as_ref()
            .and_then(|r| r.message.as_deref())
            .is_some_and(|m| m.starts_with("conflicts: r o / r t / r b")),
        "{:?}",
        t.review.as_ref().and_then(|r| r.message.clone())
    );
    // `r b` from the list: the whole file, ours then theirs.
    press(&mut t, 'h');
    assert_eq!(t.review.as_ref().unwrap().focus, review::Focus::List);
    press(&mut t, 'r');
    press(&mut t, 'b');
    assert!(wait(&mut t, 10, |t| blocks_shown(t, "f.txt") == Some(0)));
    let text = std::fs::read_to_string(d.join("f.txt")).unwrap();
    assert!(text.contains("three main\nthree side\n"), "{text}");
    let _ = std::fs::remove_dir_all(d);
}

/// No conflicts: `M` says so; `Y` / `N` with nothing in progress say so.
#[test]
fn m_and_y_with_nothing_to_resolve_say_so() {
    let Some(d) = repo("cf-none", 1) else { return };
    let mut t = tab_on(&d);
    press(&mut t, 'M');
    assert!(t.review.is_none());
    assert!(msg_has(&t, "no conflicted (U/U) files"));
    press(&mut t, 'N');
    assert!(msg_has(&t, "nothing in progress"));
    // HEAD on the base itself, no origin: no base to sync with.
    assert!(t.base_sync.is_none());
    assert_eq!(t.branches_title(), " Branches ");
    let _ = std::fs::remove_dir_all(d);
}
