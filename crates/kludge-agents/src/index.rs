//! Phase-A RAG index over the local repo.
//!
//! Walks the repo (gitignore-aware via the `ignore` crate), chunks text
//! files into overlapping windows, embeds each chunk via the shared
//! `EmbeddingClient`, and persists them as rows in a LanceDB vector
//! table. Search is delegated to `VectorStore::search` — LanceDB
//! builds and uses its own ANN index, so we no longer carry our own
//! HNSW.
//!
//! Metadata (per-file `mtime` + chunk id list for incremental
//! re-embed, plus the persisted directory snapshot) still lives in a
//! KV table.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;

use kludge_config::CoderIndexConfig;

use super::embeddings::EmbeddingClient;

const CHUNKS_TREE: &str = "coder/index/chunks";
const META_TREE: &str = "coder/index/meta";

/// The tables the index derives from the files it walks (the chunks
/// vector table and its per-file metadata): `!index` rebuilds them, so
/// nothing edits their rows by hand (the DB view refuses to).
pub const INDEX_TABLES: [&str; 2] = [CHUNKS_TREE, META_TREE];
/// Pre-v3.16 single meta row, shared by every root — which made each
/// `index_repo` sweep every *other* root's chunks as stale. Read once,
/// for the root `dir_map` says it belongs to, and then superseded by
/// the per-root [`repo_meta_key`].
const LEGACY_REPO_META_KEY: &[u8] = b"repo_meta";
const DIR_MAP_KEY: &[u8] = b"dir_map";
/// Every root indexed so far (canonical strings, JSON list).
const ROOTS_KEY: &[u8] = b"roots";

fn repo_meta_key(root: &str) -> Vec<u8> {
    format!("repo_meta:{root}").into_bytes()
}

/// Canonical form of a root, the form `repo_root` is stored in: symlinks
/// resolved (`/var` -> `/private/var` on macOS), `.` / `..` and trailing
/// slashes gone. A path that doesn't exist is still made absolute and
/// normalised lexically, so it compares the same way. Does I/O.
pub fn canonical_root(root: &Path) -> PathBuf {
    if let Ok(c) = root.canonicalize() {
        return c;
    }
    let abs = if root.is_absolute() {
        root.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(root)
    };
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    // Resolve symlinks in the part that does exist.
    let mut tail = Vec::new();
    let mut head = out.as_path();
    while let Some(parent) = head.parent() {
        if let Ok(c) = head.canonicalize() {
            let mut r = c;
            r.extend(tail.iter().rev());
            return r;
        }
        tail.push(head.file_name().map(PathBuf::from).unwrap_or_default());
        head = parent;
    }
    out
}

/// Whether `path` is `root` or inside it, compared by path components
/// (so `/r/a` is not under `/r/ab`). Both should be canonical.
pub fn is_under(path: &Path, root: &Path) -> bool {
    path.starts_with(root)
}

/// Whether an index over `indexed` has chunks for files under `root`:
/// `root` is the indexed root, inside it, or contains it.
pub fn root_covers(indexed: &Path, root: &Path) -> bool {
    is_under(root, indexed) || is_under(indexed, root)
}

/// Progress of one `index_repo` run, reported after each file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexProgress {
    /// Files looked at so far (embedded or skipped).
    pub done: usize,
    /// Files the walk found.
    pub total: usize,
}

/// Cap on the number of symbols we append to the second-hop query.
/// Picked empirically: more than ~8 starts to dilute the embedding
/// (the symbol soup overwhelms the original utterance); fewer than
/// ~3 doesn't pivot meaningfully.
const MULTIHOP_MAX_SYMBOLS: usize = 6;

/// Widest vector search [`Index::search_where`] widens to.
pub const MAX_FILTERED_FETCH: usize = 4_000;

/// Payload columns stored alongside the embedding in the chunks vector
/// table. Kept as JSON for v1 — schema-aware Lance columns are a
/// follow-up if performance ever matters.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct ChunkPayload {
    repo_root: String,
    path: String,
    chunk_idx: u32,
    start_line: u32,
    end_line: u32,
    content: String,
    indexed_at: i64,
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
    /// Repo root the chunk was indexed against, captured at
    /// `!index` time. Combine with `path` to get an absolute path
    /// (useful for filesystem operations like reading mtime or
    /// opening the file).
    pub repo_root: String,
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub score: f32,
    pub snippet: String,
}

