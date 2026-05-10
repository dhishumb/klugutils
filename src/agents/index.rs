//! Phase-A RAG index over the local repo.
//!
//! v1 keeps it simple: walk the repo (gitignore-aware via the `ignore`
//! crate), chunk text files into overlapping windows, embed each chunk
//! via the shared `EmbeddingClient`, and persist them in a sled tree.
//! Search is brute-force cosine across all stored chunks. Plenty for
//! repos in the hundreds of MB; we'll swap in a proper vector store
//! (LanceDB / sqlite-vss) once the upstream story is more stable.
//!
//! API stays opaque to callers so the backing store can change later.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use ignore::WalkBuilder;
use instant_distance::{Builder as HnswBuilder, HnswMap, Point as HnswPoint, Search as HnswSearch};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;

use crate::config::CoderIndexConfig;

use super::embeddings::{EmbeddingClient, cosine};

const CHUNKS_TREE: &str = "coder/index/chunks";
const META_TREE: &str = "coder/index/meta";
const HNSW_TREE: &str = "coder/index/hnsw";
const REPO_META_KEY: &[u8] = b"repo_meta";
const DIR_MAP_KEY: &[u8] = b"dir_map";
const HNSW_BLOB_KEY: &[u8] = b"blob";
const HNSW_FORMAT_VERSION: u8 = 1;

/// Wrapper around an embedding so we can `impl Point`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EmbedVec(pub Vec<f32>);

