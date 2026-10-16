# kludge-kg — the code index: symbols, item chunks, hybrid search, `uses` edges

The code half of the knowledge graph (`docs/plans/knowledge-graph-notes-and-code-rag.md`,
slice K1 = 5.0). Walks roots, scans each file's declarations, cuts
item-shaped chunks, embeds them through an `Embedder`, and answers
hybrid searches and edge queries. Lib crate, no features; depends on
`kludge-storage`, `kludge-config`, `serde`, `serde_json`, `sha2`,
`ignore`, `regex` - never on a tab crate or on `kludge-agents` (which
implements `Embedder` for its `EmbeddingClient` and re-exports `index`
/ `walk` under their 4.x paths, `kludge_agents::index::*`).

Users: the chat (`!index`, `!search`, `!agent`, RAG), the search
modal's Semantic / Ask, Notes' Related code, the DB view's `v`, the
server's `ClientMsg::KgIndex` and `kludge kg` (kludge-core `kg_cmd.rs`).

## Modules

| Module | What |
| --- | --- |
| `embedder.rs` | `Embedder` trait; `HashEmbedder` (tests, probes) |
| `symbols.rs` (+ `symbols/tests.rs`) | `Lang`, `lang_of`, `Symbol`, `SymbolKind`, `scan` |
| `chunk.rs` | `chunk_file` (item-shaped), `chunk_lines` (the old windows), `embed_text` |
| `index.rs` | `Index`: walk, run, store, `symbol` / `symbols_in`, roots, version, `Hit` |
| `hybrid.rs` | `Index::search` / `search_where` / `search_multihop` (an alias) |
| `edges.rs` | `uses` edges: `SymbolId`, `Edge`, `edges_out` / `edges_in` / `clear_edges_for_file` |
| `walk.rs` | `Excludes` (`[search] exclude` + `.kludge/search-ignore`), shared with the search modal |
| `probe.rs` | the ignored timing probe |

## The embedder boundary

```rust
pub trait Embedder: Send + Sync {
    fn embed(&self, text: &str) -> Result<Vec<f32>, String>;            // blocking: workers only
    fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String>; // never loads a model
    fn is_resident(&self) -> bool;
    fn unavailable_reason(&self) -> Option<String>;
}
```

`Index::new(kv, vec, embedder: Arc<dyn Embedder>, cfg)` - no runtime
handle (the embedder owns its runtime use) and no separate text store:
the full-text side is `KvStore::text_search()`. kludge-agents'
`embeddings::KgEmbedder::shared(client, rt)` is the production one.
`HashEmbedder`: 64 dimensions from word hashes, unit length, so two
texts sharing words are near; costs nothing.

## Symbols

`scan(repo, path, text, lang) -> Vec<Symbol>`: line-oriented regexes, one
pass, nested one level (a method under its class / impl / object;
nested Jenkins stages). `Symbol { repo, path, name, qualname, kind,
start, end, signature, doc, depth }` - `start` includes the doc lines
and decorators, `signature` is the declaration up to `:` / `{` / `=`
(whitespace collapsed, <= 200 chars), `doc` <= 400 chars, `depth` 1 or
2. A repeated qualname in one file gets `#2`, `#3`.

| Lang (`lang_of`) | Declarations |
| --- | --- |
| py | `def` / `async def` (Method under a class), `class`, module-level ALL_CAPS `NAME =` (Const) |
| ts / tsx / js / jsx / mjs / cjs | `function`, `async function`, `class`, `interface`, `type X =`, `enum`, `export (default)? const x = (async)? (...) =>`, `const x = function`, class methods (`name(...) {`, `async`, `static`, `get` / `set`), top-level `module.exports.x =` |
| rs | `fn` (Method under `impl`), `struct`, `enum`, `trait`, `impl X (for Y)?` (qualname `impl X for Y`), `type`, `const` / `static`, `mod`, `macro_rules!`; `pub(..)` / `async` / `unsafe` / `extern` prefixes |
| go | `func (recv)? Name`, `type Name struct / interface / ..` |
| groovy / Jenkinsfile | `def name(`, `class`, `stage('name')` (Stage; nested depth 2) |
| sh / bash / zsh | `name() {`, `function name` |
| sql | `create (or replace)? (table / view / function / procedure / index) (if not exists)? name` |

