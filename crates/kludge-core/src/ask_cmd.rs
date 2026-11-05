//! `kludge ask "<question>"` - a one-shot answer from what the store
//! holds: the CLI face of the search modal's Ask mode (`search/ask.rs`).
//!
//! Retrieval runs in this process, as `kludge kg neighbourhood` does: the
//! code and notes are the graph neighbourhood of the question (the hybrid
//! search, text matches only when the embed fails - the `vectors
//! unavailable` line says so), over every indexed root or `--repo`; the
//! HTTP history adds its best few rows (the `kl http history` search,
//! topped up with an any-word full-text match of the question's words).
//! Before anything is packed, a chunk of a secret-looking file
//! (`*password*`, `*secret*`, `*credential*`, `.env*`, `*.pem`, `*.key`)
//! is dropped and every text left goes through the store's masking
//! (`kludge_storage::mask_text`; an HTTP row's headers and JSON body
//! through `mask_value`), so the budget counts the masked text and no
//! secret reaches the model.
//!
//! The prompt is the modal's (`build_ask_prompt_with`, the HTTP rows
//! numbered after the packed sections), the agent `--agent`, else
//! `[search] ask_agent`, else the chat's default, spawned from a registry
//! built here (the addon kinds registered as the server does) with the
//! profile's `[env]` part as its child env. Tokens stream to stdout as
//! they come; `--json` is JSONL (`text` events, then `source` events,
//! then `done`, or `error` last). The store is opened read-only; nothing
//! is written. Exit 0 / 1 / 2 (`cli_out`).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kludge_agents::AgentRegistry;
use kludge_agents::index::{Index, canonical_root, is_under};
use kludge_config::{AgentConfig, Config};
use kludge_kg::neighbourhood::est_tokens;
use kludge_kg::{Hit, Neighbourhood, NeighbourhoodOpts, SectionKind};
use kludge_storage::{KvStore, mask_text};
use kludge_tab_api::SessionCtx;
use serde_json::json;

use crate::cli_out::{Args, EXIT_FAILED, EXIT_OK, Out, Usage};
use crate::search::ask::{ASK_HITS, AskMsg, build_ask_prompt_with, spawn_answer};

/// `kludge ask`'s usage (the help, the usage errors, the completion's
/// flags).
pub(crate) const USAGE: &str = "kludge ask <question|-> [--agent <name>] [--profile <p>] [--repo <root>] [--k <n>] [--budget <tokens>] [--dry-run] [--json]\n\
     A one-shot answer from the store: the code and notes around the question\n\
     (every indexed root, or --repo) and the HTTP history's best rows, secrets\n\
     masked, sent to --agent (else [search] ask_agent, else the chat's default).\n\
     The answer streams to stdout, then `sources:`. `-` reads the question from\n\
     stdin. --k caps the hits per source (code 8, notes 6, http 3); --budget the\n\
     packed tokens (default [search] rag_budget_tokens). --json: JSON lines.\n\
     --dry-run prints what an ask would use - the agent and where it was chosen,\n\
     the embedder, the budget, the k per source - with no retrieval and no agent\n\
     call; the question is optional there.";

/// HTTP history rows an ask takes when `--k` is not given.
const HTTP_K: usize = 3;
/// Characters of an HTTP response body an ask sends.
#[cfg(feature = "tab-http")]
const HTTP_BODY_CHARS: usize = 400;
/// Characters of an HTTP request body an ask sends.
#[cfg(feature = "tab-http")]
const HTTP_REQUEST_CHARS: usize = 200;
/// How much wider the neighbourhood is built than `--k` (room for the
/// secret files dropped after it).
const SLACK: usize = 2;
/// How much wider when `--repo` is not an indexed root itself (its hits
/// are filtered out of every repo's).
const FETCH_FACTOR: usize = 4;

