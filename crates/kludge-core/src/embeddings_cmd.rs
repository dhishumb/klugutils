//! `kludge embeddings check [--json]`: is the embedder working, and does
//! the store's every vector table hold its vectors?
//!
//! Read-only. Builds the embedder from the store's `[router.embeddings]`
//! in this process (as `kludge kg search` does - the bundled model loads
//! here), embeds one probe, and compares every vector table with it
//! (`kludge_storage::vec_meta`): the identity, the probe's time (the
//! model load included), each table's rows / dimension / model, a verdict
//! line and, when something is wrong, the fix in one line. Exit 0 when
//! all is well, 1 on a failed probe or a mismatched table, 2 on a usage
//! error (the `cli_out` contract). Nothing is written: a mismatch is the
//! server's to convert (`reembed.rs`), on its next start or reload.
//!
//! **A running server is asked first** (`ClientMsg::Status`, its
//! `ServerStatus::json`): its table rows carry what only it knows - a
//! table it is converting is `reembedding` with `progress: {done,
//! total}`, a mismatch it will convert next is `queued`. While it
//! converts, nothing is the user's to do: verdict `reembedding`,
//! `verdict: re-embedding by the server: n/m`, no fix, exit 0. With no
//! server the store is judged alone: a mismatch - or a rebuild a
//! restart cut short (`reembedding` rows) - is `mismatch` with the fix
//! (start the server), exit 1.

use std::sync::Arc;
use std::time::Instant;

use kludge_agents::embeddings::EmbeddingClient;
use kludge_storage::{KvStore, VectorStore};
use serde_json::{Value, json};

use crate::cli_out::{Args, EXIT_USAGE, Out, Usage};

/// Every `embeddings` verb's usage line(s) (completions read the flags).
pub(crate) const VERBS: &[(&str, &str)] = &[(
    "check",
    "kludge embeddings check [--json]\n\
     Build the embedder from [router.embeddings] in this process, embed one\n\
     probe and compare every vector table with it: the embedder, the probe's\n\
     time (a model load included), each table's rows / dim / model, a\n\
     verdict. A running server says what it is re-embedding (exit 0).\n\
     Exit 1 on a failure or a mismatch, with the fix. Read-only.",
)];

/// The usage of `verb` (empty when there is none).
pub(crate) fn usage_of(verb: &str) -> &'static str {
    VERBS
        .iter()
        .find(|(v, _)| *v == verb)
        .map_or("", |(_, u)| u)
}

fn help_text() -> String {
    let mut out = String::from("usage:\n");
    for (_, u) in VERBS {
        for l in u.lines() {
            out.push_str("  ");
            out.push_str(l.trim_start());
            out.push('\n');
        }
    }
    out
}

/// What `check` works over: the store and the embedder, and a running
/// server's status (`ServerStatus::json`), when one answers.
pub(crate) struct CheckEnv {
    pub kv: Arc<dyn KvStore>,
    pub vec: Arc<dyn VectorStore>,
    pub client: Arc<EmbeddingClient>,
    pub rt: tokio::runtime::Handle,
    pub server: Option<Value>,
}

/// `args` after `embeddings`: `--json` for `check`.
pub(crate) fn parse(args: &[String]) -> Result<bool, Usage> {
    let Some((verb, rest)) = args.split_first() else {
        return Err(Usage("embeddings: which verb? (check)".into()));
    };
    if verb != "check" {
        return Err(Usage(format!("embeddings: unknown verb `{verb}`")));
    }
    let mut a = Args::new(rest);
    let json = a.flag(&["--json"]);
    a.positionals(0, 0)?;
    Ok(json)
}

