//! kludge's repo index, read in place when it exists. kludge chunks
//! every indexed repo into line windows and stores them (text and all)
//! in `vec_meta` next to a sqlite-vec table of embeddings. Vector
//! search needs the extension and the same embedding model kludge
//! used; issei reads only the plain rows and ranks them by term
//! overlap with the story. Good enough to hand the agent the files that
//! talk about the same things; nothing here is required.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use rusqlite::{Connection, OpenFlags};

const CHUNKS_TBL: &str = "coder/index/chunks";
const META_TBL: &str = "coder/index/meta";

/// Where kludge's store is: the setting, else `$KLUDGE_DB_PATH`, else
/// `~/.kludge/kludge.db`.
pub fn kludge_db_path(setting: &str) -> PathBuf {
    if !setting.trim().is_empty() {
        return PathBuf::from(crate::tui::views::sidebar::shellexpand_home(setting.trim()));
    }
    if let Some(p) = std::env::var_os("KLUDGE_DB_PATH") {
        return PathBuf::from(p);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".kludge").join("kludge.db")
}

/// One indexed window of a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub content: String,
    pub score: f32,
}

#[derive(serde::Deserialize)]
struct Payload {
    #[serde(default)]
    repo_root: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    start_line: u32,
    #[serde(default)]
    end_line: u32,
    #[serde(default)]
    content: String,
}

fn open_ro(db: &Path) -> anyhow::Result<Option<Connection>> {
    if !db.is_file() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_secs(2))?;
    Ok(Some(conn))
}

fn has_table(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type IN ('table','view') AND name = ?1",
        [name],
        |_| Ok(()),
    )
    .is_ok()
}

/// The repo roots kludge has indexed (`[]` when there is no store or
/// no index).
pub fn indexed_roots(db: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let Some(conn) = open_ro(db)? else {
        return Ok(Vec::new());
    };
    if !has_table(&conn, "kv") {
        return Ok(Vec::new());
    }
    let raw: Option<Vec<u8>> = conn
        .query_row(
            "SELECT value FROM kv WHERE tbl = ?1 AND CAST(key AS TEXT) = 'roots'",
            [META_TBL],
            |r| r.get(0),
        )
        .ok();
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let roots: Vec<String> = serde_json::from_slice(&raw).unwrap_or_default();
    Ok(roots.into_iter().map(PathBuf::from).collect())
}

/// Whether `root` (or a parent of it) is indexed.
pub fn covers(db: &Path, root: &Path) -> bool {
    indexed_roots(db)
        .unwrap_or_default()
        .iter()
        .any(|r| under(root, r))
}

/// `path` is `base` or inside it, symlinks (macOS `/var` → `/private/var`)
/// notwithstanding.
fn under(path: &Path, base: &Path) -> bool {
    let forms = |p: &Path| {
        let mut v = vec![p.to_path_buf()];
        if let Ok(c) = p.canonicalize() {
            v.push(c);
        }
        v
    };
    let paths = forms(path);
    let bases = forms(base);
    paths.iter().any(|p| bases.iter().any(|b| p.starts_with(b)))
}

/// Terms worth matching: lowercase alphanumeric runs of 3+ chars that
/// are not filler.
pub fn terms(text: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "the", "and", "for", "that", "this", "with", "from", "are", "was", "when", "then", "than",
        "should", "would", "could", "will", "can", "not", "but", "all", "any", "has", "have",
        "into", "out", "use", "user", "users", "add", "new", "one", "also", "its", "our", "you",
        "your", "they", "them", "there", "where", "which", "what", "how", "why", "see", "per",
        "via", "need", "needs", "story", "ticket", "task", "feature", "page", "data",
    ];
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for w in text
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .map(|w| w.trim_matches('_').to_ascii_lowercase())
    {
        if w.len() < 3 || STOP.contains(&w.as_str()) || w.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if seen.insert(w.clone()) {
            out.push(w);
        }
    }
    out
}