/// A parsed `kludge ask`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AskCmd {
    /// `None`: `-`, read from stdin.
    pub question: Option<String>,
    pub agent: Option<String>,
    pub profile: Option<String>,
    /// `--repo`, canonical.
    pub repo: Option<PathBuf>,
    pub k: Option<usize>,
    pub budget: Option<usize>,
    pub json: bool,
    /// `--dry-run`: print the plan only (the question is optional, and
    /// stdin is never read).
    pub dry_run: bool,
}

/// `kludge ask <args>`, parsed (pure; `--repo` resolved against `cwd`).
pub(crate) fn parse(args: &[String], cwd: &Path) -> Result<AskCmd, Usage> {
    let mut a = Args::new(args);
    let json = a.flag(&["--json"]);
    let agent = a.value(&["--agent"])?;
    let profile = a.value(&["--profile", "--env"])?;
    let repo = a.value(&["--repo"])?.map(|v| canonical_root(&cwd.join(v)));
    let k = match a.value(&["--k", "-k"])? {
        None => None,
        Some(v) => match v.parse::<usize>() {
            Ok(0) => return Err(Usage("--k must be at least 1".into())),
            Ok(n) => Some(n),
            Err(_) => return Err(Usage(format!("--k: not a number: {v}"))),
        },
    };
    let budget = match a.value(&["--budget"])? {
        None => None,
        Some(v) => Some(
            v.parse::<usize>()
                .map_err(|_| Usage(format!("--budget: not a number: {v}")))?,
        ),
    };
    let dry_run = a.flag(&["--dry-run"]);
    let words = a.positionals(usize::from(!dry_run), usize::MAX)?;
    let question = if words.len() == 1 && words[0] == "-" {
        None
    } else if words.iter().any(|w| w == "-") {
        return Err(Usage("`-` (the question on stdin) stands alone".into()));
    } else {
        let q = words.join(" ");
        if q.trim().is_empty() && !dry_run {
            return Err(Usage("the question is empty".into()));
        }
        Some(q.trim().to_string())
    };
    Ok(AskCmd {
        question,
        agent: agent.filter(|a| !a.trim().is_empty()),
        profile: profile.filter(|p| !p.trim().is_empty()),
        repo,
        k,
        budget,
        json,
        dry_run,
    })
}

/// A usage error (exit 2, the usage on stderr).
fn usage(u: Usage) -> Out {
    Out::usage_error(USAGE, format_args!("ask: {u}"))
}

/// What an ask runs against: the store (opened read-only), the config,
/// an index embedding in this process, the agent registry.
pub(crate) struct AskEnv {
    pub kv: Arc<dyn KvStore>,
    pub index: Index,
    pub config: Config,
    pub registry: Arc<AgentRegistry>,
    pub rt: tokio::runtime::Handle,
    /// The invoking process's directory and shell (the agent's session).
    pub cwd: PathBuf,
    pub shell: String,
}

impl AskEnv {
    /// Over an opened store, with `embedder` for the index (tests: a fake
    /// or a failing one) and the built-in agent kinds.
    #[cfg(test)]
    fn over(
        store: Arc<kludge_storage::SqliteStore>,
        config: Config,
        embedder: Arc<dyn kludge_kg::Embedder>,
        rt: tokio::runtime::Handle,
    ) -> Self {
        let index = Index::new(
            store.clone(),
            store.clone(),
            embedder,
            config.coder.index.clone(),
        );
        index.set_search_exclude(&config.search.exclude);
        Self {
            kv: store,
            index,
            config,
            registry: Arc::new(AgentRegistry::with_builtins()),
            rt,
            cwd: std::env::temp_dir(),
            shell: "/bin/sh".into(),
        }
    }

