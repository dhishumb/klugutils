//! A `help = "retrieved"` agent's chat turns through the shell
//! (docs/plans/local-chat.md, tests 7, 8, 10, 11, 13): the excerpts built
//! on the turn's worker, the fixed system prompt, the size check that
//! sends a big local turn to the fallback with its reason, and a local
//! agent's error falling back once. The agents are in-process (`echo`,
//! a `local` agent with no model file, an `acp` agent whose command does
//! not exist): no model, no network, no clock.

use super::test_support::*;
use super::*;
use crate::help_corpus::tests::{Counting, wait_for};

/// `[[agents]]` and `[routes]` over the defaults (no ollama: every
/// agent is named).
fn config(toml_text: &str) -> Config {
    let mut c: Config = toml::from_str(toml_text).expect("config");
    c.router.mode = "rules".into();
    c
}

/// Tick `app` until `done` (60 s hang-catcher, never the assertion).
fn pump(app: &mut App, mut done: impl FnMut(&App) -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        app.poll_async();
        if done(app) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    done(app)
}

fn send(app: &mut App, text: &str) {
    let view = &mut app.chat_view;
    app.chat
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .submit_for_test(text, view);
}

fn idle(app: &App) -> bool {
    !app.chat_view.has_pending_work()
        && app
            .chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .in_flight_agents()
            .is_empty()
}

fn lines(app: &App, needle: &str) -> Vec<String> {
    app.chat
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .transcript_lines(needle)
}

/// Plans tests 7, 8 (the `Services` half) and 13 through a `retrieved`
/// echo agent (it echoes its system prompt and context): nothing built at
/// start; the first retrieved turn builds the index; its excerpts ride
/// the turn; the system prompt is the same fixed text for two different
/// questions; every embed ran on the prepare worker or the index thread,
/// never this (the session's) thread.
#[test]
fn a_retrieved_turn_builds_the_index_off_the_lock_with_a_fixed_prompt() {
    let emb = Arc::new(Counting::default());
    let services = test_services_with_help(
        config(
            r#"
[[agents]]
name = "helper"
kind = "echo"
env = { KLUDGE_ECHO_DELAY_MS = "0" }
roles = ["help"]
help = "retrieved"

[routes]
"contains:fold" = ["helper"]
"contains:import" = ["helper"]
"#,
        ),
        emb.clone(),
    );
    let mut app = test_app(
        services.clone(),
        crate::search::test_dir("local-chat-built"),
    );
    assert!(!services.help.is_built(), "nothing built at start");
    assert_eq!(emb.calls.load(std::sync::atomic::Ordering::Relaxed), 0);

    send(&mut app, "how do I fold all hunks");
    assert!(pump(&mut app, |a| idle(a)
        && !lines(a, "you said: how do I fold").is_empty()));
    assert!(
        services.help.is_built(),
        "the first retrieved turn built it"
    );
    let first = lines(&app, "you said: how do I fold");
    assert!(first[0].contains("kludge reference ("), "{}", first[0]);
    assert!(
        first[0].contains("zM"),
        "the excerpt with the key: {}",
        first[0]
    );
    // Let the corpus vectors land, so the next turn embeds its question.
    let ix = services.help.index();
    assert!(wait_for(|| ix.vectors().is_some()));
    send(&mut app, "how do I import a postman collection");
    assert!(pump(&mut app, |a| idle(a)
        && !lines(a, "you said: how do I import").is_empty()));
    let second = lines(&app, "you said: how do I import");
    assert!(!second[0].contains("lexical only"), "{}", second[0]);

    let system = |body: &str| -> String {
        let start = body.find("(system prompt) ").expect("a system prompt");
        let rest = &body[start..];
        rest[..rest.find("(context I would forward").unwrap_or(rest.len())].to_string()
    };
    assert_eq!(
        system(&first[0]),
        system(&second[0]),
        "one fixed system prompt"
    );
    assert!(system(&first[0]).contains("You are the help assistant inside kludge"));
    assert!(
        !system(&first[0]).contains("## Git tab"),
        "never the whole reference"
    );

    let threads = emb.threads.lock().unwrap().clone();
    assert!(
        threads.iter().any(|t| t == "kludge-help-index"),
        "{threads:?}"
    );
    assert!(
        threads.iter().any(|t| t == "kludge-chat-prepare"),
        "the question: {threads:?}"
    );
    for t in &threads {
        assert!(
            t == "kludge-help-index" || t == "kludge-chat-prepare",
            "embedded on {t}"
        );
    }
}

