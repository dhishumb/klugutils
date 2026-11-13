//! The code index over local roots.
//!
//! Walks a root (gitignore-aware via the `ignore` crate), scans each
//! text file's declarations ([`crate::symbols`]), cuts item-shaped
//! chunks ([`crate::chunk`]), embeds each through the [`Embedder`], and
//! persists them as rows in a vector table, their text in the full-text
//! index `fts_kg_chunks`, the symbols in `kg/symbols` and the `uses`
//! edges between them in `kg/edges` ([`crate::edges`]). Search is
//! [`crate::hybrid`].
//!
//! Metadata (per-file `mtime` + chunk id list for incremental
//! re-embed, plus the persisted directory snapshot) lives in a KV table.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use kludge_config::CoderIndexConfig;
use kludge_storage::{CODER_CHUNKS_TABLE, KG_CHUNKS_TEXT, KG_SYMBOLS_TABLE, KvStore, TextSearch};

use crate::chunk::{chunk_file, embed_text};
use crate::embedder::Embedder;
use crate::hub::FileHub;
use crate::symbols::{Symbol, SymbolKind, lang_of, scan};

pub(crate) const CHUNKS_TREE: &str = CODER_CHUNKS_TABLE;
const META_TREE: &str = "coder/index/meta";
pub(crate) const SYMBOLS_TABLE: &str = KG_SYMBOLS_TABLE;
/// Exact-name lookup rows: `n \0 name \0 repo \0 path \0 qualkey` and
/// `q \0 qualname \0 repo \0 path \0 qualkey`, value the symbol's kind.
pub(crate) const NAMES_TABLE: &str = "kg/names";
pub(crate) const EDGES_TABLE: &str = "kg/edges";
const KG_META_TABLE: &str = "kg/meta";

/// The tables the index derives from the files it walks (the chunks
/// vector table, its per-file metadata, the symbols, their name rows,
/// the edges and the index's version): `!index` rebuilds them, so
/// nothing edits their rows by hand (the DB view refuses to). The
/// chunks table is first.
pub const INDEX_TABLES: [&str; 7] = [
    CHUNKS_TREE,
    META_TREE,
    SYMBOLS_TABLE,
    NAMES_TABLE,
    EDGES_TABLE,
    KG_META_TABLE,
    crate::hub::REPOS_TABLE,
];

/// What `kg/meta`'s `index_version` holds for an index this build cut;
/// each root's `index_version:<root>` too. Any change to what a run
/// stores bumps it (5: K1's symbols and chunks; 6: K2's hubs and
/// dependency edges; 7: secret files - `kludge_storage::is_secret_path` -
/// are no longer indexed, and a run drops what an older one stored), and
/// the server's upgrade pass re-runs every root whose version differs ([`Index::stale_roots`]). An index without it
/// (4.x: no symbols, no chunk text) is stale. 8 (8.2): a root's chunks
/// are exactly the ones its meta lists - the run that converts a root
/// sweeps the chunks and symbols a run cut short left behind
/// ([`Index::audit_root`]). 9 (8.3): the built-in exclusions
/// (`kludge_config::INDEX_DEFAULT_EXCLUDES`: lock files, minified files,
/// vendored code, Python environments...) and generated files
/// ([`looks_generated`]) are no longer indexed; the converting run drops
/// what is now left out, reads every unchanged file once (its content
/// hash, the generated check) and embeds nothing else.
pub const INDEX_VERSION: &str = "9";
const INDEX_VERSION_KEY: &[u8] = b"index_version";
/// A file's chunks are current when its meta carries this.
const FILE_VERSION: u32 = 5;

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

fn root_version_key(root: &str) -> Vec<u8> {
    format!("index_version:{root}").into_bytes()
}

/// `kg/meta` keys of the runs in progress: `indexing:<root>`.
const RUN_MARKER_PREFIX: &[u8] = b"indexing:";

fn run_marker_key(root: &str) -> Vec<u8> {
    let mut k = RUN_MARKER_PREFIX.to_vec();
    k.extend_from_slice(root.as_bytes());
    k
}

/// A root's run in progress (`kg/meta` `indexing:<root>`): written
/// before the run's first write, removed after its version is recorded.
/// One still there when no run of the root is going in this process was
/// cut short (a server stop, a crash, a failed embed).
#[derive(Clone, Debug, Serialize, Deserialize)]
struct RunMarker {
    /// The root had never finished a run when this one started: its
    /// chunks are hidden from searches until a run of it finishes.
    first: bool,
    /// Unix seconds the run started.
    started: i64,
}

/// Removes a root from `Index::running` however its run ends.
struct RunningGuard<'a> {
    set: &'a Mutex<HashSet<String>>,
    root: String,
}

impl Drop for RunningGuard<'_> {
    fn drop(&mut self) {
        self.set
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.root);
    }
}

/// What [`Index::audit_root`] found for one root: its meta against the
/// chunks and symbols the store holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RootAudit {
    /// Chunk ids the root's meta lists.
    pub meta_chunks: usize,
    /// Chunks the store holds for the root.
    pub stored_chunks: usize,
    /// Stored chunks of the root its meta does not list.
    pub orphans: usize,
    /// Chunk ids the meta lists that the store does not hold.
    pub missing: usize,
    /// Symbol rows of files the meta does not list.
    pub orphan_symbols: usize,
    /// A run marker is there (a run in progress or cut short).
    pub marked: bool,
}

impl RootAudit {
    /// Nothing out of step and no run pending.
    pub fn is_consistent(&self) -> bool {
        self.orphans == 0 && self.missing == 0 && self.orphan_symbols == 0 && !self.marked
    }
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

/// A code index re-embed in progress ([`Index::reembed_progress`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReembedProgress {
    /// The model the chunks are re-embedded for.
    pub model: String,
    /// Roots current again, of `repos_total`.
    pub repos_done: usize,
    pub repos_total: usize,
    /// Chunks written so far, of the `chunks_total` there were before.
    pub chunks_done: usize,
    pub chunks_total: usize,
}

impl ReembedProgress {
    /// The root being run: one past the done ones, at most the total.
    pub fn repo_position(&self) -> usize {
        (self.repos_done + 1).min(self.repos_total)
    }

    /// `index: re-embedding (1/1 repos, 75/302 chunks)`.
    pub fn line(&self) -> String {
        format!(
            "index: re-embedding ({}/{} repos, {}/{} chunks)",
            self.repo_position(),
            self.repos_total,
            self.chunks_done,
            self.chunks_total
        )
    }
}

/// Progress of one `index_repo` run, reported after each file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexProgress {
    /// Files looked at so far (embedded or skipped).
    pub done: usize,
    /// Files the walk found.
    pub total: usize,
}

/// Widest vector search [`Index::search_where`] widens to.
pub const MAX_FILTERED_FETCH: usize = 4_000;

/// Payload columns stored alongside the embedding in the chunks vector
/// table, as JSON.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ChunkPayload {
    pub repo_root: String,
    pub path: String,
    pub chunk_idx: u32,
    pub start_line: u32,
    pub end_line: u32,
    pub content: String,
    pub indexed_at: i64,
    /// The qualname of the symbol the chunk is (part of); none for a
    /// window and for every chunk a 4.x index cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

impl ChunkPayload {
    pub(crate) fn into_hit(self, score: f32) -> Hit {
        Hit {
            repo_root: self.repo_root,
            path: self.path,
            start_line: self.start_line,
            end_line: self.end_line,
            score,
            snippet: self.content,
            symbol: self.symbol,
            kind: self.kind,
            fused: 0.0,
            symbol_lines: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct RepoMeta {
    /// Path → `(mtime_secs, mtime_nanos, indexed_chunks)`. Used for
    /// incremental re-embed on subsequent `!index` runs.
    files: BTreeMap<String, FileMeta>,
    /// Files read and left out by their content (binary, generated), so
    /// an unchanged one is not read again (8.3). Never lists a file
    /// `files` does.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    skipped: BTreeMap<String, SkippedFile>,
    /// The `git rev-parse HEAD` of the root when its last run finished
    /// (8.3; absent for a root that is no git work tree). Recorded so a
    /// git change list can be weighed again; nothing reads it yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    head: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct FileMeta {
    mtime_secs: i64,
    mtime_nanos: u32,
    chunk_ids: Vec<String>,
    /// [`FILE_VERSION`] when cut by this build; 0 (absent) from 4.x.
    #[serde(default)]
    v: u32,
    /// What the repo hub needs of the file (K2); absent in a 5.0 meta,
    /// filled the next run by reading the file once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hub: Option<FileHub>,
    /// The sha256 of the bytes the chunks were cut from (8.3; hex). A
    /// file whose mtime moved and whose bytes did not is not re-cut or
    /// re-embedded. Absent in an older meta: filled the next time the
    /// file is read (its mtime moves, or the run converting the root).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hash: Option<String>,
}

/// A file read and left out by its content, with the mtime it had.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct SkippedFile {
    mtime_secs: i64,
    mtime_nanos: u32,
    why: SkipWhy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum SkipWhy {
    Binary,
    Generated,
}

/// What a run left out, per reason (8.3). What `.gitignore` keeps out
/// never reaches the walk's filter, so it is not counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkipCounts {
    /// Directories the exclusions pruned (each counted once; what is
    /// under one is never walked).
    pub excluded_dirs: usize,
    /// Files the exclusions matched.
    pub excluded_files: usize,
    /// Over `[coder.index] max_file_bytes`.
    pub too_large: usize,
    /// A NUL in the first 8000 bytes.
    pub binary: usize,
    /// `kludge_storage::is_secret_path`.
    pub secret: usize,
    /// A line over [`GENERATED_LONGEST_LINE`] characters, or lines over
    /// [`GENERATED_AVERAGE_LINE`] on average: minified or generated.
    pub generated: usize,
    /// Could not be stat'ed or read.
    pub unreadable: usize,
}

impl SkipCounts {
    /// Every file left out (the pruned directories are not files).
    pub fn files(&self) -> usize {
        self.excluded_files
            + self.too_large
            + self.binary
            + self.secret
            + self.generated
            + self.unreadable
    }

    /// `excluded 2 dirs + 5 files, 1 too large, 3 binary, 1 secret, 2
    /// generated` - the non-zero reasons; empty when nothing was left out.
    pub fn line(&self) -> String {
        let mut parts = Vec::new();
        match (self.excluded_dirs, self.excluded_files) {
            (0, 0) => {}
            (d, 0) => parts.push(format!("excluded {d} dirs")),
            (0, f) => parts.push(format!("excluded {f} files")),
            (d, f) => parts.push(format!("excluded {d} dirs + {f} files")),
        }
        for (n, what) in [
            (self.too_large, "too large"),
            (self.binary, "binary"),
            (self.secret, "secret"),
            (self.generated, "generated"),
            (self.unreadable, "unreadable"),
        ] {
            if n > 0 {
                parts.push(format!("{n} {what}"));
            }
        }
        parts.join(", ")
    }
}

/// A text file with a line longer than this is generated or minified
/// and not indexed (8.3).
pub const GENERATED_LONGEST_LINE: usize = 2_000;
/// A text file of at least [`GENERATED_MIN_BYTES`] whose lines average
/// more than this is generated or minified and not indexed (8.3).
pub const GENERATED_AVERAGE_LINE: usize = 300;
/// The average-line rule needs this many bytes: a short one-line file
/// (a small JSON value, a one-line script) is not "generated".
pub const GENERATED_MIN_BYTES: usize = 1_024;

/// What one `index_repo` run did.
#[derive(Clone, Debug, Default)]
pub struct IndexStats {
    pub files_walked: usize,
    pub files_indexed: usize,
    /// Every file left out ([`SkipCounts::files`]).
    pub files_skipped: usize,
    /// Why ([`SkipCounts`]).
    pub skipped: SkipCounts,
    /// Files whose mtime moved but whose bytes are the ones indexed (a
    /// branch switched and back, a `touch`): not re-cut or re-embedded.
    pub files_same_content: usize,
    pub chunks_added: usize,
    pub chunks_removed: usize,
    pub elapsed_ms: u128,
    /// Total entries in the persisted directory map (every file the
    /// walk surfaced — embedded, skipped-binary, skipped-too-big alike).
    pub dir_map_files: usize,
    /// Symbols written (the files indexed this run).
    pub symbols: usize,
    /// `uses` edges written (from the files indexed this run, and the
    /// unchanged ones a new name re-ran).
    pub edges: usize,
    /// Microseconds the repo hub took (manifests, hub row, its edges).
    pub hub_us: u128,
}

impl IndexStats {
    /// ` | kept out: excluded 2 dirs + 5 files, 3 binary | 4 touched, same
    /// content` - what a run left out and what it did not re-embed, for a
    /// line's tail; empty when there is neither.
    pub fn kept_out_note(&self) -> String {
        let mut s = String::new();
        let line = self.skipped.line();
        if !line.is_empty() {
            s.push_str(&format!(" | kept out: {line}"));
        }
        if self.files_same_content > 0 {
            s.push_str(&format!(
                " | {} touched, same content",
                self.files_same_content
            ));
        }
        s
    }
}

/// Persisted directory snapshot, captured during `!index`. Decoupled
/// from the chunk store so it can be served without scanning chunks.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct DirMap {
    /// Repo root that produced this map (canonicalised). Used as a
    /// sanity check on the loader.
    root: String,
    /// Repo-relative paths, sorted.
    files: Vec<String>,
}

/// One search result: a chunk.
#[derive(Clone, Debug, Default)]
pub struct Hit {
    /// Repo root the chunk was indexed against, captured at
    /// `!index` time. Combine with `path` to get an absolute path
    /// (useful for filesystem operations like reading mtime or
    /// opening the file).
    pub repo_root: String,
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    /// The cosine similarity (for display); 0 for a hit only the
    /// full-text index found.
    pub score: f32,
    pub snippet: String,
    /// The qualname of the symbol the chunk is (part of).
    pub symbol: Option<String>,
    /// That symbol's kind (`function`, `method`, ...).
    pub kind: Option<String>,
    /// The fused rank score hits are ordered by (reciprocal ranks of
    /// the vector and the full-text lists, plus the exact-name boost).
    pub fused: f32,
    /// The lines of the symbol the hit reports when the chunk only holds
    /// it (K2 1a containment: `method UserRepo.find` inside the class
    /// chunk); [`Hit::location`] shows them, the snippet stays the chunk.
    pub symbol_lines: Option<(u32, u32)>,
}

impl Hit {
    /// The hit's file as an absolute path.
    pub fn abs_path(&self) -> PathBuf {
        Path::new(&self.repo_root).join(&self.path)
    }

    /// The root's last path component (`kludge` for `/src/kludge`).
    pub fn repo_name(&self) -> &str {
        Path::new(&self.repo_root)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&self.repo_root)
    }

    /// `kind qualname` when the chunk is (part of) a symbol (an impl
    /// block's qualname, `impl X for Y`, already says its kind).
    pub fn symbol_label(&self) -> Option<String> {
        let sym = self.symbol.as_deref().filter(|s| !s.is_empty())?;
        Some(kind_label(self.kind.as_deref(), sym))
    }