/// The `k` chunks of `root` that share the most terms with `query`,
/// best first; empty when nothing is indexed or nothing matches.
pub fn search(db: &Path, root: &Path, query: &str, k: usize) -> anyhow::Result<Vec<Chunk>> {
    let Some(conn) = open_ro(db)? else {
        return Ok(Vec::new());
    };
    if !has_table(&conn, "vec_meta") || k == 0 {
        return Ok(Vec::new());
    }
    let q = terms(query);
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let mut st = conn.prepare("SELECT payload FROM vec_meta WHERE tbl = ?1")?;
    let rows = st.query_map([CHUNKS_TBL], |r| r.get::<_, String>(0))?;
    let mut chunks: Vec<(Payload, HashMap<String, u32>)> = Vec::new();
    for raw in rows {
        let Ok(p) = serde_json::from_str::<Payload>(&raw?) else {
            continue;
        };
        let chunk_root = Path::new(&p.repo_root);
        if !(under(root, chunk_root) || under(chunk_root, root)) {
            continue;
        }
        let mut counts: HashMap<String, u32> = HashMap::new();
        for t in terms(&format!("{} {}", p.path, p.content)) {
            *counts.entry(t).or_default() += 1;
        }
        chunks.push((p, counts));
    }
    if chunks.is_empty() {
        return Ok(Vec::new());
    }
    // idf-weighted overlap: a term in every chunk says little.
    let n = chunks.len() as f32;
    let mut scored: Vec<Chunk> = chunks
        .iter()
        .filter_map(|(p, counts)| {
            let mut score = 0.0f32;
            for t in &q {
                let Some(&c) = counts.get(t) else {
                    continue;
                };
                let df = chunks.iter().filter(|(_, m)| m.contains_key(t)).count() as f32;
                let idf = (n / df).ln() + 1.0;
                score += idf * (1.0 + (c as f32).ln());
                if p.path.to_ascii_lowercase().contains(t) {
                    score += idf;
                }
            }
            (score > 0.0).then(|| Chunk {
                path: p.path.clone(),
                start_line: p.start_line,
                end_line: p.end_line,
                content: p.content.clone(),
                score,
            })
        })
        .collect();
    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.start_line.cmp(&b.start_line))
    });
    scored.truncate(k);
    Ok(scored)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A kludge-shaped store with one indexed repo.
    pub(crate) fn fake_kludge_db(dir: &Path, root: &Path, chunks: &[(&str, u32, &str)]) -> PathBuf {
        let db = dir.join("kludge.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE kv(tbl TEXT, key BLOB, value BLOB, PRIMARY KEY(tbl,key)) WITHOUT ROWID;
             CREATE TABLE vec_meta(rid INTEGER PRIMARY KEY, tbl TEXT, id TEXT, payload TEXT, UNIQUE(tbl,id));",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO kv VALUES (?1, CAST('roots' AS BLOB), ?2)",
            rusqlite::params![
                META_TBL,
                serde_json::to_vec(&[root.display().to_string()]).unwrap()
            ],
        )
        .unwrap();
        for (i, (path, start, content)) in chunks.iter().enumerate() {
            let payload = serde_json::json!({
                "repo_root": root.display().to_string(), "path": path, "chunk_idx": i,
                "start_line": start, "end_line": start + 10, "content": content,
            });
            conn.execute(
                "INSERT INTO vec_meta (tbl, id, payload) VALUES (?1, ?2, ?3)",
                rusqlite::params![CHUNKS_TBL, format!("c{i}"), payload.to_string()],
            )
            .unwrap();
        }
        db
    }

    #[test]
    fn missing_store_is_empty_not_an_error() {
        let p = Path::new("/nonexistent/kludge.db");
        assert!(indexed_roots(p).unwrap().is_empty());
        assert!(search(p, Path::new("/x"), "refund", 5).unwrap().is_empty());
        assert!(!covers(p, Path::new("/x")));
    }

    #[test]
    fn ranks_chunks_by_term_overlap() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("payments");
        std::fs::create_dir(&root).unwrap();
        let db = fake_kludge_db(
            dir.path(),
            &root,
            &[
                (
                    "src/refunds.rs",
                    1,
                    "pub fn refund(order: &Order) -> Money { … }",
                ),
                (
                    "src/orders.rs",
                    1,
                    "pub struct Order { id: OrderId, total: Money }",
                ),
                (
                    "README.md",
                    1,
                    "payments service: orders, invoices, refunds and ledgers",
                ),
            ],
        );
        assert!(covers(&db, &root));
        assert!(!covers(&db, dir.path()));
        let hits = search(&db, &root, "Refund an order's money", 2).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].path, "src/refunds.rs");
        assert!(hits[0].score > hits[1].score);
        assert!(search(&db, &root, "kubernetes", 2).unwrap().is_empty());
    }
}
