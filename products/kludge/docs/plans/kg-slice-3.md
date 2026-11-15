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
  unlinked note hit, a symbol with an edge to another hit +0.01 (the plan said +0.10; see B1's deviation);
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

## What shipped (B1)

Branch `worktree-agent-a0cc515e7f4627526`, one commit `wip: K3 B1 -
neighbourhood, CLI, MCP` on `066897b` (the shared-shape commit; the
worktree started at `5c89e29` and was fast-forwarded to it first).

**1. The neighbourhood** (`kludge-kg/src/neighbourhood.rs`). One embed:
`hybrid.rs` gained `search_where_vec` (the hybrid search over a vector
already embedded; `search_where` calls it) and the fusion became generic,
`hybrid::rrf(lists, merge)` - the code search and the notes both fuse
through it (no copy). `uses`: `edges_out` / `edges_in` (`USES`) per
symbol, `uses_cap` each way, deduped. `notes` (`notes_near`): vector
search over `notes/items` with the same query vector, fused with
`fts_notes` (`search_any` on `text_terms(query)`, payloads read by id),
`note_k` rows, **plus every linked note not among them** (read by id),
so a linked decision always has its text for the pack. `is_decision`
(tag `decision` or `Decision:` title, any case), `note_snippet` (the
`## Decision` section's first 400 chars, else the first three non-empty
lines that are not headings - a fresh template is all headings).
Ranks: `LINKED_DECISION_BONUS` 0.30 on a linked decision note,
`EDGE_BONUS` 0.10 on a hit whose symbol has a `uses` edge to another
hit's symbol (`edge_bonus`; symbols follow their hit's rank; `Hit.fused`
untouched; stable sort). `pack` now orders the notes linked decisions,
other decisions, linked plain notes (a linked note that could not be
read: its `links` line), other notes; within a kind it follows
`notes` / `hits` order. `to_json`: `uses` ends as `{repo, path,
qualname}` objects (was a `Debug` string), hits carry `symbol_lines`,
scores rounded to four decimals (an `f32` widened to `f64` printed 17
digits that do not parse back equal - the round-trip test caught it).
New, additive: `why.rs` - `Index::why(sym, note_rows, uses_cap) ->
WhyData { symbol, decisions: Vec<NoteRef>, notes: Vec<NoteMention>,
used_by, uses }` (store reads only), so the chat's `!why` (B2) can share
the data; `pub fn is_decision`, `note_snippet`, consts `EDGE_BONUS`,
`LINKED_DECISION_BONUS`. `kludge_kg::{NoteMention, WhyData}` exported.

**5. CLI and MCP** (`kludge-core`). `kg_cmd.rs`: `neighbourhood <text>
[--budget n] [--k n] [--repo root] [--json]` (default budget 2000 =
`DEFAULT_BUDGET`; text = the sections then `-- N left out, per repo: api
3, web_lib 1  (~T tokens of B)`; JSON = `to_json` + `packed`), `why
<symbol|path#symbol|repo:path#symbol> [--repo] [--json]` (the card as
in section 4, `-` for an empty row; `git log -S<name> --oneline -n 8
--date=short`, parsed through a tab-separated `--format`, printed as
`%h  %s  (%ad)`; none -> exit 1, several -> the candidates
`repo:path#qualname` and exit 1). Every `*_out` now fills `Out::value`
(the JSON) whichever was asked; `search_out` / `symbol_out` /
`neighbourhood_out` / `why_out` / `hub_out` / `deps_out` / `open_index`
/ `repo_label` / `DEFAULT_BUDGET` are `pub(crate)` for `mcp.rs`.
`mcp.rs`: `serve(reader, writer, McpDeps { open_index, add_note, cwd })`,
newline-delimited JSON-RPC 2.0, methods and errors as briefed (plus: an
unknown tool is `-32602`, a missing argument is a tool error
`isError: true`, a JSON-RPC batch array is answered as an array). The
index opens lazily on the first tool that needs it. `run` dup's fd 1 and
points it at stderr, writing messages only to the saved descriptor.
`main.rs` routes `mcp`; `kludge --help` lists `mcp`, `kg neighbourhood`,
`kg why` (`help_text()` split out of `print_help` for the test).

