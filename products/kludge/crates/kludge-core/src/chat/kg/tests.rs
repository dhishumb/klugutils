//! `!design` / `!why` through a real pane over an isolated store (a temp
//! SQLite file, the fake embedding model, the echo agent).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use kludge_config::{AgentConfig, Config};
use kludge_tab_api::SessionCtx;

use crate::chat::kg_chat_tests::{link_note, put_note};
use crate::chat::{ChatView, Entry};

fn services(cfg: Config) -> Arc<crate::app::Services> {
    crate::app::test_support::test_services_with_embed(
        cfg,
        Arc::new(kludge_agents::embeddings::EmbeddingClient::with_fake_model(
            Duration::ZERO,
            Duration::ZERO,
        )),
    )
}

/// The default config with one echo agent (the fake: it answers with
/// the system prompt and the context it was handed) and small budgets,
/// so the echo's streamed reply stays short.
fn echo_config() -> Config {
    let mut cfg = Config::default();
    cfg.agents = vec![AgentConfig {
        name: "echo".into(),
        kind: "echo".into(),
        ..Default::default()
    }];
    cfg.router.fallback = "echo".into();
    cfg.chat.design_budget_tokens = 200;
    cfg.chat.why_explain_budget_tokens = 200;
    cfg
}

/// A repo with `a.py` (`load_user`), indexed; its canonical root and name.
fn indexed_repo(s: &crate::app::Services, tag: &str) -> (PathBuf, String) {
    let r = crate::search::test_dir(tag);
    std::fs::write(r.join("a.py"), "def load_user(uid):\n    return uid\n").unwrap();
    let r = kludge_agents::index::canonical_root(&r);
    s.index.index_repo(&r).unwrap();
    let name = r.file_name().unwrap().to_str().unwrap().to_string();
    (r, name)
}

fn view(dir: &std::path::Path) -> ChatView {
    ChatView::new(SessionCtx::new(dir.to_path_buf(), "sh".into()), None)
}

fn run(s: &crate::app::Services, view: &mut ChatView, cmd: &str) {
    s.chat
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .run_command_external(cmd, view);
}

fn key(s: &crate::app::Services, view: &mut ChatView, code: KeyCode) {
    s.chat
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .handle_event(
            &Event::Key(KeyEvent::new(code, KeyModifiers::NONE)),
            || None,
            view,
        );
}