Ends: brace languages match braces from the declaration (strings and
line comments skipped, naively); Python by indentation; shell functions
at the `}` in column 0; SQL at `;`. An `end` never passes the next
declaration at the same depth.

## Chunks

`chunk_file(text, &symbols, cfg) -> Vec<Chunk { start, end, content,
symbol, kind, signature }>`: one chunk per depth-1 symbol; one longer
than `chunk_lines` becomes a header chunk (declaration + doc +
everything before its first child) plus one per depth-2 child (tagged
with the child), a child longer than `chunk_lines` windows with
`chunk_overlap`, all tagged with it; uncovered lines are windows.
`embed_text` = `"{repo_name}/{path} | {kind} {qualname} {signature}\n{content}"`
for a symbol chunk, `"{repo_name}/{path} | lines {start}-{end}\n{content}"`
otherwise; the stored content has no header. `chunk_id` stays
`sha256(repo, path, idx)`.

## Tables

| Table | Kind | Key -> value |
| --- | --- | --- |
| `coder/index/chunks` | vector | chunk id -> embedding + `ChunkPayload { repo_root, path, chunk_idx, start_line, end_line, content, indexed_at, symbol?, kind? }` |
| `coder/index/meta` | KV | `repo_meta:<root>` -> per-file `{ mtime, chunk_ids, v }` (`v` = `FILE_VERSION` 5; a 4.x file has none and is re-cut whatever its mtime); `roots`; `dir_map` |
| `kg/symbols` | KV | `repo \0 path \0 qualname` -> `Symbol` JSON; full-text `fts_kg_symbols` (the store keeps it) |
| `kg/names` | KV | `n \0 name \0 repo \0 path \0 qualkey` and `q \0 qualname \0 repo \0 path \0 qualkey` -> the kind: exact lookups by prefix scan |
| `kg/edges` | KV | `out \0 src \0 kind \0 dst` and `in \0 dst \0 kind \0 src` -> `{ w, repo }`; `src` / `dst` are `repo \0 path \0 qualname` (a file is the empty qualname) |
| `kg/meta` | KV | `index_version` = `INDEX_VERSION` (`"5"`), and `index_version:<root>` per root |
| `fts_kg_chunks` | FTS5 | fed by the run (`TextSearch::index("kg/chunks", id, [path, symbol, content])`); the store drops a row with its vector |

`INDEX_TABLES` names the six KV / vector tables (chunks first): the DB
view refuses to edit them, `kludge db clear-index` and `Index::clear`
empty them (the FTS rows go with them). A file's symbols, names and
edges are deleted (`delete_many` over an `iter_prefix`) before its new
rows are written (`put_many`).

## Runs, roots, version

- `index_repo(root)` / `index_repo_with_progress(root, progress)`: one
  lock per root; walk, then per changed file scan + chunk + embed +
  store, then the `uses` edges of the changed files, then the version.
- `index_all(roots, progress)`: each root in order (canonical), one
  result per root, a failed root not stopping the next.
- `indexed_roots()`; `all_roots()` = those, then `[coder.index] roots`
  not among them (`~/` expanded, canonical) - what `--all` means.
- `needs_rebuild()`: chunks exist and `kg/meta` has no `index_version`
  `5` (a 4.x index). Search still answers over the old chunks; callers
  show `index from 4.x: run !index --reset (or kludge kg index --all)`.
  A root's run re-cuts all of that root's files once; the index version
  is written when every indexed root has its own.

## Hybrid search

`search(query, k)` = `search_where(query, k, 4k, &|_| true)`: one embed;
the vector list (cosine, widened x4 per round up to
`MAX_FILTERED_FETCH` 4000 while `accept` rejects) and the full-text list
(`fts_kg_chunks` via `search_any`, BM25, the same `accept`); fused by
reciprocal rank (`1 / (60 + rank)` summed); the chunks tagged with a
symbol the query names exactly (`identifiers`: `[A-Za-z_][A-Za-z0-9_.]*`,
>= 3 chars, not a stop word, at most 8; looked up in `kg/names` by
qualname then name) get `+1.0`; ties by cosine; the best `k`. `Hit {
repo_root, path, start_line, end_line, score, snippet, symbol, kind,
fused }`: `score` is the cosine (0.0 for a full-text-only hit), `fused`
the order. **Callers keep the fused order** (kludge-core's RAG blends
recency on top of fused; the search modal's `filter_to_root` sorts by
fused then cosine). `Hit::symbol_label()` (`kind qualname`; an impl's
qualname already says `impl`, `kind_label`), `location()`
(`path:start-end`), `row_label()` (`kind qualname  path:start-end`, or
the location) and `repo_name()` are the display helpers every list
uses.

