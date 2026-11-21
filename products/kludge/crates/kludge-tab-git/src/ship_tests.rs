//! The ship pipeline and the PR review writes, end to end over fixture
//! repos: real `git`, a local bare `origin`, and fake `just` / `gh`
//! scripts reached through the session's child env (`PATH`), which also
//! proves every step runs with it. The drafting agent is the default
//! config's in-process `echo` agent. No network.

use super::*;
use crate::ops::pr::Side as CSide;
use crate::review::viewed::mem::MemKv;
use std::path::Path;
use std::sync::OnceLock;

fn rt() -> tokio::runtime::Handle {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Runtime::new().unwrap())
        .handle()
        .clone()
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A scratch dir.
fn dir(tag: &str) -> PathBuf {
    let d = crate::ops::scratch_path(&format!("ship-{tag}"));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The fixture: `<root>/repo` on branch `feat` (no upstream) with a
/// Justfile and a modified `a.txt`, `main` pushed to `<root>/origin.git`;
/// `<root>/bin` holds the fake `just` and `gh`. `None` without git.
struct Fixture {
    root: PathBuf,
    repo: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Option<Fixture> {
        let root = dir(tag);
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["--version"])?;
        git(&repo, &["init", "-q", "-b", "main"]).expect("init");
        for (k, v) in [
            ("user.name", "t"),
            ("user.email", "t@example.invalid"),
            ("commit.gpgsign", "false"),
        ] {
            git(&repo, &["config", k, v]).expect("config");
        }
        std::fs::write(
            repo.join("Justfile"),
            "test:\n\tcargo test\n\nfmt:\n\tcargo fmt\n",
        )
        .unwrap();
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        git(&repo, &["add", "."]).expect("add");
        git(&repo, &["commit", "-q", "-m", "init"]).expect("commit");
        let origin = root.join("origin.git");
        git(&root, &["init", "-q", "--bare", "origin.git"]).expect("bare");
        git(
            &repo,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        )
        .expect("remote");
        git(&repo, &["push", "-q", "origin", "main"]).expect("push main");
        git(&repo, &["checkout", "-q", "-b", "feat"]).expect("branch");
        std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let r = root.display();
        script(
            &bin.join("just"),
            &format!(
                "#!/bin/sh\necho \"just $* env=$KLUDGE_SHIP_T\" >> {r}/just.log\n\
                 case \"$1\" in\n\
                 test) if [ -f {r}/fail ]; then echo 'boom: 1 test failed'; exit 1; fi; echo 'test result: ok';;\n\
                 fmt) echo formatted;;\n\
                 esac\n"
            ),
        );
        script(
            &bin.join("gh"),
            &format!(
                "#!/bin/sh\nprev=''\n\
                 for a in \"$@\"; do\n\
                 if [ \"$prev\" = --body-file ]; then cp \"$a\" {r}/gh.body; fi\n\
                 if [ \"$prev\" = --input ]; then cp \"$a\" {r}/gh.input; fi\n\
                 prev=\"$a\"\n\
                 done\n\
                 echo \"$*\" >> {r}/gh.log\n\
                 case \"$1 $2\" in\n\
                 'pr create') echo https://github.com/o/r/pull/9;;\n\
                 'pr list') echo '[]';;\n\
                 *) echo '{{}}';;\n\
                 esac\n"
            ),
        );
        Some(Fixture { root, repo })
    }

    fn log(&self, name: &str) -> String {
        std::fs::read_to_string(self.root.join(name)).unwrap_or_default()
    }

    /// A Git tab on the repo whose session env puts the fakes first.
    fn tab(&self) -> GitTab {
        let ctx = SessionCtx::new(self.repo.clone(), "sh".into());
        let path = std::env::var("PATH").unwrap_or_default();
        ctx.set_child_env(vec![
            (
                "PATH".into(),
                format!("{}:{path}", self.root.join("bin").display()),
            ),
            ("KLUDGE_SHIP_T".into(), "from-profile".into()),
        ]);
        let mut t = GitTab::new(
            rt(),
            Arc::new(crate::test_config()),
            ctx,
            Arc::new(MemKv::default()),
        );
        t.gh_program = "gh";
        t.clipboard = |_| Ok(());
        t.follow_root(&self.repo);
        assert!(settle(&mut t), "the first refresh");
        t
    }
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

/// Nothing in flight: no `git status` holds the index.
fn settle(t: &mut GitTab) -> bool {
    wait(t, |t| t.in_flight == 0 && t.pending_auto_diff.is_none())
}

fn press(t: &mut GitTab, c: char) {
    t.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::Char(c),
        KeyModifiers::NONE,
    )));
}

fn code(t: &mut GitTab, c: KeyCode) {
    t.handle_event(&Event::Key(KeyEvent::new(c, KeyModifiers::NONE)));
}

/// An ex command into the open editor modal.
fn ex(t: &mut GitTab, cmd: &str) {
    code(t, KeyCode::Esc);
    for c in cmd.chars() {
        press(t, c);
    }
    code(t, KeyCode::Enter);
}

fn state(t: &GitTab, step: ship::Step) -> ship::State {
    t.ship.as_ref().unwrap().row(step).state.clone()
}