    /// `path:start-end`: the reported symbol's lines when the chunk only
    /// holds it ([`Hit::symbol_lines`]), else the chunk's.
    pub fn location(&self) -> String {
        let (a, b) = self
            .symbol_lines
            .unwrap_or((self.start_line, self.end_line));
        format!("{}:{a}-{b}", self.path)
    }

    /// What a list row shows: `kind qualname  path:start-end` for a
    /// symbol's chunk, else `path:start-end`.
    pub fn row_label(&self) -> String {
        match self.symbol_label() {
            Some(l) => format!("{l}  {}", self.location()),
            None => self.location(),
        }
    }
}

/// `kind qualname` for display: just `qualname` when there is no kind or
/// the qualname already starts with it (`impl Request`).
pub fn kind_label(kind: Option<&str>, qualname: &str) -> String {
    match kind.filter(|k| !k.is_empty()) {
        Some(k) if !qualname.starts_with(&format!("{k} ")) => format!("{k} {qualname}"),
        _ => qualname.to_string(),
    }
}

/// The index: shared by every session of a server.
pub struct Index {
    pub(crate) kv: Arc<dyn KvStore>,
    pub(crate) vec: Arc<dyn kludge_storage::VectorStore>,
    pub(crate) embedder: Arc<dyn Embedder>,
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
    /// Roots with a run going in this process (added before its marker
    /// is written, removed after the marker goes or the run fails): a
    /// marker of one of these is a live run, not an interrupted one.
    running: Mutex<HashSet<String>>,
}