/// Tick the pane for `view` until `needle` is in the transcript (a
/// 60 s hang-catcher, never the assertion).
fn wait_for(s: &crate::app::Services, view: &mut ChatView, needle: &str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let mut chat = s.chat.lock().unwrap_or_else(|e| e.into_inner());
        chat.tick(view);
        if chat.transcript_contains(needle) {
            return;
        }
        drop(chat);
        assert!(Instant::now() < deadline, "never saw `{needle}`");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Tick until `needle` is in `n` lines of the transcript.
fn wait_count(s: &crate::app::Services, view: &mut ChatView, needle: &str, n: usize) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        s.chat.lock().unwrap_or_else(|e| e.into_inner()).tick(view);
        if transcript(s).iter().filter(|l| l.contains(needle)).count() >= n {
            return;
        }
        assert!(Instant::now() < deadline, "never saw `{needle}` {n} times");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Tick until no agent turn is in flight (the echo's answer finalized).
fn wait_idle(s: &crate::app::Services, view: &mut ChatView) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let mut chat = s.chat.lock().unwrap_or_else(|e| e.into_inner());
        chat.tick(view);
        if chat.in_flight_agents().is_empty() {
            return;
        }
        drop(chat);
        assert!(Instant::now() < deadline, "a turn never finished");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn transcript(s: &crate::app::Services) -> Vec<String> {
    let chat = s.chat.lock().unwrap_or_else(|e| e.into_inner());
    chat.transcript
        .iter()
        .map(|e| match e {
            Entry::User(t) | Entry::System(t) | Entry::Error(t) => t.clone(),
            Entry::Assistant { body, .. } => body.clone(),
        })
        .collect()
}

fn last_answer(s: &crate::app::Services, agent: &str) -> String {
    s.chat
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .last_finalized_body(agent)
        .unwrap_or_default()
}

const QUESTION: &str = "how should load_user validate ids";

/// Plan test: `!design` shows only the counts, sends nothing before
/// `y`; `y` sends the question with the pack as `design context` and the
/// design framing.
#[test]
fn design_confirms_counts_then_sends() {
    let s = services(echo_config());
    let (root, name) = indexed_repo(&s, "chat-design-send");
    link_note(
        &s,
        (&name, "a.py", "load_user"),
        (
            "n1",
            "Decision: ids are ints",
            "## Decision\nInts, never strings.\n",
        ),
        &["decision"],
    );
    let mut v = view(&root);
    run(&s, &mut v, &format!("design {QUESTION}"));
    wait_for(&s, &mut v, "-> y to send, anything else cancels");
    let lines = transcript(&s);
    let counts = lines
        .iter()
        .find(|l| l.starts_with("design: ") && l.contains("-> y to send"))
        .unwrap();
    assert!(
        counts.contains("snippet") && counts.contains("tokens"),
        "{counts}"
    );
    assert!(
        !lines
            .iter()
            .any(|l| l.contains("return uid") || l.contains("router >")),
        "only the counts before y: {lines:?}"
    );
    assert!(
        s.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .in_flight_agents()
            .is_empty(),
        "nothing sent before y"
    );
    key(&s, &mut v, KeyCode::Char('y'));
    assert_eq!(v.input(), "", "y was the confirm, not text");
    wait_for(&s, &mut v, "design: save as decision note? y / n");
    let answer = last_answer(&s, "echo");
    assert!(answer.contains("[text | design context]"), "{answer}");
    assert!(answer.contains("load_user"), "the pack went: {answer}");
    assert!(
        answer.contains("one-line recommendation"),
        "the framing: {answer}"
    );
    assert!(
        answer.contains(&format!("you said: {QUESTION}")),
        "{answer}"
    );
    let lines = transcript(&s);
    assert!(
        lines.iter().any(|l| l == QUESTION),
        "the question is the user line"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("router > echo")),
        "{lines:?}"
    );
}

/// Any key but `y` cancels the counts: `n` / `Esc` are used up, another
/// key is typed as usual; a command cancels too.
#[test]
fn design_cancels_on_any_other_key() {
    let s = services(echo_config());
    let (root, _) = indexed_repo(&s, "chat-design-cancel");
    let mut v = view(&root);
    run(&s, &mut v, &format!("design {QUESTION}"));
    wait_for(&s, &mut v, "-> y to send");
    key(&s, &mut v, KeyCode::Char('x'));
    assert!(transcript(&s).iter().any(|l| l == "design: cancelled"));
    assert_eq!(v.input(), "x", "the key goes on to the input");
    // Now nothing waits: `y` is text.
    key(&s, &mut v, KeyCode::Char('y'));
    assert_eq!(v.input(), "xy");
    assert!(
        s.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .in_flight_agents()
            .is_empty()
    );
    // `n` is used up; a command cancels.
    key(&s, &mut v, KeyCode::Backspace);
    key(&s, &mut v, KeyCode::Backspace);
    run(&s, &mut v, &format!("design {QUESTION}"));
    wait_count(&s, &mut v, "-> y to send", 2);
    let before = transcript(&s).len();
    key(&s, &mut v, KeyCode::Char('n'));
    assert_eq!(v.input(), "");
    assert_eq!(transcript(&s).len(), before + 1);
    run(&s, &mut v, &format!("design {QUESTION}"));
    wait_count(&s, &mut v, "-> y to send", 3);
    let before = transcript(&s)
        .iter()
        .filter(|l| *l == "design: cancelled")
        .count();
    run(&s, &mut v, "usage");
    let after = transcript(&s)
        .iter()
        .filter(|l| *l == "design: cancelled")
        .count();
    assert_eq!(after, before + 1, "a command cancels");
    key(&s, &mut v, KeyCode::Char('y'));
    assert_eq!(v.input(), "y", "nothing waits any more");
}

/// `y` on the save offer writes a decision note: the title, `## Context`
/// / `## Decision`, the neighbourhood's links under `## Links`, the
/// decision and repo tags, the decisions category.
#[test]
fn design_saves_a_decision_note_with_the_links() {
    let s = services(echo_config());
    let (root, name) = indexed_repo(&s, "chat-design-save");
    let mut v = view(&root);
    run(&s, &mut v, &format!("design {QUESTION}"));
    wait_for(&s, &mut v, "-> y to send");
    key(&s, &mut v, KeyCode::Char('y'));
    wait_for(&s, &mut v, "design: save as decision note? y / n");
    key(&s, &mut v, KeyCode::Char('y'));
    wait_for(&s, &mut v, "design: saved decision note");
    let title = format!("Decision: {QUESTION}");
    assert!(
        transcript(&s)
            .iter()
            .any(|l| *l == format!("design: saved decision note `{title}`"))
    );
    let notes = s.vec.list(kludge_storage::NOTES_TABLE, 100).unwrap();
    let (_, p) = notes
        .iter()
        .find(|(_, p)| p["title"] == title.as_str())
        .expect("the note");
    let body = p["body_md"].as_str().unwrap();
    assert!(
        body.starts_with(&format!("## Context\n{QUESTION}\n\n## Decision\n")),
        "{body}"
    );
    assert!(
        body.contains("you said: "),
        "the answer is the decision: {body}"
    );
    assert!(
        body.contains(&format!("## Links\n- [[{name}:a.py#load_user]]")),
        "{body}"
    );
    let tags: Vec<&str> = p["tags"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t.as_str())
        .collect();
    assert!(tags.contains(&"decision"), "{tags:?}");
    assert!(tags.contains(&format!("repo:{name}").as_str()), "{tags:?}");
    assert_eq!(p["category"], "decisions");
    // The Notes tab's link table follows the note.
    let rows = kludge_kg::code_links::rows_from(
        s.kv.iter_prefix(kludge_kg::code_links::TABLE, b"").unwrap(),
    );
    assert!(
        rows.iter()
            .any(|r| r.symbol == "load_user" && r.refs.iter().any(|x| x.title == title)),
        "{rows:?}"
    );
}

/// A shell `git` for the fixture repo (no system config).
fn git(dir: &std::path::Path, args: &[&str]) -> bool {
    std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The `!why` fixture: a temp git repo with two commits naming
/// `lookup_user` (`users.py`, then a caller in `main.py`), indexed, a
/// decision note linking `UserRepo.lookup_user` and a note naming it.
/// Its canonical root and name; `None` without git.
fn why_fixture(s: &crate::app::Services, tag: &str) -> Option<(PathBuf, String)> {
    let r = crate::search::test_dir(tag);
    if !git(&r, &["init", "-q", "-b", "main"]) {
        return None;
    }
    std::fs::write(
        r.join("users.py"),
        "class UserRepo:\n    def lookup_user(self, uid):\n        return uid\n",
    )
    .unwrap();
    assert!(git(&r, &["add", "."]) && git(&r, &["commit", "-q", "-m", "add lookup_user"]));
    std::fs::write(
        r.join("main.py"),
        "def handler(repo):\n    return repo.lookup_user(1)\n",
    )
    .unwrap();
    assert!(
        git(&r, &["add", "."]) && git(&r, &["commit", "-q", "-m", "call lookup_user from main"])
    );
    let root = kludge_agents::index::canonical_root(&r);
    s.index.index_repo(&root).unwrap();
    let name = root.file_name().unwrap().to_str().unwrap().to_string();
    link_note(
        s,
        (&name, "users.py", "UserRepo.lookup_user"),
        (
            "n1",
            "Decision: ids are ints",
            "## Decision\nInts, never strings.\n",
        ),
        &["decision"],
    );
    put_note(
        s,
        "n2",
        "Onboarding checklist",
        "call lookup_user first",
        &[],
    );
    Some((root, name))
}

/// The lines of the card starting `head` in the transcript, `n` of them.
fn card_at(s: &crate::app::Services, head: &str, n: usize) -> Vec<String> {
    let lines = transcript(s);
    let at = lines
        .iter()
        .rposition(|l| l.starts_with(head))
        .unwrap_or_else(|| panic!("no `{head}`: {lines:?}"));
    lines[at..].iter().take(n).cloned().collect()
}

/// Plan test: the card names the linked decision, a note mentioning the
/// symbol, its `uses` edge in, and the two commits that touched it;
/// `--explain` sends the card and the code to the agent.
#[test]
fn why_card_lists_decisions_notes_edges_and_commits() {
    let s = services(echo_config());
    let Some((root, name)) = why_fixture(&s, "chat-why-card") else {
        eprintln!("skipped: no git");
        return;
    };
    let mut v = view(&root);
    run(&s, &mut v, "why UserRepo.lookup_user");
    wait_for(&s, &mut v, "  git:");
    let lines = transcript(&s);
    let at = lines
        .iter()
        .position(|l| l.starts_with("why UserRepo.lookup_user  ("))
        .unwrap_or_else(|| panic!("{lines:?}"));
    let card = &lines[at..];
    let row = |label: &str| {
        card.iter()
            .find(|l| l.starts_with(&format!("  {label}:")))
            .unwrap_or_else(|| panic!("no {label}: {card:?}"))
            .clone()
    };
    assert!(
        card[0].contains(&format!("{name}/users.py:2-3, method")),
        "{}",
        card[0]
    );
    assert!(
        row("decisions").contains(&format!(
            "Decision: ids are ints  (line 1)  [[{name}:users.py#UserRepo.lookup_user]]"
        )),
        "{card:?}"
    );
    assert!(row("notes").contains("Onboarding checklist"), "{card:?}");
    assert!(
        !row("notes").contains("ids are ints"),
        "linked notes are not repeated"
    );
    assert!(row("used by").contains("main.py#handler (1)"), "{card:?}");
    let all = card.join("\n");
    assert!(all.contains("add lookup_user  ("), "{all}");
    assert!(all.contains("call lookup_user from main  ("), "{all}");

    // `--explain`: the card, the decision and the code go to the agent.
    run(&s, &mut v, "why UserRepo.lookup_user --explain");
    wait_for(&s, &mut v, "router > echo");
    wait_idle(&s, &mut v);
    let answer = last_answer(&s, "echo");
    assert!(answer.contains("[text | why context]"), "{answer}");
    assert!(
        answer.contains("citing the decisions and commits"),
        "{answer}"
    );
    assert!(answer.contains("why UserRepo.lookup_user  ("), "{answer}");
    assert!(
        answer.contains("you said: why is UserRepo.lookup_user the way it is?"),
        "{answer}"
    );
    assert!(
        transcript(&s)
            .iter()
            .any(|l| l.starts_with("why: ") && l.contains("tokens"))
    );
}

/// The chat's card is the CLI's: `!why <sym>`'s transcript lines are
/// `kludge kg why <sym>`'s stdout lines (the ASCII filter a no-op here);
/// `!why <path>` draws the file card through the same rows.
#[test]
fn why_card_is_the_cli_card() {
    let s = services(Config::default());
    let Some((root, name)) = why_fixture(&s, "chat-why-cli") else {
        eprintln!("skipped: no git");
        return;
    };
    let cli = crate::kg_cmd::why_out(&s.index, "UserRepo.lookup_user", None, false);
    assert!(!cli.failed, "{:?}", cli.notes);
    let want: Vec<String> = cli.stdout.lines().map(str::to_string).collect();
    assert!(want.len() >= 7, "{want:?}");
    let mut v = view(&root);
    run(&s, &mut v, "why UserRepo.lookup_user");
    wait_for(&s, &mut v, "  git:");
    assert_eq!(card_at(&s, "why UserRepo.lookup_user  (", want.len()), want);

    // The file: its links, its edges from another file, `git log -- rel`.
    run(&s, &mut v, "why users.py");
    let head = format!("why {name}/users.py  (2 symbols)");
    wait_for(&s, &mut v, &head);
    let card = card_at(&s, &head, 7);
    assert_eq!(
        card[1],
        format!(
            "  decisions:  Decision: ids are ints  (line 1)  [[{name}:users.py#UserRepo.lookup_user]]"
        )
    );
    // `users` reaches "lookup_user" through the stemming tokenizer.
    assert_eq!(
        card[2],
        "  notes:      Onboarding checklist  (mentions users)"
    );
    assert_eq!(
        card[3],
        format!("  used by:    {name}/main.py#handler -> UserRepo.lookup_user (1)")
    );
    assert_eq!(card[4], "  uses:       -");
    // Only the commit touching the file, not the caller's.
    assert!(
        card[5].starts_with("  git:        ") && card[5].contains("  add lookup_user  ("),
        "{card:?}"
    );
    assert_eq!(card.len(), 6, "{card:?}");
}

/// A name two symbols carry: the candidates, each as the
/// `repo:path#qualname` that picks it; a qualified one resolves.
#[test]
fn why_names_candidates_when_ambiguous() {
    let s = services(Config::default());
    let r = crate::search::test_dir("chat-why-amb");
    std::fs::write(r.join("a.py"), "def render(page):\n    return page\n").unwrap();
    std::fs::write(r.join("b.py"), "def render(doc):\n    return doc\n").unwrap();
    let root = kludge_agents::index::canonical_root(&r);
    s.index.index_repo(&root).unwrap();
    let name = root.file_name().unwrap().to_str().unwrap().to_string();
    let mut v = view(&root);
    run(&s, &mut v, "why render");
    let lines = transcript(&s);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("why: `render` names 2 symbols - say which")),
        "{lines:?}"
    );
    assert!(lines.contains(&format!("  {name}:a.py#render  (function, line 1)")));
    assert!(lines.contains(&format!("  {name}:b.py#render  (function, line 1)")));
    run(&s, &mut v, &format!("why {name}:b.py#render"));
    wait_for(&s, &mut v, "why render  (");
    assert!(
        transcript(&s)
            .iter()
            .any(|l| l.contains(&format!("({name}/b.py:1-2, function)")))
    );
    run(&s, &mut v, "why no_such_symbol_here");
    assert!(
        transcript(&s)
            .iter()
            .any(|l| l == "why: no symbol or indexed file named `no_such_symbol_here`")
    );
}