/// The editor is open and the agent's draft has finished landing.
fn drafted(t: &GitTab) -> bool {
    t.body_draft_rx.is_none()
        && t.body_modal
            .as_ref()
            .is_some_and(|m| m.buffer.text().contains("you said"))
}

fn commits(repo: &Path) -> usize {
    git(repo, &["rev-list", "--count", "HEAD"])
        .unwrap_or_default()
        .trim()
        .parse()
        .unwrap_or(0)
}

/// Plan test 1: the steps run in order with the child env; a failing
/// test stops the pipeline and `r` re-runs it; `a` stops at stage /
/// commit / push / PR; the commit stop opens the editor on the agent's
/// draft, `:q` aborts with nothing committed, `:wq` commits with that
/// message; push sets `-u` on the new branch against a local `origin`;
/// the fake `gh` records `pr create` and the body has `## Testing`.
#[test]
fn the_pipeline_runs_stops_and_ships() {
    let Some(fx) = Fixture::new("flow") else {
        return;
    };
    let mut t = fx.tab();
    t.set_focus(Pane::Status);
    press(&mut t, 'W');
    assert!(t.ship_open && t.captures_input() && t.allows_leader());
    assert!(wait(&mut t, |t| t
        .ship
        .as_ref()
        .is_some_and(|p| p.commands.is_some())));
    let cmds = t.ship.as_ref().unwrap().commands.clone().unwrap();
    assert_eq!(cmds.test, ["just", "test"]);
    assert_eq!(cmds.format, ["just", "fmt"]);

    // A failing test stops everything.
    std::fs::write(fx.root.join("fail"), "").unwrap();
    press(&mut t, 'a');
    assert!(wait(&mut t, |t| matches!(
        state(t, ship::Step::Tests),
        ship::State::Failed(_)
    )));
    let p = t.ship.as_ref().unwrap();
    assert!(!p.auto && p.next_step().is_none());
    assert!(
        p.row(ship::Step::Tests)
            .output
            .iter()
            .any(|l| l.contains("boom"))
    );
    assert_eq!(state(&t, ship::Step::Format), ship::State::Pending);
    assert!(
        fx.log("just.log").contains("just test env=from-profile"),
        "child env"
    );

    // `r` re-runs it; then `a` goes on to the stage stop.
    std::fs::remove_file(fx.root.join("fail")).unwrap();
    press(&mut t, 'r');
    assert!(wait(&mut t, |t| matches!(
        state(t, ship::Step::Tests),
        ship::State::Ok(_)
    )));
    assert_eq!(
        state(&t, ship::Step::Format),
        ship::State::Pending,
        "r runs one step"
    );
    press(&mut t, 'a');
    assert!(wait(&mut t, |t| t.ship.as_ref().unwrap().stop.is_some()));
    assert!(matches!(state(&t, ship::Step::Format), ship::State::Ok(_)));
    assert!(matches!(
        state(&t, ship::Step::PreCommit),
        ship::State::Skipped(_)
    ));
    match t.ship.as_ref().unwrap().stop.clone().unwrap() {
        ship::Stop::Stage { listing } => assert!(listing.contains("a.txt"), "{listing}"),
        s => panic!("expected the stage stop, got {s:?}"),
    }
    assert!(!t.allows_leader(), "a stop has the keys");
    assert!(settle(&mut t));
    press(&mut t, 'y');

    // Staged; the commit stop: the editor on the echo agent's draft.
    assert!(wait(&mut t, drafted), "the commit draft");
    assert!(matches!(state(&t, ship::Step::Stage), ship::State::Ok(_)));
    let staged = git(&fx.repo, &["diff", "--cached", "--name-only"]).unwrap();
    assert_eq!(staged.trim(), "a.txt");
    let before = commits(&fx.repo);
    ex(&mut t, ":q");
    assert!(t.body_modal.is_none());
    assert_eq!(commits(&fx.repo), before, ":q commits nothing");
    assert_eq!(state(&t, ship::Step::Commit), ship::State::Pending);
    assert!(!t.ship.as_ref().unwrap().auto);

    // Enter asks again; `:wq` commits the draft.
    code(&mut t, KeyCode::Enter);
    assert!(wait(&mut t, drafted), "the second commit draft");
    let draft = t.body_modal.as_ref().unwrap().buffer.text();
    ex(&mut t, ":wq");
    assert!(wait(&mut t, |t| matches!(
        state(t, ship::Step::Commit),
        ship::State::Ok(_)
    )));
    assert_eq!(commits(&fx.repo), before + 1);
    let msg = git(&fx.repo, &["log", "-1", "--format=%B"]).unwrap();
    assert!(msg.contains("you said"), "committed with the draft: {msg}");
    assert_eq!(
        msg.lines().next().map(str::trim_end),
        draft.lines().next().map(str::trim_end),
        "committed with the draft"
    );

    // Push: `-u` on the new branch, after y.
    assert!(settle(&mut t));
    press(&mut t, 'a');
    assert!(wait(&mut t, |t| t.ship.as_ref().unwrap().stop.is_some()));
    assert_eq!(
        t.ship.as_ref().unwrap().stop,
        Some(ship::Stop::Push {
            remote: "origin".into(),
            branch: "feat".into(),
            set_upstream: true,
        })
    );
    press(&mut t, 'y');
    assert!(wait(&mut t, drafted), "the PR draft");
    assert!(matches!(state(&t, ship::Step::Push), ship::State::Ok(_)));
    assert_eq!(
        git(&fx.repo, &["rev-parse", "--abbrev-ref", "@{u}"])
            .unwrap()
            .trim(),
        "origin/feat"
    );
    let text = t.body_modal.as_ref().unwrap().buffer.text();
    assert!(
        text.starts_with("# Merging into: main\n# From branch:  feat\n"),
        "{text}"
    );
    assert!(text.contains("## Testing"), "{text}");

    // `:wq`: `gh pr create`, the URL kept for `y`.
    ex(&mut t, ":wq");
    assert!(wait(&mut t, |t| matches!(
        state(t, ship::Step::Pr),
        ship::State::Ok(_)
    )));
    let p = t.ship.as_ref().unwrap();
    assert!(p.finished());
    assert_eq!(p.pr_url.as_deref(), Some("https://github.com/o/r/pull/9"));
    let gh = fx.log("gh.log");
    let create = gh
        .lines()
        .find(|l| l.starts_with("pr create"))
        .expect("pr create");
    assert!(create.contains("--title "), "{create}");
    assert!(create.ends_with("--head feat --base main"), "{create}");
    let body = fx.log("gh.body");
    assert!(
        body.contains("## Testing") && body.contains("- tests: ok"),
        "{body}"
    );
    assert!(body.contains("- pre-commit: skipped"), "{body}");
    press(&mut t, 'y');
    assert_eq!(
        t.last_copied.as_deref(),
        Some("https://github.com/o/r/pull/9")
    );

    // Esc leaves the view.
    code(&mut t, KeyCode::Esc);
    assert!(!t.ship_open && !t.captures_input());
    let _ = std::fs::remove_dir_all(&fx.root);
}

