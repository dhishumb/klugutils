# Repository indexing (`!index` / `!search` / `kludge kg`)

kludge keeps a code index over the roots you index. The chat, the coder
loop, the search modal and the Notes tab pull relevant code from it. Every
file is scanned for its **symbols** (functions, methods, classes, structs,
stages, tables...), cut into **item-shaped chunks** (one per declaration),
searched by a **hybrid** of vectors, full text and exact symbol names, and
linked by **`uses` edges** between symbols. It all lives in the one store,
`~/.kludge/kludge.db`.

## Index a project

You want kludge to know your code.

1. In the chat (`<leader> i`), type `!index`. It indexes the session's
   directory on a worker and reports per root: files, chunks, symbols,
   edges.
2. Search with `!search ChatPane`: hybrid hits print to the transcript as
   `score  repo/path:start-end  kind qualname`.
3. From a shell, `kludge kg index` and `kludge kg search "where is
   load_user"` do the same.

It needs an embedder: the bundled model (`kludge fetch-models`, or `kludge
init`) or whatever `[router.embeddings]` names. Without one, `kludge kg
index` reports that vectors are unavailable and full-text search still
works.

## Index automatically

The Editor indexes a project (a folder with `.git`, `.kludge`, `.hg` or
`.svn`) the first time you open a file in it, unless `[coder] auto_index =
false`; a file outside any project is never indexed. The server
re-indexes a root whose branch moved (`[coder.index] watch_git`, checked
every 30 seconds) and upgrades an index an older kludge wrote, by itself,
in the background. The status row shows an `index:` line while it works.

## Index several repos

`!index <path>` indexes another folder. `!index --all` (or `kludge kg
index --all`) covers every indexed root plus `[coder.index] roots`:

```toml
[coder.index]
roots = ["~/src/api", "~/src/web"]
```

`!index --reset` empties the index first, then indexes. Indexing is
incremental: only files whose bytes changed are re-scanned and
re-embedded, and a deleted file's chunks go with it. `kludge db
clear-index` empties every index table.

## Commands

| Command | Effect |
| --- | --- |
| `!index [path\|--all] [--reset]` | Index in the chat |
| `!search <query>` | Top `[coder] top_k` hybrid hits |
| `!tree` | The directory map the last index run captured |
| `kludge kg search <query\|-> [--repo <root>] [--k n] [--json]` | The same search from the shell; `--k` defaults to 10 |
| `kludge kg symbol <name\|path#name\|->` | Where a symbol is declared: exact qualname, else name, else prefix |
| `kludge kg show <name\|repo:path#symbol\|-> [--notes]` | Its source, exactly the indexed lines |
| `kludge kg neighbourhood <text> [--budget n]` | What the graph knows around a question, packed to a token budget |
| `kludge kg why <symbol>` | Linking notes, naming notes, uses, recent commits |
| `kludge kg index [<path>\|--all] [--reset]` | Index from the shell (through the server when one runs) |
| `kludge kg roots` / `hub [<root>\|--all]` / `deps` / `links <repo:path#symbol>` | Roots, a repo's hub, `depends` edges, the notes linking a symbol |

`kludge kg --help` lists every verb. All take `--json`. `-` reads the
query from stdin. Search, symbol and roots read the store directly and
embed in the CLI process.

## Search from the shell and from chat

