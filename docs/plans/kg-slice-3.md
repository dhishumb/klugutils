# Knowledge graph slice 3 (v5.2.0): retrieve along the graph

The payoff slice of `docs/plans/knowledge-graph-notes-and-code-rag.md`
(sections 4 and 5, the issei half of "Consumers outside kludge"), plus
what K2 left over (`docs/plans/kg-slice-2.md`, "What shipped" B1 / B2
deviations). Owner, 2026-10-16: "lets wrap it up with k3 and whatever is
left".

Constraints that shape everything here: the agent at work is Copilot on
an 8k window, so every attachment has a hard token budget counted before
it is sent (`est_tokens` = chars / 3.5); the retrieval layer is a
library (`kludge-kg`) with the chat, the CLI and an MCP server as thin
front ends, so issei retrieves exactly as `!design` does; work repos
leave the machine only through the agent the user routes to, and
`!design` says what it is about to send before it sends.

## 0. Nothing to convert

No index shape change: `INDEX_VERSION` stays `"6"`, the notes payload
is unchanged, no new store tables (the new reads are over `kg/*`,
`notes/code_links` and `notes/items`). `PROTOCOL_VERSION` stays 15
unless a builder must add a message; the CLI and MCP read the store
directly and embed in their own process as `kludge kg search` does, and
write through the server's existing `NotesAdd` when one runs. The
Upgrading line says: nothing to run.

## 1. The neighbourhood builder (`kludge-kg`, shared shape first)

`crates/kludge-kg/src/neighbourhood.rs` (the session committed the types,
`est_tokens`, `pack`, `provenance`, `links`, `to_json` and a first
`Index::neighbourhood` that fills `hits`, `symbols`, `linked` and `hubs`
- commit "kg: the neighbourhood shape"; B1 completes `uses`, `notes`,
the rank bonuses and the tests):

```rust
pub struct NeighbourhoodOpts { pub top_k: usize /* 8 */, pub uses_cap: usize /* 8 per symbol */,
                               pub note_k: usize /* 6 */, pub repo: Option<String> }
pub struct NoteRef  { pub id: String, pub title: String, pub line: u32,
                      pub repo: String, pub path: String, pub symbol: String }   // from notes/code_links
pub struct NoteHit  { pub id: String, pub title: String, pub snippet: String, pub score: f32,
                      pub decision: bool }                                       // vector / FTS over notes/items
pub struct Neighbourhood {
    pub query: String,
    pub hits: Vec<Hit>,          // hybrid code hits, best first (the index's order)
    pub symbols: Vec<Symbol>,    // the definitions those chunks hold (signature, lines)
    pub uses: Vec<Edge>,         // one hop out and in from `symbols`, `uses_cap` each way per symbol
    pub linked: Vec<NoteRef>,    // notes linking `symbols` (then their files), by `notes/code_links`
    pub notes: Vec<NoteHit>,     // notes near the query (vectors + FTS, fused), decisions marked
    pub hubs: Vec<RepoHub>,      // one per repo touched by `hits`
}
pub struct Section { pub kind: SectionKind, pub header: String, pub body: String, pub tokens: usize }
pub enum SectionKind { Decision, Note, Signature, HubLayout, Chunk }
pub struct Packed { pub sections: Vec<Section>, pub tokens: usize, pub left_out: usize,
                    pub per_repo: Vec<(String, usize)> /* repo name, chunks sent */ }
impl Index { pub fn neighbourhood(&self, query: &str, opts: &NeighbourhoodOpts) -> Result<Neighbourhood, String>; }
impl Neighbourhood {
    pub fn pack(&self, budget_tokens: usize) -> Packed;   // 0 = no cap
    pub fn provenance(&self) -> Vec<String>;              // `repo/path#qualname`, `note: Title`
    pub fn to_json(&self) -> serde_json::Value;
}
pub fn est_tokens(s: &str) -> usize;                      // chars * 2 / 7, rounded up (moved from chat.rs)
```

- **Build.** One embed. `hits` = `search_where`-style hybrid search
  restricted to `opts.repo` when set. `symbols` = for each hit, the
  symbols of `(repo, path)` whose lines the chunk holds (`Hit.symbol`
  names one; a class chunk holds several), deduped. `uses` =
  `edges_out` / `edges_in` with `USES` for each symbol, capped.
  `linked` = `notes/code_links` rows for each symbol (`repo, path,
  qualname` and `name`), then for each hit's file. `notes` = vector
  search over `notes/items` (`kludge_storage::NOTES_TABLE`; the payload
  is JSON with `title`, `body_md`, `tags`, `category`) fused with
  `fts_notes` the hybrid way, `note_k` rows; a note whose
  tags hold `decision` or whose title starts `Decision:` is `decision`.
  `hubs` = `hub(root)` of each distinct `repo_root` in `hits`.
- **Rank** (for the pack order and `provenance`): fused score first; a
  flat bonus per edge kind: a linked decision note +0.30 over an
  unlinked note hit, a symbol with an edge to another hit +0.10;
  recency is the caller's (chat keeps `rank_for_rag` over `hits`
  before packing - pass the ranked hits back with
  `Neighbourhood::with_hits(ranked)`).
- **Pack**, cheapest first, each section's tokens counted before it is
  added, stop when the next would pass the budget (`left_out` counts
  the rest): (1) linked decision notes (`## Decision` paragraph, ~60
  tokens; the whole note when under 400 tokens), (2) other decision
  hits, (3) one signature line per symbol (`def find(self, id)  api/app/
  users.py:3`), (4) each touched hub's package + layout (a dozen
  lines), (5) chunk bodies in rank order, each cut at an item boundary
  (a chunk is already an item; cut at `max_lines_per_hit` = 60 lines
  with `... (N more lines)`). Headers: `--- repo/path:start-end  kind
  qualname ---`, `--- note: Title (decision) ---`, `--- repo: name ---`.
  `per_repo` counts the chunk sections per repo (the egress line).