`search_multihop` is `search` (kept for the `!agent` callers;
`[coder] multihop_retrieval` is parsed and ignored).

## `uses` edges

Per changed file after the run's scans: identifiers (word boundary,
len >= 3, not a keyword of the file's language, not in the noise list)
are mapped to the symbols with that `name` in the same repo (built once
per run from `kg/names`; a name with several definitions is skipped;
cross-repo only for names unique in the whole index with len >= 6). Each
occurrence at line L gives the enclosing symbol of this file (or the
file) a counted `uses -> target`; at most 200 targets per source. Impl
blocks are not targets. A file's old edges (both directions out of it)
go before its new ones; a deleted file's go with its chunks. Edges into
a symbol from files that did not change appear when those files change.

## Storage additions this crate needs (kludge-storage)

`KvStore::iter_prefix`, `put_many`, `delete_many`; `TextSearch::search_any`;
the FTS specs `fts_kg_symbols` (derived) and `fts_kg_chunks` (fed);
`FTS_VERSION` 2; `KG_SYMBOLS_TABLE`, `KG_CHUNKS_TEXT`,
`CODER_CHUNKS_TABLE`.

## Tests

- `symbols::tests` (`symbols/tests.rs`): one fixture per language
  (Python classes / methods / constants; TS arrow exports and a class
  with async / static / getters; Rust `impl X for Y` methods and
  `pub(crate) async fn`; Go; Jenkinsfile stages nesting one level; shell
  functions; SQL), `end_stops_at_the_next_declaration`,
  `symbols_serialize_with_lowercase_kinds`.
- `chunk::tests`: a long class is a header plus one chunk per method;
  leftover lines are windows; the embedded text carries the header and
  the stored content does not; a long member windows, tagged.
- `hybrid::tests`: a query naming a symbol puts its chunk first even
  when the vector ranks it fourth; a term only full text finds reaches
  the top k; the repo filter applies to both lists.
- `edges::tests`: a call makes one edge readable both ways; an ambiguous
  name makes none; a file re-index replaces its edges; cross-repo edges
  need a unique long name.
- `index::root_tests`: the moved 4.x tests (second root keeps the
  first's chunks, symlinked roots, exclusions), `a_4x_index_needs_a_rebuild_and_one_run_re_cuts_it`,
  `index_all_runs_each_root_and_all_roots_adds_the_configured_ones`,
  `symbols_are_stored_per_file_and_looked_up_exactly_then_by_prefix`,
  `clear_empties_the_chunks_symbols_edges_and_text`;
  `hit_label_tests::a_hit_labels_its_symbol_and_location`.
- `embedder::tests`, `walk::tests`.
- Ignored probe `probe::probe_index_and_search_50k_lines`
  (`cargo test -p kludge-kg --release -- --ignored probe_ --nocapture`).

## Probe numbers (K1, 5.0)

A generated 50,680-line repo, 250 files (60% Python, 30% TS, 10% Rust /
Jenkinsfile / sh), `HashEmbedder`:

| What | Result |
| --- | --- |
| Symbol scan | 52-59 ms, 4,630 symbols |
| Chunks | 890 old (`chunk_lines`) vs 4,880 new |
| Index run (no embedding cost) | 1.4 s, 4,385 `uses` edges |
| Re-index, nothing changed | 3-4 ms |
| Search, 20 queries | hybrid median 2.3 ms; vector only 0.45 ms |
| Symbol-naming queries | 20 of 20 got the definition first |

Real embedder: about 24 ms per chunk (vs 96 ms for an old window), 5.5x
the chunks - about 1.4x the old full-index cost.

## Rules for working here

- Every run of a root holds that root's lock; the `roots` list has its
  own. Locks: `unwrap_or_else(|e| e.into_inner())`.
- `search*` and `index*` block on the embedder: a worker thread or
  `spawn_blocking`, never a runtime thread, the session loop or the
  chat lock.
- A new table goes in `INDEX_TABLES` (and so in `clear` and `kludge db
  clear-index`).
- Nothing here names the 3.x store.