/// `--commit` skips push and PR; a chat-started pipeline (`run`) goes at
/// once and reopening an unfinished one keeps it.
#[test]
fn through_commit_and_reopening() {
    let Some(fx) = Fixture::new("through") else {
        return;
    };
    let mut t = fx.tab();
    t.ship_pipeline(
        &[fx.repo.join("a.txt")],
        kludge_tab_api::ShipThrough::Commit,
        true,
    );
    assert!(t.ship_open);
    let p = t.ship.as_ref().unwrap();
    assert_eq!(p.files, ["a.txt"]);
    assert!(matches!(
        p.row(ship::Step::Push).state,
        ship::State::Skipped(_)
    ));
    assert!(matches!(
        p.row(ship::Step::Pr).state,
        ship::State::Skipped(_)
    ));
    assert!(
        wait(&mut t, |t| t.ship.as_ref().unwrap().stop.is_some()),
        "ran to stage"
    );
    let token = t.ship.as_ref().unwrap().token;
    code(&mut t, KeyCode::Esc);
    assert!(t.ship_open, "Esc answers the stop first");
    code(&mut t, KeyCode::Esc);
    assert!(!t.ship_open);
    t.ship_pipeline(
        &[fx.repo.join("a.txt")],
        kludge_tab_api::ShipThrough::Commit,
        false,
    );
    assert_eq!(
        t.ship.as_ref().unwrap().token,
        token,
        "reopened, not restarted"
    );
    assert!(settle(&mut t));
    let _ = std::fs::remove_dir_all(&fx.root);
}

/// A step is its own process and nothing else: each `Enter` on the
/// tests row runs the step's command once and spawns no `git` (the tab
/// refreshes after a commit or a push, never between steps - a
/// refresh's `git status` takes `index.lock`). Counted with a logging
/// `git` and `just` first on the session's `PATH`; the time a step
/// costs is `probe_ship_step_overhead`.
#[test]
fn a_step_runs_its_command_once_and_no_git() {
    let Some(fx) = Fixture::new("overhead") else {
        return;
    };
    let bin = fx.root.join("bin");
    let git_log = fx.root.join("git.log");
    crate::ops::testutil::counting_git(&bin, &git_log).expect("a real git");
    script(
        &bin.join("just"),
        &format!(
            "#!/bin/sh\necho \"$*\" >> {}/steps.log\necho ok\n",
            fx.root.display()
        ),
    );
    let mut t = fx.tab();
    assert!(
        !crate::ops::testutil::git_calls(&git_log).is_empty(),
        "the tab's git goes through the counting one"
    );
    t.set_focus(Pane::Status);
    press(&mut t, 'W');
    assert!(wait(&mut t, |t| t
        .ship
        .as_ref()
        .is_some_and(|p| p.commands.is_some())));
    assert!(settle(&mut t));
    let before = crate::ops::testutil::git_calls(&git_log);
    for _ in 0..20 {
        t.ship.as_mut().unwrap().rows[0].state = ship::State::Pending;
        code(&mut t, KeyCode::Enter);
        assert!(wait(&mut t, |t| matches!(
            state(t, ship::Step::Tests),
            ship::State::Ok(_)
        )));
    }
    assert!(settle(&mut t));
    assert_eq!(
        fx.log("steps.log").lines().collect::<Vec<_>>(),
        ["test"; 20],
        "one `just test` per step"
    );
    let after = crate::ops::testutil::git_calls(&git_log);
    assert_eq!(
        after.len(),
        before.len(),
        "no git between steps: {:?}",
        &after[before.len().min(after.len())..]
    );
    let _ = std::fs::remove_dir_all(&fx.root);
}