/// `kludge embeddings ...`.
pub(crate) fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    if matches!(
        args.first().map(String::as_str),
        None | Some("--help" | "-h" | "help")
    ) {
        print!("{}", help_text());
        return Ok(());
    }
    let json = match parse(args) {
        Ok(j) => j,
        Err(Usage(why)) => {
            let out = Out::usage_error(usage_of("check"), why);
            let code = out.emit();
            debug_assert_eq!(code, EXIT_USAGE);
            return crate::cli_out::exit(code);
        }
    };
    let (config, warning) = crate::config_cmd::cli_config()?;
    let opened = crate::config_cmd::open_db()?;
    // The server's own view of its conversion, when one answers (an
    // older or unreachable one: judged from the store alone).
    let server = crate::server::server_running()
        .then(crate::client::fetch_status_json)
        .and_then(Result::ok);
    let env = CheckEnv {
        kv: opened.kv.clone(),
        vec: opened.vec.clone(),
        client: Arc::new(EmbeddingClient::new(config.router.embeddings.clone())),
        rt,
        server,
    };
    let mut out = check(&env, json);
    if let Some(w) = warning {
        out = out.note(format!("kludge: {w}"));
    }
    crate::cli_out::exit(out.emit())
}

/// The check: probe, compare, verdict.
pub(crate) fn check(env: &CheckEnv, json: bool) -> Out {
    let started = Instant::now();
    let client = env.client.clone();
    let probe = env
        .rt
        .block_on(async move { client.embed(crate::reembed::PROBE_TEXT).await });
    let ms = started.elapsed().as_millis() as u64;
    let active = env.client.identity();
    let mut text = vec![format!("embedder: {}", active.label())];
    let probe_json = match &probe {
        Ok(v) => {
            text.push(format!("probe: ok, {}-dim, {ms} ms", v.len()));
            json!({"ok": true, "dim": v.len(), "ms": ms, "error": null})
        }
        Err(e) => {
            text.push(format!("probe: failed - {e}"));
            json!({"ok": false, "dim": null, "ms": ms, "error": e})
        }
    };
    // The rows: the server's (it knows what it converts), else the
    // store's alone.
    let rows: Vec<Value> = match env
        .server
        .as_ref()
        .and_then(|v| v.get("tables"))
        .and_then(Value::as_array)
    {
        Some(t) => t.clone(),
        None => crate::reembed::table_reports(env.kv.as_ref(), env.vec.as_ref(), &active, None)
            .iter()
            .map(crate::reembed::TableReport::json)
            .collect(),
    };
    let word = |r: &Value| r["verdict"].as_str().unwrap_or("").to_string();
    for r in &rows {
        text.push(row_line(r));
    }
    if rows.is_empty() {
        text.push("(no vector tables yet)".to_string());
    }
    let named = |w: &str| -> Vec<String> {
        rows.iter()
            .filter(|r| word(r) == w)
            .filter_map(|r| r["table"].as_str().map(str::to_string))
            .collect()
    };
    let (mismatched, converting) = (named("mismatch"), named("reembedding"));
    // The server's pass waits (the embedder is not there): its reason.
    let waiting: Option<String> = env.server.as_ref().and_then(|v| {
        fn state(s: &Value) -> Option<String> {
            s.as_str()?.strip_prefix("waiting: ").map(str::to_string)
        }
        state(&v["reembed"]["state"]).or_else(|| rows.iter().find_map(|r| state(&r["state"])))
    });
    let (verdict, line, fix) = match &probe {
        Err(e) => ("failed", format!("FAILED - {e}"), Some(fix_for(e))),
        Ok(_) if mismatched.is_empty() && converting.is_empty() => ("ok", "ok".to_string(), None),
        Ok(_) if env.server.is_some() && waiting.is_none() => {
            let (done, total) = rows
                .iter()
                .filter_map(|r| {
                    let p = r.get("progress")?;
                    Some((p["done"].as_u64()?, p["total"].as_u64()?))
                })
                .fold((0, 0), |(d, t), (a, b)| (d + a, t + b));
            let line = if total > 0 {
                format!("re-embedding by the server: {done}/{total}")
            } else {
                format!(
                    "re-embedding by the server: queued - {}",
                    mismatched.join(", ")
                )
            };
            ("reembedding", line, None)
        }
        Ok(_) => {
            let all: Vec<String> = mismatched.iter().chain(&converting).cloned().collect();
            let fix = match &waiting {
                Some(why) => format!("the server's re-embed waits ({why}): {}", fix_for(why)),
                None => "start or restart the server (kludge server restart): it re-embeds them \
                         by itself - kludge server status shows the progress"
                    .to_string(),
            };
            (
                "mismatch",
                format!(
                    "MISMATCH - {} written by another model: {}",
                    if all.len() == 1 { "a table" } else { "tables" },
                    all.join(", ")
                ),
                Some(fix),
            )
        }
    };
    text.push(format!("verdict: {line}"));
    if let Some(f) = &fix {
        text.push(format!("fix: {f}"));
    }
    let value = json!({
        "embedder": {"backend": active.backend, "model": active.model, "dim": active.dim},
        "probe": probe_json,
        "tables": rows,
        "verdict": verdict,
        "fix": fix,
        "server": env.server.is_some(),
    });
    let mut out = Out::data(json, value, text.join("\n") + "\n");
    out.failed = !matches!(verdict, "ok" | "reembedding");
    out
}

