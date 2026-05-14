# kludge-storage — KV + vector traits, LanceDB backend

All persistence flows through two traits:

- **`KvStore`** — byte-level KV API with a `tables()` discovery
  method. Tables are namespaced (`http/collections`,
  `chat/transcripts`, `editor/workspaces`, `editor/breakpoints`,
  `coder/index/meta`).
- **`VectorStore`** — `ensure_vector_table(name, dim)` + `upsert` /
  `delete` / `search(embedding, k)` / `list` / `count` / `clear`.
  One schema: `(id Utf8, embedding FixedSizeList<Float32, dim>,
  payload_json Utf8)`. v1 keeps the payload as opaque JSON — typed
  columns are a v2 concern.

The live backend is `LanceStore` at `~/.kludge/lance/` (override via
`KLUDGE_LANCE_PATH`). The legacy `SledStore` is kept around purely
so `kludge migrate-sled` can read existing `~/.kludge/db/` and copy
each tree's rows into Lance. No live TUI code touches sled — drop
the crate from `kludge-storage`'s deps once you're confident no
users need the migrator any more.

## Storage trait surface is sync

…even though LanceDB is async-first. The Lance backend holds a
tokio `Handle` and `block_on`s internally on every call — keeps the
editor / HTTP / DB call sites untouched at the sync/async boundary.

## LanceDB table name sanitization

LanceDB table names use `/` for hierarchy (e.g. `coder/index/chunks`)
but Lance only allows `[A-Za-z0-9_\-\.]` in identifiers. The
`LanceStore` impl sanitizes `/ → __sep__` on every name boundary and
reverses it in `tables()`, so consumers see the original names. If
you ever browse the on-disk `~/.kludge/lance/` directly, that's why
the `.lance` dirs are spelled `coder__sep__index__sep__chunks.lance`.

## Persistence-table namespacing

Tables are owned by the tab that uses them:
- `http/collections`, `http/history`, `http/envs`
- `chat/transcripts`
- `editor/workspaces`, `editor/breakpoints`
- `coder/index/chunks` (vector), `coder/index/meta`
- `notes/items` (vector)

The DB tab discovers these via `KvStore::tables()` so anything new
shows up automatically.

## Adding dependencies

When adding a dep that the LanceDB-via-arrow stack already pulls in
(anything in the `arrow-*` / `tokio` / `serde` families), check the
version actually used by lancedb first — mismatched arrow versions
silently break `Scannable` blanket impls.