/// PROBE (not a gate): a step's overhead beyond its process - spawn
/// through the worker, the streamed line, the merge in `poll` - against
/// the same script run directly, 20 runs each; the budget is a few ms.
/// `cargo test -p kludge-tab-git probe_ship_step_overhead -- --ignored
/// --nocapture`.
#[test]
#[ignore]
fn probe_ship_step_overhead() {
    let Some(fx) = Fixture::new("overhead-probe") else {
        return;
    };
    let mut t = fx.tab();
    script(&fx.root.join("bin").join("just"), "#!/bin/sh\necho ok\n");
    let direct = {
        let t0 = Instant::now();
        for _ in 0..20 {
            std::process::Command::new(fx.root.join("bin").join("just"))
                .output()
                .unwrap();
        }
        t0.elapsed() / 20
    };
    t.set_focus(Pane::Status);
    press(&mut t, 'W');
    assert!(wait(&mut t, |t| t
        .ship
        .as_ref()
        .is_some_and(|p| p.commands.is_some())));
    let mut total = Duration::ZERO;
    for _ in 0..20 {
        t.ship.as_mut().unwrap().rows[0].state = ship::State::Pending;
        let t0 = Instant::now();
        code(&mut t, KeyCode::Enter);
        assert!(wait(&mut t, |t| matches!(
            state(t, ship::Step::Tests),
            ship::State::Ok(_)
        )));
        total += t0.elapsed();
    }
    let step = total / 20;
    println!(
        "PROBE ship step (Enter -> `just test` ok merged, mean of 20): {step:?} per step, \
         {direct:?} for the process alone, overhead {:?} (budget: a few ms)",
        step.saturating_sub(direct)
    );
    let _ = std::fs::remove_dir_all(&fx.root);
}

/// A ready PR review (#7, head `h`) of `a.txt` in the fixture repo, put
/// straight into the tab (no `gh` to resolve a range).
fn pr_review(t: &mut GitTab) {
    let mut ui = ReviewUi::new(
        ReviewTarget::Range {
            base: "b".into(),
            head: "h".into(),
            pr: Some(PrRef {
                number: 7,
                base_ref: "main".into(),
                head_oid: "h".into(),
            }),
        },
        99,
        None,
    );
    ui.apply_listing(Listing {
        files: vec![FileEntry {
            status: 'M',
            path: "a.txt".into(),
            old_path: None,
            added: Some(1),
            deleted: Some(0),
            binary: false,
            old: review::model::Side::Blob("o".into()),
            new: review::model::Side::Blob("n".into()),
            old_mode: "100644".into(),
            new_mode: "100644".into(),
        }],
        viewed: None,
        range: None,
    });
    let _ = ui.take_wanted();
    let d = FileDiff::compute(Arc::from("one\n"), Arc::from("one\ntwo\n"));
    ui.merge_diffs(vec![(0, 0, Ok(Arc::new(d)))]);
    t.review = Some(ui);
}

/// Move the review cursor onto the row showing `text`.
fn review_to(t: &mut GitTab, text: &str) {
    for c in format!("/{text}").chars() {
        press(t, c);
    }
    code(t, KeyCode::Enter);
}

/// Type `body` below the template in the open editor and `:wq`.
fn write_body(t: &mut GitTab, body: &str) {
    code(t, KeyCode::Esc);
    press(t, 'G');
    press(t, 'o');
    for c in body.chars() {
        press(t, c);
    }
    ex(t, ":wq");
}