    /// The user's store, read-only (`KLUDGE_DB_PATH` or `~/.kludge`), its
    /// config, `[router.embeddings]` in this process and every agent kind
    /// this build has. Config warnings go to stderr.
    fn open(rt: tokio::runtime::Handle) -> Result<Self, String> {
        let (store, config) = open_config()?;
        crate::slm_cmd::configure_local(&config);
        let client = Arc::new(kludge_agents::embeddings::EmbeddingClient::new(
            config.router.embeddings.clone(),
        ));
        let index = Index::new(
            store.clone(),
            store.clone(),
            kludge_agents::embeddings::KgEmbedder::shared(client, rt.clone()),
            config.coder.index.clone(),
        );
        index.set_search_exclude(&config.search.exclude);
        Ok(Self {
            kv: store,
            index,
            config,
            registry: Arc::new(crate::app::build_agent_registry()),
            rt,
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            shell: std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()),
        })
    }
}

/// The user's store, read-only (`KLUDGE_DB_PATH` or `~/.kludge`), and its
/// config as the server loads it (`load_snapshot`, the override files
/// honoured). Config warnings go to stderr.
fn open_config() -> Result<(Arc<kludge_storage::SqliteStore>, Config), String> {
    crate::legacy_store::refuse_legacy_store().map_err(|e| e.to_string())?;
    let db = kludge_storage::default_db_path();
    if !db.is_file() {
        return Err(format!(
            "no store at {} (start kludge once first)",
            db.display()
        ));
    }
    let store = Arc::new(
        kludge_storage::SqliteStore::open_read_only(&db)
            .map_err(|e| format!("open the store: {e}"))?,
    );
    let snap = crate::config_hub::load_snapshot(
        &kludge_storage::ConfigStore::new(store.clone()),
        &crate::config_hub::Overrides::from_env(),
    );
    if let Some(w) = &snap.warnings.config {
        for l in w.lines() {
            eprintln!("kludge: {l}");
        }
    }
    Ok((store, (*snap.config).clone()))
}

/// Run `kludge ask <args>`: parse (a usage error answers before the store
/// opens), the question (stdin for `-`), then [`exec`] onto this
/// process's stdout / stderr; the exit code is the result's. `--dry-run`
/// opens the config only and prints [`dry_run`]'s plan.
pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let cmd = match parse(args, &cwd) {
        Ok(c) => c,
        Err(u) => return crate::cli_out::exit(usage(u).emit()),
    };
    if cmd.dry_run {
        let mut out = std::io::stdout().lock();
        let mut err = std::io::stderr().lock();
        let code = match open_config() {
            Ok((_, config)) => dry_run(&config, &cmd, &mut out, &mut err),
            Err(e) => fail(cmd.json, &mut out, &mut err, &e),
        };
        drop(out);
        drop(err);
        return crate::cli_out::exit(code);
    }
    let question = match &cmd.question {
        Some(q) => q.clone(),
        None => match question_from_stdin() {
            Ok(q) => q,
            Err(u) => return crate::cli_out::exit(usage(u).emit()),
        },
    };
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    let env = match AskEnv::open(rt) {
        Ok(e) => e,
        Err(e) => return crate::cli_out::exit(fail(cmd.json, &mut out, &mut err, &e)),
    };
    let code = exec(&env, &cmd, &question, &mut out, &mut err);
    drop(out);
    drop(err);
    crate::cli_out::exit(code)
}

/// The question on stdin (`-`): all of it, trimmed. A terminal stdin is
/// refused (never a prompt), and so is an empty one.
fn question_from_stdin() -> Result<String, Usage> {
    use std::io::{IsTerminal, Read};
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(Usage(
            "`-` reads the question from stdin, and stdin is a terminal".into(),
        ));
    }
    let mut q = String::new();
    stdin
        .read_to_string(&mut q)
        .map_err(|e| Usage(format!("stdin: {e}")))?;
    let q = q.trim();
    if q.is_empty() {
        return Err(Usage("no question on stdin".into()));
    }
    Ok(q.to_string())
}

