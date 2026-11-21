//! kludge's repo index, read in place when it exists. kludge chunks
//! every indexed repo into line windows and stores them (text and all)
//! in `vec_meta` next to a sqlite-vec (`vec0`) table of embeddings.
//!
//! Two ways to ask it what relates to a story. [`search`] ranks the
//! plain rows by term overlap (no network, always available).
//! [`search_rich`] embeds the query with the embedder kludge's own
//! config names (Ollama's `/api/embeddings` or an OpenAI-compatible
//! `/embeddings`; the request shapes are copied from kludge-agents) and
//! runs vec0's KNN through the vendored sqlite-vec extension, falling
//! back to [`search`] when the embedder is `bundled` / `disabled`, does
//! not answer, or the index has no vectors. Nothing here is required:
//! no kludge, no chunks, no context, and the agent reads the code.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Once,
};

use rusqlite::{Connection, OpenFlags};

const CHUNKS_TBL: &str = "coder/index/chunks";
const META_TBL: &str = "coder/index/meta";

/// How long the embedder may take; past it the lexical search answers.
const EMBED_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// The embedder kludge's config names: what to call for the query
/// vector. `None` for `bundled` (in-process ONNX, not reachable from
/// here) and `disabled`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Embedder {
    /// `POST {endpoint}/api/embeddings {"model","prompt"}`.
    Ollama { endpoint: String, model: String },
    /// `POST {url} {"input","model"}` with an optional auth header.
    OpenAi {
        url: String,
        model: String,
        header: Option<(String, String)>,
    },
}

impl Embedder {
    /// One line for the transcript.
    pub fn describe(&self) -> String {
        match self {
            Embedder::Ollama { endpoint, model } => format!("{model} at {endpoint}"),
            Embedder::OpenAi { url, model, .. } => {
                let host = url
                    .split("//")
                    .nth(1)
                    .and_then(|r| r.split('/').next())
                    .unwrap_or(url);
                format!("{model} at {host}")
            }
        }
    }

    /// The vector for `text`.
    pub async fn embed(&self, client: &reqwest::Client, text: &str) -> Result<Vec<f32>, String> {
        #[derive(serde::Deserialize)]
        struct Ollama {
            #[serde(default)]
            embedding: Vec<f32>,
        }
        #[derive(serde::Deserialize)]
        struct Datum {
            #[serde(default)]
            embedding: Vec<f32>,
        }
        #[derive(serde::Deserialize)]
        struct OpenAi {
            #[serde(default)]
            data: Vec<Datum>,
        }
        let v = match self {
            Embedder::Ollama { endpoint, model } => {
                let url = format!("{}/api/embeddings", endpoint.trim_end_matches('/'));
                let resp = client
                    .post(url)
                    .json(&serde_json::json!({ "model": model, "prompt": text }))
                    .send()
                    .await
                    .map_err(|e| e.to_string())?;
                if !resp.status().is_success() {
                    return Err(format!("embed status {}", resp.status()));
                }
                resp.json::<Ollama>()
                    .await
                    .map_err(|e| e.to_string())?
                    .embedding
            }
            Embedder::OpenAi { url, model, header } => {
                let mut req = client
                    .post(url)
                    .json(&serde_json::json!({ "input": text, "model": model }));
                if let Some((k, v)) = header {
                    req = req.header(k, v);
                }
                let resp = req.send().await.map_err(|e| e.to_string())?;
                if !resp.status().is_success() {
                    return Err(format!("embed status {}", resp.status()));
                }
                resp.json::<OpenAi>()
                    .await
                    .map_err(|e| e.to_string())?
                    .data
                    .into_iter()
                    .next()
                    .map(|d| d.embedding)
                    .unwrap_or_default()
            }
        };
        if v.is_empty() {
            return Err("empty embedding".into());
        }
        Ok(v)
    }
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct EmbeddingsSection {
    backend: String,
    endpoint: String,
    model: String,
    openai_compat: OpenAiSection,
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct OpenAiSection {
    endpoint: String,
    auth_header: String,
    api_key_env: String,
    api_key: String,
    api_version: String,
    deployment: String,
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct ConfigDoc {
    embeddings: EmbeddingsSection,
}

/// The embedder in kludge's config text (`[embeddings]`), with
/// kludge's defaults (Ollama on 11434, `nomic-embed-text`). The key of
/// an OpenAI-compatible endpoint comes from the env var the config
/// names, else its literal; it is used for the request and never
/// shown.
pub fn parse_embedder(config_toml: &str) -> Option<Embedder> {
    let doc: ConfigDoc = toml::from_str(config_toml).unwrap_or_default();
    let e = doc.embeddings;
    let model = if e.model.is_empty() {
        "nomic-embed-text".to_string()
    } else {
        e.model
    };
    match e.backend.as_str() {
        "" | "ollama" => Some(Embedder::Ollama {
            endpoint: if e.endpoint.is_empty() {
                "http://localhost:11434".into()
            } else {
                e.endpoint.trim_end_matches('/').to_string()
            },
            model,
        }),
        "openai_compat" => {
            let o = e.openai_compat;
            if o.endpoint.is_empty() {
                return None;
            }
            let base = o.endpoint.trim_end_matches('/');
            let mut url = if o.deployment.is_empty() {
                format!("{base}/embeddings")
            } else {
                format!("{base}/deployments/{}/embeddings", o.deployment)
            };
            if !o.api_version.is_empty() {
                url.push_str(&format!("?api-version={}", o.api_version));
            }
            let key = if !o.api_key_env.is_empty() {
                std::env::var(&o.api_key_env).unwrap_or_default()
            } else {
                o.api_key.clone()
            };
            let header = if key.is_empty() {
                None
            } else {
                match o.auth_header.as_str() {
                    "" | "bearer" | "Bearer" => {
                        Some(("Authorization".to_string(), format!("Bearer {key}")))
                    }
                    "api_key" | "api-key" => Some(("api-key".to_string(), key)),
                    _ => None,
                }
            };
            Some(Embedder::OpenAi { url, model, header })
        }
        _ => None,
    }
}

/// The embedder kludge's store is configured with; `None` without a
/// store, a config, or a reachable kind.
pub fn embedder(db: &Path) -> Option<Embedder> {
    let conn = open_ro(db).ok().flatten()?;
    if !has_table(&conn, "kv") {
        return None;
    }
    let raw: Vec<u8> = conn
        .query_row(
            "SELECT value FROM kv WHERE tbl = 'config/docs' AND CAST(key AS TEXT) = 'config'",
            [],
            |r| r.get(0),
        )
        .ok()?;
    parse_embedder(&String::from_utf8_lossy(&raw))
}

/// Make vec0 available to every connection this process opens.
fn register_vec() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: `sqlite3_vec_init` is the extension's entry point with
        // the signature `sqlite3_auto_extension` expects; it is linked
        // statically (built with SQLITE_CORE). Same call as kludge's.
        unsafe {
            rusqlite::ffi::sqlite3_auto_extension(Some(std::mem::transmute::<
                *const (),
                unsafe extern "C" fn(
                    *mut rusqlite::ffi::sqlite3,
                    *mut *mut std::os::raw::c_char,
                    *const rusqlite::ffi::sqlite3_api_routines,
                ) -> std::os::raw::c_int,
            >(
                sqlite_vec::sqlite3_vec_init as *const (),
            )));
        }
    });
}

