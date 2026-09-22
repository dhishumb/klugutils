# Workspace search modal

## Goal

One modal, reachable from every tab, that searches the workspace the
user is in four ways — **Files** (fuzzy path), **Text** (grep),
**Semantic** (vector search over the coder index) and **Ask** (a RAG
answer with cited sources) — with a results list, a preview pane, and
Enter opening the selection in the Editor tab.

## Design

- **It is a shell overlay in `kludge-core`, not an editor feature.**
  New module `crates/kludge-core/src/search/`, held on `App` as
  `search: Option<SearchModal>` beside `palette` and `help`.
  *Reason:* Semantic and Ask need `Services` (`Index`, `Config`, the
  agent registry), which no tab crate has; tab crates can't depend on
  each other; and a shell overlay is automatically available from every
  tab, which is the "extend to all tabs" ask. The overlay is per
  session (on `App`, never on `ChatPane`/`Services`) — every result
  answers "for whom?".

- **Each tab says what "the workspace" is.** New on `Tab`
  (`kludge-tab-api`): `fn search_root(&self) -> Option<PathBuf>`,
  default `None`.
  - The Editor returns `current_project_root`.
  - Files returns its cwd.
  - Git returns the selected repo.
  - Otherwise the fallback is `find_repo_root(ctx.cwd())`.

  The root is fixed when the modal opens and shown in its header.
  *Reason:* the daemon rule "never read the process cwd"; each tab
  already knows its root better than the shell does.