/// One source of an answer, as the `sources:` block and the `source`
/// events show it.
#[derive(Debug, Clone, PartialEq)]
struct Source {
    /// `note`, `code` or `http`.
    kind: &'static str,
    /// The plain line without the kind: `<title>`, `<repo>:<path>:<a>-<b>
    /// <symbol>`, `<METHOD> <url> #<id>`.
    reference: String,
    /// A code source's absolute root (`--json`'s `root`); none for the
    /// others.
    root: Option<String>,
    score: f32,
}

/// An HTTP row for the prompt: `(title, body, source line)` (a tuple: the
/// slim build, with no HTTP tab, never makes one).
type HttpRow = (String, String, Source);

/// Ask `question` (already read) as `cmd` says, writing the answer and the
/// sources to `out` and every message to `err`; the exit code.
pub(crate) fn exec(
    env: &AskEnv,
    cmd: &AskCmd,
    question: &str,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    if cmd.dry_run {
        return dry_run(&env.config, cmd, out, err);
    }
    let failed =
        |out: &mut dyn Write, err: &mut dyn Write, why: &str| fail(cmd.json, out, err, why);
    let agent = match resolve_agent(&env.config, cmd.agent.as_deref()) {
        Ok((a, _)) => a,
        Err(e) => return failed(out, err, &e),
    };
    let profile = cmd
        .profile
        .as_deref()
        .map(kludge_storage::normalize_profile_name)
        .unwrap_or_else(|| env.config.profiles.starting_profile());
    let child_env = match kludge_storage::EnvStore::new(env.kv.clone()).load(&profile) {
        Ok(Some(p)) => p.child_env(),
        Ok(None) if cmd.profile.is_none() => Vec::new(),
        Ok(None) => return failed(out, err, &format!("no profile `{profile}`")),
        Err(e) => return failed(out, err, &format!("profile `{profile}`: {e}")),
    };

    // Retrieve, drop and mask, then pack.
    let budget = cmd.budget.unwrap_or_else(|| env.config.search_rag_budget());
    let (n, lines) = neighbourhood(&env.index, question, cmd.repo.as_deref(), cmd.k);
    for l in &lines {
        let _ = writeln!(err, "{l}");
    }
    let http = http_rows(env.kv.as_ref(), question, cmd.k.unwrap_or(HTTP_K));
    let (http, http_tokens) = fit_http(http, budget);
    let code_budget = match budget {
        0 => 0,
        b => b.saturating_sub(http_tokens).max(1),
    };
    let packed = n.pack(code_budget);
    let mut sources = packed_sources(&n, &packed);
    sources.extend(http.iter().map(|(_, _, s)| s.clone()));
    if packed.sections.is_empty() && http.is_empty() {
        let _ = writeln!(
            err,
            "ask: nothing in the store matched; answering without context"
        );
    }
    let extra: Vec<(String, String)> = http
        .into_iter()
        .map(|(title, body, _)| (title, body))
        .collect();
    let prompt = build_ask_prompt_with(question, &packed, &extra);

    // Answer.
    let ctx = SessionCtx::new(env.cwd.clone(), env.shell.clone());
    ctx.set_child_env(child_env);
    let job = spawn_answer(
        env.registry.clone(),
        agent.clone(),
        env.rt.clone(),
        ctx,
        prompt,
    );
    let mut last = '\n';
    let mut wrote = false;
    loop {
        match job.rx.recv() {
            Ok(AskMsg::Token(t)) => {
                let written = if cmd.json {
                    event(out, &[("type", json!("text")), ("text", json!(t))])
                } else {
                    out.write_all(t.as_bytes()).and_then(|_| out.flush())
                };
                if written.is_err() {
                    // Stdout went away (`| head`): dropping the job
                    // cancels the turn.
                    return EXIT_FAILED;
                }
                if let Some(c) = t.chars().last() {
                    last = c;
                    wrote = true;
                }
            }
            Ok(AskMsg::Done) => break,
            Ok(AskMsg::Error(e)) => {
                if wrote && !cmd.json && last != '\n' {
                    let _ = writeln!(out);
                }
                return fail(cmd.json, out, err, &e);
            }
            Ok(_) => {}
            Err(_) => {
                return fail(cmd.json, out, err, "the agent stopped without an answer");
            }
        }
    }

    // Sources, then done.
    if cmd.json {
        for s in &sources {
            let mut fields = vec![
                ("type", json!("source")),
                ("kind", json!(s.kind)),
                ("ref", json!(s.reference)),
            ];
            if let Some(root) = &s.root {
                fields.push(("root", json!(root)));
            }
            fields.push(("score", json!(round4(s.score))));
            let _ = event(out, &fields);
        }
        let _ = event(
            out,
            &[("type", json!("done")), ("agent", json!(agent.name))],
        );
    } else {
        let mut text = String::new();
        if wrote && last != '\n' {
            text.push('\n');
        }
        if sources.is_empty() {
            text.push_str("\nsources: none\n");
        } else {
            text.push_str("\nsources:\n");
            for s in &sources {
                text.push_str(&format!("  {}  {}\n", s.kind, s.reference));
            }
        }
        let _ = out.write_all(text.as_bytes());
        let _ = out.flush();
    }
    EXIT_OK
}