**6a.** `Buffer::set_eol_notes(Vec<(usize, String)>)` (sorted, one per
row; `set_eol_note` is the one-item wrapper the blame uses). Editor
`note_links::eol_note` returns `Vec<(row, text)>`: `N notes  <leader> t
n` on every linked definition (the `(+N more linked here)` tail is
gone), the file's own links on row 0 (`N notes on this file`, or `, M on
this file` appended to a definition note there); `poll_note_links`
calls `set_eol_notes`. Only those two places in `note_links.rs` changed
(plus tests). **6c.** `Hit.symbol_lines: Option<(u32, u32)>`, set in
`fuse` for a hit that reports a contained symbol (not for a chunk tagged
with the named symbol itself); `location()` / `row_label()` use it
(`users.py:8-13`); the snippet and `start_line` / `end_line` stay the
chunk's. **6d.** `kludge kg search` rows are `kg_cmd::search_row` -
`fused` first, three decimals; `--json` has `score`, `fused` and
`symbol_lines`. The chat's `!search` (`chat::search_row`) is untouched
(B2's file).

**Deviations.**
- `structuredContent` is always an object (MCP requires one): an array
  value is wrapped - `{hits}`, `{symbols}`, `{hubs}`, `{edges}`; the
  root-given hub, `neighbourhood` and `why` are objects already.
- `why` also takes `--repo` (the MCP tool has `repo`), and a target
  `path#name` / `repo:path#name`; no file-only mode in the CLI (the
  brief lists symbols only).
- The pack does not put a linked decision's *whole* note in when it is
  under 400 tokens (the plan's (1)); it uses the snippet the brief
  defines (the `## Decision` section, 400 chars).
- `notes` includes the linked notes even when they are not near the
  query (score 0 + the bonus): without that, a linked decision outside
  the top `note_k` had no text to pack.
- The MCP `repo` / `root` argument also accepts an indexed root's
  *name* (`api`), not only a path - an MCP client rarely knows the
  canonical path.
- `kg_cmd::why_card` (text + JSON of the card) lives in kludge-core
  next to `commits_naming`; B2's `!why` could call both (and
  `Index::why`) so the two cards cannot drift - for the merge.

**Finding on the edge bonus (kept as planned, for the session to
judge).** RRF fused scores are at most 2/61 = 0.033 without a name
boost, so the flat +0.10 dominates relevance: in the isolated smoke
(below) the query `retry a failed GET` put `api/app/users.py` (two hits
joined by `find -> load_row`, fused 0.016 each) above the one relevant
chunk `web_lib/web/http.py` (fused 0.033). Scaling the bonus to the RRF
range (e.g. 0.01) or applying it only among named / boosted hits would
fix it; the +0.30 note bonus is meant to dominate and does.

**Tests added.** kludge-kg: `neighbourhood::tests::the_neighbourhood_of_a_question_over_two_repos_and_three_notes`,
`decisions_and_snippets`, `the_edge_bonus_needs_an_edge_to_another_hit`;
`why::tests::why_lists_the_linking_and_naming_notes_and_the_edges`;
`hybrid::tests::a_method_inside_a_short_class_is_found_by_name` extended
(6c); the ignored `probe::probe_neighbourhood`. kludge-core:
`kg_cmd::tests::neighbourhood_and_why_parse`,
`neighbourhood_and_why_over_a_fixture` (temp git repo, two commits;
skipped without git); `mcp::tests::{initialize_and_tools_list,
search_code_over_a_fixture_store, errors_keep_the_loop_alive,
add_decision_writes_a_note}`; `help_tests::help_lists_mcp_and_the_new_kg_commands`.
kludge-buffer: `pass2_tests::several_eol_notes_draw_on_their_rows`.
kludge-tab-editor: `note_links::tests::two_linked_methods_get_two_markers_and_blame_wins`
(and `the_eol_note_counts_symbol_and_file_links` updated).