/// Plan test 3: `R` / `C` build the `gh pr review` argv; `c` with
/// `send: now` posts one comment with path / line / side / commit_id;
/// drafts batch into one review with the event; `x` posts the GraphQL
/// mutation; resolved threads are dimmed; `o` runs `gh pr view --web`.
#[test]
fn review_writes_go_through_gh() {
    let Some(fx) = Fixture::new("review") else {
        return;
    };
    let mut t = fx.tab();
    pr_review(&mut t);
    // The PR pane's own `gh pr list` lands whenever it likes: skip it.
    let calls = |fx: &Fixture| -> Vec<String> {
        fx.log("gh.log")
            .lines()
            .filter(|l| !l.starts_with("pr list"))
            .map(str::to_string)
            .collect()
    };
    let gh_line = |fx: &Fixture, n: usize| calls(fx).get(n).cloned();
    let gh_lines = |fx: &Fixture| calls(fx).len();
    let n0 = gh_lines(&fx);

    // `R` without drafts: `gh pr review 7 --request-changes --body-file`.
    press(&mut t, 'R');
    assert!(t.body_modal.is_some());
    write_body(&mut t, "please fix");
    assert!(wait(&mut t, |_| gh_lines(&fx) > n0));
    let l = gh_line(&fx, n0).unwrap();
    assert!(
        l.starts_with("pr review 7 --request-changes --body-file "),
        "{l}"
    );
    assert_eq!(fx.log("gh.body").trim(), "please fix");
    assert!(settle(&mut t));
    // `C`: `--comment`; `:q` on the untouched template sends nothing.
    press(&mut t, 'C');
    ex(&mut t, ":q");
    assert!(settle(&mut t));
    assert_eq!(gh_lines(&fx), n0 + 1, ":q sent nothing");
    press(&mut t, 'C');
    write_body(&mut t, "fyi");
    assert!(wait(&mut t, |_| gh_lines(&fx) > n0 + 1));
    assert!(
        gh_line(&fx, n0 + 1)
            .unwrap()
            .starts_with("pr review 7 --comment --body-file ")
    );
    assert!(settle(&mut t));

    // `c` with `send: now`: one comment, posted at once.
    review_to(&mut t, "two");
    press(&mut t, 'c');
    {
        let m = t.body_modal.as_mut().unwrap();
        let text = m.buffer.text().replace("send: draft", "send: now");
        let path = m.buffer.path.clone();
        m.buffer.replace(path, text, None);
    }
    write_body(&mut t, "nit");
    assert!(wait(&mut t, |_| gh_lines(&fx) > n0 + 2));
    let l = gh_line(&fx, n0 + 2).unwrap();
    assert_eq!(
        l,
        "api -X POST repos/{owner}/{repo}/pulls/7/comments -f body=nit -f path=a.txt -F line=2 -f side=RIGHT -f commit_id=h"
    );
    assert!(t.review.as_ref().unwrap().drafts.is_empty());
    assert!(settle(&mut t));

    // `V` + `c` twice as drafts, `s` prefills the fence, then `A` sends
    // one review carrying both.
    review_to(&mut t, "one");
    press(&mut t, 'V');
    press(&mut t, 'j');
    press(&mut t, 'c');
    write_body(&mut t, "both lines");
    review_to(&mut t, "two");
    press(&mut t, 's');
    let text = t.body_modal.as_ref().unwrap().buffer.text();
    assert!(text.contains("```suggestion\ntwo\n```"), "{text}");
    ex(&mut t, ":wq");
    let ui = t.review.as_ref().unwrap();
    assert_eq!(ui.drafts.len(), 2);
    assert_eq!(ui.drafts[0].anchor.start, Some((CSide::Right, 1)));
    assert_eq!(t.pr_drafts[&7].len(), 2, "kept per PR for the session");
    assert!(screen(&mut t).contains("[draft]"));
    press(&mut t, 'A');
    write_body(&mut t, "lgtm");
    assert!(wait(&mut t, |_| gh_lines(&fx) > n0 + 3));
    let l = gh_line(&fx, n0 + 3).unwrap();
    assert!(
        l.starts_with("api -X POST repos/{owner}/{repo}/pulls/7/reviews --input "),
        "{l}"
    );
    let v: serde_json::Value = serde_json::from_str(&fx.log("gh.input")).unwrap();
    assert_eq!(v["event"], "APPROVE");
    assert_eq!(v["commit_id"], "h");
    assert_eq!(v["body"], "lgtm");
    let c = v["comments"].as_array().unwrap();
    assert_eq!(c.len(), 2);
    assert_eq!(
        (c[0]["line"].as_u64(), c[0]["start_line"].as_u64()),
        (Some(2), Some(1))
    );
    assert!(c[1]["body"].as_str().unwrap().starts_with("```suggestion"));
    assert!(
        wait(&mut t, |t| t.review.as_ref().unwrap().drafts.is_empty()),
        "drafts spent"
    );
    assert!(!t.pr_drafts.contains_key(&7));
    assert!(settle(&mut t));
    t.review = None;

    // Threads: `x` resolves through GraphQL; a resolved one is dimmed.
    let comment = |id: u64| crate::git::cmd::PrReviewComment {
        id,
        in_reply_to: None,
        path: "a.txt".into(),
        position: Some(1),
        diff_hunk: String::new(),
        body: "b".into(),
        user: crate::git::cmd::PrReviewUser { login: "u".into() },
        created_at: format!("2026-01-0{id}"),
    };
    let mut threads = group_review_threads(vec![comment(1), comment(2)]);
    threads[0].thread_id = Some("PRRT_1".into());
    threads[1].thread_id = Some("PRRT_2".into());
    threads[1].resolved = true;
    t.prs = Some(PrUi {
        mode: PrMode::Threads(PrThreadsState {
            number: 7,
            threads,
            cursor: 0,
        }),
        list: Vec::new(),
        cursor: 0,
        detail: None,
        last_error: None,
    });
    let buf = screen_buf(&mut t);
    let (y, x) = find_cell(&buf, "[resolved]");
    assert!(buf[(x, y)].modifier.contains(Modifier::DIM) || buf[(x, y)].fg == Color::DarkGray);
    let resolved_row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
    let (ry, rx) = find_cell(&buf, "a.txt:1 @u [resolved]");
    assert_eq!(ry, y, "{resolved_row}");
    assert!(buf[(rx, ry)].modifier.contains(Modifier::DIM));
    press(&mut t, 'x');
    assert!(wait(&mut t, |_| gh_lines(&fx) > n0 + 4));
    let l = gh_line(&fx, n0 + 4).unwrap();
    assert!(l.starts_with("api graphql -f query=mutation"), "{l}");
    assert!(l.contains("resolveReviewThread(input: {threadId: $id})") && !l.contains("unresolve"));
    assert!(l.ends_with("-f id=PRRT_1"), "{l}");
    assert!(settle(&mut t));

    // `o`: the browser, from the threads view and the PRs pane.
    t.prs = Some(PrUi {
        mode: PrMode::Threads(PrThreadsState {
            number: 7,
            threads: Vec::new(),
            cursor: 0,
        }),
        list: Vec::new(),
        cursor: 0,
        detail: None,
        last_error: None,
    });
    press(&mut t, 'o');
    assert!(wait(&mut t, |t| t
        .last_status_msg
        .as_deref()
        .is_some_and(|m| m.contains("opened in the browser"))));
    assert!(fx.log("gh.log").lines().any(|l| l == "pr view 7 --web"));
    let _ = std::fs::remove_dir_all(&fx.root);
}