impl Index {
    /// An index over `kv` (metadata, symbols, edges; its
    /// [`KvStore::text_search`] is the full-text side) and `vec` (the
    /// chunk vectors), embedding through `embedder`.
    pub fn new(
        kv: Arc<dyn KvStore>,
        vec: Arc<dyn kludge_storage::VectorStore>,
        embedder: Arc<dyn Embedder>,
        cfg: CoderIndexConfig,
    ) -> Self {
        Self {
            kv,
            vec,
            embedder,
            cfg,
            search_exclude: Mutex::new(Vec::new()),
            root_locks: Mutex::new(HashMap::new()),
            roots_lock: Mutex::new(()),
            running: Mutex::new(HashSet::new()),
        }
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

    /// The embedder this index embeds through.
    pub fn embedder(&self) -> &Arc<dyn Embedder> {
        &self.embedder
    }

    /// The store's full-text side, when it keeps one.
    pub(crate) fn text(&self) -> Option<&dyn TextSearch> {
        self.kv.text_search()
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

    /// What "every root" means (`!index --all`): the indexed roots, then
    /// `[coder.index] roots` not among them (`~/` expanded), canonical.
    pub fn all_roots(&self) -> Vec<PathBuf> {
        let mut out = self.indexed_roots();
        for r in &self.cfg.roots {
            let r = r.trim();
            if r.is_empty() {
                continue;
            }
            let p = match r.strip_prefix("~/") {
                Some(rest) => std::env::var_os("HOME")
                    .map(|h| PathBuf::from(h).join(rest))
                    .unwrap_or_else(|| PathBuf::from(r)),
                None => PathBuf::from(r),
            };
            let c = canonical_root(&p);
            if !out.contains(&c) {
                out.push(c);
            }
        }
        out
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

    /// Whether the stored index predates this build's (a 4.x index: no
    /// symbols, no chunk text): search still answers, over the old
    /// chunks, until `!index --reset` (or a run per root) re-cuts it.
    pub fn needs_rebuild(&self) -> bool {
        self.chunk_count() > 0
            && self.meta(INDEX_VERSION_KEY).as_deref() != Some(INDEX_VERSION)
            // Chunks with no indexed root are a first run cut short (its
            // marker re-queues it), not an older build's index.
            && !self.indexed_roots().is_empty()
    }

    fn meta(&self, key: &[u8]) -> Option<String> {
        let b = self.kv.get(KG_META_TABLE, key).ok().flatten()?;
        String::from_utf8(b).ok()
    }

    /// Whether `root`'s stored version is this build's.
    fn root_current(&self, root: &Path) -> bool {
        self.meta(&root_version_key(&root.display().to_string()))
            .as_deref()
            == Some(INDEX_VERSION)
    }

    /// The roots a run must (re)index for the store to be this build's:
    /// the indexed roots whose version differs (a 4.x store has none, so
    /// every root), then the `[coder.index] roots` never indexed. Only
    /// directories that exist (an unmounted root is left as it is). With
    /// none stale by version but the index's own version old, every
    /// indexed root. Then every root whose last run was cut short
    /// ([`Index::interrupted_roots`]), current or never indexed. Store
    /// reads and a `stat` per root: cheap, but not for every frame.
    pub fn stale_roots(&self) -> Vec<PathBuf> {
        let indexed = self.indexed_roots();
        let mut out: Vec<PathBuf> = indexed
            .iter()
            .filter(|r| r.is_dir() && !self.root_current(r))
            .cloned()
            .collect();
        if out.is_empty() && self.needs_rebuild() {
            out = indexed.iter().filter(|r| r.is_dir()).cloned().collect();
        }
        for r in self.all_roots().into_iter().skip(indexed.len()) {
            if r.is_dir() && !out.contains(&r) {
                out.push(r);
            }
        }
        for r in self.interrupted_roots() {
            if !out.contains(&r) {
                out.push(r);
            }
        }
        out
    }

    /// Every root with a run marker, and whether that run was the root's
    /// first. Store reads only.
    fn run_markers(&self) -> Vec<(String, RunMarker)> {
        self.kv
            .iter_prefix(KG_META_TABLE, RUN_MARKER_PREFIX)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(k, v)| {
                let root = String::from_utf8(k[RUN_MARKER_PREFIX.len()..].to_vec()).ok()?;
                let m = serde_json::from_slice::<RunMarker>(&v).ok()?;
                Some((root, m))
            })
            .collect()
    }

    fn running_here(&self, root: &str) -> bool {
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(root)
    }

    /// The roots (existing directories) whose last run started and never
    /// finished - a server stop or crash mid-run, or a run that failed -
    /// with no run of them going in this process now. Their chunks may
    /// be part old, part new; the upgrade pass re-runs them.
    pub fn interrupted_roots(&self) -> Vec<PathBuf> {
        self.run_markers()
            .into_iter()
            .filter(|(r, _)| !self.running_here(r))
            .map(|(r, _)| PathBuf::from(r))
            .filter(|p| p.is_dir())
            .collect()
    }

    /// The roots whose first run has not finished (in progress or cut
    /// short): searches leave their chunks out until it does. One store
    /// read (a prefix scan of the markers, empty almost always).
    pub(crate) fn partial_roots(&self) -> HashSet<String> {
        self.run_markers()
            .into_iter()
            .filter(|(_, m)| m.first)
            .map(|(r, _)| r)
            .collect()
    }

    /// `root`'s meta against what the store holds: chunks of the root it
    /// does not list (orphans), ids it lists the store lacks, symbol rows
    /// of files it does not list, and whether a run marker is there.
    /// Reads every chunk's payload: a check, not for a hot path.
    pub fn audit_root(&self, root: &Path) -> Result<RootAudit, String> {
        let repo = canonical_root(root).display().to_string();
        let meta = self.load_repo_meta(&repo);
        let listed: HashSet<&str> = meta
            .files
            .values()
            .flat_map(|f| f.chunk_ids.iter().map(String::as_str))
            .collect();
        let stored = self.stored_chunk_ids(&repo)?;
        let stored_set: HashSet<&str> = stored.iter().map(String::as_str).collect();
        let orphan_symbols = self
            .symbol_paths(&repo)?
            .iter()
            .filter(|(p, _)| !meta.files.contains_key(*p))
            .map(|(_, n)| *n)
            .sum();
        Ok(RootAudit {
            meta_chunks: listed.len(),
            stored_chunks: stored.len(),
            orphans: stored_set.iter().filter(|id| !listed.contains(*id)).count(),
            missing: listed.iter().filter(|id| !stored_set.contains(*id)).count(),
            orphan_symbols,
            marked: self
                .kv
                .get(KG_META_TABLE, &run_marker_key(&repo))
                .ok()
                .flatten()
                .is_some(),
        })
    }

    /// Every stored chunk id of `repo`, from a scan of the chunk
    /// payloads (paged; the payloads of every root are read).
    fn stored_chunk_ids(&self, repo: &str) -> Result<Vec<String>, String> {
        #[derive(Deserialize)]
        struct Owner {
            repo_root: String,
        }
        const PAGE: usize = 2_000;
        let mut out = Vec::new();
        let mut skip = 0;
        loop {
            let page = self.kv.iter(CHUNKS_TREE, skip, PAGE)?;
            let n = page.len();
            for (id, payload) in page {
                if let Ok(o) = serde_json::from_slice::<Owner>(&payload)
                    && o.repo_root == repo
                    && let Ok(id) = String::from_utf8(id)
                {
                    out.push(id);
                }
            }
            if n < PAGE {
                return Ok(out);
            }
            skip += n;
        }
    }

    /// Each file of `repo` with symbol rows, and how many it has.
    fn symbol_paths(&self, repo: &str) -> Result<BTreeMap<String, usize>, String> {
        let prefix = format!("{repo}\0").into_bytes();
        let mut out: BTreeMap<String, usize> = BTreeMap::new();
        for (k, _) in self.kv.iter_prefix(SYMBOLS_TABLE, &prefix)? {
            let rest = &k[prefix.len()..];
            let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
            if let Ok(p) = std::str::from_utf8(&rest[..end]) {
                *out.entry(p.to_string()).or_default() += 1;
            }
        }
        Ok(out)
    }

    /// Every stored chunk of `rel` in `repo`: the ids its meta listed,
    /// then `chunk_id(repo, rel, i)` from the next index on while the
    /// store has one - a run cut short may have written more than the
    /// meta it never saved lists. A cut's ids run from 0 without a gap,
    /// so the first miss ends it (one extra read per file).
    fn file_chunk_ids(&self, repo: &str, rel: &str, listed: &[String]) -> Vec<String> {
        let mut ids = listed.to_vec();
        let mut i = listed.len() as u32;
        loop {
            let id = chunk_id(repo, rel, i);
            if ids.contains(&id) {
                i += 1;
                continue;
            }
            match self.kv.get(CHUNKS_TREE, id.as_bytes()) {
                Ok(Some(_)) => ids.push(id),
                _ => return ids,
            }
            i += 1;
        }
    }

    /// The conversion's sweep (and the redo of a run cut short): every
    /// chunk of `repo` its meta does not list, and the symbols, names
    /// and edges of every file it does not list, deleted. Returns the
    /// chunks removed and the names the removed symbols had.
    fn sweep_root(&self, repo: &str, meta: &RepoMeta) -> Result<(usize, Vec<String>), String> {
        let listed: HashSet<&str> = meta
            .files
            .values()
            .flat_map(|f| f.chunk_ids.iter().map(String::as_str))
            .collect();
        let orphans: Vec<String> = self
            .stored_chunk_ids(repo)?
            .into_iter()
            .filter(|id| !listed.contains(id.as_str()))
            .collect();
        if !orphans.is_empty() {
            self.vec
                .delete(CHUNKS_TREE, &orphans)
                .map_err(|e| format!("sweep {repo}: {e}"))?;
        }
        let mut gone = Vec::new();
        let mut paths: BTreeSet<String> = self.symbol_paths(repo)?.into_keys().collect();
        paths.extend(self.edge_paths(repo)?);
        for path in paths {
            if !meta.files.contains_key(&path) {
                let (_, names) = self.write_symbols(repo, &path, &[])?;
                gone.extend(names);
                self.clear_edges_for_file(repo, &path)?;
            }
        }
        Ok((orphans.len(), gone))
    }

    /// Each file of `repo` that has `uses` edges going out (the repo's
    /// own node, the empty path, left out).
    fn edge_paths(&self, repo: &str) -> Result<BTreeSet<String>, String> {
        let prefix = format!("out\0{repo}\0").into_bytes();
        let mut out = BTreeSet::new();
        for (k, _) in self.kv.iter_prefix(EDGES_TABLE, &prefix)? {
            let rest = &k[prefix.len()..];
            let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
            if end > 0
                && let Ok(p) = std::str::from_utf8(&rest[..end])
            {
                out.insert(p.to_string());
            }
        }
        Ok(out)
    }

    /// How many indexed roots an upgrade still has to run (their version
    /// differs; every one when only the index's own version is old) -
    /// store reads only, no file system, so it may run under a lock the
    /// sessions share (the chat's `!search` line).
    pub fn outdated_root_count(&self) -> usize {
        let indexed = self.indexed_roots();
        match indexed.iter().filter(|r| !self.root_current(r)).count() {
            0 if self.needs_rebuild() => indexed.len(),
            n => n,
        }
    }

    /// After a root's run: its version, and the index's once every
    /// indexed root that exists has one.
    fn record_version(&self, root: &str) -> Result<(), String> {
        self.kv.put(
            KG_META_TABLE,
            &root_version_key(root),
            INDEX_VERSION.as_bytes(),
        )?;
        let all = self
            .indexed_roots()
            .iter()
            .filter(|r| r.is_dir() || r.display().to_string() == root)
            .all(|r| self.root_current(r));
        if all {
            self.kv
                .put(KG_META_TABLE, INDEX_VERSION_KEY, INDEX_VERSION.as_bytes())?;
        }
        Ok(())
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
    pub fn chunk_count(&self) -> usize {
        self.vec.count(CHUNKS_TREE).unwrap_or(0)
    }

    /// Walk `root`, embed and persist every changed file. Returns stats
    /// describing what happened. Blocks on the embedder: workers only.
    pub fn index_repo(&self, root: &Path) -> Result<IndexStats, String> {
        self.index_repo_with_progress(root, &|_| {})
    }

    /// [`Index::index_repo`] on each of `roots` in order (each under its
    /// own lock), `progress` told which root it is about: one result per
    /// root, a failed root not stopping the next.
    pub fn index_all(
        &self,
        roots: &[PathBuf],
        progress: &dyn Fn(&Path, IndexProgress),
    ) -> Vec<(PathBuf, Result<IndexStats, String>)> {
        roots
            .iter()
            .map(|r| {
                let canon = canonical_root(r);
                let res = self.index_repo_with_progress(&canon, &|p| progress(&canon, p));
                (canon, res)
            })
            .collect()
    }

    /// [`Index::index_repo`], calling `progress` after every file.
    ///
    /// Each root keeps its own meta, so indexing one root never touches
    /// another's chunks; runs for the same root are serialised. A file
    /// whose chunks an older build cut (no file version) is re-cut
    /// whatever its mtime.
    pub fn index_repo_with_progress(
        &self,
        root: &Path,
        progress: &dyn Fn(IndexProgress),
    ) -> Result<IndexStats, String> {
        let start = std::time::Instant::now();
        let root = canonical_root(root);
        let repo_str = root.display().to_string();
        let repo_name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| repo_str.clone());
        let lock = self.root_lock(&repo_str);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

        // The run marker, before the first write: a run cut short (a
        // server stop or crash) leaves it, and the next start's upgrade
        // pass runs the root again. A marker already there is such a run:
        // this one sweeps what it left behind and redoes every file's
        // edges.
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(repo_str.clone());
        let _running = RunningGuard {
            set: &self.running,
            root: repo_str.clone(),
        };
        let marker_key = run_marker_key(&repo_str);
        let earlier = self
            .kv
            .get(KG_META_TABLE, &marker_key)
            .ok()
            .flatten()
            .and_then(|b| serde_json::from_slice::<RunMarker>(&b).ok());
        let resumed = earlier.is_some();
        // The conversion to this version sweeps too (stores an older
        // build's cut-short runs left orphans in).
        let converting = !self.root_current(&root);
        let sweep = resumed || converting;
        let first = match &earlier {
            Some(m) => m.first,
            None => !self.indexed_roots().contains(&root) && !self.reembedding(&repo_str),
        };
        let marker = RunMarker {
            first,
            started: now_secs(),
        };
        self.kv.put(
            KG_META_TABLE,
            &marker_key,
            &serde_json::to_vec(&marker).map_err(|e| e.to_string())?,
        )?;

        let mut repo_meta = self.load_repo_meta(&repo_str);
        // The verdicts of the last run; this run's are rebuilt as it goes.
        let old_skipped = std::mem::take(&mut repo_meta.skipped);
        let (files, excluded) = self.walk_root(&root);
        let total = files.len();
        progress(IndexProgress { done: 0, total });

        let mut stats = IndexStats::default();
        stats.skipped.excluded_dirs = excluded.0;
        stats.skipped.excluded_files = excluded.1;
        let mut still_present: HashSet<String> = HashSet::new();
        // Every file the walk surfaced (the ones left out by size, kind
        // or content included; excluded ones are never walked). Used to
        // build the persisted directory map so the agent has a
        // structural picture of the repo without iterating chunks.
        let mut all_files: Vec<String> = Vec::new();
        // The files cut this run, for the edges pass.
        let mut changed: Vec<(PathBuf, String)> = Vec::new();
        // Names defined anew this run or no longer defined where they
        // were: the unchanged files naming them get the edge pass too.
        let mut touched: HashSet<String> = HashSet::new();

        for (i, (abs, rel_str)) in files.into_iter().enumerate() {
            if i > 0 {
                progress(IndexProgress { done: i, total });
            }
            stats.files_walked += 1;
            all_files.push(rel_str.clone());

            // A secret file (`.env`, a key, `*password*`...) never reaches
            // the embedder, the full-text index or a model.
            if kludge_storage::is_secret_path(&rel_str) {
                stats.skipped.secret += 1;
                continue;
            }
            let Ok(meta_fs) = std::fs::metadata(&abs) else {
                stats.skipped.unreadable += 1;
                continue;
            };
            if meta_fs.len() > self.cfg.max_file_bytes {
                stats.skipped.too_large += 1;
                continue;
            }

            let (mtime_secs, mtime_nanos) = mtime_pair(&meta_fs);
            let prev = repo_meta.files.get(&rel_str).cloned();
            let mtime_same = prev.as_ref().is_some_and(|p| {
                p.mtime_secs == mtime_secs && p.mtime_nanos == mtime_nanos && p.v == FILE_VERSION
            });
            // The run converting the root reads each file once more (its
            // hash, the generated check); any other run trusts the mtime.
            if mtime_same && !converting {
                // A 5.0 meta has no hub facts: read the file once.
                if prev.as_ref().is_some_and(|p| p.hub.is_none())
                    && let Ok(text) = std::fs::read_to_string(&abs)
                    && let Some(m) = repo_meta.files.get_mut(&rel_str)
                {
                    let n = lang_of(Path::new(&rel_str))
                        .map(|l| scan(&repo_str, &rel_str, &text, l).len())
                        .unwrap_or(0);
                    m.hub = Some(FileHub::of(&rel_str, &text, n));
                }
                still_present.insert(rel_str.clone());
                continue;
            }
            // Left out by its content last time and unchanged: not read.
            if prev.is_none()
                && let Some(s) = old_skipped.get(&rel_str)
                && s.mtime_secs == mtime_secs
                && s.mtime_nanos == mtime_nanos
            {
                stats.skipped.count(s.why);
                repo_meta.skipped.insert(rel_str.clone(), s.clone());
                continue;
            }

            let Ok(bytes) = std::fs::read(&abs) else {
                stats.skipped.unreadable += 1;
                continue;
            };
            let text = if is_binary(&bytes) {
                None
            } else {
                Some(String::from_utf8_lossy(&bytes).into_owned())
            };
            let why = match &text {
                None => Some(SkipWhy::Binary),
                Some(t) if looks_generated(&rel_str, t) => Some(SkipWhy::Generated),
                Some(_) => None,
            };
            if let Some(why) = why {
                // Left out; one indexed before drops its chunks with the
                // vanished files below (it is not `still_present`).
                stats.skipped.count(why);
                repo_meta.skipped.insert(
                    rel_str.clone(),
                    SkippedFile {
                        mtime_secs,
                        mtime_nanos,
                        why,
                    },
                );
                continue;
            }
            let text = text.unwrap_or_default();
            let hash = content_hash(&bytes);
            // The bytes the chunks were cut from: the mtime moved (a
            // branch switched and back, a `touch`, a rebase), the content
            // did not - nothing to re-cut or re-embed. A meta with no hash
            // (older) whose mtime is the same is one too: the hash is
            // filled, nothing is re-embedded to fill it.
            if let Some(p) = &prev
                && p.v == FILE_VERSION
                && (p.hash.as_deref() == Some(hash.as_str()) || (mtime_same && p.hash.is_none()))
                && let Some(m) = repo_meta.files.get_mut(&rel_str)
            {
                if !mtime_same {
                    stats.files_same_content += 1;
                }
                m.mtime_secs = mtime_secs;
                m.mtime_nanos = mtime_nanos;
                m.hash = Some(hash);
                if m.hub.is_none() {
                    let n = lang_of(Path::new(&rel_str))
                        .map(|l| scan(&repo_str, &rel_str, &text, l).len())
                        .unwrap_or(0);
                    m.hub = Some(FileHub::of(&rel_str, &text, n));
                }
                still_present.insert(rel_str.clone());
                continue;
            }
            let symbols = lang_of(Path::new(&rel_str))
                .map(|l| scan(&repo_str, &rel_str, &text, l))
                .unwrap_or_default();
            let chunks = chunk_file(&text, &symbols, &self.cfg);

            // Drop every previous chunk of this file before writing new
            // ones - the ones its meta lists and any a run cut short
            // wrote past them (the store drops their text rows with them).
            let old_ids = self.file_chunk_ids(
                &repo_str,
                &rel_str,
                prev.as_ref().map(|p| p.chunk_ids.as_slice()).unwrap_or(&[]),
            );
            if !old_ids.is_empty() {
                let _ = self.vec.delete(CHUNKS_TREE, &old_ids);
                stats.chunks_removed += old_ids.len();
            }
            let (n, old_names) = self.write_symbols(&repo_str, &rel_str, &symbols)?;
            stats.symbols += n;
            // The names this file defines anew, or no longer defines.
            let new_names: HashSet<&str> = symbols.iter().map(|s| s.name.as_str()).collect();
            for o in &old_names {
                if !new_names.contains(o.as_str()) {
                    touched.insert(o.clone());
                }
            }
            for nn in new_names {
                if !old_names.iter().any(|o| o == nn) {
                    touched.insert(nn.to_string());
                }
            }
            let file_hub = FileHub::of(&rel_str, &text, symbols.len());

            let mut chunk_ids = Vec::with_capacity(chunks.len());
            let mut rows: Vec<kludge_storage::VectorRow> = Vec::with_capacity(chunks.len());
            for (idx, chunk) in chunks.iter().enumerate() {
                let embed = match self
                    .embedder
                    .embed(&embed_text(&repo_name, &rel_str, chunk))
                {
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
                    start_line: chunk.start,
                    end_line: chunk.end,
                    content: chunk.content.clone(),
                    indexed_at: now_secs(),
                    symbol: chunk.symbol.clone(),
                    kind: chunk.kind.map(|k| k.as_str().to_string()),
                };
                let payload_json = serde_json::to_value(&payload).map_err(|e| e.to_string())?;
                rows.push(kludge_storage::VectorRow {
                    id: id.clone(),
                    embedding: embed,
                    payload: payload_json,
                });
                chunk_ids.push(id);
            }
            if !rows.is_empty() {
                self.vec
                    .upsert(CHUNKS_TREE, &rows)
                    .map_err(|e| format!("vec upsert {rel_str}: {e}"))?;
                self.record_identity(rows[0].embedding.len());
                stats.chunks_added += rows.len();
            }
            if let Some(ts) = self.text() {
                for (id, chunk) in chunk_ids.iter().zip(&chunks) {
                    ts.index(
                        KG_CHUNKS_TEXT,
                        id,
                        &[
                            ("path", rel_str.as_str()),
                            ("symbol", chunk.symbol.as_deref().unwrap_or("")),
                            ("content", chunk.content.as_str()),
                        ],
                    )
                    .map_err(|e| format!("text index {rel_str}: {e}"))?;
                }
            }

            repo_meta.files.insert(
                rel_str.clone(),
                FileMeta {
                    mtime_secs,
                    mtime_nanos,
                    chunk_ids,
                    v: FILE_VERSION,
                    hub: Some(file_hub),
                    hash: Some(hash),
                },
            );
            still_present.insert(rel_str.clone());
            changed.push((abs, rel_str));
            stats.files_indexed += 1;
        }
        progress(IndexProgress { done: total, total });
        stats.files_skipped = stats.skipped.files();

        // Drop chunks for files of *this root* that vanished from the
        // walk (deleted, newly excluded, or left out now: too large,
        // binary, generated): their symbols and edges go with them.
        let stale: Vec<String> = repo_meta
            .files
            .keys()
            .filter(|k| !still_present.contains(*k))
            .cloned()
            .collect();
        for s in stale {
            if let Some(meta) = repo_meta.files.remove(&s) {
                let ids = self.file_chunk_ids(&repo_str, &s, &meta.chunk_ids);
                if !ids.is_empty() {
                    let _ = self.vec.delete(CHUNKS_TREE, &ids);
                    stats.chunks_removed += ids.len();
                }
                let (_, gone) = self.write_symbols(&repo_str, &s, &[])?;
                touched.extend(gone);
                self.clear_edges_for_file(&repo_str, &s)?;
            }
        }

        // What a run cut short left that no meta lists (a file it cut
        // and that is gone now, a 7.x run's orphans past the meta's ids).
        if sweep {
            let (n, gone) = self.sweep_root(&repo_str, &repo_meta)?;
            stats.chunks_removed += n;
            touched.extend(gone);
        }
        // After a run cut short the names it changed are not in this
        // run's `touched` (its symbol rows are already the new ones), so
        // every file's edges are redone.
        if resumed {
            let cut: HashSet<String> = changed.iter().map(|(_, r)| r.clone()).collect();
            for rel in repo_meta.files.keys() {
                if !cut.contains(rel) {
                    changed.push((root.join(rel), rel.clone()));
                }
            }
        }

        stats.edges = self.update_edges(&repo_str, &changed, &touched, &|| {
            repo_meta.files.keys().cloned().collect()
        })?;

        all_files.sort();
        all_files.dedup();
        let hub_start = std::time::Instant::now();
        let empty = FileHub::default();
        let hub_files: Vec<(&str, usize, &FileHub)> = repo_meta
            .files
            .iter()
            .map(|(p, m)| {
                (
                    p.as_str(),
                    m.chunk_ids.len(),
                    m.hub.as_ref().unwrap_or(&empty),
                )
            })
            .collect();
        self.write_hub(&root, &hub_files, &all_files, now_secs())?;
        stats.hub_us = hub_start.elapsed().as_micros();

        repo_meta.head = crate::hub::git_head(&root);
        self.store_repo_meta(&repo_str, &repo_meta)?;
        self.record_root(&repo_str)?;
        self.record_version(&repo_str)?;
        // The run is whole: its marker goes (the root's chunks show).
        self.kv.delete(KG_META_TABLE, &marker_key)?;
        self.settle_reembed();
        let _ = self.kv.flush();

        let dir_map = DirMap {
            root: repo_str.clone(),
            files: all_files,
        };
        stats.dir_map_files = dir_map.files.len();
        self.store_dir_map(&dir_map)?;
        stats.elapsed_ms = start.elapsed().as_millis();
        Ok(stats)
    }

    /// Replace the symbols of `path` (in `repo`) with `symbols`: the
    /// old rows (and their name rows) go first. Returns how many were
    /// written and the names the old rows had.
    fn write_symbols(
        &self,
        repo: &str,
        path: &str,
        symbols: &[Symbol],
    ) -> Result<(usize, Vec<String>), String> {
        let prefix = file_prefix(repo, path);
        let old = self.kv.iter_prefix(SYMBOLS_TABLE, &prefix)?;
        let mut old_names = Vec::new();
        if !old.is_empty() {
            let mut name_keys = Vec::new();
            for (k, v) in &old {
                let Ok(sym) = serde_json::from_slice::<Symbol>(v) else {
                    continue;
                };
                let qualkey = String::from_utf8_lossy(&k[prefix.len()..]).into_owned();
                name_keys.push(name_key(b'n', &sym.name, repo, path, &qualkey));
                name_keys.push(name_key(b'q', &sym.qualname, repo, path, &qualkey));
                old_names.push(sym.name);
            }
            self.kv.delete_many(NAMES_TABLE, &name_keys)?;
            self.kv.delete_where_prefix(SYMBOLS_TABLE, &prefix)?;
        }
        if symbols.is_empty() {
            return Ok((0, old_names));
        }
        let mut rows = Vec::with_capacity(symbols.len());
        let mut names = Vec::with_capacity(symbols.len() * 2);
        for (sym, qualkey) in symbols.iter().zip(qualkeys(symbols)) {
            let v = serde_json::to_vec(sym).map_err(|e| e.to_string())?;
            rows.push((symbol_key(repo, path, &qualkey), v));
            let kind = sym.kind.as_str().as_bytes().to_vec();
            names.push((
                name_key(b'n', &sym.name, repo, path, &qualkey),
                kind.clone(),
            ));
            names.push((name_key(b'q', &sym.qualname, repo, path, &qualkey), kind));
        }
        self.kv.put_many(SYMBOLS_TABLE, &rows)?;
        self.kv.put_many(NAMES_TABLE, &names)?;
        Ok((rows.len(), old_names))
    }

    /// The symbols named `name_or_qual`: those whose qualname is exactly
    /// it, else whose name is, else (full-text) whose name or qualname
    /// starts with it. `path#name` narrows to files whose path ends with
    /// `path`. `repo` (canonical) narrows to one root.
    pub fn symbol(&self, repo: Option<&str>, name_or_qual: &str) -> Vec<Symbol> {
        let (path, q) = match name_or_qual.split_once('#') {
            Some((p, q)) => (Some(p.trim()), q.trim()),
            None => (None, name_or_qual.trim()),
        };
        if q.is_empty() {
            return Vec::new();
        }
        let keep = |s: &Symbol| {
            repo.is_none_or(|r| s.repo == r) && path.is_none_or(|p| s.path.ends_with(p))
        };
        for tag in [b'q', b'n'] {
            let found: Vec<Symbol> = self
                .named(tag, q, repo)
                .into_iter()
                .filter_map(|(_, s)| s)
                .filter(keep)
                .collect();
            if !found.is_empty() {
                return found;
            }
        }
        let lower = q.to_lowercase();
        let prefix_of = |s: &Symbol| {
            s.name.to_lowercase().starts_with(&lower)
                || s.qualname.to_lowercase().starts_with(&lower)
        };
        let mut out: Vec<Symbol> = match self.text() {
            Some(ts) => ts
                .search(SYMBOLS_TABLE, q, 200)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|h| kludge_storage::fts::id_key(&h.id))
                .filter_map(|k| self.kv.get(SYMBOLS_TABLE, &k).ok().flatten())
                .filter_map(|v| serde_json::from_slice::<Symbol>(&v).ok())
                .filter(|s| keep(s) && prefix_of(s))
                .collect(),
            None => {
                let prefix = repo
                    .map(|r| format!("{r}\0").into_bytes())
                    .unwrap_or_default();
                self.kv
                    .iter_prefix(SYMBOLS_TABLE, &prefix)
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|(_, v)| serde_json::from_slice::<Symbol>(&v).ok())
                    .filter(|s| keep(s) && prefix_of(s))
                    .collect()
            }
        };
        out.truncate(50);
        out
    }

