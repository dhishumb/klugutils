//! The re-embed conversion: a vector table written by another embedder
//! fixes itself ("a data change ships with its conversion").
//!
//! Vectors are only comparable with a query from the model that made
//! them. Every writer records its embedder beside the table
//! (`kludge_storage::vec_meta`); this pass compares each vector table
//! with the server's active `EmbeddingClient` and, on a mismatch,
//! re-embeds it in the background:
//!
//! - **`notes/items`**: every note's stored payload is embedded again
//!   with the save path's text (`NoteStore::embed_text_of`), then
//!   `VectorStore::replace_vectors` swaps every vector in **one
//!   transaction** (the vec0 table recreated at the new dimension, the
//!   ids, payloads and full text untouched; a row changed meanwhile is
//!   re-embedded and the swap tried again). No note is ever without its
//!   row: until the swap commits the old vectors stay.
//! - **`coder/index/chunks`**: `Index::reset_for_reembed` and every root
//!   through the upgrade pass (`IndexUpgrade::queue_reembed`, its
//!   `index: re-embedding (n/m)` line).
//! - A legacy table (no record) at the active model's dimension is
//!   assumed to be that model's: recorded, not re-embedded.
//!
//! While a table converts, a search over it answers `re-embedding for
//! <model>: n/m` (`VectorStore::set_busy`). Nothing runs while the
//! embedder is unavailable; the reason shows on the status row and in
//! `kludge server status`.
//!
//! The `IndexUpgrade` shape: one `Arc<Reembed>` on `Services`; every
//! session's `poll_async` calls [`Reembed::maybe_start`] (a lock when
//! nothing is due). A check is due at start, when the embedder's
//! generation moved (a reload changed `[router.embeddings]`, missing
//! model files turned up) and, while it waits, once a [`RETRY`]. The
//! check and the conversion run on one `kludge-reembed` thread - never a
//! session thread, a runtime thread or the chat lock.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kludge_agents::embeddings::EmbeddingClient;
use kludge_agents::index::Index;
use kludge_storage::vec_meta::{self, ActiveIdentity, VecTableInfo, Verdict};
use kludge_storage::{CODER_CHUNKS_TABLE, KvStore, NOTES_TABLE, Replaced, VectorRow, VectorStore};

use crate::index_upgrade::{IndexUpgrade, took_text};

/// How often a waiting check (embedder unavailable) tries again.
pub const RETRY: Duration = Duration::from_secs(60);
/// How long the "re-embedded" line stays on the status row.
pub const DONE_SHOWN: Duration = Duration::from_secs(30);
/// The text a probe embeds to learn an HTTP backend's dimension.
pub const PROBE_TEXT: &str = "kludge embeddings probe";
/// Tries at a notes swap a concurrent edit keeps beating.
const SWAP_TRIES: usize = 4;

/// What the pass needs: the shared handles.
#[derive(Clone)]
pub struct Deps {
    pub kv: Arc<dyn KvStore>,
    pub vec: Arc<dyn VectorStore>,
    pub embed: Arc<EmbeddingClient>,
    pub index: Arc<Index>,
    pub upgrade: Arc<IndexUpgrade>,
    pub rt: tokio::runtime::Handle,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    /// Re-embedding `table`'s rows: `done` of `total`.
    Running {
        table: String,
        model: String,
        done: usize,
        total: usize,
    },
    /// Finished at `at`: what it did.
    Done { text: String, at: Instant },
    /// A mismatch, and the embedder can't fix it now.
    Waiting { reason: String },
}

#[derive(Default)]
struct State {
    phase: Phase,
    running: bool,
    /// The embedder generation the last check saw.
    checked_gen: Option<u64>,
    /// When the last check ran, for the waiting retry.
    last_check: Option<Instant>,
    /// Tables converted so far (tests).
    converted: Vec<String>,
}

/// The server's re-embed pass (`Services::reembed`).
pub struct Reembed {
    state: Mutex<State>,
    /// Never starts. Every `Services` a test builds is off (no test
    /// session converts behind its test); [`Reembed::live`] runs.
    off: bool,
}

impl Default for Reembed {
    fn default() -> Self {
        Self {
            state: Mutex::new(State::default()),
            off: cfg!(test),
        }
    }
}

