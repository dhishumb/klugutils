//! Vector mode of the workspace search modal: plain nearest neighbours.
//! The query is embedded once and searched by cosine against **every**
//! indexed chunk (`coder/index/chunks`, every root - not just the
//! modal's) and every note (`notes/items`), merged by similarity, highest
//! first. No full text, no fusion, no graph: what the vectors alone say
//! (RAG is the packed neighbourhood the chat sends).
//!
//! `Index::nearest` embeds by `block_on`ing the runtime, so it runs on a
//! plain std thread (`kludge-search-vector`), never the UI thread or a
//! tokio worker. The shell's `begin_load` starts a lazy model loading
//! when the query fires; the results pane says `embeddings: loading
//! model...` meanwhile.
//!
//! Rows are ASCII: `0.62  code  repo:path:start-end  symbol` and `0.58
//! note  <title>`. The preview is the file at the chunk's line (the
//! search's usual highlighted window) or the note's body. Neither is
//! masked: RAG's preview shows files and notes as they are, and so does
//! this one. `Enter` opens a chunk in the Editor at its first line and a
//! note in the Notes tab.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
};

use kludge_agents::index::Index;
use kludge_kg::Nearest;
use kludge_tab_api::HereKey;

use super::OpenTarget;
use super::filter::{FilterSpec, PathFilter};

/// Chunks asked of the code table.
pub const CODE_K: usize = 50;
/// Notes asked of the notes table.
pub const NOTE_K: usize = 25;

/// The line for an empty store.
pub const NOTHING_INDEXED: &str =
    "nothing indexed yet - i indexes this root, kludge notes import adds notes";

/// One result row.
#[derive(Clone, Debug, PartialEq)]
pub struct VecRow {
    /// Cosine similarity.
    pub score: f32,
    pub kind: VecKind,
}

/// What a row is.
#[derive(Clone, Debug, PartialEq)]
pub enum VecKind {
    Code {
        repo_root: String,
        path: String,
        start: u32,
        end: u32,
        /// `kind qualname`, when the chunk is (part of) a symbol.
        symbol: Option<String>,
    },
    Note {
        id: String,
        title: String,
        body: String,
    },
}

/// What a Vector query came back with.
#[derive(Clone, Debug)]
pub enum VectorOutcome {
    /// Rows, best first (possibly empty: nothing passed the filter).
    Found(Vec<VecRow>),
    /// Neither table holds a row.
    Empty,
    /// The embed or the store failed: the whole reason.
    Error(String),
}

/// `nearest`'s chunks and notes as rows, merged by score (highest
/// first; ties keep code before notes). `keep` filters the chunks by
/// their repo-relative path (the include filters).
pub fn merge(n: Nearest, keep: &dyn Fn(&str) -> bool) -> Vec<VecRow> {
    let mut rows: Vec<VecRow> = n
        .code
        .into_iter()
        .filter(|h| keep(&h.path))
        .map(|h| VecRow {
            score: h.score,
            kind: VecKind::Code {
                symbol: h.symbol_label(),
                repo_root: h.repo_root,
                path: h.path,
                start: h.start_line,
                end: h.end_line,
            },
        })
        .chain(n.notes.into_iter().map(|m| VecRow {
            score: m.score,
            kind: VecKind::Note {
                id: m.id,
                title: m.title,
                body: m.body,
            },
        }))
        .collect();
    rows.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    rows
}

/// The root's last path component (`kludge` for `/src/kludge`).
fn repo_name(root: &str) -> &str {
    Path::new(root)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(root)
}

/// A row's text: `0.62  code  repo:path:start-end  symbol`, `0.58  note
/// <title>`.
pub fn row_text(r: &VecRow) -> String {
    match &r.kind {
        VecKind::Code {
            repo_root,
            path,
            start,
            end,
            symbol,
        } => {
            let mut s = format!(
                "{:.2}  code  {}:{path}:{start}-{end}",
                r.score,
                repo_name(repo_root)
            );
            if let Some(sym) = symbol {
                s.push_str("  ");
                s.push_str(sym);
            }
            s
        }
        VecKind::Note { title, .. } => format!("{:.2}  note  {title}", r.score),
    }
}

/// Where `Enter` on a code row goes: the file at the chunk's first line.
pub fn target(r: &VecRow) -> Option<OpenTarget> {
    match &r.kind {
        VecKind::Code {
            repo_root,
            path,
            start,
            ..
        } => Some(OpenTarget {
            path: PathBuf::from(repo_root).join(path),
            line: Some((*start).max(1)),
            col: None,
        }),
        VecKind::Note { .. } => None,
    }
}

/// Run one Vector query on a std thread; `key` comes back with the
/// outcome (the cache key).
pub fn spawn_query(
    index: Arc<Index>,
    query: String,
    key: String,
    spec: FilterSpec,
    generation: u64,
) -> Receiver<(u64, String, VectorOutcome)> {
    let (tx, rx) = mpsc::channel();
    super::spawn_named("kludge-search-vector", move || {
        let outcome = run_query(&index, &query, &PathFilter::new(&spec));
        let _ = tx.send((generation, key, outcome));
    });
    rx
}

