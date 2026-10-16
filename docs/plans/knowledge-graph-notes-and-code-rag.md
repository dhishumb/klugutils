# A knowledge graph over the notes and every work repo

Owner, 2026-10-15: "take a pass at the notes obsidian variant we built
along with adding RAG on the code bases we vectorize. i want them to
form a knowledge graph and eventually, as all my work repos are there,
help me make better code choices, design better solutions."

This is the recommendation. Nothing here is built; the slices at the
end are what to pick from.

## What exists (v4.8.0)

| Piece | Where | What it is today |
|---|---|---|
| Code index | `kludge-agents::Index`, `coder/index/chunks` (vec0, cosine) | Every indexed root in one table; a chunk is a **line window** (`chunk_lines`, overlap) with path / lines / snippet / `repo_root`; incremental by mtime; `!index`, `!search`, `!tree` |
| Retrieval | `Index::search`, `search_multihop`, `chat::rag_attachment` | One embed, exact KNN; multi-hop re-embeds the query with symbol names **regex-mined from the hits**; chat RAG blends in a file-mtime recency score (`[chat] rag_top_k`, `rag_recency_*`); `!agent` retrieves per step |
| Notes | `kludge-tab-notes`, `notes/items` (vec0 + FTS5) | `[[Title#Heading\|alias]]`, code links `[[file.rs#fn]]` resolved by a workspace walk + a declaration scan; backlinks per line; Related notes (embedding) and Related code (the index's chunks near the note); `G` graph = two levels of in / out links as a text tree; templates, daily note, trash, Obsidian vault sync both ways |
| Rules | `rules.toml`, `!rules`, `!lint` | Regex deny / require lints, `syn` AST lints for Rust; prepended to `!agent` prompts |
| Embedder | `[router.embeddings]` | ollama `nomic-embed-text` or the bundled ONNX model (`bge-small`), lazy, idle-unloaded |

Two stores, one weak edge: a note can point at code, nothing points
back, and code has no structure of its own (no symbols, no uses, no
repo node). "Knowledge graph" is mostly adding the missing node and
edge kinds to what is already a graph, and then retrieving along them.

## The shape to aim for

Four node kinds, five edge kinds, one SQLite table for the edges:

```
nodes   note          (notes/items; the decision template is a note kind)
        symbol        (coder/index/symbols: repo, path, name, kind, lines, signature, doc)
        repo          (a generated hub note per indexed root: `repo: <name>`)
        chunk         (coder/index/chunks, as today - the retrievable text)

edges   note -> note       [[link]]            (today, in-memory per tab)
        note -> symbol     [[repo:path#name]]  (today without the repo part)
        symbol -> symbol   uses / defines-in   (new: identifier match, per repo and across)
        repo -> dep        manifest            (new: Cargo.toml / pyproject / package.json / go.mod)
        chunk -> symbol    contains            (new: a chunk knows which item it is)

table   graph/edges (src_kind, src, dst_kind, dst, kind, repo, weight) + FTS5 on symbol names
```

No graph database, no tree-sitter in the first pass, no LLM-extracted
entity graph over everything (GraphRAG-style extraction is slow,
expensive and goes stale; the structure we want is already in the
code and in the notes you write). The edges are cheap facts; the LLM
is used at question time, over a small, well-chosen neighbourhood.

## Recommendations, in the order they pay off

### 1. Give the code index structure: symbols and symbol-shaped chunks

The single biggest retrieval win, and everything else keys on it.

- **A symbol pass at index time.** Per file, a declaration scanner
  (the one `links::find_symbol` and `mine_symbols_from_snippet` already
  sketch, made into one `kludge-agents::symbols` module with a table of
  patterns per language: Python `def` / `class` / top-level assignments
  with type hints; Rust `fn struct enum trait impl type const mod`;
  TS/JS `function class interface type export const`; Go `func type`;
  SQL `create table`). Each hit: `{repo, path, name, kind, start,
  end, signature, doc}` into `coder/index/symbols` (KV, one row per
  `repo|path|name`; FTS5 over `name` and `signature` for exact and
  prefix lookup). Regex, not an AST: good enough for definitions, zero
  dependencies; LSP `workspace/symbol` can refine a project that has a
  server running later.
- **Chunk at item boundaries.** `chunk_lines` becomes "one chunk per
  symbol (doc comment included), windows for the rest, big items split
  with overlap". Each chunk payload gains `symbol: Option<String>`.
- **A context header on the embedded text**, not the stored snippet:
  `repo/path · kind name(signature)` on the first line before
  embedding. This alone is a known, large lift for code retrieval with
  small embedders.
- **Hybrid retrieval.** An FTS5 table over chunk content (SQLite has
  it; the store already keeps two) fused with the vector hits by
  reciprocal rank fusion, plus an exact-identifier boost: a query that
  names `UserRepo.find` should put that definition first every time.
  Replaces the regex multi-hop, which is the same idea done worse.
- **`uses` edges.** After the symbol pass, one scan per file for
  identifiers that are symbol names in the same repo (word-boundary,
  excluding the noise list): `symbol -> symbol uses`. Across repos only
  for names that are unique in the whole index (shared client
  libraries show up this way). Precision is moderate; it is a map, not
  a compiler.
- `!search` prints the symbol with each hit; Notes' Related code lists
  symbols (name and signature) instead of raw windows; the DB view's
  vector search too.

### 2. Decisions as first-class notes, linked into the code

"Better code choices" is a memory problem before it is a retrieval
problem: the *why* has to be written down near the *what*.

- **A `decision` template** (the templates feature exists): Context /
  Options considered / Decision / Consequences / Links, tags `decision`,
  `repo:<name>`. `[notes] templates` already picks templates by
  category.
- **Repo-qualified code links**: `[[kludge:crates/kludge-dap/src/manager.rs#run_actor]]`
  (`repo:` optional when the note was made from inside that repo).
  Today's `[[file.rs#fn]]` resolves only against the session cwd's
  walk; with the symbol table it resolves against every indexed repo.
- **From the editor:** `<leader> t d` opens a new decision note with
  the link to the symbol under the cursor filled in (the notes tab is
  built on first use; `TabAction::OpenNote { template, links }`); `<leader>
  t n` lists the notes that link to this symbol or file (a picker,
  `Enter` opens the note). Both lowercase, on the existing `t` group.
- **Backlinks from code to notes in the editor:** a dim end-of-line note
  on a definition line (`g l`'s mechanism, `set_eol_note`) saying `2
  notes`, optional, off by default.

### 3. Repo hub notes and cross-repo edges

- **A generated note per indexed root**, `repo: <name>`, category
  `repos`, rewritten on each `!index`: languages and line counts,
  top-level layout (the `dir_map` exists), entry points (`main`, `app
  = FastAPI(...)`, `bin` targets), manifests' direct dependencies, the
  decision notes tagged `repo:<name>`. Generated notes are marked so
  the vault sync writes them read-only (frontmatter `generated: true`)
  and a user edit is not clobbered (a `## Notes` section is kept).
- **`repo -> dep` edges** from the manifests. Two repos sharing a
  dependency, or one repo depending on another's package, is an edge
  worth seeing when you decide where a change goes.
- **`[coder.index] roots = [...]`** so `!index --all` (and an idle
  server pass) covers every work repo without visiting each cwd. A
  root re-indexes when its `.git/HEAD` target changes (the editor
  already watches `.git/index` mtime for gutter signs), debounced, on
  the shared `Index` with the lock it has per root. Never on save.

### 4. Retrieve along the graph, for the chat and for `!agent`

Replace "top-k chunks near the question" with a small **neighbourhood
builder** used by `rag_attachment`, `!agent`'s per-step retrieval and
the new commands below:

1. Hybrid search over chunks and over notes (both tables, one embed).
2. Expand one hop: the symbols those chunks define, their `uses`
   neighbours (capped), the notes linking to those symbols, the repo
   hub for each repo touched.
3. Rank: vector / FTS fusion first, then a flat bonus per edge kind
   (a decision note linked to a hit symbol ranks above an unrelated
   note), recency as today.
4. Pack to a token budget: decision notes first (they are short and
   dense), then definitions with signatures, then chunk bodies.

The attachment names its provenance (`repo/path#symbol`, `note: Title`)
so the answer can be checked.

### 5. Two commands that use it: `!design` and `!why`

- **`!design <question>`**: builds the neighbourhood across every repo,
  adds the rules and the repo hubs, and asks the routed agent for
  options with trade-offs against *this* codebase ("we already have X
  in repo A, B does it the other way because of decision D"). The
  answer ends with `save as decision note? y/n`; `y` writes a
  `decision` note with the links already in it, so the graph grows from
  use. This is the "design better solutions" loop.
- **`!why <symbol | path>`**: the decision notes linked to it, the
  notes that mention it, and `git log -S<name> --oneline` (the editor's
  git worker pattern, `ctx.child_env()`), as one card. No LLM unless
  asked (`!why --explain`).

Both are chat bang-commands, so they work from any tab; the palette
gets "Design: ask across repos..." and "Why: this symbol" entries, and
the editor's `<leader> t w` runs `!why` on the symbol under the cursor.

### 6. The Notes graph view grows nodes, not pixels

`G` stays a text tree (a terminal cannot draw a force graph and the
two-level tree is the useful part). It gains the new node kinds with
ASCII prefixes: `# ` symbol, `@ ` repo, `? ` a note that doesn't exist
yet; `Enter` on a symbol opens the code (`OpenAt`), on a repo its hub
note; `1`..`3` depth; a filter line as the list has. Obsidian's own
graph still works over the vault folder, since the generated and
decision notes are files there too.

### Embedder choice (config, not code)

For code, `nomic-embed-text` is fine; `nomic-embed-code` or
`jina-embeddings-v2-base-code` through ollama are better for identifier
heavy queries if the work machine can hold them. The bundled ONNX path
is limited to what fastembed ships; leave it as the air-gap fallback.
Re-indexing after a model change is `!index --reset` (the vectors are
model-specific); the symbol and edge tables don't change.

### Privacy and bloat limits

- Work repos stay local: the index, symbols, edges and notes are in
  `kludge.db`; the only egress is the agent you route a question to,
  and `!design` says which repos' snippets it is about to send before it
  sends (a count per repo and a `y`), as `!agent` confirms its plan.
  `.kludge/search-ignore` and the secret-key rule keep env files and
  keys out of the index as today.
- No new crates in slices 1-3: regex, SQLite FTS5 and vec0, serde. A
  tree-sitter pass is the one worth considering later, per language,
  only if the regex scanner's misses hurt in practice.
- Nothing runs per keystroke or per render; indexing runs on the
  server's worker with its root lock, retrieval on a key.

## Sizing against the real constraints (owner, 2026-10-15)

- **Repos: a few MB of source in total.** At ~15 MB of store per
  100k lines (vectors 384 x 4 bytes, snippets, FTS, symbols, edges) the
  whole work set is tens of MB in `kludge.db`. A first `index --all` on
  the bundled model is minutes once; incremental runs are seconds. Size
  is not a design input; nothing is traded for it.
- **The agent is Copilot on an 8k-token window.** This is the design
  input. Everything kludge attaches shares that window with the
  question and the answer, so retrieval has a **hard budget**, counted
  before sending (a conservative chars / 3.5 estimate; the exact
  tokenizer is Copilot's, not ours):

  | Turn | Budget for what kludge attaches | Leaves for the answer |
  |---|---|---|
  | chat turn with RAG (`[chat] rag_budget_tokens`) | 2,000 default | ~5,000 |
  | `!agent` plan | 2,500: the repo hub's layout (a dozen lines), never the raw directory map | ~4,500 |
  | `!agent` step | 1,500 | ~5,500 |
  | `!design` | 4,000, shown before `y` | ~3,000 |
  | `!why` | 0 (local), `--explain` 2,000 | |

  Today's 5 x 80-line windows (~4k tokens) and the uncapped directory
  map do not fit this window; they are replaced, not tuned. The budget
  is filled cheapest-first: decision notes (~60 tokens each),
  signatures (~15), then chunk bodies cut at the item boundary. `rag_top_k`
  stays as an upper count, the budget is the stop.
- **Precision over recall.** With 2k tokens there is room for three or
  four right chunks and none for a wrong one: the identifier boost, the
  symbol-sized chunks and the one-hop graph expansion are what make the
  budget enough. No reranker model (bloat; the bundled embedder is the
  only model).
- `!design` at this window is a **two-step** when the neighbourhood is
  large: step one sends only names (symbols, decision titles, repo hubs)
  and asks which matter for the question; step two sends those bodies.
  Both steps count against the shown total. Single step when the
  neighbourhood already fits.

## Consumers outside kludge (issei)

Owner, 2026-10-15: a second product, **issei**, will use the index and
the graph to generate code for tickets. So the retrieval layer is a
library with two front ends, not a feature of the chat pane.

- **One crate owns it: `kludge-kg`** (split out of `kludge-agents`:
  `Index`, the symbol scanner, `graph/edges`, the neighbourhood builder,
  the decision-note writer). No UI, no agent calls; `kludge-agents` and
  the tabs depend on it. Everything below is a thin wrapper over it, so
  kludge's `!design` and issei's ticket run retrieve the same way.
- **CLI with JSON** (K1, grows per slice):
  `kludge kg search <query> [--repo r] [--k n] --json`,
  `kludge kg symbol <name|path#name> --json`,
  `kludge kg neighbourhood <text> [--budget tokens] --json` (K3: what
  `!design` sends, as data), `kludge kg why <symbol> --json`,
  `kludge kg index [--all]`, and the write side
  `kludge notes add --template decision --title .. --link repo:path#sym
  [--body-file f]`, so issei can record the decisions behind the code it
  generates and the graph learns from its work. Through the server when
  one runs (the model is resident there, `ClientMsg::Kg*`), else the
  store directly - the `kludge profile` / `kludge db` pattern.
- **An MCP server, `kludge mcp`** (K3 or its own minor): the same
  calls as MCP tools over stdio (`search_code`, `symbol`,
  `neighbourhood`, `why`, `add_decision`). JSON-RPC with
  `Content-Length` framing is what `kludge-dap` / `kludge-lsp` already
  speak, so this is a small module, no new dependency. It makes the
  graph usable from issei's agent, Claude Code, Copilot or Cursor
  without each of them learning a CLI. The server's token budget and
  the per-repo egress count apply to every caller.
- **Ticket -> code, what the graph adds for issei:** the neighbourhood
  for the ticket text (across repos: where this change belongs), the
  decision notes that constrain the design, `rules.toml` as guardrails,
  the repo hub for the target repo (entry points, deps, layout), and
  `why` on every symbol it is about to change. A generated change that
  contradicts a recorded decision can be flagged before a PR exists.
- **Deployment shape to settle:** `kludge.db` is per user
  (`~/.kludge`). issei on the same machine shares it through the server
  (`kludge server start` runs headless). issei as a service elsewhere
  would run its own headless kludge server over a checkout of the repos
  (`KLUDGE_DB_PATH`, `kludge kg index --all` on a timer) and talk MCP
  or CLI to it; decision notes written there sync to a vault folder
  like any other.

Open: issei's language and where it runs (same box as the server?),
and whether its runs should write decision notes back or only read.

## Slices

| Slice | Content | Why first |
|---|---|---|
| **K1** (minor) | Symbol table, item-boundary chunks with the context header, FTS5 hybrid search with identifier boost, `uses` edges, `graph/edges` table; `!search` / Related / DB view show symbols; `kludge-kg` crate split, `kludge kg search` / `symbol` / `index --all` with `--json`. Timing probe: index and search a 50k-line fixture before and after | Every later slice keys on symbols; visible at once in `!search` and Related |
| **K2** (minor) | Decision template, repo-qualified code links resolved via the symbol table, editor `<leader> t d` / `t n`, repo hub notes + manifest edges, `[coder.index] roots` + HEAD-change re-index, the graph view's new nodes | The writing side: the graph gets the "why" nodes |
| **K3** (minor) | The neighbourhood retriever behind chat RAG and `!agent`, `!design` with save-as-decision, `!why` with `git log -S`, palette entries, `<leader> t w`; `kludge kg neighbourhood` / `why`, `kludge notes add --template decision`, `kludge mcp` | The payoff: answers grounded in all repos plus your decisions |

Each slice has its own plan doc with Here rows, help rows, tests and a
measured probe before it ships.

## Answers (owner, 2026-10-15)

- **Embedder at work: the bundled one.** No ollama and no hosted free
  models at work. So the context-header trick lands with K1's re-index
  (`!index --reset` once; the bundled model is fast enough for that),
  and a better code model means packaging another fastembed-supported
  ONNX model for `kludge fetch-models` (check fastembed's list for
  `jina-embeddings-v2-base-code` before promising it; `bge-small` stays
  the default). The question-answering agent is whatever ACP / Azure
  agent work allows; retrieval, symbols, edges and notes are local.
- **Languages: Python and Node first, some Rust, Groovy (Jenkins) and
  shell.** K1's scanner table: Python, TS / JS, Rust, Groovy (`def`,
  `class`, and a Jenkinsfile's `stage('name')` as a symbol, so a
  pipeline step is addressable), shell (`name() {` functions). SQL
  `create table` if the repos carry migrations.
- **No notes outside kludge today** - this starts the practice. No
  mention scanner in K2; the decision template and `Space t d` are the
  on-ramp.
