# Repository indexing (`!index` / `!search` / `kludge kg`)

kludge keeps a code index over the roots you index so the chat, the
coding-agent layer, the search modal and the Notes tab can pull in the
relevant code. Since 5.0 it is more than embedded windows: every file is
scanned for its **symbols** (functions, methods, classes, structs,
stages, tables...), cut into **item-shaped chunks** (one per
declaration), searched by a **hybrid** of vectors, full text and exact
symbol names, and linked by **`uses` edges** between symbols. The code
lives in the `kludge-kg` crate; everything is rows in the one store
(`~/.kludge/kludge.db`).

## Quick start

```sh
ollama serve &
ollama pull nomic-embed-text   # default embedding model
kludge kg index                # this directory (through the server if one runs)
kludge kg search "where is load_user"
```

Or inside kludge, focus chat (`i`):

```
!index            # the session's cwd; reports files, chunks, symbols, edges
!search ChatPane  # hybrid hits printed to the transcript
```

If the very first index hangs, ollama isn't running or the model isn't
pulled. Watch the chat for `embed failed for <path>: ...` errors.

### Upgrading from 4.x: rebuild once

An index cut by 4.x has no symbols and no chunk text. It still answers
(over the old windows), and `!search` / `!index` / `kludge kg` say
`index from 4.x: run !index --reset (or kludge kg index --all)` until it
is rebuilt. `!index` on a root re-cuts that root once whatever its file
times; `kludge kg index --all` (or `!index --all`) does every root.

## Commands