/// `n` (PRs pane or the `H` popup) opens the review of the branch
/// against its base, titled with both branches and the commit count;
/// `p` there writes the PR: the template lists the commits, `:wq` runs
/// `gh pr create --head --base`, closes the review and puts the URL on
/// the footer. A branch with nothing over its base and a detached HEAD
/// say so and open no review.
#[test]
fn a_pr_is_created_from_the_review_of_its_branch() {
    let Some(fx) = Fixture::new("prcreate") else {
        return;
    };
    let mut t = fx.tab();
    let footer = |t: &GitTab| t.last_status_msg.clone().unwrap_or_default();

    // `feat` is `main`: nothing to create.
    t.set_focus(Pane::Prs);
    press(&mut t, 'n');
    assert!(settle(&mut t));
    assert!(t.review.is_none());
    assert!(footer(&t).contains("nothing to create"), "{}", footer(&t));

    // `feature`: two commits over `main`.
    git(&fx.repo, &["checkout", "-q", "-b", "feature"]).expect("branch");
    git(&fx.repo, &["commit", "-qam", "first subject"]).expect("commit");
    std::fs::write(fx.repo.join("b.txt"), "b\n").unwrap();
    git(&fx.repo, &["add", "b.txt"]).expect("add");
    git(&fx.repo, &["commit", "-qm", "second subject"]).expect("commit");
    t.dispatch(GitOp::Refresh);
    assert!(settle(&mut t));

    press(&mut t, 'H');
    assert!(wait(&mut t, |t| t
        .prs
        .as_ref()
        .is_some_and(|p| matches!(p.mode, PrMode::List))));
    press(&mut t, 'n');
    assert!(wait(&mut t, |t| t
        .review
        .as_ref()
        .is_some_and(|u| u.phase == review::Phase::Ready)));
    assert!(t.prs.is_none(), "the popup closed");
    let ui = t.review.as_ref().unwrap();
    assert!(
        matches!(&ui.target, ReviewTarget::Range { base, pr: None, .. } if !base.is_empty()),
        "{:?}",
        ui.target
    );
    let files: Vec<String> = ui
        .doc
        .sections
        .iter()
        .map(|s| s.entry.path.clone())
        .collect();
    assert_eq!(files, ["a.txt", "b.txt"]);
    let s = screen(&mut t);
    assert!(s.contains("PR from feature into main (2 commits)"), "{s}");
    assert!(
        s.contains("p write the PR") || s.contains("p writes the PR"),
        "{s}"
    );

    // `p` then `:q!`: back on the review, nothing created.
    press(&mut t, 'p');
    assert!(t.body_modal.is_some());
    assert!(wait(&mut t, drafted), "the first PR draft");
    ex(&mut t, ":q!");
    assert!(t.body_modal.is_none());
    let ui = t.review.as_ref().expect("still on the review");
    assert_eq!(ui.message.as_deref(), Some("PR create aborted"));
    assert!(!fx.log("gh.log").contains("pr create"));

    // `p`: the editor, the template naming base, head and both commits.
    press(&mut t, 'p');
    let text = t.body_modal.as_ref().expect("the editor").buffer.text();
    assert!(
        text.starts_with("# Merging into: main\n# From branch:  feature\n# Commits:\n#   "),
        "{text}"
    );
    let first = text.find(" first subject\n").expect("first subject");
    let second = text.find(" second subject\n").expect("second subject");
    assert!(first < second, "oldest first: {text}");
    assert!(wait(&mut t, drafted), "the PR draft");
    {
        // The echo agent says back what it got: the new system prompt and
        // a prompt over the review's range, built from the diff.
        let text = t.body_modal.as_ref().unwrap().buffer.text();
        assert!(text.contains("Notes for reviewers:"), "{text}");
        assert!(text.contains("merging `feature` into `main`"), "{text}");
        assert!(text.contains("=== DIFF (2 of 2 files"), "{text}");
        assert!(text.contains("+++ b/b.txt"), "{text}");
        let subjects = text.split("=== COMMIT SUBJECTS").nth(1).unwrap_or("");
        assert!(
            subjects.contains(" first subject") && subjects.contains(" second subject"),
            "{text}"
        );
    }
    {
        let m = t.body_modal.as_mut().unwrap();
        let text = m.buffer.text();
        let end = text.find("\n\n").expect("the preamble") + 2;
        let new = format!("{}My PR title\n\nThe body.\n", &text[..end]);
        let path = m.buffer.path.clone();
        m.buffer.replace(path, new, None);
    }
    ex(&mut t, ":wq");
    let create = fx
        .log("gh.log")
        .lines()
        .find(|l| l.starts_with("pr create"))
        .map(str::to_string)
        .expect("gh pr create ran");
    assert!(
        create.starts_with("pr create --title My PR title --body-file ")
            && create.ends_with(" --head feature --base main"),
        "{create}"
    );
    assert_eq!(fx.log("gh.body").trim(), "The body.", "no # lines");
    assert!(t.review.is_none(), "the review closed");
    assert!(
        footer(&t).contains("https://github.com/o/r/pull/9"),
        "{}",
        footer(&t)
    );
    assert!(settle(&mut t));

    // A detached HEAD: said, no review.
    git(&fx.repo, &["checkout", "-q", "--detach"]).expect("detach");
    t.set_focus(Pane::Prs);
    press(&mut t, 'n');
    assert!(settle(&mut t));
    assert!(t.review.is_none());
    assert!(footer(&t).contains("HEAD is detached"), "{}", footer(&t));
}