impl HnswPoint for EmbedVec {
    /// Cosine distance: lower is closer. We don't pre-normalise the
    /// embeddings; HNSW tolerates a not-quite-metric distance for
    /// approximate-NN purposes.
    fn distance(&self, other: &Self) -> f32 {
        1.0 - cosine(&self.0, &other.0)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChunkRecord {
    pub repo_root: String,
    pub path: String,
    pub chunk_idx: u32,
    pub start_line: u32,
    pub end_line: u32,
    pub content: String,
    pub embedding: Vec<f32>,
    pub indexed_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct RepoMeta {
    /// Path → `(mtime_secs, mtime_nanos, indexed_chunks)`. Used for
    /// incremental re-embed on subsequent `!index` runs.
    files: BTreeMap<String, FileMeta>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct FileMeta {
    mtime_secs: i64,
    mtime_nanos: u32,
    chunk_ids: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct IndexStats {
    pub files_walked: usize,
    pub files_indexed: usize,
    pub files_skipped: usize,
    pub chunks_added: usize,
    pub chunks_removed: usize,
    pub elapsed_ms: u128,
    /// Total entries in the persisted directory map (every file the
    /// walk surfaced — embedded, skipped-binary, skipped-too-big alike).
    pub dir_map_files: usize,
}

/// Persisted directory snapshot, captured during `!index`. Decoupled
/// from the chunk store so it can be served without scanning HNSW.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct DirMap {
    /// Repo root that produced this map (canonicalised). Used as a
    /// sanity check on the loader.
    root: String,
    /// Repo-relative paths, sorted.
    files: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub score: f32,
    pub snippet: String,
}

pub struct Index {
    chunks: sled::Tree,
    meta: sled::Tree,
    hnsw_tree: sled::Tree,
    hnsw_cache: Mutex<Option<HnswMap<EmbedVec, String>>>,
    embedder: Arc<EmbeddingClient>,
    rt: Handle,
    cfg: CoderIndexConfig,
}

impl Index {
    pub fn open(
        store: &crate::store::Store,
        embedder: Arc<EmbeddingClient>,
        rt: Handle,
        cfg: CoderIndexConfig,
    ) -> sled::Result<Self> {
        let chunks = store.tree(CHUNKS_TREE)?;
        let meta = store.tree(META_TREE)?;
        let hnsw_tree = store.tree(HNSW_TREE)?;
        Ok(Self {
            chunks,
            meta,
            hnsw_tree,
            hnsw_cache: Mutex::new(None),
            embedder,
            rt,
            cfg,
        })
    }

    /// Stored chunk count.
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Walk `root`, embed and persist every changed file. Returns stats
    /// describing what happened. Synchronous wrapper that drives the
    /// async embed calls on the runtime.
    pub fn index_repo(&self, root: &Path) -> Result<IndexStats, String> {
        let start = std::time::Instant::now();
        let root = root
            .canonicalize()
            .unwrap_or_else(|_| root.to_path_buf());
        let repo_str = root.display().to_string();

        let mut repo_meta = self.load_repo_meta();
        let mut walker = WalkBuilder::new(&root);
        walker
            .git_ignore(self.cfg.respect_gitignore)
            .git_exclude(self.cfg.respect_gitignore)
            .git_global(self.cfg.respect_gitignore)
            .hidden(false)
            .follow_links(false);
        let walker = walker.build();

        let mut walked = 0usize;
        let mut indexed = 0usize;
        let mut skipped = 0usize;
        let mut chunks_added = 0usize;
        let mut chunks_removed = 0usize;
        let mut still_present: Vec<String> = Vec::new();
        // Every file the walker surfaced (excluded ones included). Used
        // to build the persisted directory map so the agent has a
        // structural picture of the repo without iterating HNSW chunks.
        let mut all_files: Vec<String> = Vec::new();

        for entry in walker {
            let Ok(entry) = entry else { continue };
            if !entry
                .file_type()
                .map(|t| t.is_file())
                .unwrap_or(false)
            {
                continue;
            }
            let abs = entry.path();
            let Ok(rel) = abs.strip_prefix(&root) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().into_owned();
            walked += 1;
            all_files.push(rel_str.clone());

            if self.is_excluded(&rel_str) {
                skipped += 1;
                continue;
            }
            let Ok(meta_fs) = std::fs::metadata(abs) else {
                skipped += 1;
                continue;
            };
            if meta_fs.len() > self.cfg.max_file_bytes {
                skipped += 1;
                continue;
            }

            let (mtime_secs, mtime_nanos) = mtime_pair(&meta_fs);
            let prev = repo_meta.files.get(&rel_str).cloned();
            if let Some(p) = &prev {
                if p.mtime_secs == mtime_secs && p.mtime_nanos == mtime_nanos {
                    still_present.push(rel_str.clone());
                    continue;
                }
            }

            let bytes = match std::fs::read(abs) {
                Ok(b) => b,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            if is_binary(&bytes) {
                skipped += 1;
                continue;
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let chunks = chunk_lines(&text, self.cfg.chunk_lines, self.cfg.chunk_overlap);

            // Drop previous chunks for this file before writing new ones.
            if let Some(p) = prev {
                for id in p.chunk_ids {
                    let _ = self.chunks.remove(id.as_bytes());
                    chunks_removed += 1;
                }
            }

            let mut chunk_ids = Vec::with_capacity(chunks.len());
            for (idx, (start_line, end_line, content)) in chunks.into_iter().enumerate() {
                let embed = match self.embed_blocking(&content) {
                    Ok(v) => v,
                    Err(e) => {
                        return Err(format!("embed failed for {rel_str}: {e}"));
                    }
                };
                let id = chunk_id(&repo_str, &rel_str, idx as u32);
                let record = ChunkRecord {
                    repo_root: repo_str.clone(),
                    path: rel_str.clone(),
                    chunk_idx: idx as u32,
                    start_line,
                    end_line,
                    content,
                    embedding: embed,
                    indexed_at: now_secs(),
                };
                let bytes = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
                self.chunks
                    .insert(id.as_bytes(), bytes)
                    .map_err(|e| e.to_string())?;
                chunk_ids.push(id);
                chunks_added += 1;
            }

            repo_meta.files.insert(
                rel_str.clone(),
                FileMeta {
                    mtime_secs,
                    mtime_nanos,
                    chunk_ids,
                },
            );
            still_present.push(rel_str.clone());
            indexed += 1;
        }

        // Drop chunks for files that vanished from the walk.
        let stale: Vec<String> = repo_meta
            .files
            .keys()
            .filter(|k| !still_present.iter().any(|s| s == *k))
            .cloned()
            .collect();
        for s in stale {
            if let Some(meta) = repo_meta.files.remove(&s) {
                for id in meta.chunk_ids {
                    let _ = self.chunks.remove(id.as_bytes());
                    chunks_removed += 1;
                }
            }
        }

        self.store_repo_meta(&repo_meta)?;
        let _ = self.chunks.flush();
        let _ = self.meta.flush();

        // Rebuild + persist the HNSW from the current chunk set. Cheap
        // for tens of thousands of chunks; we'll incrementalize later.
        if chunks_added + chunks_removed > 0 {
            let _ = self.rebuild_hnsw();
        }

        all_files.sort();
        all_files.dedup();
        let dir_map = DirMap {
            root: repo_str.clone(),
            files: all_files,
        };
        let dir_map_files = dir_map.files.len();
        self.store_dir_map(&dir_map)?;

        Ok(IndexStats {
            files_walked: walked,
            files_indexed: indexed,
            files_skipped: skipped,
            chunks_added,
            chunks_removed,
            elapsed_ms: start.elapsed().as_millis(),
            dir_map_files,
        })
    }

    fn rebuild_hnsw(&self) -> Result<(), String> {
        let mut points: Vec<EmbedVec> = Vec::new();
        let mut ids: Vec<String> = Vec::new();
        for entry in self.chunks.iter() {
            let Ok((key, value)) = entry else { continue };
            let Ok(rec) = serde_json::from_slice::<ChunkRecord>(&value) else {
                continue;
            };
            ids.push(String::from_utf8_lossy(&key).into_owned());
            points.push(EmbedVec(rec.embedding));
        }
        if points.is_empty() {
            // Index emptied — drop any stale HNSW blob and clear cache.
            let _ = self.hnsw_tree.remove(HNSW_BLOB_KEY);
            let _ = self.hnsw_tree.flush();
            *self.hnsw_cache.lock().unwrap() = None;
            return Ok(());
        }
        let map: HnswMap<EmbedVec, String> = HnswBuilder::default().build(points, ids);
        let mut buf = vec![HNSW_FORMAT_VERSION];
        bincode::serialize_into(&mut buf, &map).map_err(|e| e.to_string())?;
        self.hnsw_tree
            .insert(HNSW_BLOB_KEY, buf)
            .map_err(|e| e.to_string())?;
        let _ = self.hnsw_tree.flush();
        *self.hnsw_cache.lock().unwrap() = Some(map);
        Ok(())
    }

    fn load_hnsw(&self) -> Option<HnswMap<EmbedVec, String>> {
        let bytes = self.hnsw_tree.get(HNSW_BLOB_KEY).ok().flatten()?;
        if bytes.first().copied()? != HNSW_FORMAT_VERSION {
            return None;
        }
        bincode::deserialize::<HnswMap<EmbedVec, String>>(&bytes[1..]).ok()
    }

    /// Top-k cosine search. Uses the persisted HNSW when available;
    /// falls back to brute force when the HNSW is missing, mismatched
    /// (e.g. embedding dim changed across an `ollama pull`), or the
    /// caller wants more hits than HNSW returns.
    pub fn search(&self, query: &str, top_k: usize) -> Result<Vec<Hit>, String> {
        let q = self.embed_blocking(query)?;
        if top_k == 0 {
            return Ok(Vec::new());
        }
        if let Some(hits) = self.search_hnsw(&q, top_k) {
            return Ok(hits);
        }
        Ok(self.search_brute_force(&q, top_k))
    }

    fn search_hnsw(&self, q: &[f32], top_k: usize) -> Option<Vec<Hit>> {
        // Acquire (and lazily populate) the cached HnswMap.
        let mut guard = self.hnsw_cache.lock().ok()?;
        if guard.is_none() {
            *guard = self.load_hnsw();
        }
        let map = guard.as_ref()?;
        // Dimension check — protects against `ollama pull` model swaps
        // since the last index without `--reset`.
        let mut probe = HnswSearch::default();
        let probe_q = EmbedVec(q.to_vec());
        let mut iter = map.search(&probe_q, &mut probe);
        let first = iter.next()?;
        if first.point.0.len() != q.len() {
            return None;
        }
        // Re-walk including the first hit; instant-distance returns ascending
        // by distance, so we accumulate until we have top_k.
        let mut search = HnswSearch::default();
        let mut out: Vec<Hit> = Vec::with_capacity(top_k);
        for item in map.search(&probe_q, &mut search).take(top_k) {
            let id = item.value.as_str();
            let Ok(Some(bytes)) = self.chunks.get(id.as_bytes()) else {
                continue;
            };
            let Ok(rec) = serde_json::from_slice::<ChunkRecord>(&bytes) else {
                continue;
            };
            out.push(Hit {
                path: rec.path,
                start_line: rec.start_line,
                end_line: rec.end_line,
                score: 1.0 - item.distance,
                snippet: rec.content,
            });
        }
        Some(out)
    }

    fn search_brute_force(&self, q: &[f32], top_k: usize) -> Vec<Hit> {
        let mut hits: Vec<Hit> = Vec::new();
        for entry in self.chunks.iter() {
            let Ok((_, value)) = entry else { continue };
            let Ok(rec) = serde_json::from_slice::<ChunkRecord>(&value) else {
                continue;
            };
            let score = cosine(q, &rec.embedding);
            if score <= 0.0 {
                continue;
            }
            hits.push(Hit {
                path: rec.path,
                start_line: rec.start_line,
                end_line: rec.end_line,
                score,
                snippet: rec.content,
            });
        }
        hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        hits.truncate(top_k);
        hits
    }

    /// Remove every stored chunk and reset the meta. Used by `!index --reset`.
    pub fn clear(&self) -> sled::Result<()> {
        self.chunks.clear()?;
        self.meta.clear()?;
        self.hnsw_tree.clear()?;
        self.chunks.flush()?;
        self.meta.flush()?;
        self.hnsw_tree.flush()?;
        if let Ok(mut guard) = self.hnsw_cache.lock() {
            *guard = None;
        }
        Ok(())
    }

    /// Sorted list of every file the last `!index` walk surfaced
    /// (including binaries and excluded paths). Empty when no index has
    /// been built yet.
    pub fn file_listing(&self) -> Vec<String> {
        self.load_dir_map().map(|m| m.files).unwrap_or_default()
    }

    /// Pretty-printed directory tree built from `file_listing`. Returns
    /// a friendly placeholder when no index has been run yet so callers
    /// can render it directly into a transcript.
    pub fn directory_map_text(&self) -> String {
        let map = match self.load_dir_map() {
            Some(m) if !m.files.is_empty() => m,
            _ => return String::from("(no index yet — run !index)"),
        };
        let mut out = String::new();
        out.push_str(&map.root);
        out.push('\n');
        out.push_str(&render_tree(&map.files));
        out
    }

    fn store_dir_map(&self, map: &DirMap) -> Result<(), String> {
        let bytes = serde_json::to_vec(map).map_err(|e| e.to_string())?;
        self.meta
            .insert(DIR_MAP_KEY, bytes)
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn load_dir_map(&self) -> Option<DirMap> {
        let bytes = self.meta.get(DIR_MAP_KEY).ok().flatten()?;
        serde_json::from_slice::<DirMap>(&bytes).ok()
    }

    fn embed_blocking(&self, text: &str) -> Result<Vec<f32>, String> {
        let client = self.embedder.clone();
        let text = text.to_string();
        self.rt.block_on(async move { client.embed(&text).await })
    }

    fn load_repo_meta(&self) -> RepoMeta {
        let bytes = match self.meta.get(REPO_META_KEY) {
            Ok(Some(b)) => b,
            _ => return RepoMeta::default(),
        };
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    fn store_repo_meta(&self, meta: &RepoMeta) -> Result<(), String> {
        let bytes = serde_json::to_vec(meta).map_err(|e| e.to_string())?;
        self.meta
            .insert(REPO_META_KEY, bytes)
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn is_excluded(&self, rel: &str) -> bool {
        self.cfg.exclude.iter().any(|pat| {
            let pat = pat.trim_end_matches('/');
            pat.is_empty()
                || rel == pat
                || rel.starts_with(&format!("{pat}/"))
                || rel.contains(&format!("/{pat}/"))
        })
    }
}

fn chunk_lines(text: &str, max_lines: usize, overlap: usize) -> Vec<(u32, u32, String)> {
    let max_lines = max_lines.max(1);
    let overlap = overlap.min(max_lines.saturating_sub(1));
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    if lines.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let end = (i + max_lines).min(lines.len());
        let slice = &lines[i..end];
        let body: String = slice.iter().copied().collect();
        let start_line = (i as u32) + 1;
        let end_line = (end as u32).max(start_line);
        out.push((start_line, end_line, body));
        if end == lines.len() {
            break;
        }
        i = end - overlap;
    }
    out
}

fn chunk_id(repo: &str, path: &str, idx: u32) -> String {
    let mut hasher = Sha256::new();
    hasher.update(repo.as_bytes());
    hasher.update(b"|");
    hasher.update(path.as_bytes());
    hasher.update(b"|");
    hasher.update(idx.to_le_bytes());
    let digest = hasher.finalize();
    digest.iter().fold(String::with_capacity(64), |mut s, b| {
        use std::fmt::Write;
        let _ = write!(s, "{:02x}", b);
        s
    })
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn mtime_pair(meta: &std::fs::Metadata) -> (i64, u32) {
    let mtime = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok());
    match mtime {
        Some(d) => (d.as_secs() as i64, d.subsec_nanos()),
        None => (0, 0),
    }
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|b| *b == 0)
}

/// Render a sorted list of relative paths as an ASCII directory tree.
/// Uses `├──` / `└──` / `│   ` / `    ` glyphs so the result reads like
/// a familiar `tree` output. Cheap O(n log n) and self-contained.
fn render_tree(paths: &[String]) -> String {
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Node {
        children: BTreeMap<String, Node>,
        is_file: bool,
    }

    let mut root = Node::default();
    for p in paths {
        let mut cur = &mut root;
        let parts: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
        let last_idx = parts.len().saturating_sub(1);
        for (i, part) in parts.iter().enumerate() {
            cur = cur
                .children
                .entry((*part).to_string())
                .or_insert_with(Node::default);
            if i == last_idx {
                cur.is_file = true;
            }
        }
    }

    fn walk(node: &Node, prefix: &str, out: &mut String) {
        let n = node.children.len();
        for (i, (name, child)) in node.children.iter().enumerate() {
            let is_last = i + 1 == n;
            let connector = if is_last { "└── " } else { "├── " };
            out.push_str(prefix);
            out.push_str(connector);
            out.push_str(name);
            if !child.is_file && !child.children.is_empty() {
                out.push('/');
            }
            out.push('\n');
            if !child.children.is_empty() {
                let next_prefix = format!("{prefix}{}", if is_last { "    " } else { "│   " });
                walk(child, &next_prefix, out);
            }
        }
    }

    let mut out = String::new();
    walk(&root, "", &mut out);
    out
}