/// The nearest chunks and notes for `query` (filter tokens already
/// parsed out). Blocking - worker threads only.
pub fn run_query(index: &Index, query: &str, filter: &PathFilter) -> VectorOutcome {
    if let Some(why) = index.embedder().unavailable_reason() {
        return VectorOutcome::Error(format!("embeddings unavailable: {why}"));
    }
    match index.nearest(query, CODE_K, NOTE_K) {
        Ok(n) if n.code.is_empty() && n.notes.is_empty() => VectorOutcome::Empty,
        Ok(n) => VectorOutcome::Found(merge(n, &|p| filter.is_empty() || filter.matches(p))),
        Err(e) => VectorOutcome::Error(format!("vector search failed: {e}")),
    }
}

/// The Vector mode's keys: the `?` modal's "Workspace search - Vector"
/// section.
pub const VECTOR_HERE: &[HereKey] = &[
    (
        "type",
        "query",
        "What to look for, by meaning: every indexed root's chunks and every note, nearest first (3+ characters; it runs as you pause)",
    ),
    ("Up / Down", "select", "Move through the rows"),
    (
        "Enter",
        "open",
        "A code row: the file at the chunk's line in the Editor; a note row: that note in the Notes tab",
    ),
    ("S-Up / S-Down", "scroll", "Scroll the preview"),
    (
        "i",
        "index root",
        "When it says nothing is indexed yet: index the root, then re-run",
    ),
    (
        "F7",
        "filters",
        "Filter form: types, include globs, exclude globs, path prefix (narrows the code rows)",
    ),
    (
        "Tab",
        "mode",
        "Cycle Files | Text | Vector | RAG | Ask, keeping the query",
    ),
    ("F1", "help", "This help, on the current mode's keys"),
    ("Esc", "close", "Close the modal"),
];

/// The footer's key hints, from [`VECTOR_HERE`].
pub fn footer_keys() -> String {
    let pick = ["Tab", "Up / Down", "F1", "S-Up / S-Down", "Enter", "Esc"];
    let out: Vec<String> = pick
        .iter()
        .filter_map(|k| VECTOR_HERE.iter().find(|(key, _, _)| key == k))
        .map(|(key, short, _)| format!("{key} {short}"))
        .collect();
    format!("{} ", out.join(" | "))
}

/// Rows over two roots and a note, for the modal's tests and the glyph
/// guard.
#[cfg(test)]
pub(crate) fn sample_rows(root: &Path) -> Vec<VecRow> {
    let r = root.display().to_string();
    vec![
        VecRow {
            score: 0.71,
            kind: VecKind::Code {
                repo_root: r.clone(),
                path: "src/auth.py".into(),
                start: 3,
                end: 9,
                symbol: Some("function login".into()),
            },
        },
        VecRow {
            score: 0.64,
            kind: VecKind::Note {
                id: "n1".into(),
                title: "Token rotation".into(),
                body: "Rotate the signing key weekly.\n\n- see [[auth.py#login]]\n".into(),
            },
        },
        VecRow {
            score: 0.52,
            kind: VecKind::Code {
                repo_root: r,
                path: "src/util.py".into(),
                start: 1,
                end: 12,
                symbol: None,
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use kludge_kg::{Hit, NearNote};

    fn hit(root: &str, path: &str, score: f32) -> Hit {
        Hit {
            repo_root: root.into(),
            path: path.into(),
            start_line: 4,
            end_line: 9,
            score,
            snippet: String::new(),
            symbol: Some("login".into()),
            kind: Some("function".into()),
            fused: score,
            symbol_lines: None,
        }
    }

    #[test]
    fn rows_merge_by_score_and_read_as_ascii() {
        let n = Nearest {
            code: vec![hit("/r/api", "auth.py", 0.8), hit("/r/web", "x.py", 0.4)],
            notes: vec![NearNote {
                id: "n".into(),
                title: "Tokens".into(),
                body: "b".into(),
                score: 0.6,
            }],
        };
        let rows = merge(n.clone(), &|_| true);
        let text: Vec<String> = rows.iter().map(row_text).collect();
        assert_eq!(
            text,
            vec![
                "0.80  code  api:auth.py:4-9  function login",
                "0.60  note  Tokens",
                "0.40  code  web:x.py:4-9  function login",
            ]
        );
        assert!(text.iter().all(|t| t.is_ascii()));
        assert_eq!(
            target(&rows[0]),
            Some(OpenTarget {
                path: PathBuf::from("/r/api/auth.py"),
                line: Some(4),
                col: None,
            })
        );
        assert_eq!(target(&rows[1]), None);
        // The filter narrows the code rows only.
        let rows = merge(n, &|p| p == "x.py");
        assert_eq!(rows.len(), 2);
        assert!(matches!(rows[0].kind, VecKind::Note { .. }));
    }

    #[test]
    fn the_footer_comes_from_the_here_table() {
        assert_eq!(
            footer_keys(),
            "Tab mode | Up / Down select | F1 help | S-Up / S-Down scroll | Enter open | Esc close "
        );
    }
}
