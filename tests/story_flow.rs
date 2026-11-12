//! The story flow, driven headlessly through the Story and Agent tabs:
//! repos (a local model's suggestion, against `issei fake ollama`) →
//! the four planning questions, all required → the plan file, shown and
//! edited in the Agent tab → "the agent has not started — press s" →
//! `s` starts the agent. No git anywhere: the fixture copies are plain
//! directories. Also the story text edited in the tab, a fetch that
//! asks before replacing an edit, and `b` (kludge's Git tab).

use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use issei::{
    config::Config,
    db::Db,
    detect,
    model::{Story, StoryRepo, StoryState},
    tui::{
        EventBus, KeyOutcome, Theme, UiEvent, View,
        engine::Engine,
        msg::{ConfirmId, Msg, PickId, PromptId},
        views::{
            AGENT, agent::AgentView, pickup::NOT_STARTED, stories::StoryTab, story::StoryView,
        },
        workspace::{Shared, Workspace},
    },
    work::{WorkEvent, jira::Fetched, plan, session::Stage},
};
use ratatui::{Terminal, backend::TestBackend};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

/// Type `s` into `v`; `\n` is Enter.
fn type_str(v: &mut dyn View<Msg>, s: &str) {
    for c in s.chars() {
        v.on_key(if c == '\n' {
            code(KeyCode::Enter)
        } else {
            key(c)
        });
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dest = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dest);
        } else {
            std::fs::copy(e.path(), dest).unwrap();
        }
    }
}

