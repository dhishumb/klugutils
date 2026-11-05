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

use std::sync::Arc;
use std::time::Instant;

use kludge_agents::embeddings::EmbeddingClient;
use kludge_storage::vec_meta::{self, Verdict};
use kludge_storage::{KvStore, VectorStore};
use serde_json::json;

use crate::cli_out::{Args, EXIT_USAGE, Out, Usage};

/// Every `embeddings` verb's usage line(s) (completions read the flags).
pub(crate) const VERBS: &[(&str, &str)] = &[(
    "check",
    "kludge embeddings check [--json]\n\
     Build the embedder from [router.embeddings] in this process, embed one\n\
     probe and compare every vector table with it: the embedder, the probe's\n\
     time (a model load included), each table's rows / dim / model, a\n\
     verdict. Exit 1 on a failure or a mismatch, with the fix. Read-only.",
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

/// What `check` works over: the store and the embedder.
pub(crate) struct CheckEnv {
    pub kv: Arc<dyn KvStore>,
    pub vec: Arc<dyn VectorStore>,
    pub client: Arc<EmbeddingClient>,
    pub rt: tokio::runtime::Handle,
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
    let env = CheckEnv {
        kv: opened.kv.clone(),
        vec: opened.vec.clone(),
        client: Arc::new(EmbeddingClient::new(config.router.embeddings.clone())),
        rt,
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
    let infos = vec_meta::vector_tables(env.kv.as_ref(), env.vec.as_ref()).unwrap_or_default();
    let mut tables = Vec::new();
    let mut mismatched: Vec<String> = Vec::new();
    for i in &infos {
        let (word, detail) = match vec_meta::verdict(i, &active) {
            Verdict::Empty => ("empty", String::new()),
            Verdict::Ok => ("ok", String::new()),
            Verdict::AssumedMatch => (
                "ok",
                "no record of its model; same dimension, assumed".to_string(),
            ),
            Verdict::Unknown => ("unknown", "the model's dimension is not known".to_string()),
            Verdict::Mismatch(why) => {
                mismatched.push(i.table.clone());
                ("mismatch", why)
            }
        };
        let tail = match (word, detail.is_empty()) {
            ("mismatch", _) => format!("MISMATCH - {detail}"),
            (w, true) => w.to_string(),
            (w, false) => format!("{w} ({detail})"),
        };
        text.push(vec_meta::table_line(i, &tail));
        tables.push(json!({
            "table": i.table,
            "rows": i.rows,
            "dim": i.dim,
            "model": i.identity.as_ref().map(|id| id.model.clone()),
            "backend": i.identity.as_ref().map(|id| id.backend.clone()),
            "verdict": word,
            "detail": detail,
        }));
    }
    if infos.is_empty() {
        text.push("(no vector tables yet)".to_string());
    }
    let (verdict, line, fix) = match &probe {
        Err(e) => ("failed", format!("FAILED - {e}"), Some(fix_for(e))),
        Ok(_) if !mismatched.is_empty() => (
            "mismatch",
            format!(
                "MISMATCH - {} written by another model: {}",
                if mismatched.len() == 1 {
                    "a table"
                } else {
                    "tables"
                },
                mismatched.join(", ")
            ),
            Some(
                "start or restart the server (kludge server restart): it re-embeds them by \
                 itself - kludge server status shows the progress"
                    .to_string(),
            ),
        ),
        Ok(_) => ("ok", "ok".to_string(), None),
    };
    text.push(format!("verdict: {line}"));
    if let Some(f) = &fix {
        text.push(format!("fix: {f}"));
    }
    let value = json!({
        "embedder": {"backend": active.backend, "model": active.model, "dim": active.dim},
        "probe": probe_json,
        "tables": tables,
        "verdict": verdict,
        "fix": fix,
    });
    let mut out = Out::data(json, value, text.join("\n") + "\n");
    out.failed = verdict != "ok";
    out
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
                vec_meta::record(
                    self.db.as_ref(),
                    kludge_storage::NOTES_TABLE,
                    &kludge_storage::VecIdentity::new("bundled", m, dim),
                )
                .unwrap();
            }
        }

        fn check(&self, client: EmbeddingClient, json: bool) -> Out {
            check(
                &CheckEnv {
                    kv: self.db.clone(),
                    vec: self.db.clone(),
                    client: Arc::new(client),
                    rt: self.rt.handle().clone(),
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
            vec_meta::recorded(fx.db.as_ref(), kludge_storage::NOTES_TABLE),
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