fn f32_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// vec0's nearest chunks of `root` to `vector`, best first (the score
/// is `1 - cosine distance`). Empty when the index has no vector table
/// or the dimensions differ.
pub fn knn(db: &Path, root: &Path, vector: &[f32], k: usize) -> anyhow::Result<Vec<Chunk>> {
    register_vec();
    let Some(conn) = open_ro(db)? else {
        return Ok(Vec::new());
    };
    if !has_table(&conn, "vec_dims") || !has_table(&conn, "vec_meta") || k == 0 {
        return Ok(Vec::new());
    }
    let Ok((dim, vt)) = conn.query_row(
        "SELECT dim, vt FROM vec_dims WHERE tbl = ?1",
        [CHUNKS_TBL],
        |r| Ok((r.get::<_, i64>(0)? as usize, r.get::<_, String>(1)?)),
    ) else {
        return Ok(Vec::new());
    };
    if dim != vector.len() {
        anyhow::bail!(
            "kludge's index holds {dim}-dim vectors, the embedder gave {}",
            vector.len()
        );
    }
    // Ask for more than k: the index spans every repo and the root
    // filter runs here.
    let want = (k * 16).clamp(32, 512) as i64;
    let sql = format!(
        "WITH knn AS (SELECT rowid, distance FROM {vt} WHERE embedding MATCH ?1 AND k = ?2)
         SELECT m.payload, knn.distance FROM knn JOIN vec_meta m ON m.rid = knn.rowid
         WHERE m.tbl = ?3 ORDER BY knn.distance"
    );
    let mut st = conn.prepare(&sql)?;
    let rows = st.query_map(rusqlite::params![f32_blob(vector), want, CHUNKS_TBL], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (raw, distance) = row?;
        let Ok(p) = serde_json::from_str::<Payload>(&raw) else {
            continue;
        };
        let chunk_root = Path::new(&p.repo_root);
        if !(under(root, chunk_root) || under(chunk_root, root)) {
            continue;
        }
        out.push(Chunk {
            path: p.path,
            start_line: p.start_line,
            end_line: p.end_line,
            content: p.content,
            score: (1.0 - distance as f32).max(0.0),
        });
        if out.len() == k {
            break;
        }
    }
    Ok(out)
}