- Notes reading moves the pure `code_links` module into
  `kludge_kg::code_links`; `kludge_tab_api::code_links` becomes a
  re-export, so the Notes and Editor tabs change nothing. `kludge-tab-api`
  depends on `kludge-kg` (already in every tab build through
  kludge-agents; no new crate).
- Tests (B1): a fixture store with two repos, three notes (one decision
  linked to a method, one unlinked decision, one plain) -> the
  neighbourhood holds the method's symbol, its `uses` edge, the linked
  note first in `pack(2000)`, the hubs of both repos; `pack(300)`
  leaves the chunks out and says so; `per_repo`; `provenance`;
  `to_json` round-trips through `serde_json`; `est_tokens` moved with
  its test. Probe (`#[ignore] probe_neighbourhood`): build + pack over
  the 50k fixture, before/after numbers in "What shipped".

## 2. The chat retrieves along the graph (B2)

- `rag_attachment` builds `index.neighbourhood(text, opts)` (top_k =
  `[chat] rag_top_k`), applies `rank_for_rag` to the hits (recency as
  today), packs at `[chat] rag_budget_tokens` and attaches the packed
  text under the existing label (`RAG (N of M hits, ...)` gains `, K
  notes`). Provenance stays in the headers so an answer can be checked.
- `!agent`: the plan's `dir_map` becomes the target repo's hub layout
  (package, entry points, layout: a dozen lines; `[coder]
  max_dir_map_lines` caps it) - never the raw directory map; the plan's
  hits are the neighbourhood packed at `[coder] plan_budget_tokens`
  (2500), a step's at `[coder] step_budget_tokens` (1500). The
  decomposer / step prompt builders take the packed text in place of
  the per-hit 60-line loop (`PromptInputs.hits` stays for the row
  labels; `context: &str` is new). `max_lines_per_hit` stays as the
  chunk cut.
- Config (`kludge-config`, `DEFAULT_TOML`, the retrieval-defaults test):
  `[chat] design_budget_tokens = 4000`, `[chat] why_explain_budget_tokens
  = 2000`, `[chat] design_agent = ""` (empty = the routed agent),
  `[coder] plan_budget_tokens = 2500`, `[coder] step_budget_tokens =
  1500`.
- Tests: `kg_chat_tests` updated: the RAG attachment over the fixture
  leads with the linked decision note, then the named symbol; the plan
  prompt holds the hub layout and no raw tree; budgets hold.

## 3. `!design <question>` (B2)

