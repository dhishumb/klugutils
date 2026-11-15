use std::time::Duration;

use kludge_storage::{SqliteStore, VectorRow, VectorStore};

use super::*;

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn dir(tag: &str) -> PathBuf {
    crate::search::test_dir(tag)
}

/// `Config::default()` with its `echo` agent answering at once (no
/// per-word delay). Nothing else in it reaches a real model.
fn config() -> Config {
    let mut c = Config::default();
    assert_eq!(c.search_ask_agent().map(|a| a.kind.as_str()), Some("echo"));
    for a in &mut c.agents {
        a.env.insert("KLUDGE_ECHO_DELAY_MS".into(), "0".into());
    }
    c
}

/// An embedder that is down.
struct Down;
impl kludge_kg::Embedder for Down {
    fn embed(&self, _: &str) -> Result<Vec<f32>, String> {
        Err("embedder down".into())
    }
    fn embed_if_resident(&self, t: &str) -> Result<Vec<f32>, String> {
        self.embed(t)
    }
    fn is_resident(&self) -> bool {
        false
    }
    fn unavailable_reason(&self) -> Option<String> {
        Some("embedder down".into())
    }
}

/// The history row's key (its send time, microseconds).
const HTTP_ID: i64 = 1_730_000_000_000_000;

/// A store holding two indexed roots (`api`: `auth.py` with a secret
/// constant, and `Passwords.md`; `web`: `login.js`), three notes (a
/// decision with a token in it, a plain one, one titled `Passwords`) and
/// one HTTP history row (an `Authorization: Bearer abc123` header,
/// `?api_key=xyz`, a session token in its JSON body), all embedded with
/// the fake model.
struct Fixture {
    db: PathBuf,
    api: PathBuf,
    web: PathBuf,
    embedder: Arc<dyn kludge_kg::Embedder>,
    rt: crate::runtime::Runtime,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let rt = crate::runtime::Runtime::spawn();
        let client = Arc::new(kludge_agents::embeddings::EmbeddingClient::with_fake_model(
            Duration::ZERO,
            Duration::from_secs(600),
        ));
        let embedder = kludge_agents::embeddings::KgEmbedder::shared(client, rt.handle().clone());
        let api = dir(&format!("{tag}-api"));
        std::fs::write(
            api.join("auth.py"),
            "API_SECRET = \"sk-live-zzz999\"\n\n\ndef check_token(request):\n    \"\"\"Validate the bearer token of an auth request.\"\"\"\n    header = request.headers.get(\"Authorization\")\n    return verify_auth(header)\n",
        )
        .unwrap();
        std::fs::write(
            api.join("Passwords.md"),
            "# Passwords\n\nauth bank: hunter2-gmail\nauth portal pin 4242\n",
        )
        .unwrap();
        let web = dir(&format!("{tag}-web"));
        std::fs::write(
            web.join("login.js"),
            "function login(user) {\n  // auth: post the user, keep the session\n  return fetch(\"/auth/login\", { method: \"POST\", body: JSON.stringify(user) });\n}\n",
        )
        .unwrap();
        let (api, web) = (canonical_root(&api), canonical_root(&web));
        let db = dir(&format!("{tag}-store")).join("kludge.db");
        let store = Arc::new(SqliteStore::open(&db).unwrap());
        let ix = Index::new(
            store.clone(),
            store.clone(),
            embedder.clone(),
            kludge_config::CoderIndexConfig::default(),
        );
        crate::kg_cmd::run_index(&ix, &[api.clone(), web.clone()], false).unwrap();
        let note = |id: &str, title: &str, body: &str, tags: &[&str]| VectorRow {
            id: id.into(),
            embedding: embedder.embed(&format!("{title}\n{body}")).unwrap(),
            payload: json!({ "title": title, "body_md": body, "tags": tags, "pinned": false, "created_at": 1, "updated_at": 1 }),
        };
        VectorStore::upsert(
            store.as_ref(),
            kludge_storage::NOTES_TABLE,
            &[
                note(
                    "n1",
                    "Decision: auth uses bearer tokens",
                    "## Decision\nEvery API call sends the login token as a bearer header.\ntoken = tok-NOTE-zzz\n",
                    &["decision"],
                ),
                note(
                    "n2",
                    "Onboarding",
                    "Start with check_token in auth.py, then login in login.js.\n",
                    &[],
                ),
                note("n3", "Passwords", "auth bank: hunter2-note\n", &[]),
            ],
        )
        .unwrap();
        let row = json!({
            "ts": HTTP_ID,
            "method": "GET",
            "url": "https://api.example/auth/me?api_key=xyz",
            "status": 200,
            "elapsed_ms": 12,
            "size_bytes": 52,
            "request_name": "api/me",
            "env_name": "dev",
            "collection": "api",
            "request": {
                "name": "me",
                "method": "GET",
                "url": "https://api.example/auth/me?api_key=xyz",
                "headers": [
                    { "key": "Authorization", "value": "Bearer abc123", "enabled": true },
                    { "key": "Accept", "value": "application/json", "enabled": true },
                ],
            },
            "response": { "status_text": "OK", "headers": [["Content-Type", "application/json"]], "body_cut": false },
        });
        store
            .put(
                kludge_storage::HTTP_HISTORY_TABLE,
                &HTTP_ID.to_be_bytes(),
                row.to_string().as_bytes(),
            )
            .unwrap();
        store
            .put(
                kludge_storage::HTTP_HISTORY_BODY_TABLE,
                &HTTP_ID.to_be_bytes(),
                br#"{"user":"me","role":"admin","session_token":"st-zzz"}"#,
            )
            .unwrap();
        Self {
            db,
            api,
            web,
            embedder,
            rt,
        }
    }

    /// An ask over the store, opened read-only as the CLI opens it.
    fn env(&self, config: Config, embedder: Arc<dyn kludge_kg::Embedder>) -> AskEnv {
        let ro = Arc::new(SqliteStore::open_read_only(&self.db).unwrap());
        AskEnv::over(ro, config, embedder, self.rt.handle().clone())
    }

    fn name(root: &Path) -> String {
        root.file_name().unwrap().to_string_lossy().into_owned()
    }
}