/// Where the agent of an ask was chosen: `--agent`.
const FROM_FLAG: &str = "--agent";
/// ... `[search] ask_agent`.
const FROM_ASK_AGENT: &str = "[search] ask_agent";
/// ... the chat's default agent.
const FROM_CHAT_DEFAULT: &str = "chat default";

/// `--agent <name>`, else `[search] ask_agent`, else the chat's default;
/// and which of the three chose it.
fn resolve_agent(
    config: &Config,
    name: Option<&str>,
) -> Result<(AgentConfig, &'static str), String> {
    if let Some(n) = name {
        return config
            .agent(n)
            .cloned()
            .map(|a| (a, FROM_FLAG))
            .ok_or_else(|| format!("no agent `{n}` in [[agents]]"));
    }
    let named = config.search.ask_agent.trim();
    if !named.is_empty() {
        return config
            .agent(named)
            .cloned()
            .map(|a| (a, FROM_ASK_AGENT))
            .ok_or_else(|| format!("no agent `{named}` in [[agents]] ([search] ask_agent)"));
    }
    config
        .search_ask_agent()
        .cloned()
        .map(|a| (a, FROM_CHAT_DEFAULT))
        .ok_or_else(|| {
            "no agent configured: set [search] ask_agent or add an [[agents]] entry".to_string()
        })
}

/// `--dry-run`: what an ask would use - the agent (name, kind, where it
/// was chosen), the embedder (`[router.embeddings]` backend and model),
/// the budget and the k per source - printed to `out` with no retrieval
/// and no agent call. `--json`: one `plan` object. No agent is exit 1
/// with the reason ([`fail`]).
pub(crate) fn dry_run(
    config: &Config,
    cmd: &AskCmd,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let (agent, source) = match resolve_agent(config, cmd.agent.as_deref()) {
        Ok(a) => a,
        Err(e) => return fail(cmd.json, out, err, &e),
    };
    let emb = &config.router.embeddings;
    let backend = serde_json::to_value(emb.backend)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    let budget = cmd.budget.unwrap_or_else(|| config.search_rag_budget());
    let code_k = cmd.k.unwrap_or(ASK_HITS);
    let note_k = cmd.k.unwrap_or(NeighbourhoodOpts::default().note_k);
    let http_k = if cfg!(feature = "tab-http") {
        cmd.k.unwrap_or(HTTP_K)
    } else {
        0
    };
    let written = if cmd.json {
        event(
            out,
            &[
                ("type", json!("plan")),
                (
                    "agent",
                    json!({ "name": agent.name, "kind": agent.kind, "source": source }),
                ),
                (
                    "embedder",
                    json!({ "backend": backend, "model": emb.model }),
                ),
                ("budget", json!(budget)),
                (
                    "k",
                    json!({ "code": code_k, "notes": note_k, "http": http_k }),
                ),
            ],
        )
    } else {
        let budget = match budget {
            0 => "0 (no cap)".to_string(),
            b => format!("{b} tokens"),
        };
        let text = format!(
            "agent     {} (kind {}, from {source})\n\
             embedder  {backend} {}\n\
             budget    {budget}\n\
             k         code {code_k}  notes {note_k}  http {http_k}\n",
            agent.name, agent.kind, emb.model
        );
        out.write_all(text.as_bytes()).and_then(|_| out.flush())
    };
    if written.is_err() {
        return EXIT_FAILED;
    }
    EXIT_OK
}