    /// Exact name (`tag` `n`) or qualname (`q`) lookups: each match's
    /// id `(repo, path, qualkey)`, kind and (read) row.
    pub(crate) fn named(
        &self,
        tag: u8,
        name: &str,
        repo: Option<&str>,
    ) -> Vec<((String, String, String), Option<Symbol>)> {
        named_in(&*self.kv, tag, name, repo)
    }

    /// The symbols of `path` (repo-relative) in `repo` (canonical), in
    /// order.
    pub fn symbols_in(&self, repo: &str, path: &str) -> Vec<Symbol> {
        let mut out: Vec<Symbol> = self
            .kv
            .iter_prefix(SYMBOLS_TABLE, &file_prefix(repo, path))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(_, v)| serde_json::from_slice(&v).ok())
            .collect();
        out.sort_by_key(|s: &Symbol| (s.start, s.depth));
        out
    }

    /// Record which embedder wrote the chunks (`vec/meta`), when it has a
    /// name; a write only when the record changes.
    fn record_identity(&self, dim: usize) {
        if let Some((backend, model)) = self.embedder.name() {
            let id = kludge_storage::VecIdentity::new(backend, model, dim);
            let _ = kludge_storage::vec_meta::record(self.kv.as_ref(), CHUNKS_TREE, &id);
        }
    }

    /// For a re-embed with another model: every indexed root (and the
    /// configured ones) that exists, then the chunk vectors dropped - their table
    /// too, so the next run creates it at the new model's dimension -
    /// and every other index table emptied. The caller re-runs the roots
    /// (the server's upgrade pass). With roots to re-run, a rebuild
    /// record (`vec_meta::Reembed`: the chunks there were, who wrote
    /// them, the model, the roots) is kept until the last of them is
    /// current again ([`Index::reembed_progress`]), so the progress and
    /// its total survive a restart.
    pub fn reset_for_reembed(&self) -> Result<Vec<PathBuf>, String> {
        // Only directories there now (an unmounted root is left out, as
        // `stale_roots` does).
        let roots: Vec<PathBuf> = self
            .all_roots()
            .into_iter()
            .filter(|r| r.is_dir())
            .collect();
        let total = self.chunk_count();
        let old = kludge_storage::vec_meta::recorded(self.kv.as_ref(), CHUNKS_TREE);
        if self.vec.dim(CHUNKS_TREE)?.is_some() {
            self.kv.drop_table(CHUNKS_TREE)?;
        }
        for t in &INDEX_TABLES[1..] {
            self.kv.clear(t)?;
        }
        if !roots.is_empty() {
            let (backend, model) = self
                .embedder
                .name()
                .unwrap_or_else(|| ("unknown".into(), "unknown".into()));
            let record = kludge_storage::vec_meta::Reembed {
                total,
                old,
                backend,
                model,
                roots: roots.iter().map(|r| r.display().to_string()).collect(),
            };
            kludge_storage::vec_meta::record_reembed(self.kv.as_ref(), CHUNKS_TREE, &record)?;
        }
        self.kv.flush()?;
        Ok(roots)
    }

    /// The code index's re-embed in progress (its rebuild record is
    /// there): the roots current again and the chunks written so far, of
    /// the roots and chunks there were. Store reads only - the same
    /// numbers for `kludge kg search` and `kludge server status`.
    pub fn reembed_progress(&self) -> Option<ReembedProgress> {
        let r = kludge_storage::vec_meta::reembed_of(self.kv.as_ref(), CHUNKS_TREE)?;
        let repos_done = r
            .roots
            .iter()
            .filter(|root| self.root_current(Path::new(root.as_str())))
            .count();
        Some(ReembedProgress {
            model: r.model,
            repos_done,
            repos_total: r.roots.len(),
            chunks_done: self.chunk_count(),
            chunks_total: r.total,
        })
    }

    /// The roots a re-embed still has to run (its record's roots that
    /// exist and are not current); empty without a re-embed.
    pub fn reembed_pending_roots(&self) -> Vec<PathBuf> {
        let Some(r) = kludge_storage::vec_meta::reembed_of(self.kv.as_ref(), CHUNKS_TREE) else {
            return Vec::new();
        };
        r.roots
            .iter()
            .map(PathBuf::from)
            .filter(|p| p.is_dir() && !self.root_current(p))
            .collect()
    }

    /// Whether a re-embed's record names `root` (its run re-embeds a
    /// root indexed before, not a first one).
    fn reembedding(&self, root: &str) -> bool {
        kludge_storage::vec_meta::reembed_of(self.kv.as_ref(), CHUNKS_TREE)
            .is_some_and(|r| r.roots.iter().any(|x| x == root))
    }

    /// End a re-embed whose roots are all current again (or gone): its
    /// record removed. Returns whether one ended. Every root's run calls
    /// it, so a rebuild finishes however its last root was run (the
    /// server's pass, `kludge kg index`, `!index`).
    pub fn settle_reembed(&self) -> bool {
        let Some(r) = kludge_storage::vec_meta::reembed_of(self.kv.as_ref(), CHUNKS_TREE) else {
            return false;
        };
        if r.roots.iter().any(|root| {
            let p = Path::new(root.as_str());
            p.is_dir() && !self.root_current(p)
        }) {
            return false;
        }
        kludge_storage::vec_meta::clear_reembed(self.kv.as_ref(), CHUNKS_TREE).is_ok()
    }

    /// Mark the chunk vectors busy (`Some(why)`: a search over them
    /// answers `why`) or free (`None`). See `VectorStore::set_busy`.
    pub fn set_vectors_busy(&self, why: Option<String>) {
        self.vec.set_busy(CHUNKS_TREE, why);
    }

    /// Remove every stored chunk and reset every other table of
    /// [`INDEX_TABLES`] (the meta, symbols, names, edges, version and
    /// hubs). Used by `!index --reset`.
    pub fn clear(&self) -> Result<(), String> {
        self.vec.clear(CHUNKS_TREE)?;
        for t in &INDEX_TABLES[1..] {
            self.kv.clear(t)?;
        }
        kludge_storage::vec_meta::clear_reembed(self.kv.as_ref(), CHUNKS_TREE)?;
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

    /// The files a run of `root` looks at, as `(absolute, relative)`, and
    /// how many directories and files the exclusions kept out (`(dirs,
    /// files)`): `.gitignore` (with `respect_gitignore`), then the
    /// index's exclusions ([`crate::walk::Excludes::for_index`]), pruned
    /// in the walk so an excluded directory is never descended.
    pub(crate) fn walk_root(&self, root: &Path) -> (Vec<(PathBuf, String)>, (usize, usize)) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let excludes = self.index_excludes(root);
        let dirs = Arc::new(AtomicUsize::new(0));
        let files_out = Arc::new(AtomicUsize::new(0));
        let mut walker = WalkBuilder::new(root);
        walker
            .git_ignore(self.cfg.respect_gitignore)
            .git_exclude(self.cfg.respect_gitignore)
            .git_global(self.cfg.respect_gitignore)
            .hidden(false)
            .follow_links(false);
        if !excludes.is_empty() {
            let (d, f) = (dirs.clone(), files_out.clone());
            walker.filter_entry(move |e| {
                let is_dir = e.file_type().is_some_and(|t| t.is_dir());
                let out = excludes.is_excluded(e.path(), is_dir);
                if out {
                    if is_dir { &d } else { &f }.fetch_add(1, Ordering::Relaxed);
                }
                !out
            });
        }
        let mut files = Vec::new();
        for entry in walker.build() {
            let Ok(entry) = entry else { continue };
            if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let abs = entry.path();
            let Ok(rel) = abs.strip_prefix(root) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().into_owned();
            files.push((abs.to_path_buf(), rel_str));
        }
        let counts = (
            dirs.load(Ordering::Relaxed),
            files_out.load(Ordering::Relaxed),
        );
        (files, counts)
    }

    /// Whether a run leaves the root-relative `rel` out by a rule that is
    /// not an exclusion pattern (a secret file): kludge-core's save
    /// watcher drops such paths before queueing a run. The patterns are
    /// [`Index::index_excludes`].
    pub fn skips_rel(&self, rel: &str) -> bool {
        kludge_storage::is_secret_path(rel)
    }

    /// The exclusions a run of `root` walks with (the built-in defaults,
    /// `[coder.index] exclude`, `[search] exclude`, the repo's
    /// `.kludge/search-ignore`): the save watcher filters by the same.
    pub fn index_excludes(&self, root: &Path) -> crate::walk::Excludes {
        crate::walk::Excludes::for_index(root, &self.cfg.exclude, &self.search_exclude())
    }

    /// `[coder.index] respect_gitignore`: whether the walk honours the
    /// repo's ignore files (the save watcher filters the same way).
    pub fn respects_gitignore(&self) -> bool {
        self.cfg.respect_gitignore
    }

    /// The commit `root`'s last whole run indexed (`kg/meta`
    /// `indexed_head:<root>`), recorded by kludge-core after each run of
    /// a git root; `None` for a root indexed before 8.3 or not a repo.
    pub fn indexed_head(&self, root: &Path) -> Option<String> {
        self.meta(&indexed_head_key(&canonical_root(root).display().to_string()))
    }

    /// Record the commit `root` was indexed at (see [`Index::indexed_head`]).
    pub fn set_indexed_head(&self, root: &Path, head: &str) -> Result<(), String> {
        let key = indexed_head_key(&canonical_root(root).display().to_string());
        self.kv
            .put(KG_META_TABLE, &key, head.as_bytes())
            .map_err(|e| e.to_string())
    }
}

/// `kg/meta` key of the commit a root was last indexed at.
fn indexed_head_key(root: &str) -> Vec<u8> {
    format!("indexed_head:{root}").into_bytes()
}

impl SkipCounts {
    fn count(&mut self, why: SkipWhy) {
        match why {
            SkipWhy::Binary => self.binary += 1,
            SkipWhy::Generated => self.generated += 1,
        }
    }
}

/// Whether `text` (the file `rel`) reads as generated or minified: a
/// line over [`GENERATED_LONGEST_LINE`] characters, or (at least
/// [`GENERATED_MIN_BYTES`]) lines over [`GENERATED_AVERAGE_LINE`] on
/// average. Prose (markdown, rst, plain text) is never: a paragraph per
/// line is how it is written.
pub fn looks_generated(rel: &str, text: &str) -> bool {
    let ext = Path::new(rel)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(
        ext.as_str(),
        "md" | "markdown" | "mdx" | "rst" | "txt" | "adoc" | "org"
    ) {
        return false;
    }
    let (mut lines, mut longest) = (0usize, 0usize);
    for l in text.lines() {
        lines += 1;
        longest = longest.max(l.chars().count());
        if longest > GENERATED_LONGEST_LINE {
            return true;
        }
    }
    text.len() >= GENERATED_MIN_BYTES && lines > 0 && text.len() / lines > GENERATED_AVERAGE_LINE
}

/// The sha256 of a file's bytes, hex.
fn content_hash(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(digest: &[u8]) -> String {
    digest.iter().fold(String::with_capacity(64), |mut s, b| {
        use std::fmt::Write;
        let _ = write!(s, "{:02x}", b);
        s
    })
}

/// `repo \0 path \0`: every key of a file's symbols starts with it.
pub(crate) fn file_prefix(repo: &str, path: &str) -> Vec<u8> {
    format!("{repo}\0{path}\0").into_bytes()
}

/// `repo \0 path \0 qualkey`: a symbol's row (and its id in an edge).
/// [`Index::named`] over a bare store: the `kg/names` prefix scan and
/// each match's `kg/symbols` row.
fn named_in(
    kv: &dyn KvStore,
    tag: u8,
    name: &str,
    repo: Option<&str>,
) -> Vec<((String, String, String), Option<Symbol>)> {
    let mut prefix = vec![tag, 0];
    prefix.extend_from_slice(name.as_bytes());
    prefix.push(0);
    if let Some(r) = repo {
        prefix.extend_from_slice(r.as_bytes());
        prefix.push(0);
    }
    kv.iter_prefix(NAMES_TABLE, &prefix)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, _)| {
            let mut parts = k.split(|b| *b == 0).skip(2);
            let r = String::from_utf8(parts.next()?.to_vec()).ok()?;
            let p = String::from_utf8(parts.next()?.to_vec()).ok()?;
            let q = String::from_utf8(parts.next()?.to_vec()).ok()?;
            let sym = kv
                .get(SYMBOLS_TABLE, &symbol_key(&r, &p, &q))
                .ok()
                .flatten()
                .and_then(|v| serde_json::from_slice::<Symbol>(&v).ok());
            Some(((r, p, q), sym))
        })
        .collect()
}

