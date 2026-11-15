//! The system prompt `AgentManager::prompt_framed` hands an agent, seen
//! through a recording factory: a `help = "full"` agent (and one with no
//! field) must get 6.0's prompt byte for byte; a `retrieved` agent the
//! compact fixed text.

use std::sync::{Arc, Mutex};

use kludge_config::{AgentConfig, Config};
use kludge_tab_api::SessionCtx;
use tokio::runtime::Handle;

use super::{AgentFactory, AgentManager, AgentRegistry, Session, UserMsg};

/// Records every prompt's system prompt, for the kind it is registered
/// under.
struct Recorder {
    kind: &'static str,
    seen: Arc<Mutex<Vec<Option<String>>>>,
}

impl AgentFactory for Recorder {
    fn kind(&self) -> &str {
        self.kind
    }
    fn spawn(&self, cfg: &AgentConfig, rt: &Handle, _: &SessionCtx) -> Result<Session, String> {
        let (user_tx, mut user_rx) = tokio::sync::mpsc::unbounded_channel::<UserMsg>();
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let seen = self.seen.clone();
        rt.spawn(async move {
            let _keep = event_tx;
            while let Some(m) = user_rx.recv().await {
                if let UserMsg::Prompt { system_prompt, .. } = m {
                    seen.lock().unwrap().push(system_prompt);
                }
            }
        });
        Ok(Session {
            agent_name: cfg.name.clone(),
            user_tx,
            event_rx,
        })
    }
}

/// The help text the golden was captured with.
const HELP: &str = "# kludge - terminal workbench\n\n## Global keys\n### Global\n- `?` - Open the keybinding modal\n- `<leader> p` - Profile picker\n\n## Git tab (#2)\n### Preview pane\n- `zM` - Fold all\n";

fn config() -> Config {
    Config::from_toml_str(
        r#"
[[agents]]
name = "copilot"
kind = "acp"
command = ["copilot", "--acp"]
roles = ["help", "chat"]
system_prompt = "Be brief."

[[agents]]
name = "copilot-full"
kind = "acp"
command = ["copilot", "--acp"]
roles = ["help"]
help = "full"

[[agents]]
name = "coder"
kind = "acp"
command = ["copilot", "--acp"]
roles = ["edit"]
system_prompt = "Write code."

[[agents]]
name = "local"
kind = "local"
roles = ["help"]
system_prompt = "Answer from the excerpts."

[[agents]]
name = "local-bare"
kind = "local"
roles = ["help"]

[[agents]]
name = "local-norole"
kind = "local"
roles = ["commit"]
"#,
    )
    .unwrap()
    .0
}

/// `(agent, framing)` -> the system prompt each send carried.
fn prompts(sends: &[(&str, Option<&str>)], compact: Option<&str>) -> Vec<Option<String>> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut reg = AgentRegistry::empty();
    for kind in ["acp", "local"] {
        reg.register(Box::new(Recorder {
            kind,
            seen: seen.clone(),
        }));
    }
    let mut m = AgentManager::with_registry(
        Arc::new(config()),
        rt.handle().clone(),
        Arc::new(reg),
        SessionCtx::from_process_env(),
    );
    m.set_help_text(Arc::new(HELP.to_string()));
    if let Some(c) = compact {
        m.set_help_compact(Arc::new(c.to_string()));
    }
    for (i, (agent, framing)) in sends.iter().enumerate() {
        m.prompt_framed(agent, None, "hi".into(), None, Vec::new(), *framing)
            .unwrap();
        // One at a time, so the record keeps the send order.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while seen.lock().unwrap().len() <= i && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
    }
    let out = seen.lock().unwrap().clone();
    out
}

/// The full-help agents' sends, rendered for the golden file.
fn full_golden() -> String {
    let sends = [
        ("copilot", None),
        ("copilot-full", None),
        ("copilot", Some("FRAMING: design question.")),
        ("coder", None),
        ("coder", Some("FRAMING: why.")),
    ];
    let got = prompts(&sends, Some("COMPACT"));
    let mut s = String::new();
    for ((agent, framing), p) in sends.iter().zip(got) {
        s.push_str(&format!("=== {agent} framing={framing:?}\n{p:?}\n"));
    }
    s
}

/// Captured from 6.2's `prompt_framed` before the `retrieved` branch
/// existed (`KLUDGE_BLESS=1` rewrites it - only ever on purpose).
#[test]
fn copilot_prompt_is_unchanged() {
    let golden = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/golden/full_help_system_prompts.txt"
    );
    let got = full_golden();
    if std::env::var_os("KLUDGE_BLESS").is_some() {
        std::fs::write(golden, &got).unwrap();
    }
    let want = std::fs::read_to_string(golden).expect(
        "golden missing: KLUDGE_BLESS=1 cargo test -p kludge-agents copilot_prompt_is_unchanged",
    );
    assert_eq!(got, want, "a full-help agent's system prompt changed");
    // The help text reached the help-role agents only.
    assert!(want.contains("## Git tab (#2)"));
    assert!(want.contains("Write code."));
}

/// A `retrieved` agent gets the compact text (and its own prompt after
/// it), never the whole reference; a local agent without the `help`
/// role gets neither.
#[test]
fn a_retrieved_agent_gets_the_compact_prompt() {
    let got = prompts(
        &[
            ("local", None),
            ("local-bare", None),
            ("local-norole", None),
            ("local", Some("FRAMING: design question.")),
        ],
        Some("COMPACT"),
    );
    assert_eq!(
        got[0].as_deref(),
        Some("COMPACT\n\nAnswer from the excerpts.")
    );
    assert_eq!(got[1].as_deref(), Some("COMPACT"));
    assert_eq!(got[2], None);
    assert_eq!(
        got[3].as_deref(),
        Some("COMPACT\n\nAnswer from the excerpts.\n\nFRAMING: design question.")
    );
    for p in got.iter().flatten() {
        assert!(!p.contains("## Git tab"), "never the whole reference: {p}");
    }
    // No compact text installed: a retrieved agent gets its own prompt
    // alone, still never the whole reference.
    let bare = prompts(&[("local", None)], None);
    assert_eq!(bare[0].as_deref(), Some("Answer from the excerpts."));
}
