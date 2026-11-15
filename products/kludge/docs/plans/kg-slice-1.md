# K1 (v5.0.0): symbols, item-shaped chunks, hybrid search, `uses` edges, the `kludge-kg` crate

The first slice of `docs/plans/knowledge-graph-notes-and-code-rag.md`.
It ships as **5.0.0**: the index is cut and searched differently (an
index from 4.x is rebuilt once), the retrieval code moves to its own
crate, and the defaults change to fit an 8k-token agent window. No new
dependencies. Two builders, in order: **B1 the library**, **B2 the
integration**.

## B1 - the `kludge-kg` crate

`crates/kludge-kg/` (lib, workspace member, no features, depends on
`kludge-storage`, `kludge-config`, `serde`, `serde_json`, `sha2`,
`ignore`, `regex`). `kludge-agents/src/index.rs` and `walk.rs` move
here (`git mv`, history kept) and `kludge-agents` re-exports them
(`pub use kludge_kg::index; pub use kludge_kg::walk; pub use
kludge_kg::index::Index;` and whatever `kludge_agents::...` paths the
tree uses today), so no caller's `use` line changes in B1.

### The embedder boundary

`Index` took `Arc<EmbeddingClient>` (kludge-agents). kludge-kg cannot
depend on kludge-agents, so:

```rust
// kludge-kg
pub trait Embedder: Send + Sync {
    /// One vector for `text`, blocking the caller (the index runs on a
    /// worker; the implementation may `block_on`).
    fn embed(&self, text: &str) -> Result<Vec<f32>, String>;
    /// Like `embed`, but never loads a model (`Err` when not resident).
    fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String>;
    fn is_resident(&self) -> bool;
    fn unavailable_reason(&self) -> Option<String>;
}
```

`Index::new(kv, vec, text, embedder: Arc<dyn Embedder>, cfg)`; the
`rt: Handle` field goes (the embedder owns its runtime use).
kludge-agents implements `Embedder` for `EmbeddingClient` (`block_on`
through the handle it already has: `embeddings/mod.rs` gets `impl
kludge_kg::Embedder for EmbeddingClient` or a small `KgEmbedder(Arc<
EmbeddingClient>, Handle)` newtype). `Index::embedder()` returns the
trait object; the two or three callers that used it for
`EmbeddingClient` methods (Notes Related `L`, the help modal) take the
client from `Services` instead. Tests in kludge-kg use a deterministic
fake (`HashEmbedder`: 64 dims from word hashes, so that two texts
sharing words are near).

### Symbols (`symbols.rs`)