impl Hit {
    /// The hit's file as an absolute path.
    pub fn abs_path(&self) -> PathBuf {
        Path::new(&self.repo_root).join(&self.path)
    }
}

pub struct Index {
    kv: Arc<dyn kludge_storage::KvStore>,
    vec: Arc<dyn kludge_storage::VectorStore>,
    embedder: Arc<EmbeddingClient>,
    rt: Handle,
    cfg: CoderIndexConfig,
    /// `[search] exclude`, applied to the walk with the root's
    /// `.kludge/search-ignore`. Follows `!reload` via
    /// [`Index::set_search_exclude`].
    search_exclude: Mutex<Vec<String>>,
    /// One lock per root: the background index, the file watcher, a
    /// `!index` and the search modal's `i` can all ask for the same
    /// root at once, and each run is a read-modify-write of its meta.
    root_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Guards the [`ROOTS_KEY`] read-modify-write.
    roots_lock: Mutex<()>,
}

impl Index {
    pub fn open(
        kv: Arc<dyn kludge_storage::KvStore>,
        vec: Arc<dyn kludge_storage::VectorStore>,
        embedder: Arc<EmbeddingClient>,
        rt: Handle,
        cfg: CoderIndexConfig,
    ) -> Result<Self, String> {
        Ok(Self {
            kv,
            vec,
            embedder,
            rt,
            cfg,
            search_exclude: Mutex::new(Vec::new()),
            root_locks: Mutex::new(HashMap::new()),
            roots_lock: Mutex::new(()),
        })
    }

    /// Replace the `[search] exclude` patterns the walk honours.
    pub fn set_search_exclude(&self, patterns: &[String]) {
        *self
            .search_exclude
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = patterns.to_vec();
    }