/// One table's line from its JSON row: `notes/items  2 rows  768-dim
/// nomic-embed-text  MISMATCH - <why>` / `... re-embedding 75/302` /
/// `... ok`.
fn row_line(r: &Value) -> String {
    let rows = r["rows"].as_u64().unwrap_or(0);
    let dim = match r["dim"].as_u64() {
        Some(d) => format!("{d}-dim"),
        None => "-".to_string(),
    };
    let detail = r["detail"].as_str().unwrap_or("");
    let tail = match (
        r["verdict"].as_str().unwrap_or(""),
        r["progress"].as_object(),
    ) {
        ("reembedding", Some(p)) => format!(
            "re-embedding {}/{}",
            p.get("done").and_then(Value::as_u64).unwrap_or(0),
            p.get("total").and_then(Value::as_u64).unwrap_or(0)
        ),
        ("mismatch", _) => match r["state"].as_str() {
            Some(st) => format!("MISMATCH - {detail} ({st})"),
            None => format!("MISMATCH - {detail}"),
        },
        (w, _) if detail.is_empty() => w.to_string(),
        (w, _) => format!("{w} ({detail})"),
    };
    format!(
        "{}  {rows} row{}  {dim}  {}  {tail}",
        r["table"].as_str().unwrap_or(""),
        if rows == 1 { "" } else { "s" },
        r["model"].as_str().unwrap_or("unknown")
    )
}

