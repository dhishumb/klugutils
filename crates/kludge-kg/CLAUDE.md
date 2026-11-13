# kludge-kg — the code index: symbols, item chunks, hybrid search, `uses` edges

The code half of the knowledge graph (`docs/plans/knowledge-graph-notes-and-code-rag.md`,
slice K1 = 5.0). Walks roots, scans each file's declarations, cuts
item-shaped chunks, embeds them through an `Embedder`, and answers
hybrid searches and edge queries; since K2 (5.1) one hub per repo
(languages, layout, entry points, the manifests' dependencies) and the
`dep` / `depends` edges; since K3 (5.2) the graph neighbourhood of a
question packed to a token budget and the `why` of one symbol, read by
the chat and `kludge kg neighbourhood` / `why`. Lib crate, no features; depends on
`kludge-storage`, `kludge-config`, `serde`, `serde_json`, `sha2`,
`ignore`, `regex`, `toml` (K2, the manifests; already in the tree via
kludge-config) - never on a tab crate or on `kludge-agents` (which
implements `Embedder` for its `EmbeddingClient` and re-exports `index`
/ `walk` under their 4.x paths, `kludge_agents::index::*`).

Users: the chat (`!index`, `!search`, `!agent`, RAG), the search
modal's Semantic / Ask, Notes' Related code, the DB view's `v`, the
server's `ClientMsg::KgIndex`, its upgrade pass and git watch
(kludge-core `index_upgrade.rs`), and `kludge kg` (kludge-core
`kg_cmd.rs`). A root gets indexed in the first place when the Editor's
project root becomes a project, by any path (a file from the explorer
sidebar or `:e`, a workspace load, a debug set's apps):
`TabAction::IndexProject` -> `ChatPane::start_background_index`, once
per root change, `[coder] auto_index` on, never in an edit session -
the choke point is kludge-tab-editor's "Indexing". Also `!index`,
the search modal's `i` and `kludge kg index`.

## Modules

| Module | What |
| --- | --- |
| `embedder.rs` | `Embedder` trait; `HashEmbedder` (tests, probes) |
| `symbols.rs` (+ `symbols/tests.rs`) | `Lang`, `lang_of`, `Symbol`, `SymbolKind`, `scan` |
| `chunk.rs` | `chunk_file` (item-shaped), `chunk_lines` (the old windows), `embed_text` |
| `index.rs` | `Index`: walk, run, store, `symbol` / `symbols_in`, roots, version, `Hit`; `symbols_named(kv, repo, name)` (5.13): every symbol whose qualname or name is exactly `name`, over a bare `KvStore` (no embedder / vector store) - the Editor's `gd` fallback |
| `hybrid.rs` | `Index::search` / `search_where` / `search_multihop` (an alias); `search_where_or_text` -> `Searched { hits, vectors_unavailable }` (the full-text + exact-name halves when the embed fails; `vectors_unavailable_line`); `text_terms` (public: `kludge ask`'s HTTP history search drops the same stop words) |
| `nearest.rs` | `Index::nearest(query, code_k, note_k) -> Nearest { code, notes: Vec<NearNote> }`: plain cosine KNN over every indexed root's chunks and every note, one embed, store errors whole (the search modal's Vector mode) |
| `edges.rs` | `uses` edges: `SymbolId`, `Edge`, `edges_out` / `edges_in` / `clear_edges_for_file`; the new-name pass; the hub's `dep` / `depends` edges (`write_repo_edges`, `depends_edges`) |
| `hub.rs` | `RepoHub` / `Dep` / `REPOS_TABLE`, `Index::hub` / `hubs`, the writer `write_hub`, `FileHub` (a file's hub facts), `entry_points`, `lang_label`, `layout`, `watch_targets` |
| `manifests.rs` | `parse(rel, text) -> Manifest { path, package, deps, entries }` for `Cargo.toml` / `pyproject.toml` / `requirements*.txt` / `package.json` / `go.mod`; `pep508`, `normalize` |
| `walk.rs` | `Excludes` (`[search] exclude` + `.kludge/search-ignore`), shared with the search modal; `Excludes::for_index` (8.3) puts `kludge_config::INDEX_DEFAULT_EXCLUDES` and `[coder.index] exclude` first |
| `code_links.rs` | `notes/code_links` (moved from kludge-tab-api in 5.2; `kludge_tab_api::code_links` re-exports it): key / value encoding, `lookup`, the Notes targets. Pure |
| `neighbourhood.rs` | K3: `NeighbourhoodOpts`, `Neighbourhood`, `NoteRef`, `NoteHit`, `Index::neighbourhood`, `with_hits` / `retain_hits`, `for_a_model` (7.0: secret files out, every text through `mask_text` - what any model is handed), `pack` -> `Packed` (`Section`, `SectionKind`, `Anchor`), `provenance`, `links`, `to_json`, `est_tokens`, `is_decision`, `note_snippet` |
| `why.rs` | K3: `Index::why(sym, note_rows, uses_cap) -> WhyData { symbol, decisions, notes: Vec<NoteMention>, used_by, uses }`; `Index::why_file(repo_root, rel, symbols, note_rows, uses_cap) -> WhyFileData { repo, rel, symbols, decisions, term, notes, used_by, uses }` (the chat's `!why <path>`) (store reads only; git is the caller's) |
| `probe.rs` | the ignored timing probes |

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
| `coder/index/meta` | KV | `repo_meta:<root>` -> per-file `{ mtime, chunk_ids, v, hub? }` (`v` = `FILE_VERSION` 5; a 4.x file has none and is re-cut whatever its mtime; `hub` = `FileHub { lines, symbols, entries }`, K2 - absent in a 5.0 meta, filled by reading the file once, never a re-cut; `hash`, 8.3 - the sha256 of the bytes cut); `skipped` (8.3: path -> `{ mtime, why: binary \| generated }`, so an unchanged one is not read again) and `head` (8.3: the root's HEAD after the run, read from the git files; nothing reads it yet); `roots`; `dir_map` |
| `kg/symbols` | KV | `repo \0 path \0 qualname` -> `Symbol` JSON; full-text `fts_kg_symbols` (the store keeps it) |
| `kg/names` | KV | `n \0 name \0 repo \0 path \0 qualkey` and `q \0 qualname \0 repo \0 path \0 qualkey` -> the kind: exact lookups by prefix scan |
| `kg/edges` | KV | `out \0 src \0 kind \0 dst` and `in \0 dst \0 kind \0 src` -> `{ w, repo }`; `src` / `dst` are `repo \0 path \0 qualname` (a file is the empty qualname, a repo's node `repo \0 \0`, a dependency `dep \0 <name> \0`); kinds `uses`, `dep`, `depends` |
| `kg/meta` | KV | `index_version` = `INDEX_VERSION` (`"9"` since 8.3: the built-in exclusions and generated files are left out - see "Only the necessary work, no noise"; `"8"` since 8.2: a root's chunks are exactly its meta's - the converting run sweeps the orphans; `"7"` since 7.0: secret files - `kludge_storage::is_secret_path` - are never indexed, `secret_files_are_never_indexed`; `"6"` K2; `"5"` K1), and `index_version:<root>` per root; `indexing:<root>` -> `RunMarker { first, started }` while a run of the root is in progress or after one was cut short (8.2) |
| `kg/repos` | KV | `<canonical root>` -> `RepoHub { name, root, package, languages: [(lang, files, lines)], layout, entry_points: [(path, label)], deps: [Dep { name, version, kind, manifest }], symbols, chunks, indexed_at }` JSON (K2), written at the end of every run |
| `fts_kg_chunks` | FTS5 | fed by the run (`TextSearch::index("kg/chunks", id, [path, symbol, content])`); the store drops a row with its vector |

`INDEX_TABLES` names the seven KV / vector tables (chunks first,
`kg/repos` last): the DB view refuses to edit them, `kludge db
clear-index` and `Index::clear` (every table after the chunks) empty
them (the FTS rows go with them). A file's symbols, names and
edges are deleted (`delete_many` over an `iter_prefix`) before its new
rows are written (`put_many`).

## Runs, roots, version

- `index_repo(root)` / `index_repo_with_progress(root, progress)`: one
  lock per root; walk, then per changed file scan + chunk + embed +
  store, then the `uses` edges of the changed files and the new-name
  pass, then the hub and its edges (`IndexStats::hub_us`), then the
  version.
- `index_all(roots, progress)`: each root in order (canonical), one
  result per root, a failed root not stopping the next.
- For kludge-core's index queue and save watchers (8.3, thin):
  `skips_rel(rel)` (a run's own rules: `[coder.index] exclude`, a secret
  file), `respects_gitignore()`, and `indexed_head(root)` /
  `set_indexed_head(root, head)` (`kg/meta` `indexed_head:<root>`: the
  commit a git root's last run indexed; kludge-core writes it after each
  run and compares it at the server's start). No path-level run yet.
- `indexed_roots()`; `all_roots()` = those, then `[coder.index] roots`
  not among them (`~/` expanded, canonical) - what `--all` means.
- `needs_rebuild()`: chunks exist and `kg/meta`'s `index_version` is
  not `INDEX_VERSION` (an older build's index). Search still answers
  over the old chunks; callers show kludge-core's `stale_index_line`
  (`index: upgrading in the background (N repos left) - results may be
  partial until it ends`). A 4.x root's run re-cuts all of that root's
  files once (`FILE_VERSION`); a 5.0 root's run cuts nothing and reads
  each file once for its `FileHub`. The index version is written when
  every indexed root that exists has its own.
- **`INDEX_VERSION` is the contract (K2).** Any change to what a run
  stores (chunk shape, payload fields, symbol fields, edge kinds, the
  hub rows) bumps it. `stale_roots()`: the indexed roots (existing
  directories) whose `index_version:<root>` differs - a 4.x store has
  none, so every root -, every indexed root when only the index's own
  version is old, then the `[coder.index] roots` never indexed (that
  exist). kludge-core's upgrade pass runs them in the background, so a
  release never asks for a rebuild. `outdated_root_count()` is the same
  count from store reads only (no `stat`), for the chat's line under
  its lock. `!index --reset` / `kludge kg index --all` stay for a model
  change.
- **A run cut short (8.2).** A run's writes are many transactions (per
  file; the root's meta, roots entry and version only at the end), and
  the server does not wait for index threads when it stops, so a stop /
  crash / restart can kill a run mid-root. Every run, under the root's
  lock, adds the root to the in-memory `running` set, then writes
  `kg/meta` `indexing:<root>` (`RunMarker { first, started }`; `first` =
  the root is not in `indexed_roots()` and no re-embed record names it,
  or the earlier marker said so) before its first write, and deletes it
  after `record_version` (the `running` entry goes with a guard, however
  the run ends). `interrupted_roots()` = marked roots (existing
  directories) not running in this process - a killed run, or one that
  failed (an embed error; it is retried a minute later like any stale
  root); `stale_roots()` appends them, so the upgrade pass's first check
  after a start re-queues each. A run that finds a marker (`resumed`)
  sweeps (`sweep_root`: every stored chunk of the root its meta does not
  list - a paged scan of every chunk payload - and the symbols, names
  and edges of every file the meta does not list) and runs every file's
  edge pass (the cut run's changed names are not in this run's
  `touched`). The run converting a root to version 8 (`!root_current`)
  sweeps too: that is the conversion of stores 7.x left orphans in.
  Re-cutting a file (or dropping a vanished one) deletes
  `file_chunk_ids`: the meta's ids plus `chunk_id(repo, path, i)` from
  the next index on while the store has one (a cut's ids are gapless;
  one extra read per file). **Hidden while first:** `partial_roots()`
  (markers with `first`) are filtered out of `search_where_vec` /
  `text_only` (so every hybrid search, `search_where_or_text`,
  `neighbourhood`) and `nearest` (fetched x4 meanwhile, then cut to
  `code_k`) - one prefix read of the markers per search. A root indexed
  before stays searchable during its redo. `audit_root(root) ->
  RootAudit { meta_chunks, stored_chunks, orphans, missing,
  orphan_symbols, marked }` (`is_consistent()`): the check, a full
  payload scan. Tests (`index::recovery_tests`): `a_run_cut_short_leaves_
  its_marker_and_the_next_start_finishes_it` (killed at its 7th embed by
  a panicking embedder, a new `Index` over the store = the restart),
  `a_first_run_cut_short_is_hidden_then_requeued_and_finished`,
  `a_shrunk_file_leaves_no_orphan_chunks`,
  `existing_orphans_are_removed_by_the_next_run` (gapped orphans and a
  vanished file's chunks / symbols, a root at "7"),
  `two_runs_of_one_root_serialize` (a gated embedder: the marker of a
  live run is not interrupted; the second run re-cuts nothing).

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

**Containment (K2 1a).** A class under `chunk_lines` is one chunk
tagged with the class; a symbol the query names is also matched by a
chunk of its file whose `start..=end` holds the symbol's lines whole
(`Named::spans`, from the same `kg/names` lookups; the innermost span
when several). Such a hit gets the boost and **reports the inner
symbol** (`Hit.symbol` / `kind` from it, and since K3 its lines in
`Hit.symbol_lines`, which `location()` / `row_label()` show:
`method UserRepo.find  users.py:8-13`; the snippet and `start_line` /
`end_line` stay the chunk's; `Hit` has no signature field), so
`UserRepo.find` finds the class chunk labelled `method UserRepo.find`. The extra
full-text fetch for a named symbol no list found accepts a containing
chunk too.

`search_multihop` is `search` (kept for the `!agent` callers;
`[coder] multihop_retrieval` is parsed and ignored).

**A failed embed (6.7) or vector search (6.8.1).** `search` /
`search_where` stay strict (the error is the `Err`: the DB view's `v`
shows it). `search_where_or_text` (`kludge kg search`, `!search`) and
`neighbourhood` (every caller: `kg neighbourhood`, chat RAG, `!agent`)
keep the full-text and exact-name halves (`text_only`) when the embed
fails **or the vector search over the chunks does** (another dimension:
`sqlite search: `coder/index/chunks` holds 768-dim embeddings, the
query has 384`; a table being re-embedded: `re-embedding for <model>:
n/m`; any store error - `store_reason` drops the `vec search: ` prefix):
the hits come back with the reason (`Searched::vectors_unavailable`,
`Neighbourhood::vectors_unavailable`; the notes from `fts_notes` alone),
and callers show `vectors_unavailable_line` = `vectors unavailable:
<reason>; text matches only` - the CLI as `kludge: vectors unavailable:
<reason>; text matches only` on stderr (its notes' `kludge: ` prefix),
exit 0. Nothing from the text side either: the error. `text_terms` is
public (the notes CLI's fallback ORs the same words).
Tests: `hybrid::tests::{a_failing_embedder_leaves_the_text_matches_and_says_so,
a_failing_vector_search_leaves_the_text_matches_and_says_so}`;
`nearest::tests::nearest_spans_every_root_and_the_notes`.

**A re-embed's record (6.8.1).** `reset_for_reembed` (the server's
conversion to another model) writes `vec_meta::Reembed { total: the
chunks there were, old: who wrote them, backend, model, roots }` into
`vec/reembed` (after the drop, only with roots to re-run).
`reembed_progress() -> Option<ReembedProgress { model, repos_done,
repos_total, chunks_done, chunks_total }>` (store reads: roots whose
version is current, `chunk_count()`, the record's total; `line()` =
`index: re-embedding (1/1 repos, 75/302 chunks)`, the position one past
the done roots) is what `kludge kg search` (`chat::index_note`) and
`kludge server status` both print, so they agree;
`reembed_pending_roots()` (the server's resume after a restart) and
`settle_reembed()` - every root's run calls it after recording its
version, so the record goes with the last root however it ran; `clear()`
drops it too (the store forgets it on a clear / drop of the table).
Test: `index::tests::a_reembed_record_keeps_the_total_until_the_last_root_is_current`.

## `uses` edges

Per changed file after the run's scans: identifiers (word boundary,
len >= 3, not a keyword of the file's language, not in the noise list)
are mapped to the symbols with that `name` in the same repo (built once
per run from `kg/names`; a name with several definitions is skipped;
cross-repo only for names unique in the whole index with len >= 6). Each
occurrence at line L gives the enclosing symbol of this file (or the
file) a counted `uses -> target`; at most 200 targets per source. Impl
blocks are not targets. A file's old edges (both directions out of it)
go before its new ones; a deleted file's go with its chunks.

**The new-name pass (K2 1b).** `write_symbols` returns the names a
file's old rows had; the names a changed file defines anew or no longer
defines, and a deleted file's names, are the run's `touched` set. After
the changed files' pass, each touched name that now names exactly one
definition in the repo (len >= 3, not noise) is looked up in
`fts_kg_chunks` (`search_any`, this repo, 200 rows); the files those
chunks belong to, when not changed this run, get the same edge pass
(`file_edge_pass`: read, scan, replace its edges). More than
`NEW_NAMES_ALL` (50) such names, or no full-text index: every file of
the root gets it (a first index does anyway). So `a.py` calling
`load_user` gains its edge when `b.py` starts defining it, without
`a.py` changing, and loses it when the definition goes.

**Hub edges (K2 section 3).** `write_repo_edges(hub)` (from
`write_hub`, every run): the repo node's edges both ways are cleared
(`clear_edges_for_file(root, "")`), then `dep` repo -> `dep \0 <name>`
for each declared dependency (once per name), and `depends` repo ->
repo, both directions, against every other hub: this repo's dependency
equals that one's `package`, or the reverse (names `manifests::
normalize`d: case, `_` / `.` as `-`). `edges_in(repo node, DEPENDS)`
lists who depends on a repo; `depends_edges()` every one.

## The neighbourhood (K3, `neighbourhood.rs`)

`Index::neighbourhood(query, &NeighbourhoodOpts { top_k: 8, uses_cap: 8,
note_k: 6, repo })` embeds **once** and uses the vector for both the code
(`search_where_vec`, the hybrid search over a vector already embedded;
`repo` = a canonical root, compared exactly) and the notes. Then:

- `symbols`: per hit, the symbols of its file whose lines the chunk
  holds whole, or the one it names (`Hit.symbol`), deduped.
- `uses`: `edges_out` / `edges_in` (`USES`) per symbol, `uses_cap` each
  way, deduped.
- Rank: a hit (and so its symbols, which follow their hit's order) gets
  `EDGE_BONUS` (+0.01; a few ranks - fused scores top out near 0.033) over its fused score when one of its symbols has
  a `uses` edge to another hit's symbol (`edge_bonus`); stable sort, so
  ties keep the index's order. `Hit.fused` itself is not changed.
- `linked`: `notes/code_links` rows (`code_link_rows`, the `_gen` row
  skipped) for each symbol, then each hit's file (`code_links::lookup`).
- `notes` (`notes_near`): the vector search over `notes/items`
  (`NOTES_TABLE`, the payload's `title` / `body_md` / `tags`) fused with
  `fts_notes` (`search_any` on `text_terms(query)`, payloads read by id
  from the KV side of the vector table) by `hybrid::rrf` - the code
  search's fusion, now generic (`rrf(lists, merge)`) - `note_k` of
  them; then every linked note not among them (read by id, score 0);
  a linked decision gets `LINKED_DECISION_BONUS` (+0.30); sorted by
  score. `decision` = tag `decision` or title `Decision: ...` (any
  case, `is_decision`); `snippet` = the `## Decision` section (first
  400 chars, `...` when cut) of a decision, else the body's first three
  non-empty lines that are not headings (headings only when there is
nothing else; `note_snippet`). A store with no notes, no text
  index or notes at another dimension gives none, never an error.
- `hubs`: `hub(root)` of each distinct root in `hits`.

`pack(budget)` (0 = no cap) lays out the candidates in order, each
section's tokens (`est_tokens(header) + est_tokens(body) + 2`) counted
before it goes in, and stops at the first that would pass the budget
(`left_out` = the rest): linked decision notes (`--- note: T (decision,
linked) ---`), other decision notes (`(decision)`), linked plain notes
(`(linked)`; a linked note that could not be read: its `links
<target>` line), other notes, one `--- definitions ---` section (a
signature line per symbol, `def find(self, uid)  api/app/users.py:4`),
each hub (`--- repo: name ---`: package, entry points, depends on,
layout), then the chunks (`--- repo/path:start-end  kind qualname ---`,
cut at `MAX_CHUNK_LINES` 60 with `... (N more lines)`). Within each kind
the order is `notes` / `hits`' order, so `with_hits(ranked)` (the chat's
recency blend) steers the chunks. `per_repo` counts the chunk sections
per repo name (the egress line); `Packed::text()` / `summary()`.
Each `Section` carries `anchor: Option<Anchor { repo_root, path, line,
symbol }>` (the search modal's `Enter` / `w`): a chunk's hit (its
`start_line`, `Hit.symbol`), the signature section's first symbol (its
`start`, qualname), a hub's first dep manifest else first entry point
(line 1; empty path when it has neither); `None` for a note.
`#[serde(skip)]`, so `kg neighbourhood --json`'s `packed` keeps
`{kind, header, body, tokens}` (test
`sections_carry_anchors_and_retain_hits_prunes_the_rest`, and the CLI's
`neighbourhood_and_why_over_a_fixture`).
`with_hits(hits)` replaces the hits and re-derives **nothing**;
`retain_hits(keep, limit)` filters them (in order, at most `limit`) and
drops what only the dropped hits brought - symbols no kept chunk holds
whole or names, `uses` edges touching no kept symbol, `linked` rows into
dropped code, hubs of repos no kept hit is in - keeping the notes near
the query (the search modal's root / include / exclude filters).
`to_json` (the CLI's `--json`): hits
(with `symbol_lines`), symbols, uses as `{src: {repo, path, qualname},
kind, dst, w}`, linked, notes, hubs, provenance; scores rounded to four
decimals (`round4`: an `f32` widened prints 17 digits that do not parse
back equal).

`Index::why(sym, 5, 8)` (`why.rs`): `decisions` = the code-link rows
for the symbol then its file (`NoteRef.symbol` empty for a file link),
`notes` = `fts_notes` `search` on the symbol's name, the linked ones
left out, `used_by` / `uses` = the `USES` edges in / out. kludge-core's
`kg_cmd::why_card` adds `git log -S` and draws the card - for `kludge kg
why` and the chat's `!why` alike.
`Index::why_file(root, rel, symbols, 5, 8)`: `decisions` = the links on
each symbol (in order; `symbol` = its qualname) then on the file
(`symbol` empty), one per (note, line); `term` = the file stem, `notes`
= `fts_notes` `search(term)` minus the linked; `used_by` = the `USES`
edges arriving at any of its symbols from another file, `uses` = the
edges leaving them; each list heaviest first, capped.
`kg_cmd::why_file_card` adds `git log -- <rel>`.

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
- `hybrid::tests::a_method_inside_a_short_class_is_found_by_name`
  (K2 1a); `edges::tests::a_new_symbol_gets_edges_from_unchanged_files`,
  `many_new_names_re_run_every_file` (K2 1b);
  `manifests::tests` (one per format); `hub::tests` (entry points per
  language, layout, `watch_targets`);
  `index::root_tests::a_run_writes_the_hub_and_dep_edges`,
  `stale_roots_over_an_old_a_current_and_an_empty_store`,
  `a_50_meta_gets_its_hub_facts_without_a_re_cut` (K2).
- `index::root_tests`: the moved 4.x tests (second root keeps the
  first's chunks, symlinked roots, exclusions), `a_4x_index_needs_a_rebuild_and_one_run_re_cuts_it`,
  `index_all_runs_each_root_and_all_roots_adds_the_configured_ones`,
  `symbols_are_stored_per_file_and_looked_up_exactly_then_by_prefix`,
  `clear_empties_the_chunks_symbols_edges_and_text`;
  `hit_label_tests::a_hit_labels_its_symbol_and_location`.
- `embedder::tests`, `walk::tests`.
- K3: `neighbourhood::tests::the_neighbourhood_of_a_question_over_two_repos_and_three_notes`
  (two repos, three notes - a decision linked to `UserRepo.find`, an
  unlinked decision, a plain note - written as the Notes tab writes
  them: the method's symbol, its `uses` edge, the linked note first in
  `pack(2000)`, both hubs, `pack(300)` without chunks and `left out`,
  `per_repo`, `provenance`, `links`, `to_json` round trip, the `repo`
  filter), `decisions_and_snippets`, `the_edge_bonus_needs_an_edge_to_another_hit`,
  `pack_is_cheapest_first_and_stops_at_the_budget`;
  `why::tests::why_lists_the_linking_and_naming_notes_and_the_edges`,
  `why_file_lists_the_links_the_naming_notes_and_the_outside_edges`;
  `hybrid::tests::a_method_inside_a_short_class_is_found_by_name` also
  checks `symbol_lines` / `location()` (6c).
- Ignored probes `probe::probe_index_and_search_50k_lines` and
  `probe::probe_neighbourhood` (K3)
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

## Probe numbers (K2, 5.1)

The same fixture, release, `HashEmbedder` (before = 5.0.2's code with
the same probe lines):

| What | Before | After |
| --- | --- | --- |
| Index run | 1,290 ms | 1,302 ms |
| Re-index, nothing changed | 3 ms | 3 ms |
| Incremental, one new symbol 100 unchanged files name (`class Optional`) | 6 ms, 0 edges (the K1 gap) | 140 ms, 4,713 edges re-written, `svc_0.py -> Optional` present |
| Incremental, one new symbol nothing names | 6 ms | 8 ms |
| Hub (manifests, row, edges) | - | 181 us first run, 162 us no-change run |
| Upgrade pass 5 -> 6 (one root, no re-cut, each file read once) | - | 51 ms, stale after: 0 |
| Search, 20 queries | hybrid median 2.17 ms | 2.35 ms |

## Rules for working here

- Every run of a root holds that root's lock; the `roots` list has its
  own. Locks: `unwrap_or_else(|e| e.into_inner())`.
- `search*` and `index*` block on the embedder: a worker thread or
  `spawn_blocking`, never a runtime thread, the session loop or the
  chat lock.
- A new table goes in `INDEX_TABLES` (and so in `clear` and `kludge db
  clear-index`).
- A change to what a run stores bumps `INDEX_VERSION`; the server's
  upgrade pass converts every store on its first start. Never ask the
  user for `!index --reset`.
- Nothing here names the 3.x store.

## Probe numbers (K3, 5.2)

The same fixture plus 200 notes (every tenth a decision, 20 linked
through `notes/code_links`), release, `HashEmbedder`, 20 queries,
default opts (top_k 8, uses_cap 8, note_k 6):

| What | Result |
| --- | --- |
| Hybrid search median (`probe_index_and_search_50k_lines`) | 2.46 ms before, 2.20 ms after |
| `neighbourhood` build median / max | 3.55 ms / 6.44 ms (plain search beside it: 2.71 ms) |
| `pack` median | 0.016 ms |
| Tokens, `pack(2000)` median / max | 1,626 / 1,916 |
| Tokens, `pack(4000)` median / max | 1,626 / 2,001 |
| Per query (mean) | 7.7 symbols, 15.2 `uses` edges, 6 notes, 0.2 linked |

## Probe numbers (a run cut short, 8.2)

`probe_index_and_search_50k_lines` (`recovery_probe`), the K1 fixture,
release, `HashEmbedder` (the probe's store is keyed with the test key
outright, so the release probe opens it since 7.0):

| What | Before | After |
| --- | --- | --- |
| First index | 2,298 ms | 2,270-2,288 ms (its sweep included) |
| Re-index, nothing changed | 4 ms | 5 ms (the marker's put and delete) |
| Upgrade pass 5 -> current | 58 ms | 129-138 ms (+ the sweep) |
| Conversion 7 -> 8 (nothing re-cut, sweep of 4,882 chunks) | - | 78 ms |
| Redo after a run cut short (sweep + every file's edge pass, 6,085 edges) | - | 446-456 ms |
| `audit_root` | - | 64 ms |
| Hybrid search median, 20 queries | 2.66 ms | 2.52-2.61 ms |

## Only the necessary work, no noise (8.3)

- **Content hash.** `FileMeta::hash` = sha256 of the bytes a file was
  cut from. A file whose mtime moved is read; when its hash equals the
  stored one (and `v` is current) only the mtime is updated - no re-cut,
  no embed (`IndexStats::files_same_content`). A meta with no hash (8.2)
  is not re-embedded to fill it: the converting run reads each file once
  and fills it. It only helps while the bytes equal **the last indexed**
  ones: a branch switched and back with no run between costs nothing; with
  a run on the other branch, coming back re-embeds those files (keeping
  old vectors would need a vector read by id, which `VectorStore` lacks).
- **Content verdicts.** `RepoMeta::skipped` (path -> `{ mtime, why:
  binary | generated }`): a binary or generated file is not read again
  while its mtime holds, and still counted.
- **Exclusions.** `walk_root`: `.gitignore` (with `respect_gitignore`),
  then `Excludes::for_index(root, [coder.index] exclude, [search]
  exclude)` = `kludge_config::INDEX_DEFAULT_EXCLUDES`, then the two
  config lists, then `.kludge/search-ignore` - one gitignore, so a later
  `!pattern` re-includes an earlier default. Applied in `filter_entry`,
  so an excluded directory is never descended (before, `[coder.index]
  exclude` - `.git/`, `node_modules/` - was a prefix match per walked
  file, and the dir map listed `.git/` objects). The counts come from
  the filter (`excluded_dirs`, `excluded_files`); `.gitignore`d entries
  never reach it and are not counted.
- **Generated files** (`looks_generated`): a line over
  `GENERATED_LONGEST_LINE` (2,000) chars, or, from `GENERATED_MIN_BYTES`
  (1 KB), an average over `GENERATED_AVERAGE_LINE` (300); `.md` /
  `.markdown` / `.mdx` / `.rst` / `.txt` / `.adoc` / `.org` never (a
  paragraph per line). On this repo it flags only `docs/slm/*.jsonl`.
- **Counts.** `IndexStats::skipped: SkipCounts { excluded_dirs,
  excluded_files, too_large, binary, secret, generated, unreadable }`,
  `files_skipped` = `SkipCounts::files()`; `SkipCounts::line()` /
  `IndexStats::kept_out_note()` (` | kept out: ...`) for the chat's
  lines, `kludge kg index` (`kept out:` line; `--json` `skipped`) and the
  server log. `KgIndexStats` carries them (protocol 24).
- **HEAD.** `RepoMeta::head` = `hub::git_head(root)` after each run
  (read from the git files, no process); nothing reads it yet - it is
  there so a git change list can be weighed again.
- **A git change list was measured and not adopted**
  (`probe::probe_walk_vs_git`, release, `HashEmbedder`; candidates =
  `git diff --name-only -z <head> HEAD` + `git status --porcelain=v1 -z
  --untracked-files=all`, `--no-optional-locks`):

  | Repo | Run | Whole run | walk + stat | git diff + status | Run with git (est.) |
  | --- | --- | --- | --- | --- | --- |
  | this repo (clone, 665 files walked) | no change | 25.4 ms | 11.4 ms | 78.2 ms | ~92 ms |
  | this repo | 5 files changed | 771 ms | 6.2 ms | 84.8 ms | ~850 ms |
  | synthetic, 20,001 files | no change | 685 ms | 386 ms | 110 ms | ~409 ms (0.60x) |
  | synthetic, 20,001 files | 5 files changed | 1,231 ms | 209 ms | 129 ms | ~1,151 ms (0.94x) |

  Git loses on a repo the owner's size (two process spawns cost more than
  walking 665 files) and wins under 2x on 20k files; the rest of a
  no-change run there (~300 ms) is the meta's JSON and the hub, which a
  change list would not touch.
- **Tests** (`index::noise_tests`): `a_touched_file_with_the_same_bytes_is_not_re_embedded`,
  `a_branch_switch_and_back_embeds_nothing`,
  `the_default_exclusions_keep_each_class_out`,
  `looks_generated_takes_a_long_line_or_long_lines_but_never_prose`,
  `the_stats_count_each_reason`, `a_bang_re_includes_a_default`,
  `the_version_9_conversion_drops_a_lock_files_chunks_and_embeds_nothing_else`;
  `walk::tests::the_index_defaults_apply_and_a_later_bang_re_includes`;
  `hub::tests::git_head_reads_the_loose_ref_the_packed_one_or_a_detached_head`.

## Probe numbers (8.3)

`probe_content_hash_and_conversion` (the K1 fixture plus noise an 8.2
walk let in - two lock files, a minified bundle, 20 vendored and 20
`.venv` files -, release, embeds counted):

| What | Result |
| --- | --- |
| First index, the noise in (8.2's walk) | 3,850 ms, 292 files, 6,072 embeds |
| Conversion 8 -> 9 | 1,011 ms, 1,192 chunks removed, **0 embeds** |
| Re-index, nothing changed | 5.6 ms, 0 embeds |
| 50 files switched away and back, no run between | 16 ms, **0 embeds** (8.2: every one re-cut, 976 embeds) |
| 50 files switched away, a run | 892 ms, 976 embeds |
| ... and back, a run | 855 ms, 976 embeds (the hash matches the last indexed bytes only) |

`probe_index_and_search_50k_lines`, before (8.2.1) / after, the same
machine (other builds running beside it: +-20%):

| What | Before | After |
| --- | --- | --- |
| First index | 2,556 ms | 2,341-2,498 ms |
| Re-index, nothing changed | 5 ms | 5-6 ms |
| Upgrade pass 5 -> current | 186 ms | 153-180 ms |
| Conversion 7 -> current (sweep) | 135 ms | 100 ms |
| Hybrid search median, 20 queries | 2.44 ms | 2.46-2.54 ms |
