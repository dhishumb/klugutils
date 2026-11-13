//! Plain nearest neighbours: the query's one vector against every chunk
//! of every indexed root and every note - no full text, no fusion, no
//! graph. The search modal's Vector mode.

use kludge_storage::NOTES_TABLE;

use crate::index::{CHUNKS_TREE, ChunkPayload, Hit, Index, MAX_FILTERED_FETCH};

/// A note near the query.
#[derive(Clone, Debug, PartialEq)]
pub struct NearNote {
    pub id: String,
    pub title: String,
    /// The whole markdown body.
    pub body: String,
    /// Cosine similarity.
    pub score: f32,
}

/// What [`Index::nearest`] found: chunks and notes, each nearest first.
#[derive(Clone, Debug, Default)]
pub struct Nearest {
    /// `score` is the cosine similarity (`fused` too).
    pub code: Vec<Hit>,
    pub notes: Vec<NearNote>,
}

impl Index {
    /// The `code_k` chunks and `note_k` notes nearest `query` by cosine,
    /// over every indexed root. One embed; blocks on it - workers only.
    /// An embed or store error (a table at another dimension names both)
    /// is the `Err`, whole.
    pub fn nearest(&self, query: &str, code_k: usize, note_k: usize) -> Result<Nearest, String> {
        let q = self.embedder.embed(query)?;
        // A root whose first run has not finished is left out (fetched
        // wider while there is one, so `code_k` still fill).
        let partial = self.partial_roots();
        let fetch = if partial.is_empty() {
            code_k
        } else {
            (code_k * 4).min(MAX_FILTERED_FETCH)
        };
        let code = self
            .vec
            .search(CHUNKS_TREE, &q, fetch)?
            .into_iter()
            .filter_map(|h| {
                let p = serde_json::from_value::<ChunkPayload>(h.payload).ok()?;
                let mut hit = p.into_hit(1.0 - h.distance);
                hit.fused = hit.score;
                Some(hit)
            })
            .filter(|h| !partial.contains(&h.repo_root))
            .take(code_k)
            .collect();
        let notes = self
            .vec
            .search(NOTES_TABLE, &q, note_k)?
            .into_iter()
            .map(|h| {
                let s = |k: &str| {
                    h.payload
                        .get(k)
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string()
                };
                NearNote {
                    title: s("title"),
                    body: s("body_md"),
                    id: h.id.clone(),
                    score: 1.0 - h.distance,
                }
            })
            .collect();
        Ok(Nearest { code, notes })
    }
}

#[cfg(test)]
mod tests {
    use crate::index::test_support::{index, repo};
    use kludge_storage::VectorStore;

    /// Chunks of two roots and two notes, nearest first in each list;
    /// a table at another dimension is the store's error, both named.
    #[test]
    fn nearest_spans_every_root_and_the_notes() {
        let (ix, db) = index();
        let a = repo(
            "near-a",
            &[("auth.py", "def login(token):\n    return token\n")],
        );
        let b = repo(
            "near-b",
            &[("pay.py", "def charge(card):\n    return card\n")],
        );
        ix.index_repo(&a).unwrap();
        ix.index_repo(&b).unwrap();
        db.upsert(
            kludge_storage::NOTES_TABLE,
            &[kludge_storage::VectorRow {
                id: "n1".into(),
                embedding: crate::HashEmbedder::vector("login token rotation"),
                payload: serde_json::json!({"title": "Tokens", "body_md": "rotate"}),
            }],
        )
        .unwrap();
        let n = ix.nearest("login token", 10, 5).unwrap();
        let roots: std::collections::HashSet<&str> =
            n.code.iter().map(|h| h.repo_root.as_str()).collect();
        assert_eq!(roots.len(), 2, "{:?}", n.code);
        assert_eq!(n.code[0].path, "auth.py");
        assert!(n.code.windows(2).all(|w| w[0].score >= w[1].score));
        assert_eq!(n.notes[0].title, "Tokens");
        assert_eq!(n.notes[0].body, "rotate");
        let (ix, db) = index();
        db.upsert(
            kludge_storage::NOTES_TABLE,
            &[kludge_storage::VectorRow {
                id: "n2".into(),
                embedding: vec![0.5; 3],
                payload: serde_json::json!({"title": "Old"}),
            }],
        )
        .unwrap();
        let e = ix.nearest("login token", 10, 5).unwrap_err();
        assert!(
            e.contains("holds 3-dim embeddings, the query has 64"),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(a);
        let _ = std::fs::remove_dir_all(b);
    }
}