/// `exec` over `env` with `argv`: (exit code, stdout, stderr).
fn ask(env: &AskEnv, argv: &[&str]) -> (i32, String, String) {
    let cmd = parse(&args(argv), &std::env::temp_dir()).expect("parses");
    let q = cmd.question.clone().expect("a question");
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = exec(env, &cmd, &q, &mut out, &mut err);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

/// The prompt the echo agent got: what follows its `you said: `, up to
/// the sources block.
fn echoed_prompt(out: &str) -> &str {
    let (_, rest) = out.split_once("you said: ").expect("an echo answer");
    rest.rsplit_once("\nsources:").map_or(rest, |(p, _)| p)
}

/// What must never reach the model, or stdout.
const SECRETS: &[&str] = &[
    "abc123",
    "xyz",
    "sk-live-zzz999",
    "tok-NOTE-zzz",
    "st-zzz",
    "hunter2",
    "Passwords",
];

#[test]
fn the_arguments_parse() {
    let cwd = canonical_root(&dir("ask-parse"));
    let p = |a: &[&str]| parse(&args(a), &cwd);
    assert_eq!(
        p(&["how", "does", "auth", "work"]).unwrap(),
        AskCmd {
            question: Some("how does auth work".into()),
            agent: None,
            profile: None,
            repo: None,
            k: None,
            budget: None,
            json: false,
            dry_run: false,
        }
    );
    assert_eq!(p(&["-"]).unwrap().question, None);
    // `--dry-run` needs no question.
    let dry = p(&["--dry-run"]).unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.question.as_deref(), Some(""));
    assert_eq!(
        p(&["--dry-run", "--json", "why"])
            .unwrap()
            .question
            .as_deref(),
        Some("why")
    );
    let full = p(&[
        "--agent",
        "a",
        "--profile",
        "dev",
        "--repo",
        ".",
        "--k",
        "3",
        "--budget",
        "500",
        "--json",
        "where is it",
    ])
    .unwrap();
    assert_eq!(
        full,
        AskCmd {
            question: Some("where is it".into()),
            agent: Some("a".into()),
            profile: Some("dev".into()),
            repo: Some(cwd.clone()),
            k: Some(3),
            budget: Some(500),
            json: true,
            dry_run: false,
        }
    );
    assert_eq!(
        p(&["--env", "qa", "q"]).unwrap().profile.as_deref(),
        Some("qa")
    );
    assert_eq!(p(&["--budget=0", "q"]).unwrap().budget, Some(0));
    for bad in [
        &[][..],
        &["q", "--bogus"],
        &["--k", "0", "q"],
        &["--k", "x", "q"],
        &["--budget", "lots", "q"],
        &["-", "q"],
        &["q", "--agent"],
        &["   "],
    ] {
        let u = p(bad).expect_err(&format!("{bad:?}"));
        let out = usage(u);
        assert_eq!(out.code(), 2, "{bad:?}");
        assert!(out.notes[0].starts_with("ask: "), "{:?}", out.notes);
        assert!(
            out.notes
                .iter()
                .any(|n| n.contains("kludge ask <question|->"))
        );
    }
}