1. Builds the neighbourhood across every indexed repo (no repo filter),
   packs at `[chat] design_budget_tokens`, and pushes one system line:
   `design: 5 snippets (api 3, web_lib 2), 2 decision notes, 1 hub,
   ~3,400 tokens -> y to send, anything else cancels` and arms
   `ChatView::design_pending { question, packed }` (per session: the
   question is this terminal's). `y` sends; any other key / command
   clears it with `design: cancelled`. Only the counts are shown, never
   the text (secrets never in the transcript).
2. The turn: system prompt "options with trade-offs against this
   codebase; name the repo, symbol or decision each option leans on;
   end with a one-line recommendation", the user text = the question,
   the attachment = the pack (label `design context`). Routed as any
   turn (`[chat] design_agent` overrides).
3. When that turn finishes (`ChatView::design_turn` matched against the
   pane's finished turn ids in `tick`), one system line `design: save as
   decision note? y / n` arms `design_save_pending { question, answer,
   links }`. `y` writes a note on a worker (`kludge_tab_notes::add_note`
   over the store, behind `tab-notes`; without the feature the line
   says `notes tab not built in`): title `Decision: <question, 60
   chars>`, template `decision`, `## Context` = the question, `##
   Decision` = the answer, `## Links` = every `[[repo:path#symbol]]`
   from `provenance()`, tags `decision` + `repo:<name>` per repo
   touched, `[notes] decisions_category`. The Notes tab picks it up on
   its next reload; the hub hook is not needed (the note links the
   repos, the hub's `## Notes` is the user's).
4. Two-step names-first is **not** in this slice: the pack order already
   puts the dense items first and the cut is announced (`N left out`);
   revisit if the 4,000 budget proves too small at work.
- Tests: `design_confirms_counts_then_sends` (a fake agent: the pack
  lands as the attachment, nothing before `y`), `design_cancels_on_any_
  other_key`, `design_saves_a_decision_note_with_the_links` (the
  note's `## Links`), the glyph guard screen `chat:design-confirm`.

## 4. `!why <symbol | path> [--explain]` (B2)

Local, no model: `Index::symbol(None, name)` (or every symbol of a
path), then one card as a system entry:

```
why UserRepo.find  (api/app/users.py:3-6, method)
  decisions:  Decision: Client retries  (line 10)        [[web_lib:web_lib/http.py#Client.get]]
  notes:      Onboarding checklist  (mentions find)
  used by:    app/main.py#handler (2)      uses: web_lib/http.py#Client.get
  git:        a1b2c3d  add find by id        (2026-09-01)
              9f8e7d6  users repo             (2026-08-20)
```

- decisions = `notes/code_links` rows for the symbol, then its file;
  notes = `fts_notes` over the name (`TextSearch` on `notes/items`, 5
  rows, the linked ones removed); `uses` in / out from the edges; git =
  `git -C <repo> log -S<name> --oneline -n 8 --date=short --format=...`
  on a `kludge-chat-why` thread (never under the chat lock; kludge's own
  helper, so no child env, as `!ship`'s queries), merged in `tick`.
  Ambiguous name: the card lists the candidates `repo/path#qualname`
  and asks for `repo:path#qualname`.
- `--explain`: the card plus the symbol's chunk and the linked decision
  bodies, packed at `[chat] why_explain_budget_tokens`, sent to the
  routed agent with "explain why this code is the way it is, citing the
  decisions and commits".
- Editor `<leader> t w` (`LEADER_TREE` `("t w", "why this symbol")`,
  Here row, help row, which-key): `note_links::code_here` gives the
  enclosing symbol; posts `TabAction::RunChatCommand("!why
  <repo>:<path>#<qualname>")`. The palette lists `!design` / `!why`
  through `ChatPane::commands()` as every chat command.
- Tests: `why_card_lists_decisions_notes_edges_and_commits` (a temp git
  repo with two commits touching the name), `why_names_candidates_when_
  ambiguous`, `t_w_runs_why_on_the_symbol` (editor), the card's glyph
  screen `chat:why`.

## 5. CLI and MCP for issei (B1)

- `kludge kg neighbourhood <text> [--budget <tokens>] [--k n] [--repo
  <root>] [--json]`: the pack as text (the sections, then `-- N left
  out, per repo: api 3, web 2`), or `--json` = `Neighbourhood::to_json`
  plus `packed` (sections with kind / header / body / tokens).
- `kludge kg why <symbol | repo:path#symbol> [--json]`: the card's data
  (decisions, notes, uses in / out, commits via `git log -S`), text or
  JSON.
- **`kludge mcp`**: an MCP server over stdio. Transport: **newline-
  delimited JSON-RPC 2.0** (one message per line, UTF-8, no
  `Content-Length` - the MCP stdio transport is not LSP's framing; the
  master plan's note on framing was wrong). Methods: `initialize`
  (answers the client's `protocolVersion` when it is one we know, else
  `2025-06-18`; `capabilities: { tools: {} }`; `serverInfo { name:
  "kludge", version }`), `notifications/initialized` (no reply),
  `ping` (`{}`), `tools/list`, `tools/call`; anything else `-32601`.
  Tools (each with a JSON schema in `tools/list`): `search_code
  {query, repo?, k?}`, `symbol {name, repo?}`, `neighbourhood {text,
  budget?, repo?}`, `why {symbol, repo?}`, `hub {root?}` (all when
  absent), `deps {}`, `add_decision {title, links: [string], body?,
  tags?: [string], category?}`. A result is `{ content: [{ type: "text",
  text }], structuredContent: <the --json value> }`; a failure is
  `isError: true` with the reason in the text. Reads open the store
  directly and embed in this process (`kg_cmd::open_index`);
  `add_decision` goes through the server when one runs
  (`client::notes_add`), else the store. Logging to stderr only; stdout
  carries nothing but messages. `kludge mcp --help` prints the config
  snippets for Claude Code (`claude mcp add kludge -- kludge mcp`),
  Copilot / VS Code (`.vscode/mcp.json`) and a generic `command: kludge,
  args: [mcp]`. `crates/kludge-core/src/mcp.rs`; `serve(reader: impl
  BufRead, writer: impl Write, deps)` so tests drive it in-process.
- Tests: `kg_cmd::tests::neighbourhood_and_why_over_a_fixture`,
  `mcp::tests` (`initialize` / `tools/list` / `tools/call search_code`
  over the fixture store, an unknown method's error, a malformed line
  answered with `-32700` and the loop alive, `add_decision` writes the
  note), `kludge --help` lists `mcp`.

## 6. What K2 left (B1 = a, c, d; B2 = b)

- (a) **Several notes per buffer.** `Buffer::set_eol_notes(Vec<(usize,
  String)>)` (kludge-buffer, `pass2.rs`; `set_eol_note` stays as the
  one-item wrapper, the renderer draws the note of each listed row);
  the editor's `note_links::eol_note` returns every linked definition
  (`N notes` each), line blame still owns the slot while it is on.
  Test: two linked methods, two markers.
- (b) **The save-watcher re-index calls the hub hook** when a changed
  file is a manifest (`kludge_kg::manifests::is_manifest`), so an edit
  to `pyproject.toml` refreshes the hub and its note without a manual
  run. Test: the hook fires for a manifest, not for a `.py` save.
- (c) **A method hit shows its own lines.** `Hit.symbol_lines:
  Option<(u32, u32)>` set by the K2 1a boost; `location()` uses it when
  present (`users.py:3-6  method UserRepo.find`), the snippet stays
  the chunk. Test in `hybrid::tests`.
- (d) **`kludge kg search` prints the fused score**, the one the list is
  ordered by (the mechanic saw `0.49` above `0.52`: cosine shown, fused
  ordered). `--json` keeps both.

## 7. Builders, gate, verification

Two builders in worktrees on the shared-shape commit:

- **B1** (kludge-kg, kludge-core CLI / MCP, kludge-buffer): sections 1,
  5, 6a, 6c, 6d, the probe, crate guides (`kludge-kg`, `kludge-core`,
  `kludge-buffer`).
- **B2** (chat, config, editor): sections 2, 3, 4, 6b, `docs/guides/
  chat.md` / `editor.md` / `keybindings.md`, `kludge-core/CLAUDE.md`'s
  chat part, `kludge-tab-editor/CLAUDE.md`.

The session rebase-merges B1 then B2, runs the gate (`cargo test
--workspace --no-fail-fast` exit 0, plain `cargo build -p kludge-core`,
`cargo check --no-default-features -p kludge-core --tests`, 0 warnings
dev and release), and tags v5.2.0.

**Verification by eye (mechanic, isolated daemon, never the owner's
server):** two fixture repos indexed, a decision note linked to a
method; `kludge kg neighbourhood "retry a failed GET"` shows the
decision first and the per-repo line; `kludge kg why Client.get` shows
the decision and two commits; `kludge mcp` driven by a Python script
(`-I`) over a pipe: `initialize`, `tools/list` (7 tools), `tools/call
neighbourhood`, `tools/call add_decision` (the note then listed by
`kludge kg links`); `!design` and `!why` through a chat test only (no
tmux at home). Screens / transcripts pasted into "What shipped".