- **Four modes; `Tab` / `S-Tab` cycle them and keep the query.**
  Opening chords:
  - `<leader> f`: Files mode, added to `GLOBAL_LEADER_TREE` and the editor's `LEADER_TREE`. The editor posts a new `TabAction::OpenSearch { mode, query }`, like `CycleChat`.
  - `<leader> /`: Text mode.
  - `Alt+F`: Files mode, from anywhere (same class as `Alt+P`).
  - A palette entry.

  `:grep <pat>` becomes `OpenSearch { Text, Some(pat) }`.
  *Reason:* the user asked for a toggle between categories; `Tab` is
  free inside a modal, and `<leader> f` is unbound in both leader trees.

  | Mode | Backend | Fires | Fuzzy |
  |---|---|---|---|
  | Files | `ignore` walk, gitignore-aware; the list is built once per open on a worker thread, capped at 200k paths | every keystroke, in-process | yes: `nucleo-matcher` (already a dep), match indices highlighted |
  | Text | `rg` if on `$PATH`, else the in-process `ignore` + `regex` fallback (today's `grep.rs`). The query is a regex if it parses, otherwise a literal (`rg -F`). Capped at 500 hits | debounced 150 ms; each new query drops the previous receiver | no; results come in file order |
  | Semantic | `Index::search`, over-fetched ×4 and filtered to `repo_root == root`, top 30 | debounced 400 ms, minimum 3 chars; results cached by query while the modal is open | no; cosine score shown |
  | Ask | `Index::search_multihop` filtered to root → prompt → one-shot agent session | on `Enter` only | no |

  *Reason for the triggers:* Files is cheap enough to run per keystroke.
  Semantic costs one embedding call, which may be remote. Ask costs an
  LLM turn, so it must be explicit.

- **Text search moves out of the editor.** `grep.rs` moves from
  `kludge-tab-editor` to `kludge-core/src/search/grep.rs`. The editor's
  `:grep` overlay (`grep_overlay`, `grep_rx`, `render_grep_overlay`,
  `handle_grep_key`) is deleted, and `:grep` posts `OpenSearch`.
  *Reason:* two grep UIs would drift; the modal is a superset (it adds a
  preview).

- **Ask uses a one-shot agent session, not the chat.**
  - It follows the Git commit drafter's pattern: spawn a `Session` through `AgentRegistry::spawn`, send one prompt, drain `event_rx`, drop it.
  - The agent is `[search] ask_agent` (a new optional key; add it to `DEFAULT_TOML`), falling back to `Config::default_agent()`.
  - The registry must be the one with addon kinds installed (azure at work). Put one `Arc<AgentRegistry>` on `Services`, build it once, and hand that same `Arc` to the chat's `AgentManager::with_registry` and to search. Don't call `spawn_session`, which knows only the built-ins.
  - The prompt holds the question plus numbered snippets (`[n] path:start-end` + text, at most 60 lines each, at most 8 hits), and asks for an answer that cites `[n]`.
  - The sources are the results list, and the answer streams into the preview pane.

  *Reason:* going through `ChatPane` would hold the chat lock and put the
  answer into every attached terminal's transcript. The modal's question
  belongs to one session.

- **All work is off the render path, and the modal is polled, not
  rendered, for progress.**
  - Every backend runs on a worker: a std thread or `rt.spawn_blocking`. `Index::search` calls `block_on` internally, so it must never run on a tokio worker thread or the UI thread.
  - Results come back over `std::sync::mpsc`.
  - `App`'s tick drains them and returns "changed" so the settle-window redraw fires. `render` never drains a channel.
  - Each query carries a generation counter, and stale results are dropped.
  - Closing the modal drops every receiver, which stops the workers on their next `send`.

  *Reason:* the daemon rules on per-render work, and on no blocking I/O
  under the chat lock or in render.

- **Layout.**
  - A centred panel of 90% × 80%.
  - Row 1: mode chips `Files · Text · Semantic · Ask`, with the active one reversed, and the root on the right.
  - Row 2: the query input.
  - Body: results on the left (45%) and preview on the right (55%). Below 100 columns the preview goes under the results at 40% height.
  - Footer: count · backend (`rg` / `in-proc` / `index` / agent name) · elapsed time or a spinner.

  The preview shows:
  - For a file: its head, highlighted through `kludge_buffer::syntax::highlight_text`.
  - For a text or semantic hit: the lines around the hit, with the hit line tinted.
  - In Ask mode: the answer, wrapped, with a source snippet under it when a source is selected.

  *Reason:* it matches the palette and help overlays; the stacked
  fallback keeps phone-narrow panes usable.

- **Keys inside the modal.**
  - Printable keys (including `j`/`k`) go to the query, as in help's search.
  - `Up`/`Down`/`PgUp`/`PgDn` move the selection; `Shift+Up`/`Shift+Down` scroll the preview.
  - `Tab`/`S-Tab` change mode.
  - `Enter`: open the selection. In Ask mode, `Enter` submits when the query changed since the last ask, and otherwise opens the selected source.
  - `Esc` closes the modal.
  - No `Ctrl` keys (zellij).

  The modal owns every key while open, so the leader, tab-switch keys
  and `q` don't leak through; `Alt`+digit is swallowed too.

- **Opening lands in the Editor at the line.**
  - New `TabAction::OpenAt { path, line: Option<u32>, col: Option<u32> }` (1-based) and `Tab::open_path_at(&mut self, path, line, col)`. Its default calls `open_path`, and the Editor overrides it to set the cursor, as `handle_grep_key`'s `Enter` does today.
  - The shell routes it by `TabRole::Editor` and activates that tab.

  *Reason:* `OpenInEditorTab(PathBuf)` has no position; routing by role
  keeps addon and feature builds safe.

- **Degraded states are messages in the results pane, not errors:**
  - No embedding backend reachable.
  - The index has no chunks for this root ("run `!index` in chat").
  - No agent configured for Ask.
  - `rg` missing: fall back silently and show `in-proc`.

- **Docs.**
  - Root `CLAUDE.md`: add to the global keybindings table.
  - `crates/kludge-core/CLAUDE.md`: new section.
  - `crates/kludge-tab-editor/CLAUDE.md`: replace the `:grep` section with a pointer.
  - Help-modal rows and the which-key trees.

## Files

- `crates/kludge-core/src/search/mod.rs` (new): `SearchModal` state, modes, key handling, the poll/drain step, and the pure helpers (`should_submit`, debounce, generation filtering).
- `crates/kludge-core/src/search/files.rs` (new): the walk and the nucleo ranking.
- `crates/kludge-core/src/search/grep.rs` (moved from `crates/kludge-tab-editor/src/grep.rs`), plus literal-vs-regex handling.
- `crates/kludge-core/src/search/semantic.rs` (new): root filtering and the query cache.
- `crates/kludge-core/src/search/ask.rs` (new): prompt build, session spawn, and streaming.
- `crates/kludge-core/src/search/render.rs` (new): layout and the preview.
- `crates/kludge-core/src/app.rs`:
  - the field and the open/close;
  - key routing precedence next to the palette and help;
  - the tick drain;
  - the `OpenSearch` / `OpenAt` handling;
  - `Services.agents_registry`;
  - `GLOBAL_LEADER_TREE`;
  - `Alt+F`;
  - help rows.
- `crates/kludge-core/src/palette.rs`: the entry.
- `crates/kludge-core/src/chat.rs`, or wherever `AgentManager` is built: take the shared registry.
- `crates/kludge-tab-api/src/lib.rs`: `search_root`, `open_path_at`, `TabAction::{OpenSearch, OpenAt}`, and `SearchMode`.
- `crates/kludge-tab-editor/src/lib.rs`: delete the grep overlay; `:grep` posts `OpenSearch`; add `<leader> f` and `<leader> /` to `LEADER_TREE` and the leader handler; implement `search_root` and `open_path_at`.
- `crates/kludge-tab-editor/Cargo.toml`: drop `regex` and `ignore` if they're now unused.
- `crates/kludge-tab-explorer/src/lib.rs` and `crates/kludge-tab-git/src/lib.rs`: `search_root`.
- `crates/kludge-config/src/lib.rs`: `[search] ask_agent`, and `DEFAULT_TOML`.
- `CLAUDE.md`, `crates/kludge-core/CLAUDE.md`, `crates/kludge-tab-editor/CLAUDE.md`, `crates/kludge-config/CLAUDE.md`.

## Tests that must pass

Existing gates:
- `cargo test --workspace`.
- `cargo check --no-default-features -p kludge-core`.
- `cargo clippy --workspace` clean on touched code.

New unit tests, in `#[cfg(test)]` next to the code:

1. **Files ranking:** given the paths `src/app.rs`, `crates/kludge-core/src/app.rs` and `docs/APP.md`, the query `kcapp` ranks `crates/kludge-core/src/app.rs` first, and the returned match indices point at the matched chars.
2. **Files walk:** it respects `.gitignore` (a temp dir with an ignored `target/`), and stops at the cap.
3. **Text query:** `foo(` isn't a valid regex, so it's searched as a literal and finds a line containing `foo(`; `fo+` is searched as a regex.
4. **Generation filter:** results tagged with an older generation are dropped after the query changes.
5. **Debounce:** a pure `due(now, last_edit, delay)`. Semantic doesn't fire under 3 chars or inside 400 ms, and fires once after that.
6. **Semantic root filter:** hits whose `repo_root` is another root are dropped, and the list is truncated to 30.
7. **Ask prompt:** the prompt numbers the snippets `[1]..[n]`, caps them at 8 hits and 60 lines each, and includes the question.
8. **Ask submit rule:** `should_submit(query, last_asked)` is true only when the query is non-empty and differs from the last ask.
9. **Ask streaming:** an echo-kind agent session streams `Token`s into the answer, and `Done` stops the spinner. The test uses the echo factory, not a network agent.
10. **Key routing:** with the modal open, `q`, `1`, `Alt+2` and `Space` don't reach the shell or the tab; `Tab` cycles the mode and keeps the query; `Esc` closes it.
11. **`OpenAt`:** the Editor's `open_path_at(path, Some(12), Some(5))` puts the cursor at `(11, 4)`.
12. **Leader trees:** `<leader> f` and `<leader> /` appear in both the global and the editor which-key rows.
13. **Isolation:** an open modal in session A has no effect on session B's `App`. Construct two `App`s over one `Services` and check that B's `search` is `None` and that B's render output is unchanged.

## Measurement

Run everything in a `--release` build on an idle machine: no other kludge
server, and ollama/embeddings either consistently up or consistently
down across runs.

- **Files, per-keystroke latency:** time from query change to ranked list, on this repo and on one large repo of at least 50k files. It must be under 16 ms p95 on the large repo. Also report the walk time for each; it isn't gated but gets reported.
- **Idle cost:** with the modal open and no typing for 10 s, the redraw count stays flat. Use the existing render counter, or add a debug counter. Report CPU% from `ps`, which should match having no modal open.
- **Text:** first-result latency for a common identifier on the large repo, for both `rg` and the in-process fallback (`PATH` without `rg`).
- **Semantic:** query-to-results time with the bundled embedder, averaged over 5 queries, after warm-up.
- **Two clients:** follow the CLAUDE.md recipe, with an isolated `XDG_RUNTIME_DIR` and `KLUDGE_LANCE_PATH` and two `script(1)` clients. Open the modal and run an Ask in client A. Client B's screen must not change, and B's chat transcript gains no entry.

## Builder brief

Implement the **workspace search modal** in kludge (repo
`/Users/vgupta/source/rust/kludge`). Read `CLAUDE.md` (especially the
"Daemon-era rules"), `crates/kludge-core/CLAUDE.md` and
`crates/kludge-tab-api/CLAUDE.md` first. Do not commit.

**What:** a shell-level overlay (`crates/kludge-core/src/search/`, a
field `search: Option<SearchModal>` on `App` beside `palette`/`help`)
with four modes that `Tab` / `S-Tab` cycle: Files, Text, Semantic and
Ask. It has a query line, a results list on the left, a preview on the
right, and Enter opens the selection in the Editor tab at its line.

**Plumbing:**
- `kludge-tab-api`:
  - add `enum SearchMode { Files, Text, Semantic, Ask }`;
  - add `TabAction::OpenSearch { mode: SearchMode, query: Option<String> }` and `TabAction::OpenAt { path: PathBuf, line: Option<u32>, col: Option<u32> }` (1-based);
  - add `Tab::search_root(&self) -> Option<PathBuf>`, default `None`;
  - add `Tab::open_path_at(&mut self, path: &Path, line: Option<u32>, col: Option<u32>)`, whose default calls `open_path`.
  - Each gets a one-line doc comment.
- **Editor:**
  - `search_root` returns `current_project_root`.
  - `open_path_at` does what `handle_grep_key`'s Enter does today: `open_or_focus`, then set `buf.editor.cursor`.
  - Add `("f", "search files")` and `("/", "search text")` to `LEADER_TREE`, and handle them in the leader handler by posting `OpenSearch`.
  - `:grep <pat>` posts `OpenSearch { Text, Some(pat) }`.
  - Delete the old grep overlay: `grep_overlay`, `grep_rx`, `render_grep_overlay`, `handle_grep_key` and the `GrepHit` import.
  - Move `crates/kludge-tab-editor/src/grep.rs` to `crates/kludge-core/src/search/grep.rs`, and drop the editor's `regex`/`ignore` deps if they're unused.
- **Files tab:** `search_root` returns its cwd. **Git tab:** it returns the selected repo root.
- **Shell:**
  - Root resolution: the active tab's `search_root()`, else `kludge_agents::coder::find_repo_root(ctx.cwd())`. Never the process cwd.
  - Add `("f", "search files")` and `("/", "search text")` to `GLOBAL_LEADER_TREE` and the shell's leader resolution. `resolve_leader` is pure, so extend it and its tests.
  - `Alt+F` opens Files mode from anywhere, handled where `Alt+P` is.
  - Add a palette entry.
  - Route `OpenSearch` and `OpenAt`. `OpenAt` goes by `TabRole::Editor`, calls `open_path_at` and activates that tab.
- **Registry:** put one `Arc<AgentRegistry>` on `Services`, built once with addon registrations, which today happens wherever the chat's manager gets its registry. Pass the same `Arc` to `AgentManager::with_registry` and to search. Search must not use `kludge_agents::spawn_session`, which knows only the built-in kinds.
- **Config:** `[search] ask_agent = ""` (optional; empty means `Config::default_agent()`). Add it to `DEFAULT_TOML` with a comment and to the config CLAUDE.md.

**Backends.** Every backend runs off the UI thread, and results arrive
over `std::sync::mpsc`, tagged with a generation `u64`.
- **Files:**
  - On open, walk the root with `ignore::WalkBuilder` (gitignore-aware, files only, cap 200k) on a std thread, streaming batches.
  - Rank with `nucleo-matcher` (already a dep; see `help.rs` for how match indices are extracted) on every keystroke, top 200, with matched chars highlighted.
  - The walk is per open. No cross-open cache is needed, but report the walk time.
- **Text:**
  - Use the moved `grep.rs`. If `regex::Regex::new(q)` fails, search the query as a literal (`rg -F`, or `regex::escape` in-process).
  - Debounce 150 ms. Each new query drops the old receiver. Keep the 500-hit cap.
- **Semantic:**
  - `Index::search(q, 120)` on `rt.spawn_blocking` or a std thread. It calls `block_on` internally, so never run it on a tokio worker or the UI thread.
  - Keep hits whose `repo_root` equals the root (compare canonicalized paths), then truncate to 30.
  - Debounce 400 ms, minimum 3 chars. Cache by query for the modal's lifetime.
  - If `index.chunk_count() == 0`, or no hits match this root, show "no index for <root> · run !index in chat". An embedding error becomes a one-line message in the results pane.
- **Ask:**
  - Submit on Enter when `should_submit(query, last_asked)`, i.e. the query is non-empty and differs from the last ask. Otherwise Enter opens the selected source.
  - Retrieve with `search_multihop` (or `search`, per `config.coder.multihop_retrieval`), filtered to root, top 8.
  - Build a prompt with the question, numbered `[n] path:start-end` snippets (at most 60 lines each), and an instruction to answer concisely and cite `[n]`. Put this in a pure `build_ask_prompt` fn.
  - Spawn a one-shot `Session` via the shared `AgentRegistry::spawn(&cfg, &rt, &session_ctx)`, with the agent from `[search] ask_agent` or `default_agent()`. Send the prompt through `user_tx`, following the Git tab's commit drafter for the exact message shape. Stream `AgentEvent::Token` into the answer, and drop the session on `Done` or `Error`, or when the modal closes.
  - No agent configured → the message "no agent for Ask · set [search] ask_agent".
  - **Never touch `ChatPane` or its lock for any of this.**

**Draining:** a `SearchModal::poll(&mut self) -> bool` called from
`App`'s loop tick, which returns whether anything changed so the settle
window redraws. `render` must be pure: it drains no channels.
Closing the modal drops all receivers and the session.

**Layout:**
- A centred 90% × 80% panel, drawn with `Clear`.
- Row 1: mode chips (active reversed) and the root on the right.
- Row 2: the query with a cursor.
- Body: results 45% on the left and preview 55% on the right. If the panel is under 100 columns wide, stack the preview below at 40%.
- Footer: count · backend (`rg` / `in-proc` / `index` / agent name) · elapsed time or a spinner.

The preview:
- A file's first screen, highlighted with `kludge_buffer::syntax::highlight_text` (added in the last change) and read on a worker. Cache previews by path for the modal's lifetime, and never read a file in `render`.
- For hits, the surrounding lines with the hit line tinted.
- In Ask mode, the wrapped answer, then the selected source's snippet.

**Keys while open:**
- The modal consumes every key; nothing reaches the tab or the shell (not `q`, digits, Alt+digit or leader).
- Printable keys edit the query, and so does Backspace.
- `Up`/`Down`/`PgUp`/`PgDn` move the selection; `Shift+Up`/`Shift+Down` scroll the preview.
- `Tab`/`S-Tab` cycle the mode and keep the query.
- `Enter` behaves as above; `Esc` closes.
- No Ctrl bindings.

**Rules you must not break:**
- The modal state is per session (on `App`).
- No blocking I/O on the UI thread or under the chat lock.
- `.lock().unwrap_or_else(|e| e.into_inner())` on any shared mutex.
- No tab touches the terminal.
- No new dependencies. If you think you need one, stop and report.

**Tests:** implement all 13 in the plan's "Tests that must pass". Pure
helpers (ranking, literal-vs-regex, debounce `due`, generation filter,
root filter, `build_ask_prompt`, `should_submit`, `resolve_leader`) are
unit-tested directly. Ask streaming uses the echo agent kind.

**Gates:**
- `cargo test --workspace`.
- `cargo check --no-default-features -p kludge-core`.
- `cargo clippy --workspace` clean on touched code.
- `cargo build`, then a manual smoke with `--standalone` under `script(1)` with an isolated `XDG_RUNTIME_DIR` / `KLUDGE_LANCE_PATH`, opening the modal from the Editor and from the Files tab in each mode.
- Then the two-client check from the plan's Measurement section.

**Docs:**
- Root `CLAUDE.md`: global keybindings table rows for `<leader> f`, `<leader> /` and `Alt+F`.
- `crates/kludge-core/CLAUDE.md`: a "Workspace search" section covering modes, keys, backends, threading and degraded states.
- `crates/kludge-tab-editor/CLAUDE.md`: replace the `:grep` section with a pointer.
- `crates/kludge-config/CLAUDE.md`: `[search]`.

**Report back:**
- files changed;
- which existing code you reused and which you moved;
- how the registry got onto `Services`;
- the test results;
- the Measurement numbers (Files p95 per keystroke on this repo and on a ≥50k-file repo, walk time, idle redraw count, Text first-result time for rg and in-proc, Semantic mean time);
- the two-client result;
- anything you couldn't verify or deviated on.