thread_local! {
    /// What [`recording_clipboard`] was handed, on this test's thread
    /// (the tab copies from `handle_event` / `poll`, never a worker).
    static COPIED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A clipboard that records instead of touching the real one.
fn recording_clipboard(text: &str) -> Result<(), String> {
    COPIED.with(|c| c.borrow_mut().push(text.to_string()));
    Ok(())
}

fn copied() -> Vec<String> {
    COPIED.with(|c| c.borrow().clone())
}

const PR_123: &str = "https://github.com/o/r/pull/123";

/// The fixture's `gh`, but `pr create` warns first (on both streams)
/// and answers PR 123.
fn gh_that_warns(fx: &Fixture) {
    let r = fx.root.display();
    script(
        &fx.root.join("bin").join("gh"),
        &format!(
            "#!/bin/sh\necho \"$*\" >> {r}/gh.log\n\
             case \"$1 $2\" in\n\
             'pr create') echo 'Warning: 1 uncommitted change' >&2;\
             echo 'Warning: 1 uncommitted change';\
             echo 'Creating pull request for feat into main in o/r'; echo;\
             echo {PR_123};;\n\
             'pr list') echo '[]';;\n\
             *) echo '{{}}';;\n\
             esac\n"
        ),
    );
}

/// The PR editor's `:wq` as `finalize_pr_action` sees it: the create
/// template written with a title and a body.
fn create_from_editor(t: &mut GitTab, fx: &Fixture) {
    let body_file = fx.repo.join(".git").join("KLUDGE_PR_CREATE.md");
    std::fs::write(
        &body_file,
        "# Merging into: main\n# From branch:  feat\n\nMy title\n\nThe body.\n",
    )
    .unwrap();
    t.finalize_pr_action(PendingPrAction {
        kind: PrActionKind::Create,
        number: 0,
        body_file,
        in_reply_to_id: None,
    });
}

/// `gh pr create` succeeds: the URL (its last `https://` line, after
/// gh's warnings) goes on the clipboard and the footer says so.
#[test]
fn a_created_pr_url_is_copied_and_the_status_says_so() {
    let Some(fx) = Fixture::new("prcopy") else {
        return;
    };
    gh_that_warns(&fx);
    let mut t = fx.tab();
    t.clipboard = recording_clipboard;
    create_from_editor(&mut t, &fx);
    assert!(
        fx.log("gh.log").lines().any(|l| l.starts_with("pr create")),
        "gh pr create ran"
    );
    assert_eq!(copied(), [PR_123]);
    assert_eq!(t.last_copied.as_deref(), Some(PR_123));
    assert_eq!(
        t.last_status_msg.as_deref(),
        Some("PR #123 created: https://github.com/o/r/pull/123 (copied)")
    );
    assert!(t.last_error.is_none() && t.error_ui.is_none());
    assert!(settle(&mut t));
    let _ = std::fs::remove_dir_all(&fx.root);
}

/// A clipboard that fails never fails the create: the URL stays on the
/// footer with the reason, and no error is recorded.
#[test]
fn a_failed_copy_keeps_the_url_and_the_create_succeeds() {
    let Some(fx) = Fixture::new("prcopyfail") else {
        return;
    };
    gh_that_warns(&fx);
    let mut t = fx.tab();
    t.clipboard = |_| Err("clipboard: no display".into());
    create_from_editor(&mut t, &fx);
    assert_eq!(
        t.last_status_msg.as_deref(),
        Some("PR #123 created: https://github.com/o/r/pull/123 (copy failed: no display)")
    );
    assert!(t.last_copied.is_none());
    assert!(t.last_error.is_none() && t.error_ui.is_none());
    assert!(
        !fx.repo.join(".git/KLUDGE_PR_CREATE.md").exists(),
        "cleaned up"
    );
    assert!(settle(&mut t));
    let _ = std::fs::remove_dir_all(&fx.root);
}

/// The ship pipeline's PR step copies its URL too (gh's stderr warning
/// is in the streamed output; the URL is still its last https line),
/// and `y` still copies it again.
#[test]
fn the_ship_pipeline_copies_its_pr_url_too() {
    let Some(fx) = Fixture::new("shipcopy") else {
        return;
    };
    gh_that_warns(&fx);
    let mut t = fx.tab();
    t.clipboard = recording_clipboard;
    t.ship = Some(ship::Pipeline::new(
        7,
        fx.repo.clone(),
        vec!["a.txt".into()],
        kludge_tab_api::ShipThrough::Pr,
    ));
    t.ship_open = true;
    let body_file = fx.repo.join(".git").join("KLUDGE_SHIP_PR.md");
    let opened = Opened::write(&body_file, "# Merging into: main\n".into()).unwrap();
    std::fs::write(
        &body_file,
        "# Merging into: main\n# From branch:  feat\n\nShip title\n\nThe body.\n",
    )
    .unwrap();
    t.finalize_ship_pr(body_file, opened, "main".into(), "feat".into());
    assert!(wait(&mut t, |t| matches!(
        state(t, ship::Step::Pr),
        ship::State::Ok(_)
    )));
    let p = t.ship.as_ref().unwrap();
    assert_eq!(p.pr_url.as_deref(), Some(PR_123));
    assert_eq!(
        p.message.as_deref(),
        Some("PR #123 created: https://github.com/o/r/pull/123 (copied)")
    );
    assert_eq!(copied(), [PR_123]);
    press(&mut t, 'y');
    assert_eq!(copied(), [PR_123, PR_123], "y copies it again");
    assert!(settle(&mut t));
    let _ = std::fs::remove_dir_all(&fx.root);
}

fn screen_buf(t: &mut GitTab) -> ratatui::buffer::Buffer {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    term.draw(|f| t.render(f, f.area())).unwrap();
    term.backend().buffer().clone()
}

fn screen(t: &mut GitTab) -> String {
    let buf = screen_buf(t);
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                + "\n"
        })
        .collect()
}