`kludge kg search <query>` searches from a shell (`--repo` keeps one
root's hits, `--k` sets how many, `--json` prints JSON) and `!search` from
the chat.

Search fuses a vector list and a full-text list (BM25) by reciprocal rank
and lifts the chunks of a symbol the query names exactly, so a query with
`load_user` puts its definition first.

When the vector half fails (the embedder is down, the model is missing, a
table is being re-embedded), the full-text and name halves still answer and
one stderr line says so: `kludge: vectors unavailable: <reason>; text
matches only` (exit 0). While the server re-embeds the index for a new
model, results may be partial and a line says so.

## Symbols

A line-oriented scanner per language records each declaration's name,
qualname (`UserRepo.find`), kind, line range (doc comment included),
signature and doc.

| Language | Declarations |
| --- | --- |
| Python | `def` / `async def` (method under a class), `class`, module-level ALL_CAPS constants |
| TypeScript / JavaScript | `function`, `class`, `interface`, `type X =`, `enum`, exported arrow / function constants, class methods, `module.exports.x =` |
| Rust | `fn` (method under `impl`), `struct`, `enum`, `trait`, `impl X (for Y)`, `type`, `const` / `static`, `mod`, `macro_rules!` |
| Go | `func (recv)? Name`, `type Name struct / interface / ...` |
| Groovy / Jenkinsfile | `def name(`, `class`, `stage('name')` |
| Shell | `name() {`, `function name` |
| SQL | `create [or replace] table / view / function / procedure / index name` |

## Chunks

One chunk per top-level symbol, its doc included. A symbol longer than
`chunk_lines` (80) becomes a header chunk plus one chunk per member, and a
long member splits into overlapping windows. Lines no symbol covers
(imports, config files, markdown, unknown languages) become windows. What
is embedded carries the path and the symbol's signature, so a query that
names the file or the symbol lands near it.

## `uses` edges

After a run, each changed file's identifiers are matched against the
symbols of the same repo by name. Each occurrence adds to a counted `uses`
edge from the enclosing symbol to the target. `kludge kg why`, `!why`, `kludge
kg neighbourhood` and the chat's RAG read them.

## RAG for chat turns

You ask the chat about your code. A turn routed to a `help`-role agent
that is not the local model gets the code graph around it: the best
`[chat] rag_top_k` (3) hits, the notes linking their definitions (decision
notes first), a signature line per definition, each repo's layout, then
the chunks. It is packed cheapest first and stops before the section that
would pass `[chat] rag_budget_tokens` (2000, estimated at characters / 3.5;
`0` = no cap). A local agent gets it when `[router.local] chat_rag_tokens`
is above 0. To skip it for one turn, send `!<agent> !norag <prompt>`. A
turn where it found nothing says `rag: skipped - <reason>`. `!design` and
`!agent` pack the same way to their own budgets
([chat.md](chat.md#the-code-graph-in-the-chat)).

## Directory map

Every index run captures a sorted list of the walked files. `!tree` prints
it, capped by `[coder.index] max_dir_map_chat_lines` (1000; 0 = all). The
`!agent` planner gets the target repo's hub instead (package, entry
points, top-level entries), capped by `max_dir_map_lines` (150; 0 = all).

## What gets indexed

The walker respects `.gitignore`, skips binaries, files over
`max_file_bytes` (1 MB), secret files (`.env`, keys, `*password*`...),
generated files (very long lines) and the exclusions below. The exclusions
are one gitignore, read in this order, so a later `!pattern` re-includes
an earlier one:

1. the built-in list: lock files (`*.lock`, `package-lock.json`,
   `pnpm-lock.yaml`, `go.sum`...), minified files and bundles (`*.min.js`,
   `*.min.css`, `*.bundle.js`, `*.chunk.js`, `*.map`), `vendor/`,
   `third_party/`, Python environments and caches (`.venv/`, `venv/`,
   `__pycache__/`, `.mypy_cache/`...), coverage and web build output
   (`coverage/`, `.next/`, `.nuxt/`...), `__snapshots__/`, `.idea/`,
   `.vscode/`, `.terraform/`, `.gradle/`, `target/`, `node_modules/`,
   `.git/`, `dist/`, `build/`, `.kludge/`;
2. `[coder.index] exclude`;
3. `[search] exclude`;
4. the root's `.kludge/search-ignore`.

To index something the built-in list leaves out, re-include it:
`exclude = ["!vendor/"]` under `[coder.index]`, or a `!vendor/` line in
the repo's `.kludge/search-ignore`. `kludge kg index` ends a root's line
with what it kept out (`excluded 2 dirs + 5 files, 1 too large, 3
binary...`).

## Tuning

```toml
[coder]
top_k      = 6      # hits for the planner and !search
step_top_k = 3      # hits per !agent step
plan_budget_tokens = 2500
step_budget_tokens = 1500

[coder.index]
chunk_lines            = 80
chunk_overlap          = 16
respect_gitignore      = true
max_file_bytes         = 1000000
exclude                = ["target/", "node_modules/", ".git/", "dist/", "build/", ".kludge/"]
max_dir_map_lines      = 150
max_dir_map_chat_lines = 1000
roots                  = []
watch_git              = true

[chat]
rag_top_k         = 3
rag_budget_tokens = 2000
design_budget_tokens      = 4000   # !design's pack
why_explain_budget_tokens = 2000   # !why --explain's pack
```

Every setting is in [config.md](config.md#coder).

## Embedding model

The index uses the one embedder, `[router.embeddings]`. When you change
the model, kludge re-embeds the index by itself in the background and
`kludge server status` shows the progress; nothing to run. Check it with
`kludge embeddings check`. See
[config.md](config.md#changing-the-embedding-model).

## What this enables

- The `!agent` planner and per-step coder retrieve with the hybrid
  search.
- The Notes tab's Related section shows the code chunks nearest a note.
- The search modal's Vector, RAG and Ask modes ([search.md](search.md)).
- `kludge kg` for scripts, and `kludge ask "<question>"` for a one-shot
  answer over the code, notes and HTTP history, secrets masked.