**Probe** (`cargo test -p kludge-kg --release -- --ignored probe_
--nocapture`; the 50,680-line fixture, `HashEmbedder`; for the
neighbourhood 200 notes, every tenth a decision, 20 linked; 20 queries,
default opts):

| What | Before (066897b) | After |
| --- | --- | --- |
| Hybrid search median (20 queries) | 2.46 ms | 2.20 ms (2.23 ms on a second run) |
| `neighbourhood` build median / max | - | 3.55 ms / 6.44 ms |
| Plain search in the same run | - | 2.71 ms |
| `pack` median | - | 0.016 ms |
| `pack(2000)` tokens median / max | - | 1,626 / 1,916 |
| `pack(4000)` tokens median / max | - | 1,626 / 2,001 |
| Per query (mean) | - | 7.7 symbols, 15.2 uses edges, 6 notes, 0.2 linked |

**Smoke, isolated** (`HOME` / `XDG_RUNTIME_DIR` / `KLUDGE_DB_PATH` under
`/tmp/kb1k3`, no daemon started, removed after; ollama
`nomic-embed-text` with a 30 s timeout - the default 1.5 s timed out on
the cold model): two git repos `api` / `web_lib`, `kludge notes add
--template decision --link web_lib:web/http.py#Client.get`, then `kg
neighbourhood "retry a failed GET"` (the linked decisions first, the
definitions, both hubs, the chunks, `-- 0 left out, per repo: api 3,
web_lib 1  (~322 tokens of 2000)`), `kg why Client.get` (both linked
decisions, the commit `-S` finds), `kg search` (fused first: `0.033
web_lib/web/http.py:1-5  class Client`), and `kludge mcp` driven by a
`python3 -I` script over a pipe: `initialize` (2025-06-18), `tools/list`
(7), `tools/call neighbourhood`, `why`, `add_decision` (the note then
listed by `kludge kg links`); stderr held only `kludge mcp 5.1.0:
serving on stdio`.