impl Reembed {
    /// One that runs, for the tests that drive it.
    #[cfg(test)]
    pub fn live() -> Self {
        Self {
            state: Mutex::new(State::default()),
            off: false,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Start the worker when a check is due (`now`: the injected clock):
    /// never checked, the embedder's generation moved, or the last check
    /// waited and [`RETRY`] passed. Returns whether a worker started.
    pub fn maybe_start(self: &Arc<Self>, now: Instant, deps: &Deps) -> bool {
        if self.off {
            return false;
        }
        let generation = deps.embed.generation();
        {
            let mut st = self.lock();
            if st.running {
                return false;
            }
            let moved = st.checked_gen != Some(generation);
            let retry = matches!(st.phase, Phase::Waiting { .. })
                && st.last_check.is_none_or(|t| now.duration_since(t) >= RETRY);
            if !moved && !retry {
                return false;
            }
            st.running = true;
            st.checked_gen = Some(generation);
            st.last_check = Some(now);
        }
        let me = self.clone();
        let d = deps.clone();
        let spawned = std::thread::Builder::new()
            .name("kludge-reembed".into())
            .spawn(move || {
                me.run(&d);
                me.lock().running = false;
            });
        if spawned.is_err() {
            self.lock().running = false;
            return false;
        }
        true
    }

    /// The check and, on a mismatch, the conversion (the worker; tests
    /// call it directly).
    pub fn run(&self, d: &Deps) {
        let Ok(infos) = vec_meta::vector_tables(d.kv.as_ref(), d.vec.as_ref()) else {
            return;
        };
        let mut active = d.embed.identity();
        let needs_dim =
            active.dim.is_none() && infos.iter().any(|i| i.rows > 0 && i.identity.is_none());
        let reason = d.embed.unavailable_reason();
        if needs_dim && reason.is_none() {
            // An HTTP backend's dimension: one probe embed.
            let embed = d.embed.clone();
            match d.rt.block_on(async move { embed.embed(PROBE_TEXT).await }) {
                Ok(_) => active = d.embed.identity(),
                Err(e) => return self.wait(format!("probe embed: {e}")),
            }
        }
        let mut mismatched: Vec<&VecTableInfo> = Vec::new();
        for info in &infos {
            match vec_meta::verdict(info, &active) {
                Verdict::AssumedMatch => {
                    if let Some(id) = active.known() {
                        log(&format!(
                            "{}: no record of its model; {}-dim like {}, assumed to be its vectors",
                            info.table,
                            info.dim,
                            active.label()
                        ));
                        let _ = vec_meta::record(d.kv.as_ref(), &info.table, &id);
                    }
                }
                Verdict::Mismatch(why) => {
                    log(&format!("{}: {why}", info.table));
                    mismatched.push(info);
                }
                Verdict::Empty | Verdict::Ok | Verdict::Unknown => {}
            }
        }
        if mismatched.is_empty() {
            let mut st = self.lock();
            if matches!(st.phase, Phase::Waiting { .. }) {
                st.phase = Phase::Idle;
            }
            return;
        }
        if let Some(reason) = reason {
            // A model whose load failed: ask again (a no-op within its
            // minute), so the next check finds it loaded - this pass is a
            // use of the embedder too.
            if d.embed.model_state() == kludge_agents::embeddings::ModelState::Failed {
                d.embed.begin_load();
            }
            return self.wait(reason);
        }
        let started = Instant::now();
        let mut done: Vec<String> = Vec::new();
        for info in mismatched {
            let res = match info.table.as_str() {
                NOTES_TABLE => self.reembed_notes(d, &active, info.rows),
                CODER_CHUNKS_TABLE => self.reembed_index(d, &active),
                other => {
                    log(&format!(
                        "{other}: no conversion for this table; left as it is"
                    ));
                    continue;
                }
            };
            match res {
                Ok(what) => {
                    self.lock().converted.push(info.table.clone());
                    done.push(what);
                }
                Err(e) => return self.wait(e),
            }
        }
        if done.is_empty() {
            self.lock().phase = Phase::Idle;
            return;
        }
        let text = format!(
            "embeddings: re-embedded for {} - {} ({})",
            active.model,
            done.join(", "),
            took_text(started.elapsed())
        );
        log(&text);
        self.lock().phase = Phase::Done {
            text,
            at: Instant::now(),
        };
    }

    fn wait(&self, reason: String) {
        log(&format!("re-embed waiting: {reason}"));
        self.lock().phase = Phase::Waiting { reason };
    }

    /// Every note embedded again from its stored payload, then one swap.
    fn reembed_notes(
        &self,
        d: &Deps,
        active: &ActiveIdentity,
        rows: usize,
    ) -> Result<String, String> {
        let model = active.model.clone();
        let busy = |n: usize, total: usize| {
            d.vec.set_busy(
                NOTES_TABLE,
                Some(format!("re-embedding for {model}: {n}/{total}")),
            );
        };
        busy(0, rows);
        // Running from here (the first embed may load the model first).
        self.progress(NOTES_TABLE, &active.model, 0, rows);
        let res = (|| {
            // id -> (payload embedded, vector): a retry re-embeds only
            // what changed.
            let mut done: std::collections::HashMap<String, VectorRow> =
                std::collections::HashMap::new();
            for _ in 0..SWAP_TRIES {
                let listed = d.vec.list(NOTES_TABLE, usize::MAX)?;
                let total = listed.len();
                let mut batch = Vec::with_capacity(total);
                for (i, (id, payload)) in listed.into_iter().enumerate() {
                    let fresh = done.get(&id).filter(|r| r.payload == payload).cloned();
                    let row = match fresh {
                        Some(r) => r,
                        None => {
                            let text = note_text(&payload);
                            let embed = d.embed.clone();
                            let v =
                                d.rt.block_on(async move { embed.embed(&text).await })
                                    .map_err(|e| format!("re-embedding {NOTES_TABLE}: {e}"))?;
                            VectorRow {
                                id,
                                embedding: v,
                                payload,
                            }
                        }
                    };
                    done.insert(row.id.clone(), row.clone());
                    batch.push(row);
                    self.progress(NOTES_TABLE, &active.model, i + 1, total);
                    busy(i + 1, total);
                }
                let Some(dim) = batch.first().map(|r| r.embedding.len()) else {
                    return Ok("no notes left".to_string());
                };
                let id = d.embed.written(dim);
                match d.vec.replace_vectors(NOTES_TABLE, &id, &batch)? {
                    Replaced::Done(n) => return Ok(format!("{n} note{}", plural(n))),
                    Replaced::Stale(ids) => log(&format!(
                        "{NOTES_TABLE}: {} changed meanwhile, again",
                        ids.len()
                    )),
                }
            }
            Err(format!(
                "{NOTES_TABLE}: notes kept changing during the swap; next check tries again"
            ))
        })();
        d.vec.set_busy(NOTES_TABLE, None);
        res
    }

    /// The code index: reset, then every root through the upgrade pass.
    fn reembed_index(&self, d: &Deps, active: &ActiveIdentity) -> Result<String, String> {
        let roots = d.index.reset_for_reembed()?;
        let n = roots.len();
        d.upgrade.queue_reembed(&d.index, roots, &active.model);
        // Start its worker now, not on the next tick.
        let watch_git = false;
        d.upgrade.maybe_start(Instant::now(), &d.index, watch_git);
        Ok(format!("the code index ({n} repo{} queued)", plural(n)))
    }

    fn progress(&self, table: &str, model: &str, done: usize, total: usize) {
        self.lock().phase = Phase::Running {
            table: table.to_string(),
            model: model.to_string(),
            done,
            total,
        };
    }

    /// The status-row line, if any.
    pub fn notice(&self, now: Instant) -> Option<String> {
        match &self.lock().phase {
            Phase::Idle => None,
            Phase::Running {
                table,
                model,
                done,
                total,
            } => Some(format!(
                "embeddings: re-embedding {table} for {model}: {done}/{total}"
            )),
            Phase::Done { text, at } => {
                (now.saturating_duration_since(*at) < DONE_SHOWN).then(|| text.clone())
            }
            Phase::Waiting { reason } => Some(format!("embeddings: re-embed waiting - {reason}")),
        }
    }

    /// What a mismatched table's status line ends with: `re-embedding
    /// n/m` only while a pass is converting that table, else the waiting
    /// reason, else `queued` (the next check converts it).
    pub fn table_state(&self, table: &str) -> String {
        match &self.lock().phase {
            Phase::Running {
                table: t,
                done,
                total,
                ..
            } if t == table => format!("re-embedding {done}/{total}"),
            Phase::Waiting { reason } => format!("waiting: {reason}"),
            _ => "queued".to_string(),
        }
    }

    /// Whether a worker is running (tests).
    #[cfg(test)]
    pub fn running(&self) -> bool {
        self.lock().running
    }

    /// The tables converted so far (tests).
    #[cfg(test)]
    pub fn converted(&self) -> Vec<String> {
        self.lock().converted.clone()
    }
}

/// The save path's text of a stored note (`NoteStore::embed_text_of`;
/// without the Notes tab built in, the same `title \n body_md`); a row
/// that is no note embeds its payload's JSON, so every row keeps a
/// vector.
fn note_text(payload: &serde_json::Value) -> String {
    #[cfg(feature = "tab-notes")]
    let text = kludge_tab_notes::NoteStore::embed_text_of(payload);
    #[cfg(not(feature = "tab-notes"))]
    let text = {
        let field = |k: &str| payload.get(k).and_then(|v| v.as_str());
        let (t, b) = (field("title"), field("body_md"));
        (t.is_some() || b.is_some()).then(|| format!("{}\n{}", t.unwrap_or(""), b.unwrap_or("")))
    };
    text.unwrap_or_else(|| payload.to_string())
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// One server-log line (stderr is the log under the daemon).
fn log(msg: &str) {
    use std::io::IsTerminal;
    if !std::io::stderr().is_terminal() {
        eprintln!("kludge server: {msg}");
    }
}

/// `kludge server status`'s embeddings lines after the first: one per
/// vector table, `notes/items  3 rows  768-dim  nomic-embed-text
/// MISMATCH - queued` / `... ok`. Store reads only.
pub fn table_lines(
    kv: &dyn KvStore,
    vec: &dyn VectorStore,
    active: &ActiveIdentity,
    reembed: &Reembed,
) -> Vec<String> {
    let Ok(infos) = vec_meta::vector_tables(kv, vec) else {
        return Vec::new();
    };
    infos
        .iter()
        .map(|i| {
            let tail = match vec_meta::verdict(i, active) {
                Verdict::Empty => "empty".to_string(),
                Verdict::Ok => "ok".to_string(),
                Verdict::AssumedMatch => "ok (no record; same dimension, assumed)".to_string(),
                Verdict::Unknown => "unknown (the model's dimension is not known yet)".to_string(),
                Verdict::Mismatch(_) => format!("MISMATCH - {}", reembed.table_state(&i.table)),
            };
            vec_meta::table_line(i, &tail)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index_upgrade::RunHook;

    fn dir(tag: &str) -> std::path::PathBuf {
        kludge_agents::index::canonical_root(&crate::search::test_dir(tag))
    }

    struct Fixture {
        store: Arc<kludge_storage::SqliteStore>,
        rt: tokio::runtime::Runtime,
        dirs: Vec<std::path::PathBuf>,
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let d = dir(tag);
            Self {
                store: Arc::new(kludge_storage::SqliteStore::open(d.join("kludge.db")).unwrap()),
                rt: tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .unwrap(),
                dirs: vec![d],
            }
        }

        fn deps(&self, embed: Arc<EmbeddingClient>) -> (Deps, Arc<IndexUpgrade>) {
            let index = Arc::new(Index::new(
                self.store.clone(),
                self.store.clone(),
                kludge_agents::embeddings::KgEmbedder::shared(
                    embed.clone(),
                    self.rt.handle().clone(),
                ),
                kludge_config::CoderIndexConfig::default(),
            ));
            let hook: RunHook = Arc::new(|_: &Index| {});
            let upgrade = Arc::new(IndexUpgrade::live(hook));
            (
                Deps {
                    kv: self.store.clone(),
                    vec: self.store.clone(),
                    embed,
                    index,
                    upgrade: upgrade.clone(),
                    rt: self.rt.handle().clone(),
                },
                upgrade,
            )
        }

        /// Notes as an older build (another model) left them: `dim`-dim
        /// vectors, `model` recorded (or nothing: legacy).
        fn notes(&self, n: usize, dim: usize, model: Option<&str>) {
            let rows: Vec<VectorRow> = (0..n)
                .map(|i| VectorRow {
                    id: format!("note-{i}"),
                    embedding: (0..dim).map(|j| ((i + j) % 7) as f32 + 0.5).collect(),
                    payload: serde_json::json!({
                        "title": format!("Note {i}"),
                        "body_md": format!("sourdough starter number {i}"),
                        "tags": [], "pinned": false, "attachments": [],
                        "created_at": 1, "updated_at": 1,
                    }),
                })
                .collect();
            self.store.upsert(NOTES_TABLE, &rows).unwrap();
            if let Some(m) = model {
                vec_meta::record(
                    self.store.as_ref(),
                    NOTES_TABLE,
                    &kludge_storage::VecIdentity::new("ollama", m, dim),
                )
                .unwrap();
            }
        }

        fn ids(&self) -> Vec<String> {
            let mut ids: Vec<String> = self
                .store
                .list(NOTES_TABLE, usize::MAX)
                .unwrap()
                .into_iter()
                .map(|(i, _)| i)
                .collect();
            ids.sort();
            ids
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            for d in &self.dirs {
                let _ = std::fs::remove_dir_all(d);
            }
        }
    }

    fn settle(u: &IndexUpgrade) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while u.running() {
            assert!(Instant::now() < deadline, "the upgrade never finished");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The brief's case: 768-dim notes written by nomic, the server now on
    /// a 384-dim model. Detected; every note re-embedded (count and ids
    /// unchanged); search works at 384; the identity updated; the status
    /// lines before and after.
    #[test]
    fn a_768_notes_table_is_re_embedded_for_a_384_model() {
        let f = Fixture::new("reembed-notes");
        f.notes(5, 768, Some("nomic-embed-text"));
        let before = f.ids();
        let embed = Arc::new(EmbeddingClient::with_fake_model_named("bge-small", 384));
        let (d, _) = f.deps(embed.clone());
        let r = Reembed::live();
        let active = embed.identity();
        let lines = table_lines(f.store.as_ref(), f.store.as_ref(), &active, &r);
        assert_eq!(
            lines,
            vec!["notes/items  5 rows  768-dim  nomic-embed-text  MISMATCH - queued"]
        );
        // The failure the user saw, before.
        let q = f.rt.block_on(embed.embed("sourdough")).unwrap();
        let e = VectorStore::search(f.store.as_ref(), NOTES_TABLE, &q, 3).unwrap_err();
        assert!(e.contains("768-dim"), "{e}");

        r.run(&d);
        assert_eq!(r.converted(), vec![NOTES_TABLE.to_string()]);
        assert_eq!(f.ids(), before, "count and ids unchanged");
        assert_eq!(
            VectorStore::dim(f.store.as_ref(), NOTES_TABLE).unwrap(),
            Some(384)
        );
        let hits = VectorStore::search(f.store.as_ref(), NOTES_TABLE, &q, 3).unwrap();
        assert_eq!(hits.len(), 3);
        let id = vec_meta::recorded(f.store.as_ref(), NOTES_TABLE).unwrap();
        assert_eq!(id.label(), "bundled bge-small (384-dim)");
        // A note's vector is the save path's: its title and body.
        let want =
            f.rt.block_on(embed.embed("Note 2\nsourdough starter number 2"))
                .unwrap();
        let raw = f.store.vector_rows_raw(NOTES_TABLE).unwrap();
        let got = raw.iter().find(|(i, _, _)| i == "note-2").unwrap();
        assert_eq!(got.1, want);
        assert!(
            r.notice(Instant::now())
                .unwrap()
                .starts_with("embeddings: re-embedded for bge-small - 5 notes ("),
            "{:?}",
            r.notice(Instant::now())
        );
        assert_eq!(
            table_lines(f.store.as_ref(), f.store.as_ref(), &active, &r),
            vec!["notes/items  5 rows  384-dim  bge-small  ok"]
        );
        // Nothing left to do: a second run converts nothing.
        r.run(&d);
        assert_eq!(r.converted().len(), 1);
    }

    /// The review's repro, in-process: a server with **no session**, the
    /// bundled-style model **unloaded** (its dimension known, nothing
    /// embedded yet), 768-dim notes and chunks with **no record**, a
    /// 384-dim model. The server's own ticker (`spawn_background_ticker`,
    /// what `serve()` starts) converts both: the notes re-embedded in
    /// place, the chunks dropped and their (rootless) index reset; the
    /// status says `queued` before, never `re-embedding` while idle.
    #[test]
    fn a_server_with_no_session_converts_an_unloaded_bundled_store() {
        let embed = Arc::new(EmbeddingClient::with_fake_model_named(
            "bge-small-en-v1.5",
            384,
        ));
        assert_eq!(
            embed.model_state(),
            kludge_agents::embeddings::ModelState::Unloaded
        );
        let services = crate::app::test_support::test_services_with_live_passes(embed.clone());
        let row = |id: &str, dim: usize| VectorRow {
            id: id.into(),
            embedding: (0..dim).map(|j| (j % 5) as f32 + 0.5).collect(),
            payload: serde_json::json!({"title": format!("bread {id}"), "body_md": "rye"}),
        };
        let notes: Vec<VectorRow> = ["a", "b", "c", "d"].iter().map(|i| row(i, 768)).collect();
        services.vec.upsert(NOTES_TABLE, &notes).unwrap();
        services
            .vec
            .upsert(CODER_CHUNKS_TABLE, &[row("k1", 768), row("k2", 768)])
            .unwrap();
        let active = embed.identity();
        assert_eq!(active.dim, Some(384), "known before any embed");
        let before = table_lines(
            services.kv.as_ref(),
            services.vec.as_ref(),
            &active,
            &services.reembed,
        );
        assert!(
            before.iter().all(|l| l.ends_with("MISMATCH - queued")),
            "{before:?}"
        );
        crate::app::spawn_background_ticker(&services, Duration::from_millis(5));
        let deadline = Instant::now() + Duration::from_secs(60);
        while services.reembed.running()
            || VectorStore::dim(services.vec.as_ref(), NOTES_TABLE).unwrap() != Some(384)
            || VectorStore::dim(services.vec.as_ref(), CODER_CHUNKS_TABLE)
                .unwrap()
                .is_some()
        {
            assert!(Instant::now() < deadline, "the ticker never converted");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(services.vec.count(NOTES_TABLE).unwrap(), 4);
        assert_eq!(
            vec_meta::recorded(services.kv.as_ref(), NOTES_TABLE),
            Some(kludge_storage::VecIdentity::new(
                "bundled",
                "bge-small-en-v1.5",
                384
            ))
        );
        assert!(embed.load_count() >= 1, "the model loaded to convert");
        let q = services.rt.block_on(embed.embed("bread")).unwrap();
        assert_eq!(
            VectorStore::search(services.vec.as_ref(), NOTES_TABLE, &q, 4)
                .unwrap()
                .len(),
            4
        );
        let after = table_lines(
            services.kv.as_ref(),
            services.vec.as_ref(),
            &embed.identity(),
            &services.reembed,
        );
        assert_eq!(
            after,
            vec!["notes/items  4 rows  384-dim  bge-small-en-v1.5  ok"]
        );
    }

    /// Two models of one dimension: nothing errors, the ranking is
    /// garbage - the record says so and the notes are re-embedded.
    #[test]
    fn a_same_dim_model_change_re_embeds() {
        let f = Fixture::new("reembed-samedim");
        f.notes(3, 16, Some("nomic-embed-text"));
        let embed = Arc::new(EmbeddingClient::with_fake_model_named("mxbai", 16));
        let (d, _) = f.deps(embed.clone());
        let r = Reembed::live();
        r.run(&d);
        assert_eq!(r.converted(), vec![NOTES_TABLE.to_string()]);
        assert_eq!(f.ids().len(), 3);
        assert_eq!(
            vec_meta::recorded(f.store.as_ref(), NOTES_TABLE)
                .unwrap()
                .model,
            "mxbai"
        );
    }

    /// A legacy table (no record) at the active model's dimension is
    /// assumed to be its vectors: recorded, not re-embedded (the vectors
    /// are bit for bit the old ones).
    #[test]
    fn an_unknown_same_dim_table_is_recorded_not_re_embedded() {
        let f = Fixture::new("reembed-legacy");
        f.notes(2, 16, None);
        let old = f.store.vector_rows_raw(NOTES_TABLE).unwrap();
        let embed = Arc::new(EmbeddingClient::with_fake_model_named("bge-small", 16));
        let (d, _) = f.deps(embed.clone());
        let r = Reembed::live();
        r.run(&d);
        assert!(r.converted().is_empty());
        assert_eq!(f.store.vector_rows_raw(NOTES_TABLE).unwrap(), old);
        assert_eq!(
            vec_meta::recorded(f.store.as_ref(), NOTES_TABLE),
            Some(kludge_storage::VecIdentity::new("bundled", "bge-small", 16))
        );
        assert_eq!(embed.load_count(), 0, "nothing embedded, no model loaded");
    }

    /// The code index written by another model: reset, every root re-run
    /// through the upgrade pass (`index: re-embedding (n/m)`), a search
    /// meanwhile says why, the identity updated after.
    #[test]
    fn the_code_index_re_embeds_through_the_upgrade_pass() {
        let f = Fixture::new("reembed-index");
        let repo = dir("reembed-index-repo");
        std::fs::write(repo.join("a.py"), "def load_user(uid):\n    return uid\n").unwrap();
        // Indexed by "nomic" (768-dim) as an older server left it.
        let old = Arc::new(EmbeddingClient::with_fake_model_named(
            "nomic-embed-text",
            768,
        ));
        let (old_d, _) = f.deps(old);
        old_d.index.index_repo(&repo).unwrap();
        assert_eq!(
            vec_meta::recorded(f.store.as_ref(), CODER_CHUNKS_TABLE)
                .unwrap()
                .dim,
            768
        );
        let chunks = old_d.index.chunk_count();
        assert!(chunks > 0);

        let embed = Arc::new(EmbeddingClient::with_fake_model_named("bge-small", 384));
        let (d, upgrade) = f.deps(embed.clone());
        let r = Reembed::live();
        // The live upgrade pass would also start on its own minute check;
        // the queue is what this test runs.
        r.run(&d);
        assert_eq!(r.converted(), vec![CODER_CHUNKS_TABLE.to_string()]);
        // The pass started the upgrade worker itself.
        assert_eq!(upgrade.started(), 1);
        settle(&upgrade);
        assert!(!upgrade.reembedding());
        assert!(
            upgrade
                .history()
                .iter()
                .any(|h| h.starts_with("index: re-embedding (1/1) (")),
            "{:?}",
            upgrade.history()
        );
        assert_eq!(d.index.chunk_count(), chunks);
        assert_eq!(
            vec_meta::recorded(f.store.as_ref(), CODER_CHUNKS_TABLE),
            Some(kludge_storage::VecIdentity::new(
                "bundled",
                "bge-small",
                384
            ))
        );
        let hits = d.index.search("load_user", 3).unwrap();
        assert_eq!(hits[0].path, "a.py");
        let _ = std::fs::remove_dir_all(repo);
    }

    /// No embedder: a mismatch waits (the reason on the status row), no
    /// table is touched; a reload swapping the client moves the
    /// generation, so the next `maybe_start` checks again at once.
    #[test]
    fn an_unavailable_embedder_waits_and_a_swap_rechecks() {
        let f = Fixture::new("reembed-wait");
        f.notes(2, 768, Some("nomic-embed-text"));
        let cfg = kludge_config::EmbeddingsConfig {
            backend: kludge_config::EmbeddingBackend::Disabled,
            model: "bge-small".into(),
            ..Default::default()
        };
        let embed = Arc::new(EmbeddingClient::new(cfg));
        let (d, _) = f.deps(embed.clone());
        let r = Arc::new(Reembed::live());
        let t0 = Instant::now();
        assert!(r.maybe_start(t0, &d));
        let deadline = Instant::now() + Duration::from_secs(60);
        while r.running() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            r.notice(t0).as_deref(),
            Some("embeddings: re-embed waiting - embeddings disabled by config")
        );
        assert_eq!(
            VectorStore::dim(f.store.as_ref(), NOTES_TABLE).unwrap(),
            Some(768)
        );
        // Within the minute and the same generation: nothing.
        assert!(!r.maybe_start(t0 + Duration::from_secs(5), &d));
        // A reload changed `[router.embeddings]` (to a bundled model whose
        // files are missing: no network, no load): checked again at once,
        // and still waiting - for the files now.
        let mut cfg = kludge_config::EmbeddingsConfig {
            backend: kludge_config::EmbeddingBackend::Bundled,
            model: "bge-small".into(),
            ..Default::default()
        };
        cfg.bundled.model_dir = f.dirs[0].join("models").display().to_string();
        assert!(embed.reconfigure(&cfg));
        assert!(r.maybe_start(t0 + Duration::from_secs(6), &d));
        while r.running() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let n = r.notice(t0).unwrap();
        assert!(
            n.starts_with("embeddings: re-embed waiting - bundled embedder init: missing "),
            "{n}"
        );
        assert!(n.contains("kludge fetch-models"), "{n}");
    }
}