    /// The `[search] exclude` patterns in force.
    pub fn search_exclude(&self) -> Vec<String> {
        self.search_exclude
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Every root indexed so far, canonical. Falls back to the root of
    /// the persisted directory map for an index built before roots were
    /// recorded.
    pub fn indexed_roots(&self) -> Vec<PathBuf> {
        let listed: Vec<String> = self
            .kv
            .get(META_TREE, ROOTS_KEY)
            .ok()
            .flatten()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if !listed.is_empty() {
            return listed.into_iter().map(PathBuf::from).collect();
        }
        self.load_dir_map()
            .filter(|m| !m.root.is_empty())
            .map(|m| vec![PathBuf::from(m.root)])
            .unwrap_or_default()
    }

    /// The indexed root whose chunks cover `root` (see [`root_covers`]),
    /// if any. `root` must be canonical.
    pub fn covering_root(&self, root: &Path) -> Option<PathBuf> {
        if self.chunk_count() == 0 {
            return None;
        }
        self.indexed_roots()
            .into_iter()
            .find(|r| root_covers(r, root))
    }

    fn record_root(&self, root: &str) -> Result<(), String> {
        let _g = self.roots_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut roots: Vec<String> = self
            .kv
            .get(META_TREE, ROOTS_KEY)
            .ok()
            .flatten()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if roots.iter().any(|r| r == root) {
            return Ok(());
        }
        roots.push(root.to_string());
        roots.sort();
        let bytes = serde_json::to_vec(&roots).map_err(|e| e.to_string())?;
        self.kv
            .put(META_TREE, ROOTS_KEY, &bytes)
            .map_err(|e| e.to_string())
    }

    fn root_lock(&self, root: &str) -> Arc<Mutex<()>> {
        self.root_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(root.to_string())
            .or_default()
            .clone()
    }

    /// Stored chunk count.
    /// The embedding client this index searches through.
    pub fn embedder(&self) -> &Arc<EmbeddingClient> {
        &self.embedder
    }

    pub fn chunk_count(&self) -> usize {
        self.vec.count(CHUNKS_TREE).unwrap_or(0)
    }

    /// Walk `root`, embed and persist every changed file. Returns stats
    /// describing what happened. Synchronous wrapper that drives the
    /// async embed calls on the runtime.
    pub fn index_repo(&self, root: &Path) -> Result<IndexStats, String> {
        self.index_repo_with_progress(root, &|_| {})
    }

    /// [`Index::index_repo`], calling `progress` after every file.
    ///
    /// Each root keeps its own meta, so indexing one root never touches
    /// another's chunks; runs for the same root are serialised.
    pub fn index_repo_with_progress(
        &self,
        root: &Path,
        progress: &dyn Fn(IndexProgress),
    ) -> Result<IndexStats, String> {
        let start = std::time::Instant::now();
        let root = canonical_root(root);
        let repo_str = root.display().to_string();
        let lock = self.root_lock(&repo_str);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

        let mut repo_meta = self.load_repo_meta(&repo_str);
        let excludes = crate::walk::Excludes::load(&root, &self.search_exclude());
        let mut walker = WalkBuilder::new(&root);
        walker
            .git_ignore(self.cfg.respect_gitignore)
            .git_exclude(self.cfg.respect_gitignore)
            .git_global(self.cfg.respect_gitignore)
            .hidden(false)
            .follow_links(false);
        if !excludes.is_empty() {
            walker.filter_entry(move |e| {
                let is_dir = e.file_type().is_some_and(|t| t.is_dir());
                !excludes.is_excluded(e.path(), is_dir)
            });
        }

        // Walk first, so progress has a denominator.
        let mut files: Vec<(PathBuf, String)> = Vec::new();
        for entry in walker.build() {
            let Ok(entry) = entry else { continue };
            if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let abs = entry.path();
            let Ok(rel) = abs.strip_prefix(&root) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().into_owned();
            files.push((abs.to_path_buf(), rel_str));
        }
        let total = files.len();
        progress(IndexProgress { done: 0, total });

        let mut walked = 0usize;
        let mut indexed = 0usize;
        let mut skipped = 0usize;
        let mut chunks_added = 0usize;
        let mut chunks_removed = 0usize;
        let mut still_present: std::collections::HashSet<String> = std::collections::HashSet::new();
        // Every file the walker surfaced (excluded ones included). Used
        // to build the persisted directory map so the agent has a
        // structural picture of the repo without iterating HNSW chunks.
        let mut all_files: Vec<String> = Vec::new();

        for (i, (abs, rel_str)) in files.into_iter().enumerate() {
            if i > 0 {
                progress(IndexProgress { done: i, total });
            }
            let abs = abs.as_path();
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
                    still_present.insert(rel_str.clone());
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
                if !p.chunk_ids.is_empty() {
                    let _ = self.vec.delete(CHUNKS_TREE, &p.chunk_ids);
                    chunks_removed += p.chunk_ids.len();
                }
            }

            let mut chunk_ids = Vec::with_capacity(chunks.len());
            let mut rows: Vec<kludge_storage::VectorRow> = Vec::with_capacity(chunks.len());
            for (idx, (start_line, end_line, content)) in chunks.into_iter().enumerate() {
                let embed = match self.embed_blocking(&content) {
                    Ok(v) => v,
                    Err(e) => {
                        // Keep what was embedded so far: the next run
                        // resumes instead of starting over.
                        let _ = self.store_repo_meta(&repo_str, &repo_meta);
                        return Err(format!("embed failed for {rel_str}: {e}"));
                    }
                };
                let id = chunk_id(&repo_str, &rel_str, idx as u32);
                let payload = ChunkPayload {
                    repo_root: repo_str.clone(),
                    path: rel_str.clone(),
                    chunk_idx: idx as u32,
                    start_line,
                    end_line,
                    content,
                    indexed_at: now_secs(),
                };
                let payload_json = serde_json::to_value(&payload).map_err(|e| e.to_string())?;
                rows.push(kludge_storage::VectorRow {
                    id: id.clone(),
                    embedding: embed,
                    payload: payload_json,
                });
                chunk_ids.push(id);
                chunks_added += 1;
            }
            if !rows.is_empty() {
                self.vec
                    .upsert(CHUNKS_TREE, &rows)
                    .map_err(|e| format!("vec upsert {rel_str}: {e}"))?;
            }

            repo_meta.files.insert(
                rel_str.clone(),
                FileMeta {
                    mtime_secs,
                    mtime_nanos,
                    chunk_ids,
                },
            );
            still_present.insert(rel_str.clone());
            indexed += 1;
        }
        progress(IndexProgress { done: total, total });

        // Drop chunks for files of *this root* that vanished from the
        // walk (deleted, or newly excluded).
        let stale: Vec<String> = repo_meta
            .files
            .keys()
            .filter(|k| !still_present.contains(*k))
            .cloned()
            .collect();
        for s in stale {
            if let Some(meta) = repo_meta.files.remove(&s) {
                if !meta.chunk_ids.is_empty() {
                    let _ = self.vec.delete(CHUNKS_TREE, &meta.chunk_ids);
                    chunks_removed += meta.chunk_ids.len();
                }
            }
        }

        self.store_repo_meta(&repo_str, &repo_meta)?;
        self.record_root(&repo_str)?;
        let _ = self.kv.flush();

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

    /// Top-k cosine search via the VectorStore backend (LanceDB does
    /// its own ANN under the hood). Returns `score = 1.0 - distance`
    /// to keep the original "higher is better" semantic that the
    /// transcript renderer expects.
    pub fn search(&self, query: &str, top_k: usize) -> Result<Vec<Hit>, String> {
        if top_k == 0 {
            return Ok(Vec::new());
        }
        let q = self.embed_blocking(query)?;
        self.search_vec(&q, top_k)
    }

    /// Up to `want` hits that pass `accept` (a root / path filter), best
    /// first. Embeds once, then widens the vector search (`fetch`, ×4 per
    /// round, up to [`MAX_FILTERED_FETCH`]) until enough pass or the
    /// table runs out — so a small root in a store holding several big
    /// ones still fills its page.
    pub fn search_where(
        &self,
        query: &str,
        want: usize,
        fetch: usize,
        accept: &dyn Fn(&Hit) -> bool,
    ) -> Result<Vec<Hit>, String> {
        if want == 0 {
            return Ok(Vec::new());
        }
        let q = self.embed_blocking(query)?;
        let mut k = fetch.max(want);
        loop {
            let raw = self.search_vec(&q, k)?;
            let got = raw.len();
            let mut kept: Vec<Hit> = raw.into_iter().filter(|h| accept(h)).collect();
            if kept.len() >= want || got < k || k >= MAX_FILTERED_FETCH {
                kept.sort_by(|a, b| {
                    b.score
                        .partial_cmp(&a.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                kept.truncate(want);
                return Ok(kept);
            }
            k = (k * 4).min(MAX_FILTERED_FETCH);
        }
    }

    fn search_vec(&self, q: &[f32], top_k: usize) -> Result<Vec<Hit>, String> {
        let hits = self
            .vec
            .search(CHUNKS_TREE, q, top_k)
            .map_err(|e| format!("vec search: {e}"))?;
        Ok(hits
            .into_iter()
            .filter_map(|h| {
                let payload = serde_json::from_value::<ChunkPayload>(h.payload).ok()?;
                Some(Hit {
                    repo_root: payload.repo_root,
                    path: payload.path,
                    start_line: payload.start_line,
                    end_line: payload.end_line,
                    score: 1.0 - h.distance,
                    snippet: payload.content,
                })
            })
            .collect())
    }

    /// Multi-hop retrieval: do a normal `search`, mine the top hits
    /// for declared symbols (fn / struct / class / def names plus
    /// CamelCase identifiers), then re-search with `<query> <symbol
    /// …>` appended and merge the two result sets. The merge dedupes
    /// by (path, line range), keeps the better score for collisions,
    /// and re-ranks descending. Returns at most `2 * top_k` hits so
    /// the second hop can actually contribute new files.
    ///
    /// Cost: one extra embedding + vector search. Falls back to the
    /// single-hop result when extraction yields no symbols (so the
    /// extra trip is skipped on hits that are purely prose / config).
    pub fn search_multihop(&self, query: &str, top_k: usize) -> Result<Vec<Hit>, String> {
        if top_k == 0 {
            return Ok(Vec::new());
        }
        let first = self.search(query, top_k)?;
        if first.is_empty() {
            return Ok(first);
        }
        let symbols = extract_symbols(&first, MULTIHOP_MAX_SYMBOLS);
        if symbols.is_empty() {
            return Ok(first);
        }
        let augmented = format!("{} {}", query, symbols.join(" "));
        let second = match self.search(&augmented, top_k) {
            Ok(h) => h,
            // Second hop is best-effort — failures shouldn't poison
            // the first-hop result the caller would otherwise get.
            Err(_) => return Ok(first),
        };
        Ok(merge_hits(first, second, top_k * 2))
    }

    /// Remove every stored chunk and reset the meta. Used by `!index --reset`.
    pub fn clear(&self) -> Result<(), String> {
        self.vec.clear(CHUNKS_TREE)?;
        self.kv.clear(META_TREE)?;
        self.kv.flush()?;
        Ok(())
    }

    /// Pretty-printed directory tree built from the persisted dir map.
    /// Returns a friendly placeholder when no index has been run yet so
    /// callers can render it directly into a transcript.
    pub fn directory_map_text(&self) -> String {
        let map = match self.load_dir_map() {
            Some(m) if !m.files.is_empty() => m,
            _ => return String::from("(no index yet - run !index)"),
        };
        let mut out = String::new();
        out.push_str(&map.root);
        out.push('\n');
        out.push_str(&render_tree(&map.files));
        out
    }

    fn store_dir_map(&self, map: &DirMap) -> Result<(), String> {
        let bytes = serde_json::to_vec(map).map_err(|e| e.to_string())?;
        self.kv
            .put(META_TREE, DIR_MAP_KEY, &bytes)
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn load_dir_map(&self) -> Option<DirMap> {
        let bytes = self.kv.get(META_TREE, DIR_MAP_KEY).ok().flatten()?;
        serde_json::from_slice::<DirMap>(&bytes).ok()
    }

    fn embed_blocking(&self, text: &str) -> Result<Vec<f32>, String> {
        let client = self.embedder.clone();
        let text = text.to_string();
        self.rt.block_on(async move { client.embed(&text).await })
    }

    fn load_repo_meta(&self, root: &str) -> RepoMeta {
        if let Ok(Some(b)) = self.kv.get(META_TREE, &repo_meta_key(root)) {
            return serde_json::from_slice(&b).unwrap_or_default();
        }
        // An index from before per-root meta: its one meta row describes
        // the root the directory map was last written for.
        let legacy_is_ours = self.load_dir_map().is_some_and(|m| m.root == root);
        if legacy_is_ours && let Ok(Some(b)) = self.kv.get(META_TREE, LEGACY_REPO_META_KEY) {
            return serde_json::from_slice(&b).unwrap_or_default();
        }
        RepoMeta::default()
    }

    fn store_repo_meta(&self, root: &str, meta: &RepoMeta) -> Result<(), String> {
        let bytes = serde_json::to_vec(meta).map_err(|e| e.to_string())?;
        self.kv
            .put(META_TREE, &repo_meta_key(root), &bytes)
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

/// Mine `hits` for declared symbols (fn / struct / enum / trait /
/// type / class / def names) and return the top `limit` distinct
/// candidates ranked by frequency across all hits. The goal isn't
/// perfect extraction — it's "find concepts the second-hop query
/// can pivot to."
///
/// Filters: skip generic noise (`Self`, `String`, `Vec`, `Option`,
/// `Result`, …), single-char identifiers, and uppercase-only
/// constants. The output is lowercase-deduped (so `User` and `user`
/// don't double-count).
fn extract_symbols(hits: &[Hit], limit: usize) -> Vec<String> {
    use std::collections::HashMap;
    if hits.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut counts: HashMap<String, (String, usize)> = HashMap::new();
    for hit in hits {
        for sym in mine_symbols_from_snippet(&hit.snippet) {
            let key = sym.to_lowercase();
            let entry = counts.entry(key).or_insert_with(|| (sym.clone(), 0));
            entry.1 += 1;
        }
    }
    let mut ranked: Vec<(String, usize)> =
        counts.into_values().map(|(orig, n)| (orig, n)).collect();
    // Most frequent first; tie-break alphabetically for determinism
    // (matters for tests + caching).
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.into_iter().take(limit).map(|(s, _)| s).collect()
}

fn mine_symbols_from_snippet(snippet: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in snippet.lines() {
        let line = line.trim_start();
        // Declaration-keyword forms: capture the next identifier.
        // Covers Rust (fn / struct / enum / trait / type / impl),
        // Python (def / class), JS/TS (function / class).
        for kw in &["fn ", "struct ", "enum ", "trait ", "type ", "impl ", "def ", "class ", "function "] {
            if let Some(rest) = strip_decl_keyword(line, kw) {
                if let Some(name) = take_identifier(rest) {
                    if is_useful_symbol(&name) {
                        out.push(name);
                    }
                }
            }
        }
    }
    // Also pick up CamelCase identifiers that appear in expressions
    // (`Dispatcher::handle`, `Foo { ... }`). These tend to be type
    // names; treat repeated mentions as a signal even without a
    // declaration line in the snippet.
    for word in snippet.split(|c: char| !c.is_alphanumeric() && c != '_') {
        if is_camel_case_type(word) && is_useful_symbol(word) {
            out.push(word.to_string());
        }
    }
    out
}

fn strip_decl_keyword<'a>(line: &'a str, kw: &str) -> Option<&'a str> {
    // Accept the keyword at line start, after `pub `, or after
    // `pub(...)`. Skip generics + `async` for Rust async fns.
    let stripped = line
        .strip_prefix("pub async ")
        .or_else(|| line.strip_prefix("pub "))
        .or_else(|| line.strip_prefix("async "))
        .unwrap_or(line);
    stripped.strip_prefix(kw)
}

fn take_identifier(s: &str) -> Option<String> {
    let mut chars = s.chars();
    let first = chars.next()?;
    if !(first.is_alphabetic() || first == '_') {
        return None;
    }
    let mut out = String::new();
    out.push(first);
    for c in chars {
        if c.is_alphanumeric() || c == '_' {
            out.push(c);
        } else {
            break;
        }
    }
    (out.len() >= 2).then_some(out)
}

fn is_camel_case_type(word: &str) -> bool {
    let mut chars = word.chars();
    let Some(first) = chars.next() else { return false };
    if !first.is_ascii_uppercase() {
        return false;
    }
    // Must contain at least one lowercase letter (rules out
    // SCREAMING_CASE constants like CHUNKS_TREE → which split into
    // CHUNKS / TREE, both rejected here).
    if !chars.clone().any(|c| c.is_ascii_lowercase()) {
        return false;
    }
    word.len() >= 3 && word.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn is_useful_symbol(name: &str) -> bool {
    // Filter generic noise that doesn't pivot a search meaningfully.
    // These appear in nearly every Rust snippet and tend to drag the
    // embedding back toward "any code" rather than "this concept".
    matches!(name.len(), 2..=64)
        && !matches!(
            name,
            "Self"
                | "self"
                | "String"
                | "Vec"
                | "Option"
                | "Some"
                | "None"
                | "Result"
                | "Ok"
                | "Err"
                | "Box"
                | "Arc"
                | "Rc"
                | "Cow"
                | "Path"
                | "PathBuf"
                | "HashMap"
                | "BTreeMap"
                | "HashSet"
                | "BTreeSet"
                | "Iterator"
                | "Default"
                | "Clone"
                | "Copy"
                | "Debug"
                | "Display"
                | "Send"
                | "Sync"
                | "Drop"
                | "From"
                | "Into"
                | "AsRef"
                | "Deref"
                | "Eq"
                | "Ord"
                | "Hash"
                | "Sized"
                | "true"
                | "false"
        )
}

/// Merge two hit lists (first-hop + second-hop). Dedupe by
/// `(path, start_line, end_line)` — collisions keep the higher
/// score. Sort by score descending, then truncate to `cap`.
fn merge_hits(first: Vec<Hit>, second: Vec<Hit>, cap: usize) -> Vec<Hit> {
    use std::collections::HashMap;
    let mut by_key: HashMap<(String, u32, u32), Hit> = HashMap::new();
    for h in first.into_iter().chain(second.into_iter()) {
        let key = (h.path.clone(), h.start_line, h.end_line);
        match by_key.get_mut(&key) {
            Some(existing) if existing.score >= h.score => {}
            _ => {
                by_key.insert(key, h);
            }
        }
    }
    let mut out: Vec<Hit> = by_key.into_values().collect();
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.truncate(cap);
    out
}

#[cfg(test)]
mod multihop_tests {
    use super::*;

    fn h(path: &str, start: u32, end: u32, score: f32, snippet: &str) -> Hit {
        Hit {
            repo_root: "/repo".into(),
            path: path.into(),
            start_line: start,
            end_line: end,
            score,
            snippet: snippet.into(),
        }
    }

    #[test]
    fn extract_picks_fn_and_struct_names() {
        let hits = vec![h(
            "src/foo.rs",
            1,
            10,
            0.9,
            "pub fn dispatch(&self) -> Result<()> {\n    let d = Dispatcher::new();\n    d.handle(msg)\n}",
        )];
        let syms = extract_symbols(&hits, 6);
        assert!(syms.contains(&"dispatch".to_string()), "got: {syms:?}");
        assert!(syms.contains(&"Dispatcher".to_string()), "got: {syms:?}");
    }

    #[test]
    fn extract_skips_generic_noise() {
        let hits = vec![h(
            "src/foo.rs",
            1,
            10,
            0.9,
            "let x: Vec<String> = Vec::new();\nlet y: Option<Result<()>> = None;",
        )];
        let syms = extract_symbols(&hits, 6);
        for noise in &["Vec", "String", "Option", "Result", "None"] {
            assert!(
                !syms.contains(&noise.to_string()),
                "noise leaked: {syms:?}"
            );
        }
    }

    #[test]
    fn extract_ranks_by_frequency_then_alphabetical() {
        let hits = vec![
            h("a.rs", 1, 5, 0.9, "Dispatcher Dispatcher Worker"),
            h("b.rs", 1, 5, 0.8, "Dispatcher Manager"),
        ];
        let syms = extract_symbols(&hits, 4);
        assert_eq!(syms.first().map(String::as_str), Some("Dispatcher"));
    }

    #[test]
    fn merge_keeps_best_score_on_collision() {
        let a = vec![
            h("a.rs", 1, 5, 0.6, ""),
            h("b.rs", 1, 5, 0.4, ""),
        ];
        let b = vec![
            h("a.rs", 1, 5, 0.8, ""), // higher score, same key
            h("c.rs", 1, 5, 0.5, ""),
        ];
        let merged = merge_hits(a, b, 10);
        let by_path: std::collections::HashMap<_, _> =
            merged.iter().map(|h| (h.path.as_str(), h.score)).collect();
        assert_eq!(by_path["a.rs"], 0.8);
        assert_eq!(by_path["b.rs"], 0.4);
        assert_eq!(by_path["c.rs"], 0.5);
    }

    #[test]
    fn merge_truncates_to_cap_after_sort() {
        let a = vec![
            h("a.rs", 1, 5, 0.6, ""),
            h("b.rs", 1, 5, 0.5, ""),
        ];
        let b = vec![
            h("c.rs", 1, 5, 0.9, ""),
            h("d.rs", 1, 5, 0.7, ""),
        ];
        let merged = merge_hits(a, b, 2);
        assert_eq!(merged.len(), 2);
        // Highest two are c.rs (0.9) and d.rs (0.7).
        assert_eq!(merged[0].path, "c.rs");
        assert_eq!(merged[1].path, "d.rs");
    }

    #[test]
    fn mine_picks_python_def_and_class() {
        let snippet = "class Pipeline:\n    def handle(self, msg):\n        return self.dispatch(msg)";
        let syms = mine_symbols_from_snippet(snippet);
        assert!(syms.contains(&"Pipeline".to_string()));
        assert!(syms.contains(&"handle".to_string()));
    }
}


#[cfg(test)]
mod root_tests {
    use super::*;
    use std::time::Duration;

    fn tmp(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "kludge-index-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn index(rt: &tokio::runtime::Runtime) -> Index {
        let lance =
            Arc::new(kludge_storage::LanceStore::open(tmp("lance"), rt.handle().clone()).unwrap());
        Index::open(
            lance.clone(),
            lance,
            Arc::new(EmbeddingClient::with_fake_model(
                Duration::ZERO,
                Duration::ZERO,
            )),
            rt.handle().clone(),
            CoderIndexConfig::default(),
        )
        .unwrap()
    }

    fn repo(tag: &str, files: &[(&str, &str)]) -> PathBuf {
        let d = tmp(tag);
        for (p, body) in files {
            let f = d.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, body).unwrap();
        }
        d
    }

    /// The semantic-search root cause: one meta row shared by every root
    /// made indexing root B sweep all of root A's chunks as "stale".
    #[test]
    fn indexing_a_second_root_keeps_the_first_roots_chunks() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ix = index(&rt);
        let a = repo("a", &[("src/a.rs", "fn alpha() {}\n")]);
        let b = repo("b", &[("src/b.rs", "fn beta() {}\n")]);
        ix.index_repo(&a).unwrap();
        let stats = ix.index_repo(&b).unwrap();
        assert_eq!(stats.chunks_removed, 0, "B's run removed A's chunks");
        let ca = canonical_root(&a);
        let hits = ix
            .search_where("alpha", 5, 5, &|h| is_under(&h.abs_path(), &ca))
            .unwrap();
        assert_eq!(hits.len(), 1, "A still has its chunk");
        assert_eq!(hits[0].path, "src/a.rs");
        // Re-indexing A is incremental: nothing embedded, nothing removed.
        let again = ix.index_repo(&a).unwrap();
        assert_eq!((again.files_indexed, again.chunks_removed), (0, 0));
        let mut roots = ix.indexed_roots();
        roots.sort();
        let mut want = vec![ca.clone(), canonical_root(&b)];
        want.sort();
        assert_eq!(roots, want);
        let _ = std::fs::remove_dir_all(a);
        let _ = std::fs::remove_dir_all(b);
    }

    #[test]
    fn a_symlinked_or_sloppy_root_is_the_same_root() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ix = index(&rt);
        let real = repo("real", &[("m.rs", "fn m() {}\n")]);
        let link = real.with_file_name(format!(
            "{}-link",
            real.file_name().unwrap().to_string_lossy()
        ));
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        ix.index_repo(&link).unwrap();
        let canon = canonical_root(&real);
        for asked in [
            link.clone(),
            PathBuf::from(format!("{}/", real.display())),
            real.join("sub/.."),
        ] {
            assert_eq!(canonical_root(&asked), canon, "{asked:?}");
            assert_eq!(
                ix.covering_root(&canonical_root(&asked)),
                Some(canon.clone())
            );
        }
        // A subfolder of an indexed root is covered; a sibling is not.
        assert!(root_covers(&canon, &canon.join("src")));
        assert!(!root_covers(&canon, Path::new("/nowhere/else")));
        assert!(!is_under(Path::new("/r/ab/x"), Path::new("/r/a")));
        let _ = std::fs::remove_file(link);
        let _ = std::fs::remove_dir_all(real);
    }

    #[test]
    fn search_exclude_and_the_repo_ignore_file_keep_files_out_of_the_index() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ix = index(&rt);
        ix.set_search_exclude(&["target/".into(), "*.lock".into()]);
        let r = repo(
            "ex",
            &[
                ("src/keep.rs", "fn keep() {}\n"),
                ("target/debug/gen.rs", "fn gen() {}\n"),
                ("Cargo.lock", "lock\n"),
                ("vendor/v.rs", "fn v() {}\n"),
                (".kludge/search-ignore", "vendor/\n"),
            ],
        );
        let progress = std::sync::Mutex::new(Vec::new());
        let stats = ix
            .index_repo_with_progress(&r, &|p| progress.lock().unwrap().push(p))
            .unwrap();
        let root = canonical_root(&r);
        let all = ix.search_where("fn", 50, 50, &|_| true).unwrap();
        let paths: Vec<&str> = all.iter().map(|h| h.path.as_str()).collect();
        assert!(paths.contains(&"src/keep.rs"), "{paths:?}");
        for gone in ["target/debug/gen.rs", "Cargo.lock", "vendor/v.rs"] {
            assert!(!paths.contains(&gone), "{gone} indexed: {paths:?}");
        }
        assert!(all.iter().all(|h| is_under(&h.abs_path(), &root)));
        // keep.rs + the ignore file itself.
        assert_eq!(stats.files_walked, 2, "{stats:?}");
        let p = progress.lock().unwrap();
        assert_eq!(p.first(), Some(&IndexProgress { done: 0, total: 2 }));
        assert_eq!(p.last(), Some(&IndexProgress { done: 2, total: 2 }));
        let _ = std::fs::remove_dir_all(r);
    }
}