/// What the search used, for the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Used {
    /// vec0 KNN with this embedder.
    Vectors(String),
    /// Term overlap, and why (no embedder, or it did not answer).
    Terms(String),
    /// kludge's own hybrid search, through its CLI (which binary).
    Kludge(String),
}

/// Kludge's index however it is reached: its CLI (kludge 7.x, the
/// encrypted store issei never opens), a plaintext `kludge.db` of an
/// older kludge in place, or nothing.
pub struct Index {
    pub source: super::kludge_cli::Source,
}

impl Index {
    pub fn from(cfg: &crate::config::WorkConfig) -> Self {
        Self {
            source: super::kludge_cli::Source::from(cfg),
        }
    }

    /// The roots kludge has indexed (`[]` without an index).
    pub fn roots(&self) -> anyhow::Result<Vec<PathBuf>> {
        use super::kludge_cli::Source;
        match &self.source {
            Source::Cli { command, .. } => super::kludge_cli::roots(command),
            Source::File(db) => indexed_roots(db),
            Source::Encrypted(_) | Source::None => Ok(Vec::new()),
        }
    }

    /// The best `k` windows of `root` for `query`, by whatever the
    /// source searches with; `[]` without an index; an error only when
    /// there is one that did not answer.
    pub fn search(&self, root: &Path, query: &str, k: usize) -> anyhow::Result<Vec<Chunk>> {
        use super::kludge_cli::Source;
        match &self.source {
            Source::Cli { command, .. } => super::kludge_cli::search(command, root, query, k),
            Source::File(db) => search(db, root, query, k),
            Source::Encrypted(_) => anyhow::bail!("{}", self.source.describe()),
            Source::None => Ok(Vec::new()),
        }
    }

    /// [`search`](Self::search) over `roots`, off the async thread,
    /// saying what was used. Never fails.
    pub async fn search_rich(
        &self,
        roots: &[PathBuf],
        query: &str,
        per_root: usize,
    ) -> (Vec<Chunk>, Used) {
        use super::kludge_cli::Source;
        match &self.source {
            Source::Cli {
                command, binary, ..
            } => {
                let command = command.clone();
                let roots = roots.to_vec();
                let query = query.to_string();
                let found = tokio::task::spawn_blocking(move || {
                    let mut all = Vec::new();
                    let mut err = None;
                    for r in &roots {
                        match super::kludge_cli::search(&command, r, &query, per_root) {
                            Ok(mut c) => all.append(&mut c),
                            Err(e) => err = Some(e.to_string()),
                        }
                    }
                    (all, err)
                })
                .await;
                match found {
                    Ok((all, None)) => (all, Used::Kludge(binary.display().to_string())),
                    Ok((all, Some(e))) => (all, Used::Terms(format!("kludge did not answer: {e}"))),
                    Err(e) => (
                        Vec::new(),
                        Used::Terms(format!("kludge did not answer: {e}")),
                    ),
                }
            }
            Source::File(db) => search_rich(db, roots, query, per_root).await,
            Source::Encrypted(_) => (Vec::new(), Used::Terms(self.source.describe())),
            Source::None => (Vec::new(), Used::Terms("no kludge index".into())),
        }
    }
}

/// Whether `root` (or a parent of it) is among `roots`.
pub fn covers_roots(roots: &[PathBuf], root: &Path) -> bool {
    roots.iter().any(|r| under(root, r))
}

/// The best `per_root` chunks of each root for `query`: by vectors
/// when kludge's embedder answers, else by terms. Never fails.
pub async fn search_rich(
    db: &Path,
    roots: &[PathBuf],
    query: &str,
    per_root: usize,
) -> (Vec<Chunk>, Used) {
    let lexical = |why: String| {
        let mut all = Vec::new();
        for r in roots {
            match search(db, r, query, per_root) {
                Ok(mut c) => all.append(&mut c),
                Err(e) => tracing::warn!("kludge index: {e}"),
            }
        }
        (all, Used::Terms(why))
    };
    let Some(emb) = embedder(db) else {
        return lexical("no reachable embedder in kludge's config".into());
    };
    let Ok(client) = reqwest::Client::builder()
        .timeout(EMBED_TIMEOUT)
        .connect_timeout(std::time::Duration::from_secs(2))
        .build()
    else {
        return lexical("no HTTP client".into());
    };
    let vector = match emb.embed(&client, query).await {
        Ok(v) => v,
        Err(e) => return lexical(format!("{} did not answer: {e}", emb.describe())),
    };
    let mut all = Vec::new();
    for r in roots {
        match knn(db, r, &vector, per_root) {
            Ok(mut c) => all.append(&mut c),
            Err(e) => return lexical(format!("{e}")),
        }
    }
    (all, Used::Vectors(emb.describe()))
}