/// The one-line fix for a failed probe.
fn fix_for(why: &str) -> String {
    if why.contains("fetch-models") {
        "kludge fetch-models (a running server picks the files up on its next search)".into()
    } else if why.contains("disabled by config") {
        "set [router.embeddings] backend (kludge config edit)".into()
    } else if why.contains("feature is not compiled in") {
        "use a build with the bundled-embeddings feature, or another [router.embeddings] backend"
            .into()
    } else {
        "check [router.embeddings] (kludge config edit) and that its backend answers, then \
         run this again"
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fx {
        db: Arc<kludge_storage::SqliteStore>,
        rt: tokio::runtime::Runtime,
        dir: std::path::PathBuf,
    }

    impl Fx {
        fn new(tag: &str) -> Self {
            let dir = crate::search::test_dir(tag);
            Self {
                db: Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap()),
                rt: tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .unwrap(),
                dir,
            }
        }

        fn notes(&self, dim: usize, model: Option<&str>) {
            let row = |id: &str| kludge_storage::VectorRow {
                id: id.into(),
                embedding: vec![0.25; dim],
                payload: json!({"title": id, "body_md": "x"}),
            };
            self.db
                .upsert(kludge_storage::NOTES_TABLE, &[row("a"), row("b")])
                .unwrap();
            if let Some(m) = model {
                kludge_storage::vec_meta::record(
                    self.db.as_ref(),
                    kludge_storage::NOTES_TABLE,
                    &kludge_storage::VecIdentity::new("bundled", m, dim),
                )
                .unwrap();
            }
        }

        fn check(&self, client: EmbeddingClient, json: bool) -> Out {
            self.check_with(client, None, json)
        }

        fn check_with(&self, client: EmbeddingClient, server: Option<Value>, json: bool) -> Out {
            check(
                &CheckEnv {
                    kv: self.db.clone(),
                    vec: self.db.clone(),
                    client: Arc::new(client),
                    rt: self.rt.handle().clone(),
                    server,
                },
                json,
            )
        }
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn the_verb_parses() {
        let a = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(parse(&a(&["check"])).unwrap(), false);
        assert_eq!(parse(&a(&["check", "--json"])).unwrap(), true);
        assert!(parse(&a(&["check", "extra"])).is_err());
        assert!(parse(&a(&["check", "--nope"])).is_err());
        assert!(parse(&a(&["probe"])).is_err());
        assert!(usage_of("check").starts_with("kludge embeddings check [--json]"));
    }

    /// The model the store was written with: every line, exit 0.
    #[test]
    fn ok_when_the_tables_are_the_models() {
        let fx = Fx::new("emb-check-ok");
        fx.notes(384, Some("bge-small-en-v1.5"));
        let out = fx.check(
            EmbeddingClient::with_fake_model_named("bge-small-en-v1.5", 384),
            false,
        );
        let lines: Vec<&str> = out.stdout.lines().collect();
        assert_eq!(lines[0], "embedder: bundled bge-small-en-v1.5 (384-dim)");
        assert!(lines[1].starts_with("probe: ok, 384-dim, "), "{lines:?}");
        assert_eq!(
            lines[2],
            "notes/items  2 rows  384-dim  bge-small-en-v1.5  ok"
        );
        assert_eq!(lines[3], "verdict: ok");
        assert_eq!(lines.len(), 4);
        assert_eq!(out.code(), 0);
    }

    /// 768-dim notes and a 384-dim model: MISMATCH, the fix, exit 1; the
    /// JSON says the same; nothing written.
    #[test]
    fn a_mismatch_exits_1_with_the_fix() {
        let fx = Fx::new("emb-check-mismatch");
        fx.notes(768, None);
        let out = fx.check(
            EmbeddingClient::with_fake_model_named("bge-small-en-v1.5", 384),
            false,
        );
        let lines: Vec<&str> = out.stdout.lines().collect();
        assert_eq!(
            lines[2],
            "notes/items  2 rows  768-dim  unknown  MISMATCH - written by an unknown model at \
             768-dim, the active model makes 384"
        );
        assert_eq!(
            lines[3],
            "verdict: MISMATCH - a table written by another model: notes/items"
        );
        assert!(
            lines[4].starts_with("fix: start or restart the server"),
            "{lines:?}"
        );
        assert_eq!(out.code(), 1);
        let out = fx.check(
            EmbeddingClient::with_fake_model_named("bge-small-en-v1.5", 384),
            true,
        );
        let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(v["verdict"], "mismatch");
        assert_eq!(v["tables"][0]["verdict"], "mismatch");
        assert_eq!(v["tables"][0]["dim"], 768);
        assert_eq!(v["embedder"]["dim"], 384);
        assert_eq!(out.code(), 1);
        assert_eq!(
            kludge_storage::vec_meta::recorded(fx.db.as_ref(), kludge_storage::NOTES_TABLE),
            None
        );
    }

    /// Bundled with its model files missing: the probe fails, the fix is
    /// `kludge fetch-models`, exit 1.
    #[test]
    fn a_missing_model_fails_with_fetch_models() {
        let fx = Fx::new("emb-check-missing");
        let mut cfg = kludge_config::EmbeddingsConfig {
            backend: kludge_config::EmbeddingBackend::Bundled,
            model: "bge-small-en-v1.5".into(),
            ..Default::default()
        };
        cfg.bundled.model_dir = fx.dir.join("models").display().to_string();
        let out = fx.check(EmbeddingClient::new(cfg), false);
        let lines: Vec<&str> = out.stdout.lines().collect();
        assert_eq!(
            lines[0],
            "embedder: bundled bge-small-en-v1.5 (dim unknown)"
        );
        assert!(lines[1].starts_with("probe: failed - "), "{lines:?}");
        assert_eq!(lines[2], "(no vector tables yet)");
        assert!(lines[3].starts_with("verdict: FAILED - "), "{lines:?}");
        #[cfg(feature = "bundled-embeddings")]
        assert!(
            lines[4].starts_with("fix: kludge fetch-models"),
            "{lines:?}"
        );
        assert_eq!(out.code(), 1);
        let out = fx.check(
            EmbeddingClient::new(kludge_config::EmbeddingsConfig {
                backend: kludge_config::EmbeddingBackend::Disabled,
                ..Default::default()
            }),
            true,
        );
        let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(v["verdict"], "failed");
        assert_eq!(
            v["fix"],
            "set [router.embeddings] backend (kludge config edit)"
        );
    }
}