/// `(row, column)` where `needle` starts on screen.
fn find_cell(buf: &ratatui::buffer::Buffer, needle: &str) -> (u16, u16) {
    for y in 0..buf.area.height {
        let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
        if let Some(i) = row.find(needle) {
            return (y, row[..i].chars().count() as u16);
        }
    }
    panic!("{needle} not on screen");
}

/// Plan test 4: the pipeline (every state, a stop) and the draft
/// markers draw only ASCII and box drawing; no key is Ctrl / Alt.
#[test]
fn the_pipeline_and_markers_are_ascii() {
    let Some(fx) = Fixture::new("glyphs") else {
        return;
    };
    let mut t = fx.tab();
    t.ship_pipeline(&[], kludge_tab_api::ShipThrough::Pr, false);
    {
        let p = t.ship.as_mut().unwrap();
        p.commands = Some(ship::Commands {
            test: vec!["just".into(), "test".into()],
            ..Default::default()
        });
        p.start(ship::Step::Tests);
        p.push_output(ship::Step::Tests, "test result: ok".into());
        p.finish(ship::Step::Tests, true);
        p.start(ship::Step::Format);
        p.finish(ship::Step::Format, false);
        p.skip(ship::Step::PreCommit, "no command");
        p.start(ship::Step::Stage);
        p.stop = Some(ship::Stop::Push {
            remote: "origin".into(),
            branch: "feat".into(),
            set_upstream: true,
        });
    }
    let mut screens = vec![screen(&mut t)];
    t.ship.as_mut().unwrap().stop = None;
    t.ship.as_mut().unwrap().focus = ship::Focus::Output;
    screens.push(screen(&mut t));
    t.ship_open = false;
    pr_review(&mut t);
    t.review.as_mut().unwrap().set_drafts(vec![DraftComment {
        anchor: Anchor {
            path: "a.txt".into(),
            side: CSide::Right,
            line: 2,
            start: None,
        },
        body: "x".into(),
    }]);
    screens.push(screen(&mut t));
    for s in &screens {
        for ch in s.chars() {
            let ok = ch.is_ascii() || ('\u{2500}'..='\u{259F}').contains(&ch);
            assert!(ok, "{ch:?} in\n{s}");
        }
    }
    assert!(
        screens[0].contains("push feat to origin (-u: new branch)?"),
        "{}",
        screens[0]
    );
    assert!(screens[2].contains("[draft]"));
    for (k, _, _) in crate::help::GIT_TABLES.iter().flat_map(|t| t.keys) {
        let l = k.to_lowercase();
        assert!(
            !l.contains("ctrl") && !l.contains("alt") && !l.contains("c-"),
            "{k}"
        );
        assert!(!k.contains("Space"), "{k}");
    }
    let _ = std::fs::remove_dir_all(&fx.root);
}