/// help-accuracy test 6: a retrieved help agent's answer ends with a
/// `sources:` line naming the excerpts' sections (best first, at most
/// three, ASCII); a full-help agent's answer gets none.
#[test]
fn a_local_help_answer_ends_with_its_sources() {
    let services = test_services_with_help(
        config(
            r#"
[[agents]]
name = "helper"
kind = "echo"
env = { KLUDGE_ECHO_DELAY_MS = "0" }
roles = ["help"]
help = "retrieved"

[[agents]]
name = "full"
kind = "echo"
env = { KLUDGE_ECHO_DELAY_MS = "0" }
roles = ["help"]
help = "full"

[routes]
"contains:fold" = ["helper"]
"contains:import" = ["full"]
"#,
        ),
        Arc::new(Counting::default()),
    );
    let mut app = test_app(
        services.clone(),
        crate::search::test_dir("local-chat-sources"),
    );
    send(&mut app, "how do I fold all hunks");
    assert!(pump(&mut app, |a| idle(a) && !lines(a, "sources: ").is_empty()));
    let all = lines(&app, "");
    let answer = all
        .iter()
        .position(|l| l.starts_with("helper> ") && l.contains("you said: how do I fold"))
        .expect("the answer");
    let src = &all[answer + 1];
    assert!(src.starts_with("sources: "), "after the answer: {all:?}");
    assert!(src.is_ascii(), "{src}");
    let named = crate::help_corpus::tests::source_count(src);
    assert!((1..=3).contains(&named), "{src}");
    // The excerpts the answer carried name the same first section.
    let first = src
        .trim_start_matches("sources: ")
        .split(" (")
        .next()
        .unwrap()
        .to_string();
    assert!(all[answer].contains(&first), "{first} in {}", all[answer]);

    // A full-help agent: no sources line.
    send(&mut app, "how do I import a postman collection");
    assert!(pump(&mut app, |a| idle(a)
        && !lines(a, "you said: how do I import").is_empty()));
    assert_eq!(lines(&app, "sources: ").len(), 1, "{:?}", lines(&app, ""));
}