/// `--profile`'s `[env]` part reaches the agent `kludge ask` spawns: the
/// agent's own `env` keys win, an empty (unset) value is left out.
#[test]
fn the_profile_env_reaches_the_one_shot_agent() {
    let mut agent = kludge_config::AgentConfig::default();
    agent.env.insert("OWN".into(), "agent".into());
    let child = vec![
        ("OWN".to_string(), "profile".to_string()),
        ("AWS_PROFILE".to_string(), "dev".to_string()),
        ("UNSET_ME".to_string(), String::new()),
    ];
    let a = with_profile_env(agent, &child);
    assert_eq!(a.env.get("OWN").map(String::as_str), Some("agent"));
    assert_eq!(a.env.get("AWS_PROFILE").map(String::as_str), Some("dev"));
    assert!(!a.env.contains_key("UNSET_ME"));
}

#[test]
fn secret_files_are_named_by_their_last_component() {
    for yes in [
        "Passwords.md",
        "notes/my-secrets.txt",
        "aws_credentials",
        ".env",
        ".env.local",
        "certs/server.PEM",
        "id.key",
        "Passwords",
    ] {
        assert!(kludge_storage::is_secret_path(yes), "{yes}");
    }
    for no in [
        "auth.py",
        "secretary/x.py",
        "keys.rs",
        "env.py",
        "monkey.js",
    ] {
        assert!(!kludge_storage::is_secret_path(no), "{no}");
    }
}

/// The prompt holds the code of both roots, the notes and the HTTP row,
/// masked; nothing from `Passwords.md` or the `Passwords` note; the
/// plain output ends with the sources block.
#[test]
fn the_prompt_holds_code_notes_and_http_masked_and_the_sources_follow() {
    let fx = Fixture::new("ask-plain");
    let env = fx.env(config(), fx.embedder.clone());
    // The question does reach the secret note: it is dropped, not missed.
    // The secret file is never indexed at all (7.0: the index's walk skips
    // `is_secret_path`).
    let raw = env
        .index
        .neighbourhood(
            "how does auth work",
            &NeighbourhoodOpts {
                top_k: 16,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!raw.hits.iter().any(|h| h.path == "Passwords.md"));
    assert!(raw.notes.iter().any(|n| n.title == "Passwords"));
    let (code, out, err) = ask(&env, &["how does auth work"]);
    assert_eq!(code, 0, "{err}");
    let prompt = echoed_prompt(&out);
    for want in [
        "Question: how does auth work",
        "def check_token(request):",
        "fetch(\"/auth/login\"",
        "Decision: auth uses bearer tokens",
        "Onboarding",
        "API_SECRET = \"********\"",
        "token = ********",
    ] {
        assert!(prompt.contains(want), "{want} in\n{prompt}");
    }
    #[cfg(feature = "tab-http")]
    for want in [
        &format!("http: GET https://api.example/auth/me?api_key=******** -> 200 (#{HTTP_ID})")[..],
        "request headers: Authorization: ********; Accept: application/json",
        "response body: {\"role\":\"admin\",\"session_token\":\"********\",\"user\":\"me\"}",
    ] {
        assert!(prompt.contains(want), "{want} in\n{prompt}");
    }
    for s in SECRETS {
        assert!(!out.contains(s), "{s} leaked:\n{out}");
        assert!(!err.contains(s), "{s} leaked:\n{err}");
    }
    // The sources block ends the output, one line per source.
    let (_, block) = out
        .rsplit_once("\n\nsources:\n")
        .expect("the sources block");
    let lines: Vec<&str> = block.lines().collect();
    let (api, web) = (Fixture::name(&fx.api), Fixture::name(&fx.web));
    assert!(
        lines
            .iter()
            .any(|l| *l == "  note  Decision: auth uses bearer tokens"),
        "{block}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with(&format!("  code  {api}:auth.py:"))
                && l.ends_with("  check_token")),
        "{block}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with(&format!("  code  {web}:login.js:"))),
        "{block}"
    );
    for l in &lines {
        assert!(
            ["  note  ", "  code  ", "  http  "]
                .iter()
                .any(|k| l.starts_with(k)),
            "{l}"
        );
    }
    #[cfg(feature = "tab-http")]
    assert_eq!(
        lines.last().copied(),
        Some(&format!("  http  GET https://api.example/auth/me?api_key=********  #{HTTP_ID}")[..])
    );
    assert!(out.ends_with('\n'));
    assert!(!err.contains("nothing in the store matched"), "{err}");
}

