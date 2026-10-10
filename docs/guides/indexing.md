# Repository indexing (`!index` / `!search`)

kludge ships a small RAG index over the active repo so the coding-agent
layer can pull in relevant code as context. Embedded chunks live in
the `coder/index/chunks` vector table of the store (`~/.kludge/kludge.db`);
the cosine search is sqlite-vec's exact KNN over that table (no
separate HNSW blob to build or keep warm).

## Quick start

```sh
ollama serve &
ollama pull nomic-embed-text   # default embedding model
cargo run                       # in your terminal, not the sandbox

# inside kludge, focus chat (i):
!index            # walks the repo from cwd; reports stats
!search ChatPane  # top-k cosine hits printed to the transcript
```

If the very first `!index` hangs, ollama isn't running or the model
isn't pulled. Watch the chat for `embed failed for <path>: …` errors.

## Commands

| Command                          | Effect                                                         |
| -------------------------------- | -------------------------------------------------------------- |
| `!index`                         | Walk the current working directory, embed changed files, capture a directory map, report stats. |
| `!index <path>`                  | Walk an explicit path instead of cwd.                          |
| `!index --reset`                 | Drop every stored chunk and meta, then walk + embed from scratch. |
| `!search <query>`                | Top-`coder.top_k` cosine hits as `score path:start-end first-line`. |
| `!tree`                          | Print the directory map captured by the last `!index`.         |

`!index` is **incremental** — it tracks each file's mtime in the
`coder/index/meta` KV table and only re-embeds changed files. Files
that vanish between runs have their chunks dropped automatically.

## Directory map

Alongside the embedded chunks, every `!index` run captures a sorted
list of every walked file (binaries / oversized files / excluded paths
included — the goal is structural completeness, not retrieval). The
map persists under the `dir_map` key in the `coder/index/meta` tree
and feeds two consumers:

- **`!tree`** in chat — pretty-prints the captured map. Truncated by
  `[coder.index] max_dir_map_chat_lines` (default 1000; 0 = unlimited).
- **The planner prompt** in `!agent` runs — the planner sees the
  layout under a `[repo layout — captured by !index]` section so it
  can reason about file organization, not just embeddings. Capped by
  `[coder.index] max_dir_map_lines` (default 0 = unlimited).

## What gets indexed

By default the walker:

- Respects `.gitignore` / `.git/info/exclude` / global gitignore (via
  the `ignore` crate).
- Skips binaries (NUL byte detection).
- Skips files larger than `coder.index.max_file_bytes` (default 1 MB).
- Skips paths matching `coder.index.exclude` (default: `target/`,
  `node_modules/`, `.git/`, `dist/`, `build/`, `.kludge/`).

The index is **per-repo**: each indexed chunk records its absolute
repo_root, so running `!index` in a different repo doesn't clobber the
previous one. They share the same store but live under
different keys.

## Tuning

Everything sits under `[coder.index]` in the `config` document (`kludge config edit`):

```toml
[coder.index]
chunk_lines            = 80      # window size in lines
chunk_overlap          = 16      # overlap between adjacent windows
respect_gitignore      = true
max_file_bytes         = 1000000
exclude                = ["target/", "node_modules/", ".git/", "dist/", "build/", ".kludge/"]
# Cap on directory-map lines sent to the planner. 0 = unlimited (default).
max_dir_map_lines      = 0
# Cap on directory-map lines printed by !tree. 0 = unlimited.
max_dir_map_chat_lines = 1000
```

Smaller windows → more, finer-grained chunks (better local recall,
slower index, more embedding calls). Bigger windows → coarser hits.
The defaults are tuned for codebases; bump `chunk_lines` if you're
indexing prose.

## Where it lives on disk

| Table                              | What                                                  |
| ---------------------------------- | ----------------------------------------------------- |
| `coder/index/chunks` (vector)      | One row per chunk: id + embedding (FixedSizeList) + payload_json (path · line range · snippet · repo_root · indexed_at). |
| `coder/index/meta` (KV)            | Per-file mtime + chunk-ID list (`repo_meta` key) and the persisted directory map (`dir_map` key). |

Tables inside the same store used by the rest of kludge
(`~/.kludge/kludge.db` by default; override with `KLUDGE_DB_PATH=…`).

To poke at any of these from inside kludge without leaving the app,
jump to **the DB view** (Notes tab, then `L`) — read-only store browser with inline
vector search.

## Embedding model

Reuses the `[router.embeddings]` config from the chat router, so
indexing and routing share one Ollama client + model. Default is
`nomic-embed-text`. Pull whichever model you prefer:

```sh
ollama pull nomic-embed-text     # 137M, fast, decent code recall
ollama pull mxbai-embed-large    # 335M, better recall, slower
```

If you change models, run `!index --reset` so dimensions match (cosine
across mismatched dims is meaningless).

## Performance notes

- `!index` issues one HTTP call to ollama per chunk, sequentially. On a
  ~500-file Rust repo expect 1–3 minutes for a full re-embed and
  near-instant runs after that (mtime-driven).
- `!search` is an exact cosine search in sqlite-vec — no separate
  index build step is needed. Embeddings are upserted into the
  `coder/index/chunks` table; measured at 10,000 chunks of 384
  dimensions in a few milliseconds per query (see the 4.0 CHANGELOG).
- Mixing embedding models corrupts the table (cosine across
  mismatched dimensions is meaningless). Run `!index --reset` after
  switching models so the table is rebuilt from scratch.

## Multi-hop retrieval

`!agent` runs go through `Index::search_multihop` (opt-out via
`[coder] multihop_retrieval = false`). After the first vector
search, kludge mines declared symbols from the top hits, re-embeds
`<query> <symbol …>` (cap 6 symbols), and merges the two result
sets by `(path, line range)` keeping the higher score on
collisions. Plain `!search` stays single-hop. See
[`coder.md`](coder.md) for details.

## What this enables

The index is the foundation for the rest of the coding-agent layer:

- The decomposer (Phase D) retrieves top-k relevant chunks before
  asking the planner role to break down your utterance.
- The per-step coder (Phase E) re-retrieves a focused set against the
  step's intent + target files.
- Anyone can point `!search` at it directly to find code without
  leaving the chat.

See [`docs/CODER.md`](../CODER.md) for the full plan.