/// help-other-tools test 7: a `[[chat.help_docs]]` tool's docs reach a
/// retrieved turn's excerpts, and its files are read on the prepare
/// worker - never under the chat lock or on this (the session's) thread:
/// with the slot's reads gated, the session ticks freely and nothing is
/// read; once the gate opens, the worker reads and the turn answers.
#[test]
fn help_docs_reach_the_turn_off_the_lock() {
    let (dir, ply) = crate::help_corpus::tests::ply_tool("local-chat-tools");
    let mut cfg = config(
        r#"
[[agents]]
name = "helper"
kind = "echo"
env = { KLUDGE_ECHO_DELAY_MS = "0" }
roles = ["help"]
help = "retrieved"

[routes]
"contains:pane" = ["helper"]
"#,
    );
    cfg.chat.help_docs = vec![ply];
    let services = test_services_with_help(cfg, Arc::new(Counting::default()));
    let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    services.help.gate_reads(gate.clone());
    let mut app = test_app(
        services.clone(),
        crate::search::test_dir("local-chat-tools-app"),
    );

    send(&mut app, "how do I split a pane in ply");
    // The worker is held at the read: the session keeps ticking (it takes
    // the chat lock every tick), nothing was read, no answer yet.
    for _ in 0..20 {
        app.poll_async();
    }
    assert_eq!(services.help.read_count(), 0, "read only on the worker");
    assert!(lines(&app, "you said: how do I split").is_empty());

    Counting::open(&gate);
    assert!(pump(&mut app, |a| idle(a)
        && !lines(a, "you said: how do I split").is_empty()));
    let answer = &lines(&app, "you said: how do I split")[0];
    assert!(
        answer.contains("--- ply > User guide > Panes (ply: docs/USER_GUIDE.md) ---"),
        "{answer}"
    );
    assert!(answer.contains("`ctrl+b %`"), "{answer}");
    // The fixed prompt names the tool.
    assert!(
        answer.contains("You also answer questions about these tools, from the excerpts only: ply (a terminal emulator)."),
        "{answer}"
    );
    assert_eq!(services.help.read_count(), 2, "the README and the guide");
    let threads = services.help.read_threads();
    assert!(!threads.is_empty());
    assert!(
        threads.iter().all(|t| t == "kludge-chat-prepare"),
        "{threads:?}"
    );
    assert_eq!(
        services.help.docs_status().as_deref(),
        Some("help docs: ply 2 files")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Plan test 10: a 2,000-line attachment on a local turn goes to the
/// fallback, and the transcript names the token count and the limit.
#[test]
fn an_oversized_local_turn_goes_to_the_fallback_with_a_reason() {
    let services = test_services_with_help(
        config(
            r#"
[router]
fallback = "echo"

[[agents]]
name = "local"
kind = "local"
model = "/nonexistent/kludge-test/model.gguf"
roles = ["help"]
help = "retrieved"

[[agents]]
name = "echo"
kind = "echo"
env = { KLUDGE_ECHO_DELAY_MS = "0" }

[routes]
"contains:tests" = ["local"]
"#,
        ),
        Arc::new(Counting::default()),
    );
    let mut app = test_app(services, crate::search::test_dir("local-chat-big"));
    let body: String = (0..2000)
        .map(|i| format!("    total += value_{i}\n"))
        .collect();
    app.chat_view.queue_attachment(Attachment::Text {
        label: "selection | big.py:1-2000".into(),
        body,
    });
    send(&mut app, "write tests for this");
    assert!(pump(&mut app, |a| idle(a)
        && !lines(a, "you said: write tests").is_empty()));
    let why = lines(&app, "-token context > 2,500 - via echo");
    assert_eq!(why.len(), 1, "{why:?}");
    assert!(why[0].starts_with("local: "), "{}", why[0]);
    assert!(
        why[0].contains("<leader> t a"),
        "names the selection flow: {}",
        why[0]
    );
    let n: usize = why[0]
        .trim_start_matches("local: ")
        .split('-')
        .next()
        .unwrap()
        .replace(',', "")
        .parse()
        .unwrap();
    assert!(n > 2500, "{n}");
    assert!(
        lines(&app, "local: no model").is_empty(),
        "the local agent was never sent it"
    );
}

/// Plan test 11: a local agent with no model file falls back once (the
/// echo answers); an `acp` agent's error does not re-route; a fallback
/// that fails too is not fallen back from again.
/// (The `local` kind exists only with `bundled-llm`.)
#[cfg(feature = "bundled-llm")]
#[test]
fn a_local_error_falls_back_once() {
    let services = test_services_with_help(
        config(
            r#"
[router]
fallback = "echo"

[[agents]]
name = "local"
kind = "local"
model = "/nonexistent/kludge-test/model.gguf"
roles = ["help"]
help = "retrieved"

[[agents]]
name = "remote"
kind = "acp"
command = ["/nonexistent/kludge-test-acp-agent"]

[[agents]]
name = "echo"
kind = "echo"
env = { KLUDGE_ECHO_DELAY_MS = "0" }

[routes]
"contains:fold" = ["local"]
"contains:remote" = ["remote"]
"#,
        ),
        Arc::new(Counting::default()),
    );
    let mut app = test_app(services, crate::search::test_dir("local-chat-error"));
    send(&mut app, "how do I fold all hunks");
    assert!(pump(&mut app, |a| idle(a)
        && !lines(a, "you said: how do I fold").is_empty()));
    assert_eq!(lines(&app, "local: no model").len(), 1);
    assert_eq!(lines(&app, "falling back to echo").len(), 1);
    // The fallback got the turn without the local agent's excerpts (it
    // is not a retrieved agent).
    assert!(!lines(&app, "you said: how do I fold")[0].contains("kludge reference ("));

    send(&mut app, "ask the remote agent");
    assert!(pump(&mut app, |a| idle(a) && !lines(a, "remote: ").is_empty()));
    assert_eq!(
        lines(&app, "falling back to").len(),
        1,
        "an acp error does not re-route"
    );
    assert!(lines(&app, "you said: ask the remote").is_empty());

    // A failing fallback is not fallen back from.
    let services = test_services_with_help(
        config(
            r#"
[router]
fallback = "local-b"

[[agents]]
name = "local-a"
kind = "local"
model = "/nonexistent/kludge-test/a.gguf"
roles = ["help"]
help = "retrieved"

[[agents]]
name = "local-b"
kind = "local"
model = "/nonexistent/kludge-test/b.gguf"
roles = ["help"]
help = "retrieved"

[routes]
"contains:fold" = ["local-a"]
"#,
        ),
        Arc::new(Counting::default()),
    );
    let mut app = test_app(services, crate::search::test_dir("local-chat-twice"));
    send(&mut app, "how do I fold all hunks");
    assert!(pump(&mut app, |a| idle(a) && lines(a, "no model").len() >= 2));
    // Both errors are in; give any (wrong) second fallback the chance to
    // show before counting.
    for _ in 0..20 {
        app.poll_async();
    }
    assert_eq!(
        lines(&app, "falling back to").len(),
        1,
        "one fallback, never two"
    );
    assert_eq!(lines(&app, "local-a: local: no model").len(), 1);
    assert_eq!(lines(&app, "local-b: local: no model").len(), 1);
}

/// Plan test 16: a chat dataset line's system and user messages are byte
/// for byte what `prepare_turn` builds for a retrieved agent and the
/// local kind sends (the hash embedder on both sides).
#[test]
fn the_chat_dataset_prompt_is_the_live_prompt() {
    let services = test_services_with_help(
        config(
            "[[agents]]\nname = \"local\"\nkind = \"local\"\nroles = [\"help\"]\nhelp = \"retrieved\"\n",
        ),
        Arc::new(Counting::default()),
    );
    let ix = services.help.index();
    assert!(wait_for(|| ix.vectors().is_some()));
    let q = "How do I fold all hunks in the Git preview?";
    let att = crate::chat::prepared_excerpts_for_test(
        services.config(),
        services.index.clone(),
        services.help.clone(),
        services.rt.clone(),
        vec!["local".into()],
        q,
    )
    .expect("excerpts");
    let live_user = kludge_agents::local::user_message(&None, &[att], q);
    let live_system = crate::help_corpus::compact_system_prompt();

    let emb: Arc<dyn kludge_kg::Embedder> = Arc::new(kludge_kg::HashEmbedder);
    let (system, user, _) = crate::slm_cmd::dataset_chat::messages(
        &crate::slm_cmd::sets::cli_index(Some(&emb)).0,
        Some(&emb),
        q,
        services.config().router.local.chat_budget_tokens,
        &Default::default(),
    );
    assert_eq!(system, live_system);
    assert_eq!(user, live_user);
    // ... and a whole dataset item asking it (its source found, not left
    // out) carries exactly those messages.
    let guides = crate::slm_cmd::sets::parse_train_guides(
        &format!(
            "{{\"kind\": \"guide\", \"q\": \"{q}\", \"a\": \"Press `zM`.\", \"source\": \"ref:Git tab > Git tab - Preview pane\"}}"
        ),
        "g",
    )
    .unwrap();
    let b = crate::slm_cmd::dataset_chat::build(
        Some(&emb),
        &guides,
        "g",
        &[],
        1,
        7,
        700,
        crate::slm_cmd::dataset_chat::KEEP_MISS,
        // `all`: the live index's question index, so the line is the live
        // turn's byte for byte (the default leaves the training questions
        // out of the dataset's index).
        crate::slm_cmd::dataset_chat::Questions::All,
    )
    .unwrap();
    let ex = &b.examples[0];
    assert_eq!(
        ex.state,
        crate::slm_cmd::dataset_chat::Excerpts::Retrieved,
        "the plain case"
    );
    assert_eq!(
        (ex.system.as_str(), ex.user.as_str()),
        (live_system.as_str(), live_user.as_str())
    );
    let line: serde_json::Value =
        serde_json::from_str(&crate::slm_cmd::dataset_chat::line(ex)).unwrap();
    assert_eq!(line["messages"][0]["content"], live_system);
    assert_eq!(line["messages"][1]["content"], live_user);
}

/// help-search test "Chat": a help question to a `help = "search"` agent
/// (and to a `kind = "local"` agent, whose default it is - with no model
/// installed) is answered by the key search - entries as lines and a
/// `sources:` line - and never reaches a generator: no echo, no local
/// error, nothing in flight. A turn carrying a selection and only general
/// programming words still goes to the model.
#[test]
fn a_search_turn_is_answered_by_the_key_search_never_a_model() {
    let services = test_services_with(config(
        r#"
[[agents]]
name = "helper"
kind = "echo"
env = { KLUDGE_ECHO_DELAY_MS = "0" }
roles = ["help"]
help = "search"

[[agents]]
name = "local"
kind = "local"
roles = ["help"]
model = "/nonexistent/model.gguf"

[routes]
"contains:fold" = ["helper"]
"contains:split" = ["local"]
"contains:tests" = ["helper"]
"#,
    ));
    // The table as a first search's build leaves it.
    let emb = crate::help_keys::tests::Named::new("hash");
    crate::help_keys::build_table(
        services.kv.as_ref(),
        services.vec.as_ref(),
        emb.as_ref(),
        &crate::help_keys::KeyIndex::shipped(),
        &mut |_, _| {},
    )
    .unwrap();
    let slot = crate::help_keys::KeysSlot::new(services.kv.clone(), emb);
    slot.set_vec(services.vec.clone());
    services
        .chat
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .set_keys_slot(slot);
    let mut app = test_app(
        services.clone(),
        crate::search::test_dir("local-chat-search"),
    );

    send(&mut app, "how do I close all folds");
    assert!(pump(&mut app, |a| idle(a)
        && lines(a, "").iter().any(|l| l.starts_with("helper> "))));
    let all = lines(&app, "");
    let answer = all
        .iter()
        .find(|l| l.starts_with("helper> "))
        .expect("the answer")
        .clone();
    assert!(answer.contains("zM"), "{answer}");
    assert!(!answer.contains("you said"), "never the echo: {answer}");
    assert!(answer.contains("(Editor > "), "{answer}");
    assert!(answer.contains("sources: "), "{answer}");

    send(&mut app, "how do I split the window");
    assert!(pump(&mut app, |a| idle(a)
        && lines(a, "").iter().any(|l| l.starts_with("local> "))));
    let all = lines(&app, "");
    let local = all.iter().find(|l| l.starts_with("local> ")).unwrap();
    assert!(local.to_lowercase().contains("split"), "{local}");
    assert!(
        !all.iter().any(|l| l.contains("model.gguf")),
        "the local model was never asked: {all:?}"
    );
    assert!(
        app.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .in_flight_agents()
            .is_empty()
    );

    // "write unit tests for this" with a selection: the model's turn.
    app.chat_view
        .queue_attachment(kludge_tab_api::Attachment::Text {
            label: "selection".into(),
            body: "def f(x):\n    return x + 1\n".into(),
        });
    send(&mut app, "write unit tests for this");
    assert!(pump(&mut app, |a| idle(a)
        && !lines(a, "you said: write unit tests").is_empty()));
}