/// `--json`: text events, then source events (note, code, http), then
/// done - every line JSON.
#[test]
fn json_is_text_then_sources_then_done() {
    let fx = Fixture::new("ask-json");
    let env = fx.env(config(), fx.embedder.clone());
    let (code, out, err) = ask(&env, &["how does auth work", "--json"]);
    assert_eq!(code, 0, "{err}");
    let events: Vec<serde_json::Value> = out
        .lines()
        .map(|l| {
            assert!(l.starts_with("{\"type\":"), "type first: {l}");
            serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}"))
        })
        .collect();
    let mut phase = 0;
    let mut kinds = Vec::new();
    let mut text = String::new();
    for e in &events {
        match e["type"].as_str().unwrap() {
            "text" => {
                assert_eq!(phase, 0, "{e}");
                text.push_str(e["text"].as_str().unwrap());
            }
            "source" => {
                assert!(phase <= 1, "{e}");
                phase = 1;
                kinds.push(e["kind"].as_str().unwrap().to_string());
                assert!(e["ref"].is_string() && e["score"].is_number(), "{e}");
            }
            "done" => {
                assert_eq!(phase, 1, "{e}");
                phase = 2;
                assert_eq!(e["agent"], "echo");
            }
            other => panic!("{other}: {e}"),
        }
    }
    assert_eq!(phase, 2, "ends with done");
    assert!(events.len() > 3);
    assert!(text.contains("you said: Answer a question"), "{text}");
    let mut want = vec!["note", "code"];
    if cfg!(feature = "tab-http") {
        want.push("http");
    }
    for k in want {
        assert!(kinds.iter().any(|x| x == k), "{k} in {kinds:?}");
    }
    let http = events.iter().find(|e| e["kind"] == "http");
    if let Some(h) = http {
        assert_eq!(
            h["ref"],
            format!("GET https://api.example/auth/me?api_key=********  #{HTTP_ID}")
        );
    }
    for s in SECRETS {
        assert!(!out.contains(s), "{s} leaked");
    }
    // A code source names its absolute root, after `ref` (written in that
    // order); a note or http source has none.
    let roots = [fx.api.display().to_string(), fx.web.display().to_string()];
    let mut code = 0;
    for (line, e) in out.lines().zip(&events) {
        if e["type"] != "source" {
            continue;
        }
        if e["kind"] == "code" {
            code += 1;
            let root = e["root"].as_str().expect("a code source's root");
            assert!(roots.iter().any(|r| r == root), "{root} in {roots:?}");
            assert!(Path::new(root).is_absolute(), "{root}");
            let name = Path::new(root).file_name().unwrap().to_string_lossy();
            assert!(
                e["ref"].as_str().unwrap().starts_with(&format!("{name}:")),
                "{e}"
            );
            let (r, ro, s) = (
                line.find("\"ref\":").unwrap(),
                line.find("\"root\":").unwrap(),
                line.find("\"score\":").unwrap(),
            );
            assert!(
                line.starts_with("{\"type\":\"source\",\"kind\":\"code\",") && r < ro && ro < s,
                "{line}"
            );
        } else {
            assert!(e.get("root").is_none(), "{e}");
        }
    }
    assert!(code > 0, "{out}");
}

/// A config with a second agent, `other` (the echo agent's copy).
fn two_agents() -> Config {
    let mut c = config();
    let mut other = c.agents[0].clone();
    other.name = "other".into();
    c.agents.push(other);
    c
}