| Command | Effect |
| --- | --- |
| `!index` | Index the session's cwd on a worker (the chat stays responsive), then report per root: files, chunks added / removed, symbols, edges. |
| `!index <path>` | An explicit path instead (relative to the session's cwd). |
| `!index --all` | Every root: the indexed ones, then `[coder.index] roots`. |
| `!index --reset` | Empty the index first (chunks, meta, symbols, names, edges, the full-text rows), then index. |
| `!search <query>` | Top `[coder] top_k` hybrid hits: `score  repo/path:start-end  kind qualname` (the chunk's first line when it is not a symbol). |
| `!tree` | The directory map captured by the last index run. |
| `kludge kg search <query> [--repo <root>] [--k n] [--json]` | The same search from the shell; `--repo` keeps one root's hits. |
| `kludge kg symbol <name\|path#name> [--repo <root>] [--json]` | Where a symbol is declared: exact qualname, else exact name, else a prefix. `path#name` narrows to files ending in `path`. |
| `kludge kg index [<path>\|--all] [--reset] [--json]` | Index from the shell. Through the running server when there is one (its shared index and resident model; `ClientMsg::KgIndex`), else in this process. Exit 1 when a root failed. |
| `kludge kg roots [--json]` | What `--all` covers: each root, `indexed` or `configured, not indexed yet`. |

`search`, `symbol` and `roots` open the store directly (SQLite in WAL
mode: they never wait on a running server) and embed in the CLI
process from `[router.embeddings]` - the bundled model loads there,
ollama is one request.

JSON shapes:

- `search`: `[{repo, path, start, end, symbol, kind, score, snippet}]`
  (`symbol` / `kind` null for a window).
- `symbol`: `[{repo, path, name, qualname, kind, start, end, signature, doc, depth}]`.
- `index`: `[{root, files_indexed, chunks_added, chunks_removed, symbols, edges, elapsed_ms}]`,
  `{root, error}` for a root that failed.
- `roots`: `[{root, indexed}]`.

Indexing is **incremental**: each file's mtime is kept in
`coder/index/meta`, and only changed files are re-scanned and
re-embedded. A deleted file's chunks, symbols and edges go with it.
`kludge db clear-index` empties every index table (`coder/index/*` and
`kg/*`).

## Symbols

A line-oriented scanner per language (regexes, one pass, nested one
level: a method under its class / impl / object) records each
declaration's name, qualname (`UserRepo.find`; `impl X for Y` for an
impl block; a repeated qualname in one file gets `#2`), kind, line range
(its doc comment and decorators included), signature (the declaration
up to `:` / `{` / `=`, at most 200 chars) and doc (at most 400 chars).

| Language | Declarations |
| --- | --- |
| Python | `def` / `async def` (method under a class), `class`, module-level ALL_CAPS constants |
| TypeScript / JavaScript | `function`, `class`, `interface`, `type X =`, `enum`, exported arrow / function constants, class methods (`async` / `static` / `get` / `set`), `module.exports.x =` |
| Rust | `fn` (method under `impl`), `struct`, `enum`, `trait`, `impl X (for Y)`, `type`, `const` / `static`, `mod`, `macro_rules!` |
| Go | `func (recv)? Name`, `type Name struct / interface / ...` |
| Groovy / Jenkinsfile | `def name(`, `class`, `stage('name')` (nested stages one level) |
| Shell | `name() {`, `function name` |
| SQL | `create [or replace] table / view / function / procedure / index [if not exists] name` |

Ends: brace languages match braces (strings and line comments skipped),
Python by indentation, shell functions by the closing `}` at column 0,
SQL statements by `;`; a symbol never runs past the next declaration at
its depth.

## Chunks

- One chunk per top-level symbol, its doc included.
- A top-level symbol longer than `chunk_lines` (80) becomes a header
  chunk (the declaration, its doc and whatever precedes its first
  member) plus one chunk per member, each tagged with the member's
  qualname; a member longer than `chunk_lines` splits into windows
  (`chunk_overlap` lines shared), all tagged with it.
- Lines no symbol covers (imports, module code, config files, markdown,
  unknown languages) become windows as before.

What is embedded carries a header - `repo/path | kind qualname
signature` for a symbol's chunk, `repo/path | lines s-e` for a window -
so a query that names the file or the symbol lands near it; the stored
chunk text has no header. Each chunk's text is also in the full-text
index `fts_kg_chunks` (path, symbol, content).

## Hybrid search

`Index::search(query, k)` (and `search_where` / `search_where_vec`, which
`Index::neighbourhood` - the chat's RAG and the search modal's RAG / Ask
views - starts from):

1. the vector list: cosine top `4k` (sqlite-vec's exact KNN);
2. the full-text list: `fts_kg_chunks` top `4k` (BM25; symbol 8, path
   2, content 1; `UserRepo.find` matches `UserRepo` and `find`);
3. reciprocal-rank fusion (`1 / (60 + rank)` summed over both lists);
4. the chunks of a symbol the query names exactly (an identifier of
   three or more characters, looked up in `kg/symbols` by qualname or
   name) get `+1.0`, so they come first;
5. the best `k`. A hit carries `score` (the cosine, for display; 0 for a
   hit only full text found), `fused` (what it is ordered by), `symbol`
   and `kind`.

Everything that lists hits keeps that order: the chat's RAG attachment
blends recency on top of the fused score, not the cosine, and the search
modal's root filter sorts by fused.

When the vector half fails - the embed (the embedder down, the bundled
model missing, a timeout) or the vector search itself (the chunks
another model wrote at another dimension, the table busy re-embedding,
any store error) - the full-text and exact-name halves still answer:
`kludge kg search` prints the text matches and exactly one line on
stderr,

```
kludge: vectors unavailable: <reason>; text matches only
```

e.g. `kludge: vectors unavailable: sqlite search: `coder/index/chunks`
holds 768-dim embeddings, the query has 384; text matches only` (exit
0; with `--json` every row carries `"vectors": false`; exit 1, with one
`kludge: search failed: <reason>` line and no error report, only when
nothing matched either). `kludge kg neighbourhood` and `kludge notes
search --related` (the full-text hits for any word of the query) print
the same line, and `!search`, `!agent`, `!design`, the chat's RAG (`rag:
vectors unavailable: ...`) and the search modal's RAG footer say it
without the `kludge: ` prefix.

While the server re-embeds the code index for a new model, `kludge kg
search` leads with `kludge: index: re-embedding (1/1 repos, 75/302
chunks) - results may be partial until it ends` - the line `kludge
server status` shows (both read the store's record of the rebuild). A help turn whose RAG
found nothing, failed, or fitted nothing gets one transcript line,
`rag: skipped - <reason>`, and still goes out.

`[coder] multihop_retrieval` is still read and ignored: the hybrid
search covers what the old symbol-mining second hop did, and
`search_multihop` is an alias of `search`.

## `uses` edges

After a run's files are scanned, every changed file's identifiers are
matched against the symbols of the same repo by name (a name with
several definitions is skipped; across repos only names unique in the
whole index and six characters or longer). Each occurrence adds to a
`uses` edge from the enclosing symbol (or the file) to the target,
counted. Rows go both ways in `kg/edges` (`out` and `in` prefixes) so
either direction is one prefix scan; a file's edges are replaced when it
is re-indexed. Edges *into* a new symbol from files that did not change
appear when those files next change. Nothing in 5.0 draws them yet; the
graph view and the neighbourhood retriever (K2 / K3) read them.

## Roots

`[coder.index] roots` lists roots `--all` covers besides the indexed
ones (absolute, `~/` allowed):

```toml
[coder.index]
roots = ["~/src/api", "~/src/web"]
```

A hit's `repo_root` is stored canonical (symlinks resolved), and every
comparison is by path components, so a symlinked or subfolder root
finds its chunks.

## RAG for chat turns

A turn routed to a `help` agent (ollama) gets the code graph around it
as an attachment (5.2): the best `[chat] rag_top_k` (3) hits and what
surrounds them - the notes linking their definitions (decision notes
first), one signature line per definition, each repo's layout, then
the chunks, each under a header `--- repo/path:start-end  kind qualname
---`. It is packed cheapest first and stops before the section that
would take it past `[chat] rag_budget_tokens` (2000, estimated as
characters / 3.5, the headers included; `0` = no cap) - so a long class
cannot crowd out the question in an 8k-token window. When not even the
first section fits, no attachment is sent. `!norag <prompt>` skips it
for one turn. `!design` and `!agent` pack the same way to their own
budgets (see [chat.md](chat.md#the-code-graph-in-the-chat)).

## Directory map

Every index run also captures a sorted list of every walked file
(binaries / oversized / generated files included; excluded paths are
never walked). It persists
under `dir_map` in `coder/index/meta` and feeds:

- **`!tree`** in chat - capped by `[coder.index] max_dir_map_chat_lines`
  (default 1000; 0 = unlimited).
The `!agent` planner no longer gets this tree (5.2): its `[repo
layout]` is the target repo's hub - package, entry points, the
top-level entries with their file counts - capped by `[coder.index]
max_dir_map_lines` (150; 0 = unlimited).

## What gets indexed

The walker respects `.gitignore` / `.git/info/exclude` / the global
gitignore, skips binaries (a NUL byte), files over
`[coder.index] max_file_bytes` (1 MB), secret files (`.env`, keys,
`*password*`...), generated files (a line over 2,000 characters, or -
1 KB and up - lines over 300 on average; markdown, rst and plain text
never count), and paths matching the exclusions. Those are one
gitignore, read in this order, so a later `!pattern` re-includes an
earlier one:

1. the built-in list: lock files (`*.lock`, `package-lock.json`,
   `npm-shrinkwrap.json`, `pnpm-lock.yaml`, `go.sum`...), `*.min.js`,
   `*.min.css`, `*.bundle.js`, `*.chunk.js`, `*.map`, `vendor/`,
   `third_party/`, `.venv/`, `venv/`, `.tox/`, `.nox/`, `__pycache__/`,
   `.mypy_cache/`, `.pytest_cache/`, `.ruff_cache/`,
   `.ipynb_checkpoints/`, `coverage/`, `htmlcov/`, `.nyc_output/`,
   `.next/`, `.nuxt/`, `.svelte-kit/`, `.parcel-cache/`, `.turbo/`,
   `__snapshots__/`, `.idea/`, `.vscode/`, `.terraform/`, `.gradle/`,
   `target/`, `node_modules/`, `.git/`, `dist/`, `build/`, `.kludge/`;
2. `[coder.index] exclude`;
3. `[search] exclude`;
4. the root's `.kludge/search-ignore`.

To index something the built-in list leaves out, re-include it:
`exclude = ["!vendor/"]` under `[coder.index]`, or a `!vendor/` line in
the repo's `.kludge/search-ignore` (that repo only). An excluded
directory is never descended.

A file whose mtime moved but whose bytes did not (a branch switched
and back, a rebase, a `touch`) is not re-cut or re-embedded: each
file's meta keeps the sha256 of what was cut. `kludge kg index` ends a
root's line with `kept out: excluded 2 dirs + 5 files, 1 too large, 3
binary, 1 secret, 2 generated` (`--json`: `skipped`), and the chat's
index lines with ` | kept out: ...`.

## Tuning

```toml
[coder]
top_k      = 6       # hits for the !agent planner (and !search)
step_top_k = 3       # hits per !agent step
plan_budget_tokens = 2500  # the planner's packed context
step_budget_tokens = 1500  # each step's

[coder.index]
chunk_lines            = 80
chunk_overlap          = 16
respect_gitignore      = true
max_file_bytes         = 1000000
exclude                = ["target/", "node_modules/", ".git/", "dist/", "build/", ".kludge/"]  # after the built-in list; "!x" re-includes
max_dir_map_lines      = 150
max_dir_map_chat_lines = 1000
roots                  = []

[chat]
rag_top_k         = 3
rag_budget_tokens = 2000
design_budget_tokens      = 4000   # !design's pack
why_explain_budget_tokens = 2000   # !why --explain's pack
```

## Where it lives in the store

| Table | What |
| --- | --- |
| `coder/index/chunks` (vector) | One row per chunk: id, embedding, payload (repo_root, path, line range, content, `symbol`, `kind`, indexed_at). Its text is in `fts_kg_chunks`. |
| `coder/index/meta` (KV) | Per root: each file's mtime, chunk ids and cut version; the indexed roots; the directory map. |
| `kg/symbols` (KV) | `repo \0 path \0 qualname` -> the symbol (JSON). Full-text indexed as `fts_kg_symbols` (name, qualname, signature, kind, repo). |
| `kg/names` (KV) | Exact-name lookup rows: `n \0 name \0 repo \0 path \0 qualname` and `q \0 qualname \0 ...` -> the kind. |
| `kg/edges` (KV) | `out \0 src \0 uses \0 dst` and `in \0 dst \0 uses \0 src` -> `{w, repo}`. |
| `kg/meta` (KV) | `index_version` (`5`) and one per root. |

The DB view (Notes tab, view `2`) browses all of them and runs a vector
search over the chunks (`v`), rows showing `kind qualname  path:start-end`.

## Embedding model

Reuses `[router.embeddings]` (one client, one model for routing,
indexing and search). Default `nomic-embed-text` on ollama:

```sh
ollama pull nomic-embed-text     # 137M, fast, decent code recall
ollama pull mxbai-embed-large    # 335M, better recall, slower
```

After switching models run `!index --reset` (or `kludge kg index --all
--reset`): cosine across mismatched dimensions is meaningless.

## Performance

Measured on a generated 50,680-line repo (250 files: 60% Python, 30%
TypeScript, 10% Rust / Jenkinsfile / shell), with a fake embedder so the
numbers are kludge's own cost:

| What | 5.0 |
| --- | --- |
| Symbol scan | 52-59 ms for 4,630 symbols |
| Chunks | 4,880 (the 4.x windows: 890) |
| Index run (scan, chunk, store, edges) | 1.4 s, 4,385 `uses` edges |
| Re-index with nothing changed | 3-4 ms |
| Hybrid search | median 2.3 ms (vector only: 0.45 ms) |
| 20 queries naming a symbol | the definition first in every one |

With a real embedder the chunks are smaller, so each embed is cheaper:
about 24 ms a chunk against 96 ms for the old windows, 5.5x the chunks
- about 1.4x the old full-index time. Re-runs stay mtime-driven.

## What this enables

- The `!agent` decomposer and per-step coder retrieve with the hybrid
  search (`top_k`, `step_top_k`).
- Notes' Related section shows the code chunks nearest a note, named by
  their symbol.
- The search modal's Vector view (`<leader> f`, `Tab`): plain cosine
  over every indexed root's chunks and every note, nearest first.
- The search modal's RAG and Ask views (`<leader> f`, `Tab`): the graph
  neighbourhood the chat would send, packed to a budget.
- `kludge kg` for scripts and other tools.
- `kludge ask "<question>"`: Ask from the shell - an answer over the
  same neighbourhood plus the HTTP history, secrets masked (see
  [keybindings](keybindings.md#ask-from-the-shell)).

See [`docs/CODER.md`](../CODER.md) for the coder plan and
`docs/plans/knowledge-graph-notes-and-code-rag.md` for where the graph
goes next.