fn frame(view: &mut dyn View<Msg>, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| view.render(f, f.area(), &Theme::default()))
        .unwrap();
    let buf = term.backend().buffer();
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The whole chat, unwrapped (what the store keeps).
fn chat(ws: &Shared) -> String {
    ws.borrow()
        .agent
        .as_ref()
        .map(|a| {
            a.chat
                .iter()
                .map(|l| l.text.clone())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

fn notice(ws: &Shared) -> String {
    ws.borrow().notice.clone().unwrap_or_default()
}

/// A store with fixture copies under `tmp` (named by `names`) onboarded
/// as projects: a repo root is its project's root, so a plan file must
/// land in a temp dir, never in tests/fixtures. No `.git` anywhere.
fn workspace(tmp: &Path, names: &[&str]) -> (Shared, Vec<PathBuf>) {
    let db = Db::open(&tmp.join("store")).unwrap();
    let mut roots = Vec::new();
    for n in names {
        copy_dir(&fixture("node-single"), &tmp.join(n));
        // Onboarding stores the canonical root (macOS: /private/var).
        let root = tmp.join(n).canonicalize().unwrap();
        let draft = detect::scan(&root, &Config::default()).unwrap();
        issei::onboard::onboard(&db, draft).unwrap();
        roots.push(root);
    }
    let ws = Workspace::with_db(db).unwrap().shared();
    {
        let mut w = ws.borrow_mut();
        // No test reaches the user's kludge store or model servers.
        w.cfg.work.kludge_db = tmp.join("none.db").display().to_string();
        w.cfg.work.local_servers = vec!["dead=http://127.0.0.1:1".into()];
        w.cfg.work.agent = "local".into();
    }
    (ws, roots)
}

fn slug_of(ws: &Shared, root: &Path) -> String {
    ws.borrow()
        .projects
        .iter()
        .find(|p| p.root == root)
        .unwrap()
        .slug
        .clone()
}

/// A stored story with its text (and `repos` from the stored projects).
fn story(ws: &Shared, key_: &str, summary: &str, description: &str, roots: &[&Path]) -> i64 {
    let mut s = Story::new(key_);
    s.summary = summary.into();
    s.description = description.into();
    for r in roots {
        let p = ws
            .borrow()
            .projects
            .iter()
            .find(|p| p.root == *r)
            .cloned()
            .unwrap();
        s.repos.push(StoryRepo {
            project_id: p.id.unwrap(),
            slug: p.slug,
            root: p.root,
            branch: None,
        });
    }
    let mut w = ws.borrow_mut();
    w.db.insert_story(&mut s).unwrap();
    w.reload().unwrap();
    let i = w.stories.iter().position(|x| x.key == key_).unwrap();
    w.select_story(i);
    w.wside.focus = false;
    s.id.unwrap()
}

fn tabs(ws: &Shared, bus: &EventBus<Msg>) -> (StoryTab, StoryTab) {
    let story = StoryTab::new(
        ws.clone(),
        bus.sender(),
        Box::new(StoryView::new(ws.clone(), bus.sender())),
        true,
    );
    let agent = StoryTab::new(
        ws.clone(),
        bus.sender(),
        Box::new(AgentView::new(ws.clone(), bus.sender())),
        false,
    );
    (story, agent)
}

/// Every `App(Msg)` on the bus to both tabs, as the shell would.
fn both(bus: &EventBus<Msg>, a: &mut dyn View<Msg>, b: &mut dyn View<Msg>) {
    while let Some(ev) = bus.try_recv() {
        if let UiEvent::App(m) = ev {
            a.on_msg(&m);
            b.on_msg(&m);
        }
    }
}

/// Pump until `done`, for messages an engine posts from its threads.
fn until(
    bus: &EventBus<Msg>,
    a: &mut dyn View<Msg>,
    b: &mut dyn View<Msg>,
    what: &str,
    mut done: impl FnMut(&mut dyn View<Msg>, &mut dyn View<Msg>) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        both(bus, a, b);
        if done(a, b) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `issei fake ollama` on a free port.
struct Fake {
    child: Child,
    url: String,
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn fake_ollama() -> Fake {
    let mut child = Command::new(env!("CARGO_BIN_EXE_issei"))
        .args(["fake", "ollama", "--port", "0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("fake server");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = line.trim().rsplit(' ').next().unwrap().to_string();
    Fake {
        child,
        url: format!("http://127.0.0.1:{port}"),
    }
}

/// The whole flow with an engine: a suggestion from the fake model,
/// accepted with Enter → four required answers (an empty one asked
/// again) → the plan written by the engine and shown → the one "not
/// started" line → `s` starts the local agent on it, which writes a
/// file through its tool.
#[test]
fn a_local_model_suggests_the_repos_then_questions_plan_and_s_start_the_agent() {
    let tmp = tempfile::tempdir().unwrap();
    let (ws, roots) = workspace(tmp.path(), &["apiserver", "web"]);
    let api = slug_of(&ws, &roots[0]);
    let web = slug_of(&ws, &roots[1]);
    assert_ne!(api, web);
    let fake = fake_ollama();
    let bus: EventBus<Msg> = EventBus::new();
    {
        let mut w = ws.borrow_mut();
        w.cfg.work.local_servers = vec![format!("fake={}", fake.url)];
        w.cfg.work.auto_approve = true;
        w.engine = Some(Engine::start(bus.sender(), tmp.path().join("store")).unwrap());
    }
    let sid = story(
        &ws,
        "DEMO-1",
        "Add a palindrome check",
        &format!("POST /text/palindrome in the {api} service."),
        &[],
    );
    let (mut tab, mut agent) = tabs(&ws, &bus);
    // s: the Agent tab, its chat asking for repos; the model is asked.
    assert!(matches!(tab.on_key(key('s')), KeyOutcome::Goto(AGENT)));
    until(&bus, &mut tab, &mut agent, "the suggestion", |_, _| {
        chat(&ws).contains("suggested:")
    });
    assert!(agent.captures_input(), "the chat is ready to type");
    assert_eq!(agent.take_goto(), Some(AGENT));
    let text = chat(&ws);
    assert!(
        text.contains(&format!(
            "suggested: {api} — Enter accepts, or type project names / dirs / URLs"
        )),
        "{text}"
    );
    assert!(
        !text.contains("ghost-repo"),
        "an unknown slug is dropped: {text}"
    );
    let screen = frame(&mut agent, 140, 40);
    assert!(screen.contains("step 1 of 4"), "{screen}");
    // Enter accepts it; the first question follows.
    agent.on_key(code(KeyCode::Enter));
    both(&bus, &mut tab, &mut agent);
    let s = ws.borrow().db.get_story("DEMO-1").unwrap().unwrap();
    assert_eq!(
        s.repos.iter().map(|r| r.slug.clone()).collect::<Vec<_>>(),
        vec![api.clone()]
    );
    assert_eq!(ws.borrow().agent.as_ref().unwrap().intake_q, Some(0));
    // An empty answer asks the same question again, with a hint.
    agent.on_key(code(KeyCode::Enter));
    assert_eq!(ws.borrow().agent.as_ref().unwrap().intake_q, Some(0));
    assert!(
        chat(&ws).contains("This one needs an answer"),
        "{}",
        chat(&ws)
    );
    for a in [
        "the endpoint answers true for racecar\n",
        "app/services/text.py\n",
        "the schema\n",
        "npm test\n",
    ] {
        type_str(&mut agent, a);
        both(&bus, &mut tab, &mut agent);
    }
    // The engine writes the plan; the Agent tab shows it.
    until(&bus, &mut tab, &mut agent, "the plan", |_, b| {
        b.take_goto() == Some(AGENT)
    });
    let path = plan::path(&roots[0], "DEMO-1");
    let doc = std::fs::read_to_string(&path).unwrap();
    assert!(
        doc.contains("**Done when:** the endpoint answers true"),
        "{doc}"
    );
    assert!(!doc.contains("feature branch"), "{doc}");
    let screen = frame(&mut agent, 140, 40);
    assert!(
        screen.contains("# DEMO-1: Add a palindrome check"),
        "{screen}"
    );
    assert!(screen.contains(NOT_STARTED), "{screen}");
    assert_eq!(
        ws.borrow().db.get_story("DEMO-1").unwrap().unwrap().state,
        StoryState::Prepared
    );
    // s: the agent starts on the plan as it is on disk.
    assert!(!agent.captures_input());
    agent.on_key(key('s'));
    let made = roots[0].join("ISSEI_FAKE.txt");
    until(&bus, &mut tab, &mut agent, "the agent's turn", |_, _| {
        made.is_file()
            && ws
                .borrow()
                .agent
                .as_ref()
                .is_some_and(|a| a.turns > 0 && !a.busy)
    });
    assert_eq!(
        std::fs::read_to_string(&made).unwrap(),
        "hello from the fake model\n"
    );
    {
        let w = ws.borrow();
        let a = w.agent.as_ref().unwrap();
        assert_eq!(a.stage, Stage::Agent);
        assert!(
            a.chat
                .iter()
                .any(|l| l.text.contains("sent DEMO-1: .issei/DEMO-1.md"))
        );
    }
    assert_eq!(
        ws.borrow().db.get_story("DEMO-1").unwrap().unwrap().state,
        StoryState::Working
    );
    // Shut down: the agent, then the engine.
    if let Some(a) = ws.borrow_mut().agent.as_mut() {
        a.stop();
    }
    let engine = ws.borrow_mut().engine.take().unwrap();
    engine.shutdown(Duration::from_secs(2));
    let _ = sid;
}

/// No model answering: one plain line, and the repos are typed.
#[test]
fn no_local_model_means_no_suggestion_in_one_plain_line() {
    let tmp = tempfile::tempdir().unwrap();
    let (ws, _roots) = workspace(tmp.path(), &["apiserver"]);
    let bus: EventBus<Msg> = EventBus::new();
    ws.borrow_mut().engine = Some(Engine::start(bus.sender(), tmp.path().join("store")).unwrap());
    story(&ws, "DEMO-2", "Something", "Text.", &[]);
    let (mut tab, mut agent) = tabs(&ws, &bus);
    tab.on_key(key('s'));
    until(
        &bus,
        &mut tab,
        &mut agent,
        "the no-suggestion line",
        |_, _| chat(&ws).contains("no repo suggestion"),
    );
    let text = chat(&ws);
    assert!(
        text.contains(
            "no repo suggestion (no local model answered); type project names / dirs / URLs"
        ),
        "{text}"
    );
    assert!(!text.contains("error"), "{text}");
    // An empty line without a suggestion or repos is refused.
    agent.on_key(code(KeyCode::Enter));
    assert!(notice(&ws).contains("no repos yet"), "{}", notice(&ws));
    let engine = ws.borrow_mut().engine.take().unwrap();
    engine.shutdown(Duration::from_secs(2));
}

/// Without an engine (headless): a story written in the tab is picked
/// up, the repos typed, the questions answered (all required), the plan
/// written by terms and shown, then `s` starts the agent.
#[test]
fn a_story_written_here_goes_through_repos_questions_and_the_plan() {
    let tmp = tempfile::tempdir().unwrap();
    let (ws, roots) = workspace(tmp.path(), &["payments"]);
    let slug = slug_of(&ws, &roots[0]);
    let bus: EventBus<Msg> = EventBus::new();
    let (mut tab, mut agent) = tabs(&ws, &bus);
    // n: a key, then its text in the tab; Esc saves and picks it up.
    tab.on_key(key('n'));
    tab.on_msg(&Msg::Prompt(PromptId::NewStoryKey, Some("PAY-3".into())));
    both(&bus, &mut tab, &mut agent);
    assert!(tab.captures_input());
    type_str(&mut tab, "Refunds\n\nMoney back.");
    tab.on_key(code(KeyCode::Esc));
    assert!(notice(&ws).contains("story saved") || chat(&ws).contains("PAY-3"));
    let s = ws.borrow().db.get_story("PAY-3").unwrap().unwrap();
    assert_eq!(
        (s.summary.as_str(), s.description.as_str()),
        ("Refunds", "Money back.")
    );
    both(&bus, &mut tab, &mut agent);
    assert!(agent.captures_input(), "the chat is ready to type");
    assert_eq!(agent.take_goto(), Some(AGENT));
    let screen = frame(&mut agent, 140, 40);
    assert!(screen.contains("picking up PAY-3"), "{screen}");
    assert!(screen.contains("Which repos"), "{screen}");
    // A stored project by name; a bad path is said so; a note is kept.
    type_str(&mut agent, &format!("{slug}\n"));
    type_str(&mut agent, "/nonexistent/dir\n");
    type_str(&mut agent, "keep the ledger format\n");
    both(&bus, &mut tab, &mut agent);
    let s = ws.borrow().db.get_story("PAY-3").unwrap().unwrap();
    assert_eq!(s.repos.len(), 1);
    assert_eq!(s.notes.trim(), "keep the ledger format");
    assert!(chat(&ws).contains("is not a directory"));
    // An empty line: the questions, each one required.
    agent.on_key(code(KeyCode::Enter));
    let screen = frame(&mut agent, 140, 40);
    assert!(screen.contains("1 of 4: What should be true"), "{screen}");
    assert!(screen.contains("step 2 of 4"), "{screen}");
    agent.on_key(code(KeyCode::Enter));
    assert!(
        chat(&ws).contains("This one needs an answer (e.g."),
        "{}",
        chat(&ws)
    );
    assert_eq!(ws.borrow().agent.as_ref().unwrap().intake_q, Some(0));
    type_str(&mut agent, "the ledger shows the refund\n");
    assert_eq!(ws.borrow().agent.as_ref().unwrap().intake_q, Some(1));
    // `s` while a question is open asks it again (no skipping).
    agent.on_key(code(KeyCode::Esc));
    agent.on_key(key('s'));
    assert_eq!(ws.borrow().agent.as_ref().unwrap().intake_q, Some(1));
    assert!(agent.captures_input(), "the chat types again");
    type_str(&mut agent, "src/pay\n");
    type_str(&mut agent, "nothing\n");
    type_str(&mut agent, "cargo test -p pay\n");
    both(&bus, &mut tab, &mut agent);
    // The plan is written (by terms, no engine) and shown.
    assert_eq!(agent.take_goto(), Some(AGENT));
    let path = plan::path(&roots[0], "PAY-3");
    let doc = std::fs::read_to_string(&path).unwrap();
    for want in [
        "# PAY-3: Refunds",
        &format!(
            "## Where the code is\n\n- {slug} — {}\n",
            roots[0].display()
        ),
        "Work in the repos as they are; never switch branches, commit or push unless asked.",
        "**Done when:** the ledger shows the refund",
        "**Verify with:** cargo test -p pay",
        "- keep the ledger format",
    ] {
        assert!(doc.contains(want), "missing {want:?} in:\n{doc}");
    }
    assert!(!doc.contains("feature branch"), "{doc}");
    // No git: nothing to exclude, nothing said about it.
    assert!(!roots[0].join(".git").exists());
    let screen = frame(&mut agent, 140, 40);
    assert!(screen.contains(".issei/PAY-3.md — e edits"), "{screen}");
    assert!(screen.contains(NOT_STARTED), "{screen}");
    let said = chat(&ws);
    assert!(
        !said.contains("branch") && !said.contains("uncommitted"),
        "{said}"
    );
    assert!(said.contains(NOT_STARTED));
    // s starts the agent on it (no engine here: the session is set up).
    agent.on_key(key('s'));
    let (first, label) = ws.borrow().agent.as_ref().unwrap().queued.clone().unwrap();
    assert!(
        first.starts_with("Your brief for PAY-3 is `.issei/PAY-3.md`"),
        "{first}"
    );
    assert!(label.contains("as you left it"), "{label}");
    assert_eq!(
        ws.borrow().db.get_story("PAY-3").unwrap().unwrap().state,
        StoryState::Working
    );
}

/// `w` writes the plan and the Agent tab shows it; `e` edits it in the
/// pane (digits and `q` are text there) and Esc saves; a second `w`
/// asks; `s` hands the agent the edited file. The exclude goes to the
/// repo the root sits in, above it.
#[test]
fn w_shows_the_plan_in_the_agent_tab_and_e_edits_it_in_place() {
    let tmp = tempfile::tempdir().unwrap();
    // The project sits below a repo's top (as ~/source/python/apiserver).
    std::fs::create_dir_all(tmp.path().join("mono/.git")).unwrap();
    let (ws, roots) = workspace(tmp.path(), &["mono/api"]);
    let sid = story(&ws, "PAY-7", "Refunds", "Money back.", &[&roots[0]]);
    let bus: EventBus<Msg> = EventBus::new();
    let (mut tab, mut agent) = tabs(&ws, &bus);
    assert!(matches!(tab.on_key(key('w')), KeyOutcome::Consumed));
    both(&bus, &mut tab, &mut agent);
    assert_eq!(agent.take_goto(), Some(AGENT));
    let path = plan::path(&roots[0], "PAY-7");
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("# PAY-7")
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("mono/.git/info/exclude")).unwrap(),
        ".issei/\n"
    );
    assert!(!roots[0].join(".git").exists());
    assert!(
        notice(&ws).contains(".issei/PAY-7.md written"),
        "{}",
        notice(&ws)
    );
    let screen = frame(&mut agent, 140, 40);
    assert!(screen.contains("# PAY-7: Refunds"), "{screen}");
    // e: editing; every printable key is text, Esc saves.
    agent.on_key(key('e'));
    assert!(agent.captures_input());
    type_str(&mut agent, "q1 hand-written step\n");
    let screen = frame(&mut agent, 140, 40);
    assert!(screen.contains("editing; Esc saves"), "{screen}");
    agent.on_key(code(KeyCode::Esc));
    assert!(!agent.captures_input());
    assert_eq!(notice(&ws), "saved .issei/PAY-7.md");
    let doc = std::fs::read_to_string(&path).unwrap();
    assert!(doc.starts_with("q1 hand-written step\n# PAY-7"), "{doc}");
    // The pane scrolls with the nav keys once it has the keyboard.
    agent.on_key(key('G'));
    agent.on_key(key('g'));
    // A second w asks; no shows it as it is.
    ws.borrow_mut().wside.focus = false;
    assert!(matches!(tab.on_key(key('w')), KeyOutcome::Overlay(_)));
    tab.on_msg(&Msg::Confirm(ConfirmId::OverwritePlan(sid), false));
    both(&bus, &mut tab, &mut agent);
    assert_eq!(agent.take_goto(), Some(AGENT));
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("hand-written")
    );
    // s with the questions unanswered asks them first.
    agent.on_key(key('s'));
    assert_eq!(ws.borrow().agent.as_ref().unwrap().intake_q, Some(0));
    {
        let w = ws.borrow();
        w.db.set_story_notes(
            sid,
            "done when: a\nwhere: b\ndo not touch: c\nverify with: d\n",
        )
        .unwrap();
    }
    ws.borrow_mut().reload().unwrap();
    agent.on_key(code(KeyCode::Esc));
    agent.on_key(key('s'));
    let (first, label) = ws.borrow().agent.as_ref().unwrap().queued.clone().unwrap();
    assert!(first.contains("hand-written step"), "{first}");
    assert!(label.contains(".issei/PAY-7.md (as you left it"), "{label}");
    // Yes rewrites from the story: the hand-written step is gone.
    ws.borrow_mut().agent = None;
    tab.on_msg(&Msg::Confirm(ConfirmId::OverwritePlan(sid), true));
    both(&bus, &mut tab, &mut agent);
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("hand-written")
    );
}

/// `e` edits the story's text in the tab; `r`'s fetch asks before it
/// replaces a text that differs, and says nothing when it is the same.
#[test]
fn e_edits_the_story_and_a_fetch_asks_before_replacing_it() {
    let tmp = tempfile::tempdir().unwrap();
    let (ws, roots) = workspace(tmp.path(), &["api"]);
    story(&ws, "DEMO-1", "Palindromes", "Check them.", &[&roots[0]]);
    let bus: EventBus<Msg> = EventBus::new();
    let (mut tab, mut agent) = tabs(&ws, &bus);
    tab.on_key(key('e'));
    assert!(tab.captures_input());
    let screen = frame(&mut tab, 120, 30);
    assert!(screen.contains("editing: first line = summary"), "{screen}");
    // Digits and q are text while editing.
    type_str(&mut tab, "Fast 1q ");
    tab.on_key(code(KeyCode::Esc));
    assert_eq!(notice(&ws), "DEMO-1: story saved");
    let s = ws.borrow().db.get_story("DEMO-1").unwrap().unwrap();
    assert_eq!(s.summary, "Fast 1q Palindromes");
    assert_eq!(s.description, "Check them.");
    let fetched = |summary: &str, description: &str| Fetched {
        key: "DEMO-1".into(),
        url: "https://jira.example/browse/DEMO-1".into(),
        summary: summary.into(),
        description: description.into(),
        status: Some("In Progress".into()),
        issue_type: Some("Story".into()),
    };
    // Different: a Confirm; no keeps the edit (the status is taken).
    tab.on_msg(&Msg::Work(WorkEvent::Fetched {
        key: "DEMO-1".into(),
        result: Ok(fetched("Palindromes", "Check them.")),
    }));
    assert!(tab.take_overlay().is_some(), "asks first");
    tab.on_msg(&Msg::Confirm(
        ConfirmId::ReplaceStoryText("DEMO-1".into()),
        false,
    ));
    let s = ws.borrow().db.get_story("DEMO-1").unwrap().unwrap();
    assert_eq!(s.summary, "Fast 1q Palindromes");
    assert_eq!(s.status.as_deref(), Some("In Progress"));
    // Yes replaces it.
    tab.on_msg(&Msg::Work(WorkEvent::Fetched {
        key: "DEMO-1".into(),
        result: Ok(fetched("Palindromes", "Check them.")),
    }));
    assert!(tab.take_overlay().is_some());
    tab.on_msg(&Msg::Confirm(
        ConfirmId::ReplaceStoryText("DEMO-1".into()),
        true,
    ));
    let s = ws.borrow().db.get_story("DEMO-1").unwrap().unwrap();
    assert_eq!(s.summary, "Palindromes");
    // The same text: nothing to ask.
    tab.on_msg(&Msg::Work(WorkEvent::Fetched {
        key: "DEMO-1".into(),
        result: Ok(fetched("Palindromes", "Check them.")),
    }));
    assert!(tab.take_overlay().is_none(), "same text, no question");
    both(&bus, &mut tab, &mut agent);
}

/// `b`: kludge's Git tab on the story's repo. With one repo it goes
/// straight there, with two a picker asks which; kludge missing (as
/// under cargo) is one notice and nothing else.
#[test]
fn b_opens_kludge_s_git_tab_or_says_kludge_is_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let (ws, roots) = workspace(tmp.path(), &["one", "two"]);
    let sid = story(&ws, "DEMO-3", "x", "y", &[&roots[0]]);
    let bus: EventBus<Msg> = EventBus::new();
    let (mut tab, _agent) = tabs(&ws, &bus);
    assert!(matches!(tab.on_key(key('b')), KeyOutcome::Consumed));
    assert!(
        notice(&ws).contains("kludge is not on PATH"),
        "{}",
        notice(&ws)
    );
    assert!(tab.take_suspend().is_none());
    // Two repos: a picker first.
    let mut s = ws.borrow().db.get_story("DEMO-3").unwrap().unwrap();
    let p2 = ws
        .borrow()
        .projects
        .iter()
        .find(|p| p.root == roots[1])
        .cloned()
        .unwrap();
    s.repos.push(StoryRepo {
        project_id: p2.id.unwrap(),
        slug: p2.slug,
        root: p2.root,
        branch: None,
    });
    ws.borrow().db.set_story_repos(sid, &s.repos).unwrap();
    ws.borrow_mut().reload().unwrap();
    ws.borrow_mut().notice = None;
    assert!(matches!(tab.on_key(key('b')), KeyOutcome::Overlay(_)));
    tab.on_msg(&Msg::Picked(
        PickId::KludgeRepo { story_id: sid },
        Some(vec![1]),
    ));
    assert!(
        notice(&ws).contains("kludge is not on PATH"),
        "{}",
        notice(&ws)
    );
    assert!(tab.take_suspend().is_none());
    // `?` names the key.
    assert!(
        tab.hints()
            .iter()
            .any(|(k, what)| *k == "b" && what.contains("kludge's Git tab"))
    );
}