/// `dry_run` over `config` with `argv`: (exit code, stdout, stderr).
fn plan(config: &Config, argv: &[&str]) -> (i32, String, String) {
    let cmd = parse(&args(argv), &std::env::temp_dir()).expect("parses");
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = dry_run(config, &cmd, &mut out, &mut err);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

/// `--dry-run` names the agent and where it was chosen - the chat's
/// default, `[search] ask_agent`, `--agent` - the embedder, the budget
/// and the k per source, plain and `--json`; `--k` / `--budget` show in
/// it. No store, no index, no agent is involved: `dry_run` takes the
/// config alone.
#[test]
fn dry_run_prints_the_plan_for_each_source() {
    let mut c = two_agents();
    c.router.embeddings.backend = kludge_config::EmbeddingBackend::Bundled;
    c.router.embeddings.model = "bge-small-en-v1.5".into();
    let budget = c.search_rag_budget();
    let http_k = if cfg!(feature = "tab-http") { 3 } else { 0 };

    let (code, out, err) = plan(&c, &["--dry-run"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        format!(
            "agent     echo (kind echo, from chat default)\n\
             embedder  bundled bge-small-en-v1.5\n\
             budget    {budget} tokens\n\
             k         code 8  notes 6  http {http_k}\n"
        )
    );
    assert!(err.is_empty(), "{err}");

    let (code, out, _) = plan(&c, &["--dry-run", "--json", "any question"]);
    assert_eq!(code, 0);
    assert_eq!(out.lines().count(), 1, "{out}");
    assert!(out.starts_with("{\"type\":\"plan\","), "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v,
        json!({
            "type": "plan",
            "agent": { "name": "echo", "kind": "echo", "source": "chat default" },
            "embedder": { "backend": "bundled", "model": "bge-small-en-v1.5" },
            "budget": budget,
            "k": { "code": 8, "notes": 6, "http": http_k },
        })
    );

    c.search.ask_agent = "other".into();
    let (code, out, _) = plan(&c, &["--dry-run", "--json"]);
    assert_eq!(code, 0);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["agent"]["name"], "other");
    assert_eq!(v["agent"]["source"], "[search] ask_agent");
    let (_, out, _) = plan(&c, &["--dry-run"]);
    assert!(
        out.starts_with("agent     other (kind echo, from [search] ask_agent)\n"),
        "{out}"
    );

    let (code, out, _) = plan(
        &c,
        &[
            "--dry-run",
            "--json",
            "--agent",
            "echo",
            "--k",
            "2",
            "--budget",
            "0",
        ],
    );
    assert_eq!(code, 0);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["agent"]["name"], "echo");
    assert_eq!(v["agent"]["source"], "--agent");
    assert_eq!(v["budget"], 0);
    assert_eq!(
        v["k"],
        json!({ "code": 2, "notes": 2, "http": if http_k == 0 { 0 } else { 2 } })
    );
    let (_, out, _) = plan(&c, &["--dry-run", "--agent", "echo", "--budget", "0"]);
    assert!(out.contains("\nbudget    0 (no cap)\n"), "{out}");
    assert!(
        out.starts_with("agent     echo (kind echo, from --agent)\n"),
        "{out}"
    );
}

/// `--dry-run` with no agent to use: exit 1 with the reason, the `error`
/// event alone with `--json` - no agents at all, an `[search] ask_agent`
/// that is not one, an `--agent` that is not one.
#[test]
fn dry_run_without_an_agent_is_exit_1_with_the_reason() {
    let mut none = config();
    none.agents.clear();
    let (code, out, err) = plan(&none, &["--dry-run"]);
    assert_eq!(code, 1);
    assert!(out.is_empty(), "{out}");
    assert!(err.starts_with("ask: no agent configured"), "{err}");
    let (code, out, _) = plan(&none, &["--dry-run", "--json"]);
    assert_eq!(code, 1);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 1, "{out}");
    let e: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(e["type"], "error");
    assert!(
        e["message"]
            .as_str()
            .unwrap()
            .starts_with("no agent configured")
    );

    let mut named = config();
    named.search.ask_agent = "nope".into();
    let (code, _, err) = plan(&named, &["--dry-run"]);
    assert_eq!(code, 1);
    assert_eq!(
        err.trim(),
        "ask: no agent `nope` in [[agents]] ([search] ask_agent)"
    );
    let (code, _, err) = plan(&config(), &["--dry-run", "--agent", "nope"]);
    assert_eq!(code, 1);
    assert_eq!(err.trim(), "ask: no agent `nope` in [[agents]]");
}