**Gate** (B1's tree): `cargo test --workspace --no-fail-fast`: exit 0, 1,910
passed, 0 failed, 73 ignored (an earlier run of the same tree had one
failure, the cloud flake below). Plain `cargo build -p kludge-core`: 0.
`cargo check --no-default-features -p kludge-core --tests`: 0 (one
warning, `Services::after_index` never used, pre-existing in `app.rs`;
the slim `client::notes_add` warning is gone - the slim `mcp`
`add_decision` uses it). `cargo check -p <crate> --tests` for kludge-kg,
kludge-core, kludge-buffer, kludge-tab-editor: 0 errors, 0 warnings
each. Warnings (all targets, the gate's count): dev 0, release 0. The
glyph-scan and key-scan guards ran in the workspace tests. rustfmt:
every touched file clean except where it was not at `066897b` (chat.rs,
pass2_tests.rs, main.rs keep exactly their old hunks; neighbourhood.rs,
6 hunks at the shape commit, is now clean).

**For the merge.**
- `Hit` has a new field `symbol_lines` (B2: a `Hit { .. }` literal needs
  `..Default::default()`; I changed the one in `chat.rs`'s `kg_chat_tests`
  helper to that - one line).
- `kludge_kg::neighbourhood` public API unchanged; additions only
  (`is_decision`, `note_snippet`, the two bonus consts, `why.rs`).
  Behaviour B2 sees: `notes` now holds linked notes too; `pack`'s note
  order is as above.
- `crates/kludge-tab-editor/CLAUDE.md` (B2's) still describes one eol
  note per buffer with `(+N more linked here)`: it should read "every
  linked definition gets its own `N notes`; `Buffer::set_eol_notes`".
- `chat::search_row` (the chat's `!search`) showed the cosine (the session moved it to the fused score at merge);
  `kg_cmd::search_row` shows fused - B2 may want the chat to match.
- A pre-existing flake seen once in the workspace run:
  `kludge-tab-cloud auth::tests::stored_credentials_are_shared_and_survive_a_restart`
  (`restarted.resident(..)` false; passed 5 of 5 alone) - not touched
  here.

## What shipped (B2)

Builder B2 (chat, config, editor), on a worktree branch off `066897b`
(the shape commit). Built against the neighbourhood as committed: no
edit to `neighbourhood.rs`, `hybrid.rs`, `index.rs`, `kg_cmd.rs`,
kludge-buffer or the editor's eol-note code. Nothing from the shape was
missing; `!why`'s card is computed beside it (see 4).

**2. The chat retrieves along the graph.**
- `rag_attachment` = `Index::neighbourhood(text, top_k = [chat]
  rag_top_k)` -> `rank_for_rag` over `n.hits` -> `with_hits` ->
  `rag_body(text, &n, [chat] rag_budget_tokens)`: `RAG_INTRO` +
  `Packed::text()`, the pack budget being the setting minus the intro's
  tokens (so the whole attachment holds the budget, as before). Label
  `RAG (N of M hits, K notes, B-token budget, for: ...)`, or `RAG (N
  hits, K notes for: ...)` when nothing was cut. `est_tokens` is
  `kludge_kg::est_tokens`; the chat copy and `rag_header` are gone.
- `!agent`: `spawn_retrieval(index, query, top_k, budget)` returns
  `Retrieved { hits, context, summary }` (the neighbourhood packed on the
  `kludge-chat-retrieve` thread): the planner at `[coder]
  plan_budget_tokens`, a step at `[coder] step_budget_tokens`. A `context
  | <summary>` row follows the `retrieval | ...` rows. `PromptInputs` /
  `StepPromptInputs` gained `context: &str`, sent in place of the per-hit
  loop when non-empty. `dir_map_for_prompt(repo_root)` is
  `hub_layout_text(Index::hub(root))` (`repo:`, `package:`, `entry
  points:`, the layout lines, capped); `directory_map_text` is only
  `!tree`'s now.
- Config: `[chat] design_budget_tokens = 4000`,
  `why_explain_budget_tokens = 2000`, `design_agent = ""`, `[coder]
  plan_budget_tokens = 2500`, `step_budget_tokens = 1500` (struct,
  `Default`, `DEFAULT_TOML` with comments, the retrieval-defaults test).

**3. `!design`** (`crates/kludge-core/src/chat/kg.rs`, a child module of
`chat`): as planned. The view's state is one field `ChatView::kg:
ViewKg`. The neighbourhood is built on `kludge-chat-design` (default
opts, `top_k` 8, every repo); `design: <Packed::summary()> -> y to send,
anything else cancels`. `y` -> `[chat] design_agent` (must be
configured) or this view's pin or the rules routing (never embeds) ->
`AgentManager::prompt_framed` with `Attachment::Text { "design context"
}` and the framing. **Finished turns** did not exist: the pane reported
nothing to views. Added `InFlightTurn { turn, framing }` and
`ChatPane::finished_turns` (`(turn, Option<answer>)`, capped at 32),
pushed on `Done` / `Error` / a timeout without fallback (a fallback
keeps the turn id and the framing); the view matches its `design_turn`
in `tick` and offers the save. `y` writes on `kludge-chat-design-save`
through `ChatPane::note_writer` (`notes_cmd::decision_writer` =
`kludge_tab_notes::add_note`, template `decision`, the body as given;
set by `Services::with_embed` under `tab-notes`; unset -> `design: notes
tab not built in`). Only counts and short status lines reach the
transcript. `ChatPane::commands()` and `!help` list `design` / `why`.

**4. `!why`**: resolution under the lock (store reads only), the card on
a `kludge-chat-why` thread (`build_why`: `notes/code_links`, `fts_notes`
`search_any`, `edges_in` / `edges_out`, `git log -S`), merged in `tick`
as one transcript line per card row. Ambiguous -> the candidates as
`repo:path#qualname` lines. `--explain` packs card + linked decision
bodies + the symbol's source lines (`pack_pieces`) at `[chat]
why_explain_budget_tokens` and sends it (`why context`, the framing).
Editor `<leader> t w` (`why.rs`) posts `RunChatCommand("!why
repo:path#qualname")`; `App::perform_action` already runs it on this
session's `chat_view` (`run_command_external`).

**6b.** The `notify` callback now sends whether an event's paths hold a
manifest (`touches_manifest`); the debouncer ORs the batch and
`watch_reindex` calls the index hook after the re-index only then.

**Deviations (and why).**
- `[coder] max_dir_map_lines` in the brief is `[coder.index]
  max_dir_map_lines` in the code; that one caps the hub layout.
- The `!design` / `!why` code is in a new child module
  `chat/kg.rs` (+ `chat/kg/tests.rs`) instead of chat.rs, to keep
  chat.rs (6.7k lines) from growing and the merge with B1 small. Child
  modules see the pane's private fields, so nothing was made public.
- The framing is a system prompt through a new
  `AgentManager::prompt_framed` (kludge-agents `lib.rs`, outside the
  coder builders): every agent kind honours `system_prompt`, so the
  framing is appended to the agent's own for one send, not folded into
  the user text.
- `NoteWriter` is a closure over plain arguments `(title, body, links,
  tags, &NotesConfig)`, not a struct, so the slim build (no
  `tab-notes`) has no never-read fields and needs no `allow`.
- `!why`: the whole card (store reads included) is built on the thread,
  not only `git`; only the resolution runs under the lock. Note titles /
  bodies come from `notes/items` payloads, so the pane got `notes_vec`
  (the vector store, set by `Services`). `kg_cmd::parse_code_target` is
  private, so `parse_why_target` is the same parser in `kg.rs`. A file
  card's commits are `git log -- <rel>` (`-S` needs a name).
- `kg_confirm_key` runs first in `handle_event` (before the coder /
  apply confirms): `y` sends; any other key cancels; `n` / `Esc` are
  used up, other keys are then typed as usual; scroll keys keep the
  offer; any command cancels (`kg_command_cancels` at the top of
  `run_command`).
- Glyph guard: a screen named `*-confirm` must be an overlay form on the
  overlay bg; `chat:design-confirm` is a transcript line, so the check
  skips `chat:` names (one condition in `app.rs`).
- The test helper `Hit` literals (chat's `kg_chat_tests::hit`, the new
  decomposer test) end in `..Default::default()`, so B1's
  `Hit.symbol_lines` merges without touching them.

**Tests added / changed** (all pass): kludge-core
`chat::kg_chat_tests::{rag_attachment_stops_at_the_budget_and_names_the_symbol
(rewritten over a Neighbourhood),
rag_attachment_over_the_index_leads_with_the_linked_decision_then_the_symbol
(replaces ..._leads_with_the_named_symbol: the linked decision first,
then the definitions holding load_user, then its chunk first),
the_plan_prompt_holds_the_hub_layout_and_the_budgets_hold,
the_save_watcher_calls_the_hook_for_a_manifest_only}`,
`chat::kg::tests::{design_confirms_counts_then_sends,
design_cancels_on_any_other_key,
design_saves_a_decision_note_with_the_links,
why_card_lists_decisions_notes_edges_and_commits (two commits in a temp
git repo, plus --explain), why_names_candidates_when_ambiguous}`, the
glyph guard's `chat:design-confirm` and `chat:why`; kludge-agents
`coder::decomposer::tests::the_packed_context_replaces_the_per_hit_snippets`;
kludge-tab-editor `why::tests::t_w_runs_why_on_the_symbol`
(+ `t w` in `help_lists_every_pass_two_key`, `workspace_and_test_levels`);
kludge-config `retrieval_defaults_fit_an_8k_window` (the five keys).

The two screens, from the guard's dump (120x40):

```
│design: 2 snippets (api 1, web_lib 1), 1 decision note, 1 hub, ~3,400 tokens, 2 left out -> y to send, anything else  │
│cancels                                                                                                               │
│why UserRepo.find  (api/app/users.py:3-6, method)                                                                     │
│  decisions:  Decision: Client retries  (line 10)  [[api:app/users.py#UserRepo.find]]                                 │
│  notes:      Onboarding checklist  (mentions find)                                                                   │
│  used by:    1: app/main.py#handler (2)                                                                              │
│  uses:       1: web_lib:web_lib/http.py#Client.get (1)                                                               │
│  git:        a1b2c3d  add find by id  (2026-09-01)                                                                   │
│              9f8e7d6  users repo  (2026-08-20)                                                                       │
```

**Gate (this worktree).** `cargo test --workspace --no-fail-fast` exit 0:
1,906 passed, 0 failed, 72 ignored. Plain `cargo build -p kludge-core`
exit 0. `cargo check --no-default-features -p kludge-core --tests` exit
0 (its two warnings, `Services::after_index` and `client::notes_add`
never used, are K2's, not this change). `cargo check -p <crate> --tests`
exit 0 for kludge-core, kludge-agents, kludge-config, kludge-tab-editor.
`cargo build --workspace --all-targets` warnings: 0 dev, 0 release.
Formatter: the tree is not rustfmt-clean, so only the new files
(`chat/kg.rs`, `chat/kg/tests.rs`, `tab-editor/src/why.rs`) were run
through `rustfmt`.

**Not verified:** the binary was not run by eye (the plan leaves
`!design` / `!why` to chat tests at home); `!design` against a real
Copilot / ollama agent; the RAG tests ran against the shape commit's
first-cut neighbourhood (`notes` and the rank bonuses are B1's), so the
"linked decision first" assertion holds through `linked`, and should
hold with B1's `notes` too (the pack puts a linked decision first
either way).

**Left for the merge:** chat.rs's `kg_chat_tests` and the editor's
`lib.rs` rows are the only places B1 might also touch; `Hit` literals
are default-terminated. If B1 changes `Packed::summary()` wording, the
`design:` line follows it (the tests only check `snippet` / `tokens`).

## Merged (the session): `!why` shares the CLI card

B1 and B2 each built `!why`: the chat gathered its own data
(`notes/code_links`, `fts_notes`, the edges, its own `git log`) and drew
its own card (edges summed into `N: a (w), +M more`, `(none)`), while
`kludge kg why` went through `Index::why` + `kg_cmd::why_card`. Now the
chat draws the CLI's card: a symbol is `Index::why` +
`kg_cmd::commits_naming` + `kg_cmd::why_card`, line for line
`kludge kg why`'s stdout (`chat::kg::tests::why_card_is_the_cli_card`
asserts it); a path is the new `Index::why_file` (kludge-kg, store reads
only) + `kg_cmd::commits_touching` (`git log -- <rel>`) +
`kg_cmd::why_file_card` over the same `card_rows`. The chat keeps only
the resolution (`resolve_why`, now on `kg_cmd::parse_code_target` - the
two parsers were the same function), the ASCII filter on the lines it
pushes, and `--explain`'s packing. Card for a file:

```
why api/users.py  (2 symbols)
  decisions:  Decision: ids are ints  (line 1)  [[api:users.py#UserRepo.lookup_user]]
  notes:      Onboarding checklist  (mentions users)
  used by:    api/main.py#handler -> UserRepo.lookup_user (1)
  uses:       -
  git:        3f2a1bc  add lookup_user  (2026-10-17)
```