```rust
pub enum SymbolKind { Function, Method, Class, Struct, Enum, Trait, Impl, Type, Const, Module, Interface, Stage, Table, Other }
pub struct Symbol {
    pub repo: String,        // canonical root
    pub path: String,        // repo-relative
    pub name: String,        // `find`
    pub qualname: String,    // `UserRepo.find` (parent.name, depth <= 2)
    pub kind: SymbolKind,
    pub start: u32, pub end: u32,   // 1-based, inclusive; doc lines included in start
    pub signature: String,   // the declaration line(s) up to `:` / `{` / `=`, whitespace collapsed, <= 200 chars
    pub doc: String,         // the doc comment / docstring, <= 400 chars
}
pub fn lang_of(path: &Path) -> Option<Lang>;           // py ts js tsx jsx mjs cjs rs go groovy Jenkinsfile sh bash zsh sql
pub fn scan(repo: &str, path: &str, text: &str, lang: Lang) -> Vec<Symbol>;
```

Regex per language, line-oriented, one pass; nested one level (a
method under its class / impl / object). Ends: brace languages match
braces from the declaration (strings and line comments skipped,
naively), Python by indentation (the first later non-blank line at the
same or a lower indent), shell functions by the closing `}` at column
0, SQL statements by `;`. A symbol's `end` never passes the next
declaration at the same depth. Doc: contiguous `///` `//!` `#` `//` `*`
lines right above (and the `/** */` block), or a Python docstring as
the first statement.

| Lang | Declarations |
|---|---|
| py | `def` / `async def` (Function; Method under a class), `class`, module-level `NAME = ` all-caps (Const) |
| ts / js | `function`, `async function`, `class`, `interface`, `type X =`, `enum`, `export (default)? const x = (async)? (...) =>` and `const x = function` (Function), methods inside a class (`name(...) {`, `async name`, `static name`, `get`/`set`), top-level `module.exports.x =` |
| rs | `fn` (Method under `impl`), `struct`, `enum`, `trait`, `impl X (for Y)?` (qualname `impl X for Y`), `type`, `const` / `static`, `mod`, `macro_rules!`; `pub(..)` / `async` / `unsafe` / `extern` prefixes |
| go | `func (recv)? Name`, `type Name struct/interface/..` |
| groovy / Jenkinsfile | `def name(`, `class`, `stage('name')` / `stage("name")` (Stage; nested stages depth 2 under the outer) |
| sh | `name() {`, `function name` |
| sql | `create (or replace)? (table\|view\|function\|procedure\|index) (if not exists)? name` |

Storage: KV table `kg/symbols`, key `repo \x00 path \x00 qualname`,
value JSON `Symbol`. Written per file in the index run (the file's old
rows deleted first - a prefix delete; `KvStore::iter` with the prefix
and `delete` each, or a new `delete_prefix` on the trait if it stays
simple). Text search: a new FTS spec in `kludge-storage/src/fts.rs`
`SPECS`: `fts_kg_symbols` over `kg/symbols` with cols `name, qualname,
signature, kind, repo` (weights name 10, qualname 6, signature 2, kind
1, repo 1) - the store keeps it in step on `put` / `delete` as it does
for notes, so the index code only writes rows. `FTS_VERSION` bumps.

`Index::symbol(repo: Option<&str>, name_or_qual: &str) -> Vec<Symbol>`
(exact qualname, then exact name, then FTS prefix) and
`Index::symbols_in(repo, path) -> Vec<Symbol>`.

### Chunks (`chunk.rs`, replaces `chunk_lines`)

`chunk_file(text, &symbols, cfg) -> Vec<Chunk { start, end, content,
symbol: Option<String>, kind: Option<SymbolKind> }>`:

- One chunk per depth-1 symbol (its doc included). A depth-1 symbol
  longer than `chunk_lines` (80): a header chunk (declaration + doc +
  everything before its first depth-2 child) then one chunk per
  depth-2 child, each tagged with the child's qualname; a child longer
  than `chunk_lines` splits into windows with `chunk_overlap`, all
  tagged with it.
- Lines not covered by any symbol (imports, module code, config files,
  markdown, unknown languages) become windows as today.
- `ChunkPayload` gains `symbol: Option<String>`, `kind:
  Option<String>`; `chunk_id` stays `sha256(repo, path, idx)`.
- **Embedded text** = `"{repo_name}/{path} | {kind} {qualname}
  {signature}\n{content}"` for a symbol chunk, `"{repo_name}/{path}
  | lines {start}-{end}\n{content}"` otherwise (`repo_name` = the
  root's basename). The **stored** `content` has no header. ASCII `|`.
- `fts_kg_chunks`: a second new FTS spec over the chunks' text, but
  chunks live in the vec0 table, not a KV table, so this one is fed
  explicitly: `TextSearch::index("kg/chunks", id, &[("content", ..),
  ("symbol", ..), ("path", ..)])` / `unindex` from the index run (the
  trait has both), `text_tables()` lists it, `clear` on `--reset`. Cols
  `path, symbol, content`, weights path 2, symbol 8, content 1.

### Hybrid search (`hybrid.rs`)

`Index::search(query, k)` becomes:

1. `vec`: cosine top `4k` (as today, through `search_where`'s widening
   when a filter is on).
2. `fts`: `fts_kg_chunks` top `4k` with `fts_query(query)` (the helper
   in `fts.rs`: words, prefix-matched) - identifiers like `UserRepo.find`
   are split into `UserRepo` and `find` by the tokenizer, which is what
   we want here.
3. Fuse by reciprocal rank (`1 / (60 + rank)` summed; a hit in both
   lists wins), keep the better cosine as `score` for display.
4. **Identifier boost**: each query token that is an identifier (`[A-Za-z_][A-Za-z0-9_.]*`,
   length >= 3, not a stop word) is looked up in `kg/symbols` (exact
   qualname / name, the repo filter applied); the chunks tagged with
   those symbols get `+1.0` fused score - they come first. Ties by
   cosine.
5. Truncate to `k`. `Hit` gains `symbol: Option<String>`, `kind:
   Option<String>`, `fused: f32`.

`search_multihop` becomes a thin alias of `search` (the regex
symbol-mining code goes); `[coder] multihop_retrieval` is still parsed
and ignored (a comment in `DEFAULT_TOML` says so). `search_where`
keeps its signature and filters both lists.

### `uses` edges (`edges.rs`)

KV table `kg/edges`; two rows per edge so both directions prefix-scan:
`out \x00 src \x00 kind \x00 dst` and `in \x00 dst \x00 kind \x00 src`,
value JSON `{ "w": u32, "repo": .. }`. `src` / `dst` are symbol ids
`repo \x00 path \x00 qualname`. API: `Index::edges_out(sym, kind)`,
`edges_in(sym, kind)`, `clear_edges_for_file(repo, path)`.

After a run's files are scanned, per **changed** file: tokenize
identifiers (word boundary, len >= 3, not a keyword of the file's
language, not in the noise list the multihop code had), map each to
the symbols with that `name` in the same repo (built once per run from
`kg/symbols`; an ambiguous name - several definitions - is skipped);
for each token at line L, the enclosing symbol of this file at L (or
the file itself as `repo \x00 path \x00 ` with an empty qualname) gets
`uses -> target`, counted (`w`). Cross-repo only for names unique in
the whole index with len >= 6. A file's old edges (both directions)
are deleted before its new ones. Cap 200 targets per source. A deleted
file's edges go with its chunks.

### Index runs, roots, version

- `[coder.index] roots: Vec<String>` (new, default empty).
  `Index::index_all(roots, progress)` runs each root in order under its
  lock, returns one `IndexStats` per root. `indexed_roots()` plus the
  config's roots is what `--all` means.
- `kg/meta` key `index_version` = `"5"`. An index without it (4.x) is
  **stale**: `Index::needs_rebuild() -> bool`; `search` still answers
  over the old chunks (no symbols, no FTS rows) and callers show
  `index from 4.x: run !index --reset` (B2). `index_repo(root)` on a
  stale index re-embeds every file of that root once (ignores mtimes),
  then writes the version.

### Timing probe

`#[ignore] fn probe_index_and_search_50k_lines` with the `HashEmbedder`
over a generated repo (~50k lines: 60% Python, 30% TS, 10% Rust /
Jenkinsfile / sh, realistic shapes - classes with methods, imports):
reports scan ms, chunk count old (`chunk_lines`) vs new, index ms
(without embedding cost, the fake is ~free), `uses` edge count, and
search ms for 20 queries (hybrid vs vector-only). Numbers go in the
report and in the "What shipped" section.

### B1 tests (kludge-kg)

`symbols::tests`: one fixture per language with the expected symbol
list (names, kinds, qualnames, ranges, a doc, a signature); the
Jenkinsfile stages; a Python class with methods and a module constant;
a TS arrow export and a class with `async` / `static` / getters; Rust
`impl X for Y` methods and `pub(crate) async fn`; shell functions;
`end` stops at the next declaration. `chunk::tests`: a 300-line class
becomes a header chunk plus one per method; leftover lines are windows;
the embedded text carries the header and the stored content does not.
`hybrid::tests`: a query naming a symbol puts its chunk first even when
the fake vector ranks it fourth; a term only FTS finds reaches the top
k; the repo filter applies to both lists. `edges::tests`: `a.py` calls
`b.py`'s `load_user` -> one `uses` edge, both directions readable; an
ambiguous name makes no edge; a file re-index replaces its edges.
`index::tests`: the existing tests pass (moved); `needs_rebuild` on a
store without the version; `index_all` over two roots.

## B2 - the integration (kludge-core, tabs, CLI, docs)

- **`!search`**: `score  repo/path:start-end  kind qualname` (first
  line of the snippet when no symbol). `!index --all`. The stale-index
  line.
- **Chat RAG** (`chat::rag_attachment`): a token budget. `[chat]
  rag_budget_tokens` (new, default **2000**; `0` = unlimited): the
  attachment stops before the chunk that would pass it (`chars / 3.5`,
  the header lines included). `rag_top_k` default **5 -> 3**. A
  symbol chunk's header line in the attachment reads `--- repo/path:
  start-end  kind qualname ---`.
- **`!agent`**: `[coder.index] max_dir_map_lines` default **0 -> 150**
  (the cap already exists; the hub replaces the map in K2).
  `[coder] top_k` **8 -> 6**, `step_top_k` **4 -> 3**. The DEFAULT_TOML
  comments say why (an 8k window).
- **Notes Related code** (`related.rs`): rows read `kind qualname
  path:start-end` when the hit has a symbol; `Enter` / `f` unchanged.
  **DB view** vector results: the same row text.
- **Search modal** Semantic / Ask (`search/semantic.rs`, `ask.rs`):
  rows show the symbol; nothing else changes.
- **CLI** `kludge kg` (kludge-core, `kg_cmd.rs`): `search <query>
  [--repo <root>] [--k n] [--json]`, `symbol <name|path#name> [--repo]
  [--json]`, `index [<path>|--all] [--reset] [--json]`, `roots`.
  `search` / `symbol` / `roots` open the store directly (read, WAL) and
  build the embedder from the config (the bundled model loads in the
  CLI process; ollama over HTTP). `index` goes **through the server
  when one runs** - `ClientMsg::KgIndex { roots: Vec<PathBuf>, reset:
  bool }` -> `ServerMsg::KgIndexed(Vec<(root, stats)>)` (one message,
  after the run; the server does it on its runtime with the shared
  `Index`, so the resident model is used and the one-writer rule
  holds) - else directly. JSON shapes: `search` -> `[{repo, path,
  start, end, symbol, kind, score, snippet}]`; `symbol` -> `[Symbol]`;
  `index` -> `[{root, files_indexed, chunks_added, chunks_removed,
  symbols, edges, elapsed_ms}]`. `kludge --help` lists them.
- **Defaults and the Upgrading line**: `cargo update -w`, version
  5.0.0; CHANGELOG `[5.0.0]` with a **Breaking** paragraph: the index
  is rebuilt once (`!index --reset`, or `kludge kg index --all`), the
  changed defaults and why, `kludge_agents::index` now lives in
  `kludge-kg`.
- **Docs**: `docs/guides/indexing.md` (symbols, chunks, hybrid, `kg`
  CLI, roots, the budget), `docs/guides/notes.md` (Related code rows),
  `docs/guides/config.md` (new keys), `crates/kludge-kg/CLAUDE.md`
  (new: the tables, the scanner table, the embedder trait, the tests),
  `crates/kludge-agents/CLAUDE.md` (what moved), `crates/kludge-storage/CLAUDE.md`
  (the two FTS specs, `kg/*` tables in the namespacing list), root
  `CLAUDE.md` (workspace layout row `kludge-kg/`, per-crate guide
  link, the FTS row of the tech-stack table), `docs/ARCHITECTURE.md`,
  `docs/CODER.md` (Phase A row: hybrid), the plan's "What shipped".
- **B2 tests**: `chat` - `rag_attachment` stops at the budget and names
  the symbol; `!search` output format; kludge-core `kg_cmd` tests
  (`search --json` over a fixture store, `symbol`, `index` on a temp
  root, `--all` with configured roots, the stale line); the Notes
  Related row text (`related::tests`); the DB view row text;
  `codec` round-trip for the two new IPC messages; the config defaults
  test; the glyph guard unaffected (no new screens; the rows are
  ASCII).

## Gate

Both builders: the usual four plus zero warnings (dev and release),
`cargo check -p kludge-kg --tests` and `-p kludge-agents --tests` on
their own (feature unification), the slim build. B1 reports the probe
numbers; B2 reports the `kludge kg` outputs against a fixture.

## Not in K1

Decision notes, repo hubs, the editor keys, the graph view's new
nodes, HEAD-change re-index (K2); the neighbourhood retriever,
`!design`, `!why`, MCP (K3).

## What shipped

Both halves as planned, with these differences.

### B1 (the library)

- `Index::new(kv, vec, embedder, cfg)` takes no `text` store: the
  full-text side is `KvStore::text_search()` of `kv`.
- An exact-lookup table `kg/names` (`n \0 name \0 repo \0 path \0
  qualkey` and `q \0 qualname \0 ...` -> kind) beside `kg/symbols`, for
  the identifier boost, `Index::symbol` and the edge targets: a prefix
  scan, not an FTS query.
- Storage trait additions: `KvStore::iter_prefix`, `put_many`,
  `delete_many`; `TextSearch::search_any` (any word matches, BM25) for
  the full-text list. The store drops a chunk's `fts_kg_chunks` row with
  its vector row (delete / clear / drop), so the index never `unindex`es
  by hand.
- `Symbol.depth`, `Chunk.signature`, a per-file version `v` in the meta
  (a 4.x file has none and is re-cut whatever its mtime).
- Decorators are part of a symbol's `start`; a repeated qualname in one
  file gets `#2`, `#3`; impl blocks are not `uses` targets.
- Full-text-only hits have `score` 0.0 and are ordered by `fused`.
- `index_all` reports every root (a failed one does not stop the next).
- Edges into a new symbol from unchanged files appear when those files
  change (only changed files are re-tokenized).

Probe (`probe_index_and_search_50k_lines`, 50,680 lines, 250 files,
`HashEmbedder`): scan 52-59 ms for 4,630 symbols; 890 old chunks vs
4,880 new; index run 1.4 s with 4,385 `uses` edges; no-change re-index
3-4 ms; hybrid search median 2.3 ms (vector only 0.45 ms); 20 of 20
symbol-naming queries got the definition first. A real embedder costs
about 1.4x the old cut (24 ms a chunk vs 96 ms, 5.5x the chunks).

### B2 (the integration)

- `!index` moved off the chat lock: it runs on the blocking pool
  (`ChatPane::manual_index_jobs`) and reports from `tick`. The old
  handler embedded every changed file under the lock every attached
  terminal renders through; `--all` would have made that minutes. A
  relative `!index <path>` now resolves against the session's cwd (it
  used the server process's).
- `ClientMsg::KgIndex { roots, reset }`: an empty `roots` means every
  root, resolved by the server (`Index::all_roots` with the server's
  config) so `--all` needs no store read on the client. `kg index
  --json` adds `{root, error}` for a root that failed (the plan's shape
  has no error field); exit 1 then.
- RAG ranking: `fused / best fused` is the base the recency boost blends
  with (fused itself is ~0.03 without the name lift, so a raw blend
  would let recency swamp it). When not even the first chunk fits the
  budget, no attachment is sent (rather than a truncated chunk).
- `Hit` gained display helpers in `kludge-kg` (`symbol_label`,
  `location`, `row_label`, `repo_name`, and `kind_label`, which keeps an
  impl's `impl X for Y` from reading `impl impl X for Y`); every list
  uses them. The Notes `CodeHit` gained `symbol` / `kind` from the chunk
  payload.
- The decomposer's retrieved-context headers name the symbol too
  (`--- path :: s-e  kind qualname (score) ---`), and its section titles
  say "hybrid search" instead of "by cosine similarity".
- `kludge db clear-index` covers `INDEX_TABLES` and anything under
  `kg/`.
- `kludge-core` depends on `kludge-kg` directly (in-repo; for `Symbol`
  and, in tests, `HashEmbedder`); no new external dependency anywhere.
