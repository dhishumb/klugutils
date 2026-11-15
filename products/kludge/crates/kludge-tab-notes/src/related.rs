//! The Related section: the 8 notes and the 8 code chunks nearest the
//! focused note by embedding (the notes table and the coder index's
//! chunks), refreshed on a worker after the cursor settles - and only
//! while the embedder is resident (no model load behind a cursor move;
//! `L` loads it).

use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use kludge_agents::embeddings::EmbeddingClient;
use kludge_storage::VectorStore;
use tokio::runtime::Handle;

use crate::links::{CodeHit, CodeLookup};
use crate::{Msg, NOTES_TABLE};

/// How long the cursor rests on a note before Related refreshes.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(250);
/// Rows per Related group.
pub(crate) const TOP: usize = 8;

/// One related note.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NoteHit {
    pub id: String,
    pub title: String,
    pub score: f32,
}

/// The Related section's state for the focused note.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Related {
    /// Nothing asked yet.
    None,
    /// The embedder isn't resident: nothing computed (`L` loads it).
    Idle,
    /// A refresh is running for this note id.
    Loading(String),
    Ready {
        id: String,
        notes: Vec<NoteHit>,
        code: Vec<CodeHit>,
        ms: u128,
    },
    Failed(String),
}

/// A Related code row's text: `kind qualname  path:start-end` when the
/// chunk is (part of) a symbol, else `path:start-end`.
pub(crate) fn code_row(c: &CodeHit) -> String {
    let loc = format!("{}:{}-{}", c.label, c.start_line, c.end_line);
    match c.symbol.as_deref().filter(|s| !s.is_empty()) {
        Some(sym) => format!(
            "{}  {loc}",
            kludge_agents::index::kind_label(c.kind.as_deref(), sym)
        ),
        None => loc,
    }
}

/// Compute Related for note `id` (`text` = its title and body) on the
/// blocking pool; the result arrives as `Msg::Related`.
pub(crate) fn spawn(
    rt: &Handle,
    embedder: Arc<EmbeddingClient>,
    vec: Arc<dyn VectorStore>,
    code: Option<Arc<dyn CodeLookup>>,
    id: String,
    text: String,
    tx: Sender<Msg>,
) {
    let handle = rt.clone();
    rt.spawn_blocking(move || {
        let result = compute(
            &handle,
            &embedder,
            vec.as_ref(),
            code.as_deref(),
            &id,
            &text,
        );
        let _ = tx.send(Msg::Related { id, result });
    });
}

/// The Related rows for note `id`, and how long they took (ms). Blocks:
/// call it off the session loop.
pub(crate) fn compute(
    rt: &Handle,
    embedder: &EmbeddingClient,
    vec: &dyn VectorStore,
    code: Option<&dyn CodeLookup>,
    id: &str,
    text: &str,
) -> Result<(Vec<NoteHit>, Vec<CodeHit>, u128), String> {
    let t = Instant::now();
    let emb = rt.block_on(embedder.embed_if_resident(text))?;
    let notes: Vec<NoteHit> = vec
        .search(NOTES_TABLE, &emb, TOP + 1)
        .map_err(|e| format!("search: {e}"))?
        .into_iter()
        .filter(|h| h.id != id)
        .filter_map(|h| {
            Some(NoteHit {
                title: h.payload.get("title")?.as_str()?.to_string(),
                id: h.id,
                score: 1.0 - h.distance,
            })
        })
        .take(TOP)
        .collect();
    let code = code.map(|c| c.related(&emb, TOP)).unwrap_or_default();
    Ok((notes, code, t.elapsed().as_millis()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NotePayload;

    /// A symbol's chunk names the symbol first; a window keeps today's
    /// `path:start-end`.
    #[test]
    fn a_code_row_names_its_symbol() {
        let mut c = CodeHit {
            path: "/ws/app/users.py".into(),
            label: "app/users.py".into(),
            start_line: 10,
            end_line: 24,
            score: 0.7,
            symbol: Some("UserRepo.find".into()),
            kind: Some("method".into()),
        };
        assert_eq!(code_row(&c), "method UserRepo.find  app/users.py:10-24");
        c.symbol = None;
        assert_eq!(code_row(&c), "app/users.py:10-24");
    }

    /// The measurement: one Related refresh (embed + two vector searches)
    /// over a real store holding 1,000 notes, the (fake) embedder
    /// resident. `cargo test -p kludge-tab-notes related_refresh_timing
    /// -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn related_refresh_timing() {
        let dir = std::env::temp_dir().join(format!("kludge-related-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let embedder = Arc::new(EmbeddingClient::with_fake_model(
            Duration::ZERO,
            Duration::ZERO,
        ));
        let store = crate::store::NoteStore::new(
            db.clone(),
            db.clone(),
            embedder.clone(),
            rt.handle().clone(),
        );
        let notes: Vec<(String, NotePayload)> = (0..1000)
            .map(|i| {
                (
                    format!("n{i}"),
                    NotePayload {
                        title: format!("Note {i}"),
                        body_md: format!("body {i} {}", "words ".repeat(i % 50)),
                        tags: Vec::new(),
                        pinned: false,
                        attachments: Vec::new(),
                        category: None,
                        created_at: 1,
                        updated_at: 1,
                        source_path: None,
                        conflict: false,
                    },
                )
            })
            .collect();
        store.upsert_many(&notes).unwrap();
        assert!(embedder.is_resident());
        let mut times = Vec::new();
        for i in 0..20 {
            let text = format!("Note {i}\nbody {i}");
            let (n, _, ms) =
                compute(rt.handle(), &embedder, db.as_ref(), None, "n0", &text).unwrap();
            assert_eq!(n.len(), TOP);
            times.push(ms);
        }
        times.sort();
        println!(
            "related refresh over 1000 notes (SQLite + vec0, resident fake embedder): min {} ms, median {} ms, max {} ms",
            times[0],
            times[times.len() / 2],
            times[times.len() - 1]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