/// A failure: `ask: <why>` on stderr and, with `json`, the `error` event
/// as the last line on stdout. Returns exit 1.
fn fail(json: bool, out: &mut dyn Write, err: &mut dyn Write, why: &str) -> i32 {
    let _ = writeln!(err, "ask: {why}");
    let _ = err.flush();
    if json {
        let _ = event(out, &[("type", json!("error")), ("message", json!(why))]);
    }
    EXIT_FAILED
}

/// One JSON object on one line, its fields in the order given (`type`
/// first: this crate's `serde_json` map sorts its keys), flushed.
fn event(out: &mut dyn Write, fields: &[(&str, serde_json::Value)]) -> std::io::Result<()> {
    let body: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("{}:{v}", json!(k)))
        .collect();
    let line = format!("{{{}}}\n", body.join(","));
    out.write_all(line.as_bytes())?;
    out.flush()
}

fn round4(x: f32) -> f64 {
    (f64::from(x) * 10_000.0).round() / 10_000.0
}

/// The question's neighbourhood over every root, or `repo` (an indexed
/// root exactly, else every root's hits under it), with the secret files
/// dropped and every text masked - and the stderr lines it made: the
/// stale-index line, `vectors unavailable: ...; text matches only`, or why
/// the code and notes gave nothing.
fn neighbourhood(
    index: &Index,
    question: &str,
    repo: Option<&Path>,
    k: Option<usize>,
) -> (Neighbourhood, Vec<String>) {
    let mut lines = Vec::new();
    if index.needs_rebuild() {
        lines.push(format!(
            "ask: {}",
            crate::chat::stale_index_line(index.outdated_root_count())
        ));
    }
    let defaults = NeighbourhoodOpts::default();
    let code_k = k.unwrap_or(ASK_HITS);
    let exact = repo.filter(|r| index.indexed_roots().iter().any(|i| i == r));
    let opts = NeighbourhoodOpts {
        top_k: code_k
            * if repo.is_some() && exact.is_none() {
                FETCH_FACTOR
            } else {
                SLACK
            },
        note_k: k.unwrap_or(defaults.note_k),
        repo: exact.map(|r| r.display().to_string()),
        ..defaults
    };
    let n = match index.neighbourhood(question, &opts) {
        Ok(n) => n,
        Err(e) => {
            lines.push(format!(
                "ask: code and notes unavailable: {}",
                e.lines().next().unwrap_or(&e)
            ));
            return (Neighbourhood::default(), lines);
        }
    };
    if let Some(e) = &n.vectors_unavailable {
        lines.push(kludge_kg::vectors_unavailable_line(e));
    }
    let keep = |h: &Hit| repo.is_none_or(|r| is_under(&h.abs_path(), r)) && !secret_file(&h.path);
    (scrub(n.retain_hits(&keep, code_k)), lines)
}