/// The embedder is down: the text matches answer, the line says so, exit
/// 0.
#[test]
fn a_failed_embed_keeps_the_text_matches_and_says_so() {
    let fx = Fixture::new("ask-down");
    let env = fx.env(config(), Arc::new(Down));
    let (code, out, err) = ask(&env, &["how does auth work"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.lines()
            .any(|l| l == "vectors unavailable: embedder down; text matches only"),
        "{err}"
    );
    let prompt = echoed_prompt(&out);
    assert!(prompt.contains("def check_token(request):"), "{prompt}");
    for s in SECRETS {
        assert!(!out.contains(s), "{s} leaked:\n{out}");
    }
}

/// No agent: exit 1, the reason on stderr, and with `--json` the error
/// event as the only line; a named agent that does not exist the same.
#[test]
fn no_agent_is_exit_1_with_the_reason() {
    let fx = Fixture::new("ask-noagent");
    let mut c = config();
    c.agents.clear();
    let env = fx.env(c, fx.embedder.clone());
    let (code, out, err) = ask(&env, &["how does auth work"]);
    assert_eq!(code, 1);
    assert!(out.is_empty(), "{out}");
    assert!(err.starts_with("ask: no agent configured"), "{err}");
    let (code, out, err) = ask(&env, &["how does auth work", "--json"]);
    assert_eq!(code, 1);
    assert!(err.starts_with("ask: no agent configured"), "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 1, "{out}");
    let e: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(e["type"], "error");
    assert!(
        e["message"]
            .as_str()
            .unwrap()
            .starts_with("no agent configured")
    );
    let env = fx.env(config(), fx.embedder.clone());
    let (code, _, err) = ask(&env, &["q", "--agent", "nope"]);
    assert_eq!(code, 1);
    assert_eq!(err.trim(), "ask: no agent `nope` in [[agents]]");
}

/// Nothing in the store: the line on stderr, the agent still asked (with
/// the no-context prompt), `sources: none`.
#[test]
fn nothing_matched_still_asks_the_agent() {
    let rt = crate::runtime::Runtime::spawn();
    let db = dir("ask-empty").join("kludge.db");
    drop(SqliteStore::open(&db).unwrap());
    let ro = Arc::new(SqliteStore::open_read_only(&db).unwrap());
    let env = AskEnv::over(
        ro,
        config(),
        Arc::new(kludge_kg::HashEmbedder),
        rt.handle().clone(),
    );
    let (code, out, err) = ask(&env, &["how does auth work"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.lines()
            .any(|l| l == "ask: nothing in the store matched; answering without context"),
        "{err}"
    );
    let prompt = echoed_prompt(&out);
    assert!(
        prompt.starts_with("Answer a question. Nothing in the store"),
        "{prompt}"
    );
    assert!(prompt.contains("Question: how does auth work"), "{prompt}");
    assert!(out.ends_with("\n\nsources: none\n"), "{out}");
}

/// `--repo` keeps one root's code (the notes stay: the question found
/// them); `--k 1` one chunk.
#[test]
fn repo_and_k_narrow_the_code() {
    let fx = Fixture::new("ask-repo");
    let env = fx.env(config(), fx.embedder.clone());
    let web = fx.web.display().to_string();
    let (code, out, err) = ask(&env, &["how does auth work", "--repo", &web]);
    assert_eq!(code, 0, "{err}");
    let prompt = echoed_prompt(&out);
    assert!(prompt.contains("fetch(\"/auth/login\""), "{prompt}");
    assert!(!prompt.contains("def check_token"), "{prompt}");
    let (_, block) = out.rsplit_once("\n\nsources:\n").unwrap();
    assert!(
        !block.contains(&format!("  code  {}:", Fixture::name(&fx.api))),
        "{block}"
    );
    let (code, out, _) = ask(&env, &["how does auth work", "--k", "1"]);
    assert_eq!(code, 0);
    let (_, block) = out.rsplit_once("\n\nsources:\n").unwrap();
    assert_eq!(
        block.lines().filter(|l| l.starts_with("  code  ")).count(),
        1,
        "{block}"
    );
}