/// Every symbol declared with exactly this qualname or this name
/// (qualname matches first, each once) - the exact half of
/// [`Index::symbol`] without its "qualname hides names" rule or its
/// prefix / full-text match, since `find` under the cursor may be a
/// function or any class's method. Read straight from a store's
/// `kg/names` and `kg/symbols` rows: no embedder, no vector store, two
/// indexed prefix reads. `repo` (canonical root) narrows to one root.
/// The Editor's go-to-definition fallback calls it on a key press.
pub fn symbols_named(kv: &dyn KvStore, repo: Option<&str>, name: &str) -> Vec<Symbol> {
    let name = name.trim();
    if name.is_empty() {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for tag in *b"qn" {
        for (id, s) in named_in(kv, tag, name, repo) {
            if let Some(s) = s
                && seen.insert(id)
            {
                out.push(s);
            }
        }
    }
    out
}

pub(crate) fn symbol_key(repo: &str, path: &str, qualkey: &str) -> Vec<u8> {
    format!("{repo}\0{path}\0{qualkey}").into_bytes()
}

fn name_key(tag: u8, name: &str, repo: &str, path: &str, qualkey: &str) -> Vec<u8> {
    let mut k = vec![tag, 0];
    k.extend_from_slice(format!("{name}\0{repo}\0{path}\0{qualkey}").as_bytes());
    k
}

/// Each symbol's key part: its qualname, with `#2`, `#3`.. on a
/// qualname the file repeats (two `impl Foo` blocks, a property's
/// getter and setter), so no row overwrites another.
pub(crate) fn qualkeys(symbols: &[Symbol]) -> Vec<String> {
    let mut seen: HashMap<&str, u32> = HashMap::new();
    symbols
        .iter()
        .map(|s| {
            let n = seen.entry(s.qualname.as_str()).or_insert(0);
            *n += 1;
            if *n == 1 {
                s.qualname.clone()
            } else {
                format!("{}#{n}", s.qualname)
            }
        })
        .collect()
}

/// Whether `kind` names a definition the `uses` edges may point at (an
/// impl block names its type; the type itself is the definition).
pub(crate) fn is_target_kind(kind: &str) -> bool {
    kind != SymbolKind::Impl.as_str()
}

fn chunk_id(repo: &str, path: &str, idx: u32) -> String {
    let mut hasher = Sha256::new();
    hasher.update(repo.as_bytes());
    hasher.update(b"|");
    hasher.update(path.as_bytes());
    hasher.update(b"|");
    hasher.update(idx.to_le_bytes());
    hex(&hasher.finalize())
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
            cur = cur.children.entry((*part).to_string()).or_default();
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

#[cfg(test)]
impl Index {
    /// Make `root`'s rows look like a 5.0 index's (the probe's upgrade
    /// pass): versions "5", no hub facts in the file metas, no hub.
    pub(crate) fn downgrade_to_v5_for_probe(&self, root: &Path) {
        let root = canonical_root(root).display().to_string();
        let mut meta = self.load_repo_meta(&root);
        meta.files.values_mut().for_each(|f| f.hub = None);
        self.store_repo_meta(&root, &meta).unwrap();
        self.kv
            .put(KG_META_TABLE, &root_version_key(&root), b"5")
            .unwrap();
        self.kv.put(KG_META_TABLE, INDEX_VERSION_KEY, b"5").unwrap();
        self.kv.clear(crate::hub::REPOS_TABLE).unwrap();
    }

    /// Make `root` look like a 7.x build's (the probe's conversion run).
    pub(crate) fn set_root_version_for_probe(&self, root: &Path, v: &str) {
        let root = canonical_root(root).display().to_string();
        self.kv
            .put(KG_META_TABLE, &root_version_key(&root), v.as_bytes())
            .unwrap();
    }

    /// Make `root` look like an 8.2 build's: version "8", no content
    /// hashes, no content verdicts, no HEAD (the probe's and the tests'
    /// 8 -> 9 conversion).
    pub(crate) fn downgrade_to_v8_for_probe(&self, root: &Path) {
        let key = canonical_root(root).display().to_string();
        let mut meta = self.load_repo_meta(&key);
        meta.files.values_mut().for_each(|f| f.hash = None);
        meta.skipped.clear();
        meta.head = None;
        self.store_repo_meta(&key, &meta).unwrap();
        self.set_root_version_for_probe(root, "8");
        self.kv.put(KG_META_TABLE, INDEX_VERSION_KEY, b"8").unwrap();
    }

    /// How many of `root`'s file metas carry a content hash.
    pub(crate) fn hashed_files_for_probe(&self, root: &Path) -> usize {
        let key = canonical_root(root).display().to_string();
        self.load_repo_meta(&key)
            .files
            .values()
            .filter(|f| f.hash.is_some())
            .count()
    }

    /// Leave `root` a run marker, as a run cut short does (the probe's
    /// redo).
    pub(crate) fn mark_cut_short_for_probe(&self, root: &Path) {
        let root = canonical_root(root).display().to_string();
        let m = RunMarker {
            first: false,
            started: 0,
        };
        self.kv
            .put(
                KG_META_TABLE,
                &run_marker_key(&root),
                &serde_json::to_vec(&m).unwrap(),
            )
            .unwrap();
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::embedder::HashEmbedder;

    pub(crate) fn tmp(tag: &str) -> PathBuf {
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

    /// An index over a fresh store, embedding with [`HashEmbedder`]. The
    /// store is keyed with the test key outright, so a release build of
    /// the probes (which has no test key provider) opens it too.
    pub(crate) fn index() -> (Index, Arc<kludge_storage::SqliteStore>) {
        let db = Arc::new(
            kludge_storage::SqliteStore::open_keyed(
                tmp("store").join("kludge.db"),
                &kludge_storage::DbKey::test_key(),
            )
            .unwrap(),
        );
        let ix = Index::new(
            db.clone(),
            db.clone(),
            Arc::new(HashEmbedder),
            CoderIndexConfig::default(),
        );
        (ix, db)
    }

    /// [`HashEmbedder`] that counts its embeds.
    #[derive(Default)]
    pub(crate) struct Counting {
        pub(crate) calls: std::sync::atomic::AtomicUsize,
    }

    impl Counting {
        /// The embeds so far, the count reset.
        pub(crate) fn take(&self) -> usize {
            self.calls.swap(0, std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl Embedder for Counting {
        fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            HashEmbedder.embed(text)
        }
        fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String> {
            self.embed(text)
        }
        fn is_resident(&self) -> bool {
            true
        }
        fn unavailable_reason(&self) -> Option<String> {
            None
        }
        fn name(&self) -> Option<(String, String)> {
            HashEmbedder.name()
        }
    }

    /// [`index`] embedding through a [`Counting`] embedder, with `cfg`.
    pub(crate) fn counting_index(
        cfg: CoderIndexConfig,
    ) -> (Index, Arc<Counting>, Arc<kludge_storage::SqliteStore>) {
        let (ix, db) = index();
        let c = Arc::new(Counting::default());
        let ix = Index::new(ix.kv.clone(), ix.vec.clone(), c.clone(), cfg);
        (ix, c, db)
    }

    /// The distinct paths `root`'s stored chunks belong to.
    pub(crate) fn chunk_paths(ix: &Index, root: &Path) -> BTreeSet<String> {
        let repo = canonical_root(root).display().to_string();
        ix.kv
            .iter(CHUNKS_TREE, 0, 100_000)
            .unwrap()
            .into_iter()
            .filter_map(|(_, v)| serde_json::from_slice::<ChunkPayload>(&v).ok())
            .filter(|p| p.repo_root == repo)
            .map(|p| p.path)
            .collect()
    }

    pub(crate) fn repo(tag: &str, files: &[(&str, &str)]) -> PathBuf {
        let d = tmp(tag);
        write(&d, files);
        d
    }

    /// Moves `p`'s mtime a second on, so an index run sees it changed
    /// whatever the file system's timestamp granularity.
    pub(crate) fn bump_mtime(p: &Path) {
        let t =
            std::fs::metadata(p).unwrap().modified().unwrap() + std::time::Duration::from_secs(1);
        std::fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    pub(crate) fn write(d: &Path, files: &[(&str, &str)]) {
        for (p, body) in files {
            let f = d.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, body).unwrap();
        }
    }
}

#[cfg(test)]
mod root_tests {
    use super::test_support::{bump_mtime, index, repo, write};
    use super::*;

    /// A secret file (`.env`, a key, `*password*`) is walked but never
    /// cut, embedded or full-text indexed: no chunk, no symbol, nothing
    /// a search returns.
    #[test]
    fn secret_files_are_never_indexed() {
        let (ix, db) = index();
        let a = repo(
            "secrets",
            &[
                ("src/app.py", "def handler():\n    return 1\n"),
                (".env", "API_KEY=sk-fake-env\n"),
                ("conf/db_password.py", "def pw():\n    return 'pw-fake'\n"),
                ("certs/server.key", "fake-key-material\n"),
            ],
        );
        let stats = ix.index_repo(&a).unwrap();
        assert_eq!(stats.files_skipped, 3, "{stats:?}");
        let paths: Vec<String> = kludge_storage::VectorStore::list(db.as_ref(), CHUNKS_TREE, 1000)
            .unwrap()
            .into_iter()
            .filter_map(|(_, p)| p.get("path").and_then(|p| p.as_str()).map(str::to_string))
            .collect();
        assert!(!paths.is_empty());
        assert!(paths.iter().all(|p| p == "src/app.py"), "{paths:?}");
        assert!(ix.symbol(None, "pw").is_empty());
        assert!(!ix.symbol(None, "handler").is_empty());
    }

    /// An index run records the embedder beside the chunks; a table
    /// written before the record existed reads as unknown with the vec0
    /// dimension. The re-embed reset drops the table (so another
    /// dimension can follow) and hands back the roots.
    #[test]
    fn a_run_records_the_embedder_and_the_reset_drops_the_vectors() {
        use kludge_storage::vec_meta;
        let (ix, db) = index();
        let a = repo("ident", &[("src/a.rs", "fn alpha() {}\n")]);
        ix.index_repo(&a).unwrap();
        let infos = vec_meta::vector_tables(db.as_ref(), db.as_ref()).unwrap();
        let chunks = infos.iter().find(|i| i.table == CHUNKS_TREE).unwrap();
        assert_eq!(
            chunks.identity,
            Some(kludge_storage::VecIdentity::new(
                "hash",
                "hash-64",
                crate::embedder::HASH_DIM
            ))
        );
        // Legacy: the record gone, the dimension still read.
        KvStore::delete(
            db.as_ref(),
            vec_meta::VEC_META_TABLE,
            CHUNKS_TREE.as_bytes(),
        )
        .unwrap();
        let infos = vec_meta::vector_tables(db.as_ref(), db.as_ref()).unwrap();
        let chunks = infos.iter().find(|i| i.table == CHUNKS_TREE).unwrap();
        assert_eq!(
            (chunks.identity.as_ref(), chunks.dim),
            (None, crate::embedder::HASH_DIM)
        );
        assert_eq!(chunks.model_label(), "unknown");
        let roots = ix.reset_for_reembed().unwrap();
        assert_eq!(roots, vec![canonical_root(&a)]);
        assert_eq!(
            kludge_storage::VectorStore::dim(db.as_ref(), CHUNKS_TREE).unwrap(),
            None
        );
        assert!(ix.indexed_roots().is_empty());
        // Busy: a search says why.
        ix.index_repo(&a).unwrap();
        ix.set_vectors_busy(Some("re-embedding for hash-64: 0/1".into()));
        assert_eq!(
            kludge_storage::VectorStore::search(db.as_ref(), CHUNKS_TREE, &[0.0; 64], 3)
                .unwrap_err(),
            "re-embedding for hash-64: 0/1"
        );
        ix.set_vectors_busy(None);
        let _ = std::fs::remove_dir_all(a);
    }

    /// The re-embed's record: written by the reset with the chunks there
    /// were and the roots, read the same by a second `Index` over the
    /// store (a restart), the dropped table still listed as re-embedding
    /// with 0 rows; the progress counts the rows written and the roots
    /// current; the last root's run ends it.
    #[test]
    fn a_reembed_record_keeps_the_total_until_the_last_root_is_current() {
        use kludge_storage::vec_meta::{self, Verdict};
        let (ix, db) = index();
        let a = repo(
            "rb-a",
            &[("a.rs", "fn alpha() {}\n"), ("b.rs", "fn beta() {}\n")],
        );
        let b = repo("rb-b", &[("c.rs", "fn gamma() {}\n")]);
        ix.index_repo(&a).unwrap();
        ix.index_repo(&b).unwrap();
        let before = ix.chunk_count();
        assert!(before >= 3);
        assert_eq!(ix.reembed_progress(), None);
        let roots = ix.reset_for_reembed().unwrap();
        assert_eq!(roots.len(), 2);
        // A restart: another Index over the same store.
        let again = Index::new(
            db.clone(),
            db.clone(),
            Arc::new(crate::HashEmbedder),
            CoderIndexConfig::default(),
        );
        let p = again.reembed_progress().unwrap();
        assert_eq!(
            (p.repos_done, p.repos_total, p.chunks_done, p.chunks_total),
            (0, 2, 0, before)
        );
        assert_eq!(
            p.line(),
            format!("index: re-embedding (1/2 repos, 0/{before} chunks)")
        );
        assert_eq!(again.reembed_pending_roots(), roots);
        let active = vec_meta::ActiveIdentity {
            backend: "hash".into(),
            model: "hash-64".into(),
            dim: Some(crate::embedder::HASH_DIM),
        };
        let infos = vec_meta::vector_tables(db.as_ref(), db.as_ref()).unwrap();
        let chunks = infos.iter().find(|i| i.table == CHUNKS_TREE).unwrap();
        assert_eq!((chunks.rows, chunks.dim), (0, 0));
        assert_eq!(
            vec_meta::verdict(chunks, &active),
            Verdict::Reembedding {
                done: 0,
                total: before
            }
        );
        // The first root: still re-embedding (never ok), 2/2 now.
        again.index_repo(&roots[0]).unwrap();
        let p = again.reembed_progress().unwrap();
        assert_eq!(p.repos_done, 1);
        assert!(p.chunks_done > 0 && p.chunks_done < before, "{p:?}");
        assert!(p.line().starts_with("index: re-embedding (2/2 repos, "));
        let infos = vec_meta::vector_tables(db.as_ref(), db.as_ref()).unwrap();
        let chunks = infos.iter().find(|i| i.table == CHUNKS_TREE).unwrap();
        assert!(matches!(
            vec_meta::verdict(chunks, &active),
            Verdict::Reembedding { .. }
        ));
        // The last one ends it.
        again.index_repo(&roots[1]).unwrap();
        assert_eq!(again.reembed_progress(), None);
        assert_eq!(vec_meta::reembed_of(db.as_ref(), CHUNKS_TREE), None);
        assert_eq!(again.chunk_count(), before);
        let infos = vec_meta::vector_tables(db.as_ref(), db.as_ref()).unwrap();
        let chunks = infos.iter().find(|i| i.table == CHUNKS_TREE).unwrap();
        assert_eq!(vec_meta::verdict(chunks, &active), Verdict::Ok);
        let _ = (std::fs::remove_dir_all(a), std::fs::remove_dir_all(b));
    }

    /// The semantic-search root cause: one meta row shared by every root
    /// made indexing root B sweep all of root A's chunks as "stale".
    #[test]
    fn indexing_a_second_root_keeps_the_first_roots_chunks() {
        let (ix, _db) = index();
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
        let (ix, _db) = index();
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
        let (ix, _db) = index();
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
            .index_repo_with_progress(&r, &|p| {
                progress.lock().unwrap_or_else(|e| e.into_inner()).push(p)
            })
            .unwrap();
        let root = canonical_root(&r);
        let all = ix.search_where("fn", 50, 50, &|_| true).unwrap();
        let paths: Vec<&str> = all.iter().map(|h| h.path.as_str()).collect();
        assert!(paths.contains(&"src/keep.rs"), "{paths:?}");
        for gone in ["target/debug/gen.rs", "Cargo.lock", "vendor/v.rs"] {
            assert!(!paths.contains(&gone), "{gone} indexed: {paths:?}");
        }
        assert!(all.iter().all(|h| is_under(&h.abs_path(), &root)));
        // keep.rs only: `.kludge/` (the ignore file's folder), `target/`
        // and `vendor/` are pruned whole, `Cargo.lock` is one file.
        assert_eq!(stats.files_walked, 1, "{stats:?}");
        assert_eq!(
            (stats.skipped.excluded_dirs, stats.skipped.excluded_files),
            (3, 1),
            "{stats:?}"
        );
        let p = progress.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(p.first(), Some(&IndexProgress { done: 0, total: 1 }));
        assert_eq!(p.last(), Some(&IndexProgress { done: 1, total: 1 }));
        let _ = std::fs::remove_dir_all(r);
    }

    /// A store a 4.x build indexed (chunks, no `index_version`) is
    /// stale; a run re-cuts every file of the root once (mtimes
    /// unchanged) and writes the version.
    #[test]
    fn a_4x_index_needs_a_rebuild_and_one_run_re_cuts_it() {
        let (ix, db) = index();
        let r = repo("old", &[("a.py", "def load_user(uid):\n    return uid\n")]);
        assert!(!ix.needs_rebuild(), "an empty index is not stale");
        ix.index_repo(&r).unwrap();
        assert!(!ix.needs_rebuild());
        // Make it look like 4.x: no versions anywhere.
        db.clear(KG_META_TABLE).unwrap();
        let root = canonical_root(&r).display().to_string();
        let mut meta: RepoMeta =
            serde_json::from_slice(&db.get(META_TREE, &repo_meta_key(&root)).unwrap().unwrap())
                .unwrap();
        meta.files.values_mut().for_each(|f| f.v = 0);
        db.put(
            META_TREE,
            &repo_meta_key(&root),
            &serde_json::to_vec(&meta).unwrap(),
        )
        .unwrap();
        assert!(ix.needs_rebuild());
        let s = ix.index_repo(&r).unwrap();
        assert_eq!(s.files_indexed, 1, "re-cut although the mtime is the same");
        assert!(!ix.needs_rebuild());
        let s = ix.index_repo(&r).unwrap();
        assert_eq!(s.files_indexed, 0, "and only once");
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn index_all_runs_each_root_and_all_roots_adds_the_configured_ones() {
        let (ix, _db) = index();
        let a = repo("all-a", &[("a.py", "def alpha():\n    pass\n")]);
        let b = repo("all-b", &[("b.go", "package b\n\nfunc Beta() {}\n")]);
        let seen = std::sync::Mutex::new(Vec::new());
        let res = ix.index_all(&[a.clone(), b.clone()], &|root, p| {
            seen.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((root.to_path_buf(), p.done))
        });
        assert_eq!(res.len(), 2);
        assert_eq!(res[0].0, canonical_root(&a));
        assert_eq!(res[1].0, canonical_root(&b));
        let sa = res[0].1.as_ref().unwrap();
        let sb = res[1].1.as_ref().unwrap();
        assert_eq!((sa.files_indexed, sa.symbols), (1, 1));
        assert_eq!((sb.files_indexed, sb.symbols), (1, 1));
        assert!(
            seen.lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .any(|(r, _)| r == &canonical_root(&b))
        );
        assert_eq!(ix.symbol(None, "Beta")[0].path, "b.go");
        // A configured root not indexed yet joins the list.
        let c = super::test_support::tmp("all-c");
        let mut cfg = CoderIndexConfig::default();
        cfg.roots = vec![c.display().to_string(), String::new()];
        let ix2 = Index::new(ix.kv.clone(), ix.vec.clone(), ix.embedder.clone(), cfg);
        let all = ix2.all_roots();
        assert_eq!(all.len(), 3, "{all:?}");
        assert_eq!(all[2], canonical_root(&c));
        let _ = (std::fs::remove_dir_all(a), std::fs::remove_dir_all(b));
        let _ = std::fs::remove_dir_all(c);
    }

    #[test]
    fn symbols_are_stored_per_file_and_looked_up_exactly_then_by_prefix() {
        let (ix, _db) = index();
        let r = repo(
            "sym",
            &[
                (
                    "repo.py",
                    "class UserRepo:\n    def find(self, uid):\n        return uid\n\n    def find_all(self):\n        return []\n",
                ),
                ("other.py", "def find():\n    pass\n"),
            ],
        );
        ix.index_repo(&r).unwrap();
        let root = canonical_root(&r).display().to_string();
        let q = ix.symbol(None, "UserRepo.find");
        assert_eq!(q.len(), 1);
        assert_eq!((q[0].kind, q[0].start), (SymbolKind::Method, 2));
        // An exact qualname wins over an exact name.
        let quals = |q: &str| -> Vec<String> {
            ix.symbol(Some(&root), q)
                .into_iter()
                .map(|s| s.qualname)
                .collect()
        };
        assert_eq!(quals("find"), vec!["find".to_string()]);
        // No qualname is `find_all`: the name is.
        assert_eq!(quals("find_all"), vec!["UserRepo.find_all".to_string()]);
        assert_eq!(ix.symbol(None, "other.py#find")[0].path, "other.py");
        // No exact one: a prefix.
        assert_eq!(ix.symbol(None, "find_a")[0].qualname, "UserRepo.find_all");
        assert!(ix.symbol(Some("/elsewhere"), "find").is_empty());
        // The bare-store lookup (the Editor's `gd` fallback): every exact
        // `find`, the function and the method, never the prefix match.
        let named = |repo: Option<&str>, q: &str| -> Vec<String> {
            symbols_named(&*ix.kv, repo, q)
                .into_iter()
                .map(|s| s.qualname)
                .collect()
        };
        assert_eq!(
            named(Some(&root), "find"),
            vec!["find".to_string(), "UserRepo.find".to_string()]
        );
        assert_eq!(
            named(None, "UserRepo.find"),
            vec!["UserRepo.find".to_string()]
        );
        assert!(named(None, "find_a").is_empty(), "no prefix match");
        assert!(named(Some("/elsewhere"), "find").is_empty());
        let in_file = ix.symbols_in(&root, "repo.py");
        assert_eq!(
            in_file
                .iter()
                .map(|s| s.qualname.as_str())
                .collect::<Vec<_>>(),
            vec!["UserRepo", "UserRepo.find", "UserRepo.find_all"]
        );
        // A rewrite replaces the file's symbols; a delete drops them.
        write(&r, &[("other.py", "def lookup():\n    pass\n")]);
        bump_mtime(&r.join("other.py"));
        ix.index_repo(&r).unwrap();
        assert!(ix.symbol(None, "other.py#find").is_empty());
        assert_eq!(ix.symbol(None, "lookup").len(), 1);
        std::fs::remove_file(r.join("other.py")).unwrap();
        ix.index_repo(&r).unwrap();
        assert!(ix.symbol(None, "lookup").is_empty());
        assert!(ix.symbols_in(&root, "other.py").is_empty());
        let _ = std::fs::remove_dir_all(r);
    }

    /// K2 section 3: a run writes the repo's hub (languages, layout,
    /// entry points, manifests' deps) and its edges: `dep` to each
    /// dependency, `depends` both ways between two indexed repos, in
    /// whichever order they are indexed.
    #[test]
    fn a_run_writes_the_hub_and_dep_edges() {
        use crate::edges::{DEP, DEPENDS, SymbolId};
        let (ix, db) = index();
        let web = repo(
            "hub-web",
            &[
                (
                    "pyproject.toml",
                    "[project]\nname = \"web_lib\"\ndependencies = [\"requests>=2\"]\n",
                ),
                ("web_lib/client.py", "def fetch(url):\n    return url\n"),
            ],
        );
        let api = repo(
            "hub-api",
            &[
                (
                    "pyproject.toml",
                    "[project]\nname = \"api\"\ndependencies = [\"fastapi>=0.100\", \"web-lib\"]\n\n[project.optional-dependencies]\ntest = [\"pytest\"]\n",
                ),
                (
                    "app/main.py",
                    "from fastapi import FastAPI\n\napp = FastAPI()\n\n\ndef health():\n    return 'ok'\n",
                ),
                (
                    "Dockerfile",
                    "FROM python:3.12\nCMD [\"uvicorn\", \"app.main:app\"]\n",
                ),
                ("README.md", "# api\n"),
            ],
        );
        // The dependent first: the edge appears when the other is indexed.
        let s = ix.index_repo(&api).unwrap();
        ix.index_repo(&web).unwrap();
        let (ra, rw) = (canonical_root(&api), canonical_root(&web));
        let hub = ix.hub(&ra).expect("api's hub");
        assert_eq!(hub.name, ra.file_name().unwrap().to_str().unwrap());
        assert_eq!(hub.root, ra.display().to_string());
        assert_eq!(hub.package.as_deref(), Some("api"));
        assert_eq!(hub.languages[0].0, "python", "{:?}", hub.languages);
        assert_eq!(hub.languages[0].1, 1);
        assert_eq!(hub.languages[0].2, 7);
        assert!(
            hub.layout.contains(&"app/  (1 file)".to_string()),
            "{:?}",
            hub.layout
        );
        assert!(hub.layout.contains(&"README.md".to_string()));
        assert!(
            hub.entry_points
                .contains(&("app/main.py".to_string(), "app = FastAPI()".to_string())),
            "{:?}",
            hub.entry_points
        );
        assert!(
            hub.entry_points
                .iter()
                .any(|(p, l)| p == "Dockerfile" && l.starts_with("CMD"))
        );
        let deps: Vec<(&str, &str)> = hub
            .deps
            .iter()
            .map(|d| (d.name.as_str(), d.kind.as_str()))
            .collect();
        assert_eq!(
            deps,
            [
                ("fastapi", "runtime"),
                ("web-lib", "runtime"),
                ("pytest", "dev")
            ]
        );
        assert_eq!(hub.deps[0].manifest, "pyproject.toml");
        assert_eq!(hub.symbols, 1, "def health");
        assert!(hub.chunks >= 2);
        assert!(hub.indexed_at > 0);
        assert!(s.hub_us > 0);
        assert_eq!(ix.hubs().len(), 2);

        let a = SymbolId::repo_node(&ra.display().to_string());
        let w = SymbolId::repo_node(&rw.display().to_string());
        let deps_out: Vec<String> = ix
            .edges_out(&a, DEP)
            .into_iter()
            .map(|e| e.dst.path)
            .collect();
        assert_eq!(deps_out.len(), 3, "{deps_out:?}");
        assert!(deps_out.contains(&"fastapi".to_string()));
        assert_eq!(ix.edges_in(&SymbolId::dep("fastapi"), DEP)[0].src, a);
        let out = ix.edges_out(&a, DEPENDS);
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].dst, w);
        assert_eq!(
            ix.edges_in(&w, DEPENDS)[0].src,
            a,
            "readable from the target"
        );
        assert_eq!(ix.depends_edges().len(), 1);
        // A re-run with nothing changed leaves the hub row (and its
        // `indexed_at`) as it was; the edges stand.
        let mut old = ix.hub(&ra).unwrap();
        old.indexed_at = 1;
        db.put(
            crate::hub::REPOS_TABLE,
            ra.display().to_string().as_bytes(),
            &serde_json::to_vec(&old).unwrap(),
        )
        .unwrap();
        ix.index_repo(&api).unwrap();
        assert_eq!(
            ix.hub(&ra).unwrap().indexed_at,
            1,
            "unchanged: not rewritten"
        );
        assert_eq!(ix.edges_out(&a, DEPENDS).len(), 1);
        assert_eq!(ix.edges_out(&a, DEP).len(), 3);
        // The dependency gone: the edge goes with the next run.
        write(&api, &[("pyproject.toml", "[project]\nname = \"api\"\n")]);
        bump_mtime(&api.join("pyproject.toml"));
        ix.index_repo(&api).unwrap();
        assert!(ix.edges_out(&a, DEPENDS).is_empty());
        assert!(ix.edges_in(&w, DEPENDS).is_empty());
        assert!(ix.hub(&ra).unwrap().indexed_at > 1, "changed: rewritten");
        let _ = (std::fs::remove_dir_all(api), std::fs::remove_dir_all(web));
    }

    /// K2 section 0: which roots the upgrade pass re-runs.
    #[test]
    fn stale_roots_over_an_old_a_current_and_an_empty_store() {
        let (ix, db) = index();
        assert!(ix.stale_roots().is_empty(), "an empty store: nothing");
        let a = repo("st-a", &[("a.py", "def alpha():\n    pass\n")]);
        let b = repo("st-b", &[("b.py", "def beta():\n    pass\n")]);
        let c = repo("st-c", &[("c.py", "def gamma():\n    pass\n")]);
        ix.index_all(&[a.clone(), b.clone()], &|_, _| {});
        let mut cfg = CoderIndexConfig::default();
        cfg.roots = vec![c.display().to_string(), "/nowhere/at/all".into()];
        let ix = Index::new(ix.kv.clone(), ix.vec.clone(), ix.embedder.clone(), cfg);
        let (ca, cb, cc) = (canonical_root(&a), canonical_root(&b), canonical_root(&c));
        // Current: only the configured root never indexed (a missing one
        // is not).
        assert_eq!(ix.stale_roots(), vec![cc.clone()]);
        // A 5.0 store: every root's version is "5".
        for r in [&ca, &cb] {
            db.put(
                KG_META_TABLE,
                &root_version_key(&r.display().to_string()),
                b"5",
            )
            .unwrap();
        }
        db.put(KG_META_TABLE, INDEX_VERSION_KEY, b"5").unwrap();
        assert!(ix.needs_rebuild());
        let mut want = vec![ca.clone(), cb.clone()];
        want.sort();
        let mut got = ix.stale_roots();
        assert_eq!(got.pop(), Some(cc.clone()), "the configured one last");
        got.sort();
        assert_eq!(got, want);
        // A 4.x store: no versions at all - every root.
        db.clear(KG_META_TABLE).unwrap();
        assert_eq!(ix.stale_roots().len(), 3);
        // Only the index's own version old: every indexed root again.
        for r in [&ca, &cb] {
            db.put(
                KG_META_TABLE,
                &root_version_key(&r.display().to_string()),
                INDEX_VERSION.as_bytes(),
            )
            .unwrap();
        }
        assert!(ix.needs_rebuild());
        assert_eq!(ix.stale_roots().len(), 3);
        // One pass over them: current, nothing left.
        let roots = ix.stale_roots();
        ix.index_all(&roots, &|_, _| {});
        assert!(!ix.needs_rebuild());
        assert!(ix.stale_roots().is_empty(), "{:?}", ix.stale_roots());
        let _ = (std::fs::remove_dir_all(a), std::fs::remove_dir_all(b));
        let _ = std::fs::remove_dir_all(c);
    }

    /// A 5.0 file meta (no hub facts) is read once by the next run, not
    /// re-cut: the hub counts it.
    #[test]
    fn a_50_meta_gets_its_hub_facts_without_a_re_cut() {
        let (ix, db) = index();
        let r = repo(
            "hubfacts",
            &[("main.go", "package main\n\nfunc main() {\n}\n")],
        );
        ix.index_repo(&r).unwrap();
        let root = canonical_root(&r).display().to_string();
        let mut meta: RepoMeta =
            serde_json::from_slice(&db.get(META_TREE, &repo_meta_key(&root)).unwrap().unwrap())
                .unwrap();
        meta.files.values_mut().for_each(|f| f.hub = None);
        db.put(
            META_TREE,
            &repo_meta_key(&root),
            &serde_json::to_vec(&meta).unwrap(),
        )
        .unwrap();
        db.clear(crate::hub::REPOS_TABLE).unwrap();
        let s = ix.index_repo(&r).unwrap();
        assert_eq!(s.files_indexed, 0, "not re-cut");
        let hub = ix.hub(&canonical_root(&r)).unwrap();
        assert_eq!(hub.languages, [("go".to_string(), 1, 4)]);
        assert_eq!(
            hub.entry_points,
            [("main.go".to_string(), "func main() {".to_string())]
        );
        let _ = std::fs::remove_dir_all(r);
    }

    /// `!index --reset` empties every table the index owns.
    #[test]
    fn clear_empties_the_chunks_symbols_edges_and_text() {
        let (ix, db) = index();
        let r = repo(
            "clr",
            &[
                ("a.py", "def load_user(uid):\n    return uid\n"),
                ("b.py", "def main():\n    return load_user(1)\n"),
            ],
        );
        ix.index_repo(&r).unwrap();
        assert!(ix.chunk_count() > 0);
        ix.clear().unwrap();
        assert_eq!(ix.chunk_count(), 0);
        for t in INDEX_TABLES {
            assert_eq!(KvStore::len(db.as_ref(), t).unwrap_or(0), 0, "{t}");
        }
        let ts = db.text_search().unwrap();
        assert!(
            ts.search(KG_CHUNKS_TEXT, "load_user", 5)
                .unwrap()
                .is_empty()
        );
        assert!(ts.search(SYMBOLS_TABLE, "load_user", 5).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(r);
    }
}

/// A run cut short (a server stop or crash mid-root): the marker, the
/// redo, the hidden first run, the orphan chunks.
#[cfg(test)]
pub(crate) mod recovery_tests {
    use super::test_support::{bump_mtime, index, repo, write};
    use super::*;
    use crate::embedder::HashEmbedder;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    /// [`HashEmbedder`] that panics on its `at`-th embed (1-based): the
    /// run dies mid-root with nothing after it written, as a killed
    /// server's would.
    struct Killed {
        calls: AtomicUsize,
        at: usize,
    }

    impl Embedder for Killed {
        fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
            if self.calls.fetch_add(1, Ordering::SeqCst) + 1 == self.at {
                panic!("killed mid-run (test)");
            }
            HashEmbedder.embed(text)
        }
        fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String> {
            self.embed(text)
        }
        fn is_resident(&self) -> bool {
            true
        }
        fn unavailable_reason(&self) -> Option<String> {
            None
        }
        fn name(&self) -> Option<(String, String)> {
            HashEmbedder.name()
        }
    }

    /// [`HashEmbedder`] held at its first embed until the test opens the
    /// gate; `entered` says the run got there (inside the root's lock,
    /// its marker written).
    pub(crate) struct Gate {
        pub(crate) open: Arc<AtomicBool>,
        pub(crate) entered: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    }

    impl Gate {
        pub(crate) fn new() -> (Arc<Self>, std::sync::mpsc::Receiver<()>) {
            let (tx, rx) = std::sync::mpsc::channel();
            (
                Arc::new(Self {
                    open: Arc::new(AtomicBool::new(false)),
                    entered: Mutex::new(Some(tx)),
                }),
                rx,
            )
        }
    }

    impl Embedder for Gate {
        fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
            if let Some(tx) = self
                .entered
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                let _ = tx.send(());
            }
            // A hang-catcher, not the assertion.
            let deadline = Instant::now() + Duration::from_secs(60);
            while !self.open.load(Ordering::SeqCst) {
                assert!(Instant::now() < deadline, "the gate never opened");
                std::thread::sleep(Duration::from_millis(2));
            }
            HashEmbedder.embed(text)
        }
        fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String> {
            self.embed(text)
        }
        fn is_resident(&self) -> bool {
            true
        }
        fn unavailable_reason(&self) -> Option<String> {
            None
        }
        fn name(&self) -> Option<(String, String)> {
            HashEmbedder.name()
        }
    }

    fn over(db: &Arc<kludge_storage::SqliteStore>, e: Arc<dyn Embedder>) -> Index {
        Index::new(db.clone(), db.clone(), e, CoderIndexConfig::default())
    }

    /// `ix.index_repo(root)` killed at its `at`-th embed.
    fn kill_run(db: &Arc<kludge_storage::SqliteStore>, root: &Path, at: usize) {
        let ix = over(
            db,
            Arc::new(Killed {
                calls: AtomicUsize::new(0),
                at,
            }),
        );
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ix.index_repo(root)));
        assert!(res.is_err(), "the run was not cut short");
    }

    fn defs(names: &[&str]) -> String {
        names
            .iter()
            .map(|n| format!("def {n}():\n    return '{n}'\n\n\n"))
            .collect()
    }

    fn paths_of(hits: &[Hit]) -> Vec<String> {
        hits.iter().map(|h| h.repo_root.clone()).collect()
    }

    /// A current root re-run (a save, a branch move, `!index`) killed
    /// at file k of n: the marker stays, the next start's check (a new
    /// `Index` over the store) names the root, and its run ends with the
    /// meta and the store in step.
    #[test]
    fn a_run_cut_short_leaves_its_marker_and_the_next_start_finishes_it() {
        let (ix, db) = index();
        let names = ["a.py", "b.py", "c.py", "d.py"];
        let r = repo(
            "cut-current",
            &names.map(|n| (n, "def one():\n    return 1\n")),
        );
        ix.index_repo(&r).unwrap();
        let root = canonical_root(&r);
        assert!(ix.audit_root(&r).unwrap().is_consistent());
        // Every file grows to three functions (three chunks each).
        for (i, n) in names.iter().enumerate() {
            let body = defs(&[&format!("grown_{i}_x"), &format!("grown_{i}_y"), "grown_z"]);
            write(&r, &[(n, body.as_str())]);
            bump_mtime(&r.join(n));
        }
        // Killed on the seventh embed: two files (six chunks) written.
        kill_run(&db, &r, 7);

        // The next start.
        let again = over(&db, Arc::new(HashEmbedder));
        let audit = again.audit_root(&r).unwrap();
        assert!(audit.marked, "{audit:?}");
        assert!(
            audit.orphans > 0,
            "the killed run wrote chunks its meta never listed: {audit:?}"
        );
        assert_eq!(again.interrupted_roots(), vec![root.clone()]);
        assert_eq!(again.stale_roots(), vec![root.clone()]);
        // Indexed before: not hidden meanwhile.
        assert!(!again.partial_roots().contains(&root.display().to_string()));

        let s = again.index_repo(&r).unwrap();
        assert_eq!(s.files_indexed, 4, "{s:?}");
        let audit = again.audit_root(&r).unwrap();
        assert!(audit.is_consistent(), "{audit:?}");
        assert!(audit.stored_chunks >= 12, "{audit:?}");
        assert!(again.interrupted_roots().is_empty());
        assert!(again.stale_roots().is_empty());
        assert_eq!(again.symbol(None, "grown_3_y").len(), 1);
        assert!(again.symbol(None, "one").is_empty());
        let _ = std::fs::remove_dir_all(r);
    }

    /// A root's first run killed: its chunks are in the table, but
    /// Vector, the hybrid search, the text fallback and the
    /// neighbourhood leave them out; the next start re-queues it (it is
    /// not an indexed root, and no config names it) and its run shows
    /// it.
    #[test]
    fn a_first_run_cut_short_is_hidden_then_requeued_and_finished() {
        let (ix, db) = index();
        let r = repo(
            "cut-first",
            &[
                ("a.py", "def alpha_handler():\n    return 1\n"),
                ("b.py", "def alpha_helper():\n    return 2\n"),
                ("c.py", "def alpha_other():\n    return 3\n"),
            ],
        );
        let root = canonical_root(&r);
        kill_run(&db, &r, 2);
        assert!(ix.chunk_count() > 0, "the killed run wrote a chunk");
        assert!(ix.indexed_roots().is_empty());
        assert!(!ix.needs_rebuild(), "not an older build's index");
        assert_eq!(ix.stale_roots(), vec![root.clone()]);
        assert!(ix.partial_roots().contains(&root.display().to_string()));
        assert!(ix.search("alpha", 5).unwrap().is_empty());
        assert!(ix.nearest("alpha", 5, 0).unwrap().code.is_empty());
        assert!(ix.text_only("alpha", 5, 5, &|_| true).is_empty());
        let n = ix
            .neighbourhood("alpha", &crate::neighbourhood::NeighbourhoodOpts::default())
            .unwrap();
        assert!(n.hits.is_empty(), "{:?}", paths_of(&n.hits));

        let s = ix.index_repo(&r).unwrap();
        assert_eq!(s.files_indexed, 3);
        assert!(ix.audit_root(&r).unwrap().is_consistent());
        assert_eq!(ix.indexed_roots(), vec![root.clone()]);
        assert!(ix.stale_roots().is_empty());
        assert_eq!(ix.search("alpha", 5).unwrap().len(), 3);
        assert_eq!(ix.nearest("alpha", 5, 0).unwrap().code.len(), 3);
        let _ = std::fs::remove_dir_all(r);
    }

    /// The chunks a run cut short wrote past what the meta lists
    /// (`a.py` cut to five chunks, the meta still saying two), then the
    /// file shrinks to one: the re-cut deletes all of them.
    #[test]
    fn a_shrunk_file_leaves_no_orphan_chunks() {
        let (ix, db) = index();
        let r = repo("shrunk", &[("a.py", &defs(&["f0", "f1"]))]);
        ix.index_repo(&r).unwrap();
        let repo_s = canonical_root(&r).display().to_string();
        let cut = ix.audit_root(&r).unwrap().meta_chunks as u32;
        assert!(cut >= 2);
        // What a killed run left: three chunks of a.py past the ones the
        // meta lists, no meta for them.
        let rows: Vec<kludge_storage::VectorRow> = (cut..cut + 3)
            .map(|i| kludge_storage::VectorRow {
                id: chunk_id(&repo_s, "a.py", i),
                embedding: HashEmbedder::vector(&format!("f{i}")),
                payload: serde_json::to_value(ChunkPayload {
                    repo_root: repo_s.clone(),
                    path: "a.py".into(),
                    chunk_idx: i,
                    start_line: 1,
                    end_line: 2,
                    content: format!("def f{i}():"),
                    indexed_at: 0,
                    symbol: None,
                    kind: None,
                })
                .unwrap(),
            })
            .collect();
        kludge_storage::VectorStore::upsert(db.as_ref(), CHUNKS_TREE, &rows).unwrap();
        assert_eq!(ix.audit_root(&r).unwrap().orphans, 3);
        write(&r, &[("a.py", &defs(&["f0"]))]);
        bump_mtime(&r.join("a.py"));
        let s = ix.index_repo(&r).unwrap();
        assert_eq!(
            s.chunks_removed,
            cut as usize + 3,
            "the listed ones and the three past them"
        );
        let audit = ix.audit_root(&r).unwrap();
        assert!(audit.is_consistent(), "{audit:?}");
        assert!(audit.meta_chunks < cut as usize, "{audit:?}");
        assert_eq!(audit.stored_chunks, audit.meta_chunks);
        let _ = std::fs::remove_dir_all(r);
    }

    /// A store an older build left orphans in - chunks past a file's
    /// meta with a gap before them (the per-file probe cannot reach
    /// those), and a file the cut-short run indexed that is gone now
    /// (chunks, symbols, edges no meta lists) - is swept by the root's
    /// next run, the one that converts it to this version.
    #[test]
    fn existing_orphans_are_removed_by_the_next_run() {
        let (ix, db) = index();
        let r = repo(
            "orphans",
            &[
                ("a.py", "def keep_me():\n    return 1\n"),
                ("b.py", "def caller():\n    return gone_function()\n"),
            ],
        );
        ix.index_repo(&r).unwrap();
        let repo_s = canonical_root(&r).display().to_string();
        let payload = |path: &str, i: u32| {
            serde_json::to_value(ChunkPayload {
                repo_root: repo_s.clone(),
                path: path.into(),
                chunk_idx: i,
                start_line: 1,
                end_line: 2,
                content: "orphan".into(),
                indexed_at: 0,
                symbol: None,
                kind: None,
            })
            .unwrap()
        };
        let row = |path: &str, i: u32| kludge_storage::VectorRow {
            id: chunk_id(&repo_s, path, i),
            embedding: HashEmbedder::vector("orphan"),
            payload: payload(path, i),
        };
        kludge_storage::VectorStore::upsert(
            db.as_ref(),
            CHUNKS_TREE,
            &[row("a.py", 7), row("a.py", 9), row("gone.py", 0)],
        )
        .unwrap();
        let gone = crate::symbols::scan(
            &repo_s,
            "gone.py",
            "def gone_function():\n    return 0\n",
            crate::symbols::Lang::Python,
        );
        ix.write_symbols(&repo_s, "gone.py", &gone).unwrap();
        let before = ix.audit_root(&r).unwrap();
        assert_eq!(
            (before.orphans, before.orphan_symbols),
            (3, 1),
            "{before:?}"
        );
        // A 7.x root: the next run converts it.
        db.put(KG_META_TABLE, &root_version_key(&repo_s), b"7")
            .unwrap();
        assert!(ix.stale_roots().contains(&canonical_root(&r)));
        let s = ix.index_repo(&r).unwrap();
        assert_eq!(s.files_indexed, 0, "nothing re-cut");
        let audit = ix.audit_root(&r).unwrap();
        assert!(audit.is_consistent(), "{audit:?}");
        assert!(ix.symbol(None, "gone_function").is_empty());
        assert!(ix.root_current(&canonical_root(&r)));
        // A current root's ordinary run does not scan for them.
        kludge_storage::VectorStore::upsert(db.as_ref(), CHUNKS_TREE, &[row("a.py", 9)]).unwrap();
        ix.index_repo(&r).unwrap();
        assert_eq!(ix.audit_root(&r).unwrap().orphans, 1);
        let _ = std::fs::remove_dir_all(r);
    }

    /// Two runs of one root serialize on its lock: the second, asked
    /// while the first is held mid-run, starts after it is whole (it
    /// re-cuts nothing). While the first runs its marker is a live run,
    /// not an interrupted one, and its first-run chunks stay hidden.
    #[test]
    fn two_runs_of_one_root_serialize() {
        let (_ix, db) = index();
        let r = repo(
            "serial",
            &[
                ("a.py", "def alpha_one():\n    return 1\n"),
                ("b.py", "def alpha_two():\n    return 2\n"),
            ],
        );
        let root = canonical_root(&r);
        let (gate, entered) = Gate::new();
        let ix = Arc::new(over(&db, gate.clone()));
        let first = {
            let (ix, r) = (ix.clone(), r.clone());
            std::thread::spawn(move || ix.index_repo(&r))
        };
        entered
            .recv_timeout(Duration::from_secs(60))
            .expect("the first run reached the embedder");
        assert!(ix.audit_root(&r).unwrap().marked);
        assert!(ix.interrupted_roots().is_empty(), "a live run");
        assert!(ix.stale_roots().is_empty());
        assert!(ix.partial_roots().contains(&root.display().to_string()));
        let second = {
            let (ix, r) = (ix.clone(), r.clone());
            std::thread::spawn(move || ix.index_repo(&r))
        };
        gate.open.store(true, Ordering::SeqCst);
        let a = first.join().unwrap().unwrap();
        let b = second.join().unwrap().unwrap();
        assert_eq!(a.files_indexed, 2);
        assert_eq!(
            b.files_indexed, 0,
            "the second ran after the first was whole"
        );
        assert!(ix.audit_root(&r).unwrap().is_consistent());
        assert!(ix.partial_roots().is_empty());
        let _ = std::fs::remove_dir_all(r);
    }
}

/// 8.3: only the necessary work (the content hash) and no repo noise
/// (the built-in exclusions, the generated-file heuristic, the per-reason
/// counts, the version-9 conversion).
#[cfg(test)]
mod noise_tests {
    use super::test_support::{bump_mtime, chunk_paths, counting_index, repo, write};
    use super::*;

    const PY: &str = "def load_user(uid):\n    return uid\n";

    /// A `touch` (the mtime moves, the bytes do not) re-cuts and embeds
    /// nothing; a real change does; the moved mtime is recorded.
    #[test]
    fn a_touched_file_with_the_same_bytes_is_not_re_embedded() {
        let (ix, emb, _db) = counting_index(CoderIndexConfig::default());
        let r = repo("hash", &[("a.py", PY), ("b.py", "def b():\n    pass\n")]);
        let first = ix.index_repo(&r).unwrap();
        assert_eq!(first.files_indexed, 2);
        assert!(emb.take() >= 2);
        assert_eq!(
            ix.hashed_files_for_probe(&r),
            2,
            "every cut file has its hash"
        );

        bump_mtime(&r.join("a.py"));
        let s = ix.index_repo(&r).unwrap();
        assert_eq!(emb.take(), 0, "same bytes: nothing embedded");
        assert_eq!((s.files_indexed, s.files_same_content), (0, 1), "{s:?}");
        assert_eq!((s.chunks_added, s.chunks_removed), (0, 0), "{s:?}");
        // The new mtime was recorded: the next run does not even read it.
        let s = ix.index_repo(&r).unwrap();
        assert_eq!(s.files_same_content, 0, "{s:?}");

        write(&r, &[("b.py", "def b():\n    return 2\n")]);
        bump_mtime(&r.join("b.py"));
        let s = ix.index_repo(&r).unwrap();
        assert_eq!(s.files_indexed, 1, "{s:?}");
        assert!(emb.take() >= 1, "a changed file is re-embedded");
        let _ = std::fs::remove_dir_all(r);
    }

    /// A branch switched away and back before the index runs: every
    /// mtime moved, no content did - zero embeds.
    #[test]
    fn a_branch_switch_and_back_embeds_nothing() {
        let (ix, emb, _db) = counting_index(CoderIndexConfig::default());
        let files: Vec<(String, String)> = (0..5)
            .map(|i| (format!("m{i}.py"), format!("def f{i}():\n    return {i}\n")))
            .collect();
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, b)| (p.as_str(), b.as_str()))
            .collect();
        let r = repo("branch", &refs);
        ix.index_repo(&r).unwrap();
        emb.take();
        // Away: other bytes; back: the same bytes, every mtime later.
        for (p, _) in &files {
            write(&r, &[(p, "def other():\n    pass\n")]);
        }
        write(&r, &refs);
        for (p, _) in &files {
            bump_mtime(&r.join(p));
        }
        let s = ix.index_repo(&r).unwrap();
        assert_eq!(emb.take(), 0, "{s:?}");
        assert_eq!(s.files_same_content, 5, "{s:?}");
        let _ = std::fs::remove_dir_all(r);
    }

    /// Each class of the built-in list stays out; the counts say why.
    #[test]
    fn the_default_exclusions_keep_each_class_out() {
        let (ix, _emb, _db) = counting_index(CoderIndexConfig::default());
        let noise: &[(&str, &str)] = &[
            ("Cargo.lock", "[[package]]\nname = \"x\"\n"),
            ("web/package-lock.json", "{\"lockfileVersion\": 3}\n"),
            ("web/pnpm-lock.yaml", "lockfileVersion: 9\n"),
            ("go.sum", "example.com/x v1.0.0 h1:abc=\n"),
            ("py/poetry.lock", "[[package]]\n"),
            ("web/app.min.js", "function a(){return 1}\n"),
            ("web/app.min.css", "a{color:red}\n"),
            ("web/main.bundle.js", "function b(){}\n"),
            ("web/1.chunk.js", "function c(){}\n"),
            ("web/app.js.map", "{\"version\":3}\n"),
            ("vendor/lib/v.go", "func V() {}\n"),
            ("third_party/t.py", "def t():\n    pass\n"),
            (".venv/lib/site.py", "def s():\n    pass\n"),
            ("venv/lib/site.py", "def s():\n    pass\n"),
            (".tox/py/x.py", "def x():\n    pass\n"),
            (".nox/py/x.py", "def x():\n    pass\n"),
            ("py/__pycache__/a.py", "def p():\n    pass\n"),
            (".mypy_cache/a.py", "def m():\n    pass\n"),
            (".pytest_cache/a.py", "def m():\n    pass\n"),
            (".ruff_cache/a.py", "def m():\n    pass\n"),
            ("nb/.ipynb_checkpoints/a.py", "def m():\n    pass\n"),
            ("coverage/lcov.js", "function cov(){}\n"),
            ("htmlcov/index.js", "function cov(){}\n"),
            (".nyc_output/out.js", "function cov(){}\n"),
            ("web/.next/server.js", "function n(){}\n"),
            ("web/.nuxt/app.js", "function n(){}\n"),
            ("web/.svelte-kit/app.js", "function n(){}\n"),
            ("web/.parcel-cache/a.js", "function n(){}\n"),
            ("web/.turbo/a.js", "function n(){}\n"),
            ("web/__snapshots__/a.test.js.snap", "exports[`a`] = 1;\n"),
            (".idea/workspace.xml", "<project/>\n"),
            (".vscode/launch.json", "{}\n"),
            ("infra/.terraform/modules.json", "{}\n"),
            (".gradle/cache.groovy", "def g() {}\n"),
        ];
        let mut files = noise.to_vec();
        files.extend([
            ("src/app.py", PY),
            ("web/app.js", "function app(){ return 1 }\n"),
            (
                "Jenkinsfile",
                "pipeline { stages { stage('b') { steps { sh 'make' } } } }\n",
            ),
        ]);
        let r = repo("noise", &files);
        let s = ix.index_repo(&r).unwrap();
        let paths = chunk_paths(&ix, &r);
        let want: BTreeSet<String> = ["Jenkinsfile", "src/app.py", "web/app.js"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(paths, want, "{s:?}");
        assert_eq!(s.files_walked, 3, "excluded ones are never walked: {s:?}");
        // 10 lock / minified / map files, the rest whole directories.
        assert_eq!(s.skipped.excluded_files, 10, "{s:?}");
        assert!(s.skipped.excluded_dirs >= 20, "{s:?}");
        assert_eq!(s.files_skipped, s.skipped.files());
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn looks_generated_takes_a_long_line_or_long_lines_but_never_prose() {
        let long = format!("var a={};\n", "1,".repeat(1_100));
        assert!(looks_generated("a.js", &long));
        let wide = format!("{}\n", "x".repeat(400)).repeat(5);
        assert!(looks_generated("data.json", &wide), "average over 300");
        assert!(
            !looks_generated("one.json", &format!("{}\n", "x".repeat(400))),
            "a short one-liner is not generated"
        );
        assert!(!looks_generated("a.py", &format!("{PY}{}", PY.repeat(100))));
        assert!(!looks_generated("README.md", &long), "prose never");
        assert!(!looks_generated("notes.txt", &wide));
    }

    /// Too large, binary, secret and generated files are counted per
    /// reason; a binary / generated one is not read again while its
    /// mtime holds, and still counted.
    #[test]
    fn the_stats_count_each_reason() {
        let cfg = CoderIndexConfig {
            max_file_bytes: 4_000,
            ..CoderIndexConfig::default()
        };
        let (ix, _emb, _db) = counting_index(cfg);
        let big = "# x\n".repeat(2_000);
        let minified = format!("var a={};\n", "1,".repeat(1_100));
        let r = repo(
            "reasons",
            &[
                ("src/app.py", PY),
                ("big.py", big.as_str()),
                (".env", "API_KEY=sk-fake\n"),
                ("dist2/app.js", minified.as_str()),
                ("docs/long.md", minified.as_str()),
                ("Cargo.lock", "x\n"),
            ],
        );
        std::fs::write(r.join("img.png"), [0x89, b'P', b'N', b'G', 0, 0, 1]).unwrap();
        let s = ix.index_repo(&r).unwrap();
        let want = SkipCounts {
            excluded_dirs: 0,
            excluded_files: 1,
            too_large: 1,
            binary: 1,
            secret: 1,
            generated: 1,
            unreadable: 0,
        };
        assert_eq!(s.skipped, want, "{s:?}");
        assert_eq!(s.files_skipped, 5);
        assert_eq!(
            s.skipped.line(),
            "excluded 1 files, 1 too large, 1 binary, 1 secret, 1 generated"
        );
        let paths = chunk_paths(&ix, &r);
        assert!(
            paths.contains("docs/long.md") && paths.contains("src/app.py"),
            "{paths:?}"
        );
        assert!(!paths.contains("dist2/app.js"), "{paths:?}");
        // Unchanged: the same counts from the recorded verdicts.
        let again = ix.index_repo(&r).unwrap();
        assert_eq!(again.skipped, want, "{again:?}");
        // A generated file that becomes source is indexed.
        write(&r, &[("dist2/app.js", "function app() { return 1 }\n")]);
        bump_mtime(&r.join("dist2/app.js"));
        let s = ix.index_repo(&r).unwrap();
        assert_eq!((s.files_indexed, s.skipped.generated), (1, 0), "{s:?}");
        assert!(chunk_paths(&ix, &r).contains("dist2/app.js"));
        // And source that becomes generated drops its chunks.
        write(&r, &[("dist2/app.js", minified.as_str())]);
        bump_mtime(&r.join("dist2/app.js"));
        let s = ix.index_repo(&r).unwrap();
        assert_eq!(s.skipped.generated, 1, "{s:?}");
        assert!(!chunk_paths(&ix, &r).contains("dist2/app.js"));
        assert!(ix.audit_root(&r).unwrap().is_consistent());
        let _ = std::fs::remove_dir_all(r);
    }

    /// A `!pattern` re-includes a default: in `[coder.index] exclude` and
    /// in the repo's `.kludge/search-ignore`.
    #[test]
    fn a_bang_re_includes_a_default() {
        let cfg = CoderIndexConfig {
            exclude: vec!["!Cargo.lock".into()],
            ..CoderIndexConfig::default()
        };
        let (ix, _emb, _db) = counting_index(cfg);
        let r = repo(
            "bang",
            &[
                ("src/app.py", PY),
                ("Cargo.lock", "[[package]]\nname = \"x\"\n"),
                ("uv.lock", "version = 1\n"),
                ("vendor/v.py", "def v():\n    pass\n"),
                (".kludge/search-ignore", "!vendor/\n"),
            ],
        );
        ix.index_repo(&r).unwrap();
        let paths = chunk_paths(&ix, &r);
        for p in ["src/app.py", "Cargo.lock", "vendor/v.py"] {
            assert!(paths.contains(p), "{p}: {paths:?}");
        }
        assert!(!paths.contains("uv.lock"), "{paths:?}");
        let _ = std::fs::remove_dir_all(r);
    }

    /// The 8 -> 9 conversion: a lock file an 8.x run indexed loses its
    /// chunks, symbols and edges; nothing else is embedded; every kept
    /// file gets its hash (one read, no embed).
    #[test]
    fn the_version_9_conversion_drops_a_lock_files_chunks_and_embeds_nothing_else() {
        let (ix, emb, _db) = counting_index(CoderIndexConfig::default());
        let r = repo(
            "conv9",
            &[
                ("src/app.py", PY),
                (
                    "src/b.py",
                    "from app import load_user\n\ndef b():\n    return load_user(1)\n",
                ),
                ("package-lock.json", "{\n  \"lockfileVersion\": 3\n}\n"),
                // What an 8.x walk let in: the lock file.
                (".kludge/search-ignore", "!package-lock.json\n"),
            ],
        );
        ix.index_repo(&r).unwrap();
        assert!(chunk_paths(&ix, &r).contains("package-lock.json"));
        std::fs::remove_file(r.join(".kludge/search-ignore")).unwrap();
        ix.downgrade_to_v8_for_probe(&r);
        assert!(ix.stale_roots().contains(&canonical_root(&r)));
        emb.take();

        let s = ix.index_repo(&r).unwrap();
        assert_eq!(emb.take(), 0, "the conversion embeds nothing: {s:?}");
        assert_eq!(s.files_indexed, 0, "{s:?}");
        assert!(s.chunks_removed >= 1, "{s:?}");
        let paths = chunk_paths(&ix, &r);
        assert!(!paths.contains("package-lock.json"), "{paths:?}");
        assert_eq!(paths.len(), 2, "{paths:?}");
        assert_eq!(
            ix.hashed_files_for_probe(&r),
            2,
            "hashes filled by the read"
        );
        assert!(ix.stale_roots().is_empty());
        assert!(ix.audit_root(&r).unwrap().is_consistent());
        let _ = std::fs::remove_dir_all(r);
    }
}

#[cfg(test)]
mod hit_label_tests {
    use super::*;

    /// List rows name the symbol first when the chunk has one.
    #[test]
    fn a_hit_labels_its_symbol_and_location() {
        let mut h = Hit {
            repo_root: "/src/api".into(),
            path: "app/users.py".into(),
            start_line: 10,
            end_line: 24,
            symbol: Some("UserRepo.find".into()),
            kind: Some("method".into()),
            ..Default::default()
        };
        assert_eq!(h.repo_name(), "api");
        assert_eq!(h.symbol_label().as_deref(), Some("method UserRepo.find"));
        assert_eq!(h.row_label(), "method UserRepo.find  app/users.py:10-24");
        h.symbol = Some("impl Repo for UserRepo".into());
        h.kind = Some("impl".into());
        assert_eq!(h.symbol_label().as_deref(), Some("impl Repo for UserRepo"));
        h.symbol = None;
        assert_eq!(h.symbol_label(), None);
        assert_eq!(h.row_label(), "app/users.py:10-24");
    }
}