/// Whether a file name (or a note title) looks like it holds secrets:
/// `*password*`, `*secret*`, `*credential*`, `.env*`, `*.pem`, `*.key`,
/// any case. A path is judged by its last component.
fn secret_file(path: &str) -> bool {
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase();
    ["password", "secret", "credential"]
        .iter()
        .any(|w| name.contains(w))
        || name.starts_with(".env")
        || name.ends_with(".pem")
        || name.ends_with(".key")
}

/// `n` with the notes titled like a secret file dropped (the hits went
/// in `retain_hits`), the hubs' entries naming one left out, and every
/// text the pack reads masked (`mask_text`).
fn scrub(mut n: Neighbourhood) -> Neighbourhood {
    let m = |s: &mut String| *s = mask_text(s).0;
    n.notes.retain(|x| !secret_file(&x.title));
    n.linked
        .retain(|l| !secret_file(&l.title) && !secret_file(&l.path));
    for h in &mut n.hits {
        m(&mut h.snippet);
    }
    for x in &mut n.notes {
        m(&mut x.snippet);
    }
    for s in &mut n.symbols {
        m(&mut s.signature);
        m(&mut s.doc);
    }
    for h in &mut n.hubs {
        h.layout
            .retain(|l| !secret_file(l.split_whitespace().next().unwrap_or(l)));
        h.entry_points.retain(|(p, _)| !secret_file(p));
    }
    n
}

/// The sources the pack holds, in prompt order: each note section and
/// each chunk (the chunks are the first of `n.hits`, in order); the
/// definitions and the hubs are context, not sources.
fn packed_sources(n: &Neighbourhood, packed: &kludge_kg::Packed) -> Vec<Source> {
    let mut out = Vec::new();
    let mut chunk = 0;
    for s in &packed.sections {
        match s.kind {
            SectionKind::Decision | SectionKind::Note => {
                let title = note_title(&s.header);
                let score = n
                    .notes
                    .iter()
                    .find(|x| x.title == title)
                    .map_or(0.0, |x| x.score);
                out.push(Source {
                    kind: "note",
                    reference: title,
                    root: None,
                    score,
                });
            }
            SectionKind::Chunk => {
                if let Some(h) = n.hits.get(chunk) {
                    let mut reference = format!("{}:{}", h.repo_name(), h.location());
                    if let Some(sym) = h.symbol.as_deref().filter(|s| !s.is_empty()) {
                        reference.push_str("  ");
                        reference.push_str(sym);
                    }
                    out.push(Source {
                        kind: "code",
                        reference,
                        root: Some(h.repo_root.clone()),
                        score: h.score,
                    });
                }
                chunk += 1;
            }
            SectionKind::Signature | SectionKind::HubLayout => {}
        }
    }
    out
}

/// A note section's title: `--- note: T (decision, linked) ---` -> `T`.
fn note_title(header: &str) -> String {
    let t = crate::search::rag::title(&kludge_kg::Section {
        kind: SectionKind::Note,
        header: header.to_string(),
        body: String::new(),
        tokens: 0,
        anchor: None,
    });
    let t = t.strip_prefix("note: ").unwrap_or(&t);
    for suffix in [" (decision, linked)", " (decision)", " (linked)"] {
        if let Some(base) = t.strip_suffix(suffix) {
            return base.to_string();
        }
    }
    t.to_string()
}

/// The HTTP rows that fit: in order, while their tokens stay within half
/// of `budget` (0 = no cap); and their tokens.
fn fit_http(rows: Vec<HttpRow>, budget: usize) -> (Vec<HttpRow>, usize) {
    let cap = if budget == 0 { usize::MAX } else { budget / 2 };
    let mut used = 0;
    let mut out = Vec::new();
    for r in rows {
        let t = est_tokens(&r.0) + est_tokens(&r.1) + 2;
        if used + t > cap {
            break;
        }
        used += t;
        out.push(r);
    }
    (out, used)
}