/// Where kludge's store is: the setting, else `$KLUDGE_DB_PATH`, else
/// `kludge.db` in kludge's data folder (`~/.klugutils/data/kludge` once
/// moved, else `~/.kludge`; klug-paths).
pub fn kludge_db_path(setting: &str) -> PathBuf {
    if !setting.trim().is_empty() {
        return PathBuf::from(crate::tui::views::sidebar::shellexpand_home(setting.trim()));
    }
    if let Some(p) = std::env::var_os("KLUDGE_DB_PATH") {
        return PathBuf::from(p);
    }
    klug_paths::data_dir(klug_paths::Product::Kludge)
        .unwrap_or_default()
        .join("kludge.db")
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
    fn embedder_follows_kludges_config() {
        assert_eq!(
            parse_embedder(""),
            Some(Embedder::Ollama {
                endpoint: "http://localhost:11434".into(),
                model: "nomic-embed-text".into()
            })
        );
        assert_eq!(
            parse_embedder(
                "[embeddings]\nbackend = \"ollama\"\nendpoint = \"http://box:11435/\"\nmodel = \"mxbai\"\n"
            ),
            Some(Embedder::Ollama {
                endpoint: "http://box:11435".into(),
                model: "mxbai".into()
            })
        );
        let e = parse_embedder(
            "[embeddings]\nbackend = \"openai_compat\"\nmodel = \"text-embedding-3-small\"\n\
             [embeddings.openai_compat]\nendpoint = \"https://apim.corp/openai\"\n\
             deployment = \"emb\"\napi_version = \"2024-02-01\"\nauth_header = \"api_key\"\n\
             api_key = \"k-1\"\n",
        )
        .unwrap();
        assert_eq!(
            e,
            Embedder::OpenAi {
                url: "https://apim.corp/openai/deployments/emb/embeddings?api-version=2024-02-01"
                    .into(),
                model: "text-embedding-3-small".into(),
                header: Some(("api-key".into(), "k-1".into())),
            }
        );
        assert_eq!(e.describe(), "text-embedding-3-small at apim.corp");
        assert_eq!(
            parse_embedder("[embeddings]\nbackend = \"bundled\"\n"),
            None
        );
        assert_eq!(
            parse_embedder("[embeddings]\nbackend = \"disabled\"\n"),
            None
        );
        assert_eq!(
            parse_embedder("[embeddings]\nbackend = \"openai_compat\"\n"),
            None,
            "no endpoint"
        );
    }

    #[test]
    fn knn_reads_kludges_vec0_table() {
        register_vec();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("payments");
        std::fs::create_dir(&root).unwrap();
        let db = fake_kludge_db(
            dir.path(),
            &root,
            &[
                ("src/refunds.rs", 1, "refund"),
                ("src/orders.rs", 1, "order"),
            ],
        );
        // No vec table yet: empty, not an error.
        assert!(knn(&db, &root, &[1.0, 0.0], 5).unwrap().is_empty());
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE vec_dims(tbl TEXT PRIMARY KEY, dim INTEGER, vt TEXT UNIQUE);
             CREATE VIRTUAL TABLE vec_chunks USING vec0(embedding float[2] distance_metric=cosine);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO vec_dims VALUES (?1, 2, 'vec_chunks')",
            [CHUNKS_TBL],
        )
        .unwrap();
        // rid 1 = refunds, rid 2 = orders (vec_meta's rowids).
        conn.execute(
            "INSERT INTO vec_chunks(rowid, embedding) VALUES (1, ?1)",
            [f32_blob(&[1.0, 0.0])],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO vec_chunks(rowid, embedding) VALUES (2, ?1)",
            [f32_blob(&[0.0, 1.0])],
        )
        .unwrap();
        let hits = knn(&db, &root, &[0.9, 0.1], 5).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].path, "src/refunds.rs");
        assert!(hits[0].score > hits[1].score, "{hits:?}");
        assert!(
            knn(&db, dir.path().join("other").as_path(), &[1.0, 0.0], 5)
                .unwrap()
                .is_empty()
        );
        assert!(
            knn(&db, &root, &[1.0, 0.0, 0.0], 5).is_err(),
            "dimension mismatch"
        );
        // The rich search with no reachable embedder falls back to terms.
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (chunks, used) =
            rt.block_on(search_rich(&db, std::slice::from_ref(&root), "refund", 1));
        assert_eq!(chunks.len(), 1);
        assert!(matches!(used, Used::Terms(_)), "{used:?}");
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
