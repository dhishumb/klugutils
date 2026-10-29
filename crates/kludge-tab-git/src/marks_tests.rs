//! The Status pane's marks (`marks.rs`) through the keys, over fixture
//! repos in temp dirs: `m` / `*` / `Esc`, and `d` / `s` / `u` acting on
//! the marked files only.

use super::*;
use crate::ops::testutil::{dir, git};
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

const TRACKED: [&str; 4] = ["a.txt", "b.txt", "c.txt", "d.txt"];

/// `a.txt`..`d.txt` committed then modified, `e.txt` untracked: five
/// Status rows; the tab settled on them, Status focused. `None` without
/// git.
fn five_changes(tag: &str) -> Option<(PathBuf, GitTab)> {
    let d = dir(&format!("marks-{tag}"));
    git(&d, &["--version"])?;
    git(&d, &["init", "-q", "-b", "main"]).expect("init");
    for (k, v) in [
        ("user.name", "t"),
        ("user.email", "t@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        git(&d, &["config", k, v]).expect("config");
    }
    for f in TRACKED {
        std::fs::write(d.join(f), format!("{f} committed\n")).unwrap();
    }
    git(&d, &["add", "."]).expect("add");
    git(&d, &["commit", "-qm", "init"]).expect("commit");
    for f in TRACKED {
        std::fs::write(d.join(f), format!("{f} changed\n")).unwrap();
    }
    std::fs::write(d.join("e.txt"), "e new\n").unwrap();
    let ctx = SessionCtx::new(d.clone(), "sh".into());
    let mut t = GitTab::new(
        rt(),
        Arc::new(crate::test_config()),
        ctx,
        Arc::new(MemKv::default()),
    );
    t.gh_program = "kludge-test-no-such-gh";
    t.clipboard = |_| Ok(());
    t.follow_root(&d);
    assert!(wait(&mut t, |t| t.status.len() == 5 && t.settled()));
    t.set_focus(Pane::Status);
    assert!(wait(&mut t, GitTab::settled));
    Some((d, t))
}

/// Poll until `done` (a 60 s hang-catcher, never the assertion).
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

fn key(t: &mut GitTab, code: KeyCode) {
    t.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn press(t: &mut GitTab, c: char) {
    key(t, KeyCode::Char(c));
}

/// Put the Status cursor on `path`, then `m`.
fn mark(t: &mut GitTab, path: &str) {
    t.status_cursor = t
        .status
        .iter()
        .position(|f| f.path == path)
        .unwrap_or_else(|| panic!("{path} not in Status"));
    press(t, 'm');
}

fn marked(t: &GitTab) -> Vec<&str> {
    t.marks.iter().map(String::as_str).collect()
}

fn read(d: &Path, f: &str) -> Option<String> {
    std::fs::read_to_string(d.join(f)).ok()
}

fn staged(d: &Path) -> Vec<String> {
    let mut v: Vec<String> = git(d, &["diff", "--cached", "--name-only"])
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    v.sort();
    v
}

fn screen(t: &mut GitTab) -> String {
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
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

/// Mark 3 of 5 (one untracked), `d`: the confirm names the count and
/// the untracked one; `n` discards nothing; `y` restores the two tracked
/// files, deletes the untracked one, leaves the other two alone and
/// clears the marks.
#[test]
fn d_discards_exactly_the_marked_files() {
    let Some((d, mut t)) = five_changes("discard") else {
        return;
    };
    mark(&mut t, "a.txt");
    assert_eq!(
        t.status[t.status_cursor].path, "b.txt",
        "m steps to the next row"
    );
    mark(&mut t, "c.txt");
    mark(&mut t, "e.txt");
    assert_eq!(marked(&t), ["a.txt", "c.txt", "e.txt"]);
    assert!(
        t.status_title(200).contains("| 3 marked"),
        "{}",
        t.status_title(200)
    );
    assert!(t.status_title(30).contains(" *3"), "{}", t.status_title(30));
    // The left column (45 of 120 cols), so the Preview's text is not read.
    let s = screen(&mut t);
    let left: Vec<String> = s.lines().map(|l| l.chars().take(45).collect()).collect();
    let rows: Vec<&String> = left.iter().filter(|l| l.contains(".txt")).collect();
    for f in ["a.txt", "c.txt", "e.txt"] {
        let row = rows.iter().find(|l| l.contains(f)).expect(f);
        assert!(row.contains("*"), "{f} shows its mark: {row}");
    }
    for f in ["b.txt", "d.txt"] {
        let row = rows.iter().find(|l| l.contains(f)).expect(f);
        assert!(!row.contains("*"), "{f} is not marked: {row}");
    }
    assert!(wait(&mut t, GitTab::settled));

    // `n` at the confirm: nothing discarded, the marks kept.
    press(&mut t, 'd');
    let prompt = t.pending_confirm.as_ref().expect("a confirm").prompt();
    assert_eq!(prompt, "discard 3 files (1 untracked deleted) ? ");
    assert!(screen(&mut t).contains("discard 3 files (1 untracked deleted)"));
    press(&mut t, 'n');
    assert!(t.pending_confirm.is_none());
    assert!(wait(&mut t, GitTab::settled));
    for f in TRACKED {
        assert_eq!(read(&d, f).unwrap(), format!("{f} changed\n"));
    }
    assert!(read(&d, "e.txt").is_some());
    assert_eq!(marked(&t), ["a.txt", "c.txt", "e.txt"]);

    // `y`: exactly the marked files.
    press(&mut t, 'd');
    press(&mut t, 'y');
    assert!(wait(&mut t, |t| t.settled() && t.status.len() == 2));
    assert_eq!(read(&d, "a.txt").unwrap(), "a.txt committed\n");
    assert_eq!(read(&d, "c.txt").unwrap(), "c.txt committed\n");
    assert!(read(&d, "e.txt").is_none(), "the untracked one deleted");
    assert_eq!(read(&d, "b.txt").unwrap(), "b.txt changed\n");
    assert_eq!(read(&d, "d.txt").unwrap(), "d.txt changed\n");
    assert!(t.marks.is_empty(), "cleared on success");
    assert_eq!(t.last_status_msg.as_deref(), Some("discarded 3 files"));
    let left: Vec<&str> = t.status.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(left, ["b.txt", "d.txt"]);

    // Without marks `d` is the cursor file's discard again.
    t.status_cursor = 0;
    press(&mut t, 'd');
    assert_eq!(
        t.pending_confirm.as_ref().map(|c| c.prompt()).as_deref(),
        Some("discard `b.txt` ? ")
    );
    press(&mut t, 'n');
    let _ = std::fs::remove_dir_all(d);
}

/// `*` marks every file and, pressed again, clears them; `Esc` clears;
/// `Esc` with no marks does nothing to the pane.
#[test]
fn star_marks_all_and_esc_clears() {
    let Some((d, mut t)) = five_changes("star") else {
        return;
    };
    press(&mut t, '*');
    assert_eq!(marked(&t), ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"]);
    press(&mut t, '*');
    assert!(t.marks.is_empty(), "again: cleared");
    mark(&mut t, "b.txt");
    press(&mut t, '*');
    assert_eq!(t.marks.len(), 5, "some marked: * marks the rest");
    key(&mut t, KeyCode::Esc);
    assert!(t.marks.is_empty());
    assert_eq!(t.last_status_msg.as_deref(), Some("marks cleared"));
    mark(&mut t, "a.txt");
    mark(&mut t, "a.txt");
    assert!(t.marks.is_empty(), "m toggles");
    key(&mut t, KeyCode::Esc);
    assert_eq!(t.focus, Pane::Status);
    let _ = std::fs::remove_dir_all(d);
}

/// `s` with marks stages exactly the marked files (the untracked one
/// too) and clears the marks; `u` with marks unstages exactly those.
#[test]
fn s_and_u_act_on_the_marked_files() {
    let Some((d, mut t)) = five_changes("stage") else {
        return;
    };
    mark(&mut t, "b.txt");
    mark(&mut t, "e.txt");
    press(&mut t, 's');
    assert!(wait(&mut t, |t| t.settled() && t.marks.is_empty()));
    assert_eq!(staged(&d), ["b.txt", "e.txt"]);
    assert_eq!(t.last_status_msg.as_deref(), Some("staged 2 files"));

    press(&mut t, '*');
    assert!(wait(&mut t, GitTab::settled));
    press(&mut t, 's');
    assert!(wait(&mut t, |t| t.settled() && t.marks.is_empty()));
    assert_eq!(staged(&d), ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"]);

    mark(&mut t, "a.txt");
    mark(&mut t, "e.txt");
    press(&mut t, 'u');
    assert!(wait(&mut t, |t| t.settled() && t.marks.is_empty()));
    assert_eq!(staged(&d), ["b.txt", "c.txt", "d.txt"]);
    assert_eq!(t.last_status_msg.as_deref(), Some("unstaged 2 files"));
    let _ = std::fs::remove_dir_all(d);
}

/// Marks survive a refresh, drop a path that left the list, and go
/// when another repo is picked.
#[test]
fn marks_survive_a_refresh_and_drop_a_vanished_path() {
    let Some((d, mut t)) = five_changes("refresh") else {
        return;
    };
    mark(&mut t, "a.txt");
    mark(&mut t, "c.txt");
    mark(&mut t, "e.txt");
    assert!(wait(&mut t, GitTab::settled));
    press(&mut t, 'R');
    assert!(wait(&mut t, GitTab::settled));
    assert_eq!(marked(&t), ["a.txt", "c.txt", "e.txt"], "kept by path");
    std::fs::remove_file(d.join("e.txt")).unwrap();
    std::fs::write(d.join("c.txt"), "c.txt committed\n").unwrap();
    press(&mut t, 'R');
    assert!(wait(&mut t, |t| t.settled() && t.status.len() == 3));
    assert_eq!(
        marked(&t),
        ["a.txt"],
        "gone from Status, gone from the marks"
    );
    assert!(t.status_title(200).contains("| 1 marked"));
    let idx = t.repo_idx.unwrap();
    t.select_repo(idx);
    assert!(t.marks.is_empty(), "a repo (re)picked starts unmarked");
    assert!(wait(&mut t, GitTab::settled));
    let _ = std::fs::remove_dir_all(d);
}