/// `s` cut to `n` characters, `...` the last three.
#[cfg(feature = "tab-http")]
fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut out: String = s.chars().take(n.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

/// A body (request or response) on one line with its secrets masked:
/// JSON through the store's `mask_value` (then `mask_text`), anything
/// else through `mask_text`; at most `n` characters.
#[cfg(feature = "tab-http")]
fn masked_body(body: &str, n: usize) -> String {
    let shown =
        kludge_storage::mask_value(kludge_storage::HTTP_HISTORY_BODY_TABLE, body.as_bytes()).shown;
    let line = match shown {
        kludge_storage::Shown::Text(t) => kludge_storage::Shown::Text(mask_text(&t).0).one_line(),
        other => mask_text(&other.one_line()).0,
    };
    cut(&line, n)
}

/// The HTTP history's best rows for `question`, at most `k`: the `kl http
/// history <query>` search first (every word, or the full-text index),
/// then an any-word full-text match of its words (stop words dropped),
/// each row read whole and masked - `history show`'s masking
/// (`history_entry_headless` without reveal), then the URL by `mask_text`
/// (its password too), each request header by the store's rule
/// (`is_secret_header`: `is_masked_var`, the credential headers; no scheme
/// kept), the bodies by [`masked_body`].
#[cfg(feature = "tab-http")]
fn http_rows(kv: &dyn KvStore, question: &str, k: usize) -> Vec<HttpRow> {
    let mut ids: Vec<i64> = kludge_tab_http::history_headless(kv, k, question, false)
        .into_iter()
        .map(|r| r.id)
        .collect();
    let terms = kludge_kg::hybrid::text_terms(question);
    if ids.len() < k
        && !terms.is_empty()
        && let Some(ts) = kv.text_search()
    {
        let hits = ts
            .search_any(kludge_storage::HTTP_HISTORY_TABLE, &terms, k * 4)
            .unwrap_or_default();
        for h in hits {
            let Some(key) = kludge_storage::fts::id_key(&h.id) else {
                continue;
            };
            let Ok(key) = <[u8; 8]>::try_from(key.as_slice()) else {
                continue;
            };
            let id = i64::from_be_bytes(key);
            if ids.len() >= k {
                break;
            }
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids.into_iter()
        .filter_map(|id| kludge_tab_http::history_entry_headless(kv, id, false))
        .map(|d| {
            let r = &d.row;
            let url = mask_text(&r.url).0;
            let title = format!("http: {} {url} -> {} (#{})", r.method, r.status, r.id);
            let mut body = String::new();
            let headers: Vec<String> = d
                .request_headers
                .iter()
                .map(|(k, v)| {
                    // A credential leaves no scheme behind in a prompt.
                    let v = if kludge_storage::is_secret_header(k, v) {
                        kludge_storage::MASK.to_string()
                    } else {
                        mask_text(v).0
                    };
                    format!("{k}: {v}")
                })
                .collect();
            if !headers.is_empty() {
                body.push_str(&format!("request headers: {}\n", headers.join("; ")));
            }
            if !d.request_body.trim().is_empty() {
                body.push_str(&format!(
                    "request body: {}\n",
                    masked_body(&d.request_body, HTTP_REQUEST_CHARS)
                ));
            }
            body.push_str(&format!(
                "response: {} {}\n",
                r.status,
                d.status_text.trim()
            ));
            if !d.body.trim().is_empty() {
                body.push_str(&format!(
                    "response body: {}\n",
                    masked_body(&d.body, HTTP_BODY_CHARS)
                ));
            }
            let source = Source {
                kind: "http",
                reference: format!("{} {url}  #{}", r.method, r.id),
                root: None,
                score: 0.0,
            };
            (title, body, source)
        })
        .collect()
}

/// Without the HTTP tab there is no history to read.
#[cfg(not(feature = "tab-http"))]
fn http_rows(_: &dyn KvStore, _: &str, _: usize) -> Vec<HttpRow> {
    Vec::new()
}

#[cfg(test)]
mod tests;
