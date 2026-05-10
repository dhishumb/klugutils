# Repository indexing (`!index` / `!search`)

kludge ships a small RAG index over the active repo so the coding-agent
layer can pull in relevant code as context. Embeddings persist in a
sled tree; lookups go through an embedded HNSW index
(`instant-distance`), with brute-force cosine as a fallback when the
HNSW blob is missing or its embedding dimension doesn't match the
current model.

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

`!index` is **incremental** — it tracks each file's mtime in a sled
side-tree and only re-embeds changed files. Files that vanish between
runs have their chunks dropped automatically.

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
previous one. They share the same sled DB but live under different
keys.

## Tuning

Everything sits under `[coder.index]` in `~/.kludge/config.toml`:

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

| Path                                 | What                                                  |
| ------------------------------------ | ----------------------------------------------------- |
| `~/.kludge/db/coder/index/chunks/`   | One JSON record per chunk (path, lines, content, embedding). |
| `~/.kludge/db/coder/index/meta/`     | Per-file mtime + chunk-ID list (incremental re-embed) and the persisted directory map (`dir_map` key). |
| `~/.kludge/db/coder/index/hnsw/`     | Bincoded HNSW blob built by `instant-distance`. Rebuilt at the end of every `!index` run when chunks change. |

Trees inside the same sled DB used by the rest of kludge. Override the
DB path with `KLUDGE_DB_PATH=…`.

To poke at any of these from inside kludge without leaving the app,
jump to **tab 5 (DB)** — read-only sled browser with inline vector
search.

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
- After embedding, `!index` rebuilds the HNSW from the current chunk
  set and writes it as a single blob. For tens of thousands of chunks
  this is fast; we'll incrementalise later if it bites.
- `!search` queries via HNSW (sub-linear) and falls back to brute-force
  cosine when the blob is missing or its dimension mismatches the
  query (e.g. you ran `ollama pull <different-embed-model>` without
  `!index --reset`). Run `!index --reset` after model swaps to keep
  things tidy.

## What this enables

The index is the foundation for the rest of the coding-agent layer:

- The decomposer (Phase D) retrieves top-k relevant chunks before
  asking the planner role to break down your utterance.
- The per-step coder (Phase E) re-retrieves a focused set against the
  step's intent + target files.
- Anyone can point `!search` at it directly to find code without
  leaving the chat.

See [`docs/CODER.md`](../CODER.md) for the full plan.
