# K2 (v5.1.0): decisions, repo hubs, self-upgrading index, the K1 gaps

The second slice of `docs/plans/knowledge-graph-notes-and-code-rag.md`
(sections 2, 3 and 6 there), plus the K1 gaps `kg-slice-1.md` left
open and one debugger leftover from 5.0.2. Owner, 2026-10-16: "let
start on those. please handle any conversions as a part of when i run
5.x.x at work" and "along with the follow up items".

Two builders in parallel, in worktrees, merged by rebase: **B1 the
library and the server** (kludge-kg, kludge-dap, kludge-core),
**B2 the tabs** (kludge-tab-notes, kludge-tab-editor, kludge-tab-api).
The data shapes B2 reads are fixed here so B2 can code against them
before B1 lands. No new crates; `toml` (already in the workspace via
kludge-config) becomes a kludge-kg dependency for the manifests.

## 0. Upgrades convert themselves (B1)

The owner runs each 5.x.x at work by `git checkout vX.Y.Z &&
./scripts/install.sh --upgrade && kludge server restart`. Nothing
beyond that line is ever typed again: no `!index --reset`, no `kludge
kg index --all`. 5.0.0 asked for one, and it is the last time.

- **`INDEX_VERSION` is the contract.** Any change to what a run stores
  (chunk shape, payload fields, symbol fields, edge kinds, the hub
  rows) bumps it; K2 bumps it to `"6"`. `Index::stale_roots() ->
  Vec<PathBuf>`: the indexed roots whose `index_version:<root>` is not
  the current one (a 4.x store with no versions at all counts every
  root), plus `all_roots()`'s configured roots never indexed.
  `needs_rebuild()` stays (`!search` still answers over the old chunks
  meanwhile).
- **`IndexUpgrade` (kludge-core, `index_upgrade.rs`)**, the
  `UpdateCheck` shape: `Arc<IndexUpgrade>` on `Services`; `maybe_start(
  now)` from the server loop (the same place `update.maybe_start` is
  called), cheap when nothing is due; it claims when `stale_roots()` is
  non-empty, no run is in flight and the last attempt is 60 s old; a
  worker thread `kludge-index-upgrade` runs `index.index_all(&roots,
  progress)` root by root (each run holds its root lock, so a `kludge kg
  index` or `!index` at the same time just waits; a root's run re-cuts
  every file whose `v` is below `FILE_VERSION`, as K1 does). The
  embedder is the shared one (the bundled model loads on this thread;
  ollama over HTTP). When `embedder.unavailable_reason()` is `Some`, the
  claim fails and the notice says why; it tries again a minute later.
- **The status row says what is happening**, in the slot the update
  notice uses (`app.rs` ~2120, `services.update.notice()`): `index:
  upgrading to 5.1 - 2 of 5 repos (api)` while it runs, `index upgraded
  to 5.1 (5 repos, 2m 10s)` for the next 30 s after, `index: upgrade
  waiting - <reason>` when the embedder is not there. The update notice
  wins when both are up. `kludge server status` prints the same line.
  The chat's `STALE_INDEX_LINE` becomes `index: upgrading in the
  background (N repos left) - results may be partial until it ends`;
  `kludge kg search` prints it too. `!index --reset` and `kludge kg
  index --all` still exist for a model change.
- **Notes-side shapes change additively** (`#[serde(default)]` fields,
  as `pinned` / `attachments` / `category` did), so a note saved by 4.x
  or 5.0 loads unchanged; a store-level change (FTS specs) goes through
  the store's own `FTS_VERSION` as today. Rule, into the root
  `CLAUDE.md` working agreements: *"A data change ships with its
  conversion: the index through `INDEX_VERSION` and the upgrade pass,
  the notes through serde defaults, the store through its version
  keys. A release never asks the user to run a rebuild."*
- Tests (kludge-core `index_upgrade::tests`, `HashEmbedder`, a temp
  store): a store at version `"5"` with two indexed roots and one
  configured root -> `maybe_start` claims once, the worker runs, every
  root is at `"6"`, the notice texts in order, a second `maybe_start`
  during the run does not claim; an unavailable embedder -> the waiting
  notice and no run; an empty store -> nothing claimed. kludge-kg:
  `stale_roots` over the three cases. The CHANGELOG `Upgrading` line
  says: nothing to run; the index upgrades itself on the first start
  (minutes on the bundled model; the status row shows it).

## 1. The K1 gaps (B1)

- **a. A method inside a short class is found by name.** A class under
  `chunk_lines` is one chunk tagged with the class, so a query naming
  `UserRepo.find` boosted nothing and the hit said `class UserRepo`.
  Fix in `hybrid.rs`, no re-cut: the identifier boost also fires for a
  chunk whose `(path, start..=end)` *contains* a named symbol's lines
  (`kg/symbols` gives `path`, `start`, `end` by name / qualname), and
  such a hit reports that inner symbol (`Hit.symbol` / `kind` /
  `signature` from the symbol, `Hit.symbol_label()` unchanged). Test:
  a 20-line class with two methods, query `UserRepo.find` -> first hit's
  symbol is `UserRepo.find` (Method), snippet the class chunk.
- **b. `uses` edges into a new symbol from unchanged files.** After a
  run's per-file edge pass, the names that are new this run (not in
  the name map built at the start, unambiguous in the repo) are looked
  up in `fts_kg_chunks` (`search_any` on the bare name, this repo, up
  to 200 rows) and the files those chunks belong to, when not already
  in `changed`, get their edge pass re-run (read the file, scan the
  identifiers, replace its edges as a changed file would). More than
  50 new names in one run -> every file of the root gets the edge pass
  (a first index does this anyway). Test: index `a.py` (calls
  `load_user`) then add `b.py` defining `load_user` -> the edge
  `a.py -> b.py#load_user` exists after the second run without `a.py`
  changing. Probe: the 50k-line fixture's incremental run with one new
  symbol, before / after.
- **c. The bundled-model path, checked by eye** (a mechanic task in
  Verification, not code): an isolated daemon with `[router.embeddings]
  backend = "bundled"` indexes a fixture repo through `kludge kg index`
  and answers `kludge kg search` / `symbol` with the bundled model; the
  TUI rows (`!search`, Notes Related code, the DB view's `v`) screens
  captured under `script(1)` and pasted into "What shipped".

## 2. Decision notes, linked into the code (B2, the KV shape fixed here)

- **The `decision` template is built in** (`templates.rs`:
  `DECISION_TEMPLATE`), used when the templates category has no note
  titled `decision` (a user's own wins):

  ```
  # {{title}}

  ## Context

  ## Options considered

  ## Decision

  ## Consequences

  ## Links
  {{links}}
  ```

  A decision note gets tags `decision` and `repo:<name>` (when made
  from a repo), category `[notes] decisions_category` (new, default
  `decisions`). `n` in the Notes list offers `decision` first when the
  built-in is in use.
- **Repo-qualified code links** `[[repo:path#symbol]]` (`repo:`
  optional; `kludge:crates/kludge-dap/src/manager.rs#run_actor`).
  `links::parse_link` gains `repo: Option<String>` (a prefix before the
  first `/` ending in `:` with no `.` and no space; `C:` is not a
  concern). Resolution (`links::resolve`, `CodeLookup`): a note title
  wins as today; else the symbol table - `CodeLookup::symbol_in_index(
  repo: Option<&str>, path: &str, symbol: &str) -> Option<(PathBuf,
  u32)>` through `Index::symbol` (the `Arc<Index>` the tab has for
  Related code), path matched by suffix, the repo by its name
  (`Hit::repo_name` logic) or canonical root; the workspace walk stays
  as the fallback for an unindexed file. `[[` autocomplete: after `#`
  on a code target the file's symbols from the index (`symbols_in`).
- **`notes/code_links`** (KV, written by the Notes tab whenever
  backlinks are rebuilt - `build_backlinks`'s moment - and read by the
  editor): key `repo \0 path \0 symbol` (`repo` as the link wrote it or
  empty, `symbol` empty for a file link; `path` as written) -> JSON
  `[{ "id": "<note id>", "title": "...", "line": n }]`. Rebuilt whole
  (`clear` then `put_many`), a few hundred rows at most. `INDEX_TABLES`
  does not list it (it is the notes' table; `kludge db clear-index`
  leaves it; a notes trash / delete rebuilds it).
- **Editor keys** (`<leader> t` group, `LEADER_TREE` rows `t d` /
  `t n`, lowercase):
  - `<leader> t d` - a decision note for the symbol under the cursor:
    the enclosing symbol by `kludge_kg::symbols::scan` on the buffer
    text (depth 2 first, then 1; the file when none) and the repo name
    from the nearest `.git` ancestor (`current_project_root` first) ->
    `TabAction::OpenTabAt { name: "Notes", target:
    "new:decision:<repo>:<path>#<symbol>" }` (the K1 `OpenTabAt`; the
    Notes tab's `open_target` creates the note from the template, title
    `Decision: <symbol>` (editable), `{{links}}` = `[[repo:path#symbol]]`,
    tags, category, and enters edit mode on the Context line). The
    Notes tab is built on first use by the shell as for any route.
  - `<leader> t n` - the notes linking to this symbol or file: read
    `notes/code_links` for `(repo, path, symbol)`, then `(repo, path,
    "")`, then `("", path-suffix, ..)` (a link written without the repo);
    the `lsp_ui::Picker` lists `title  (line n)`; `Enter` ->
    `OpenTabAt { "Notes", "note:<id>:<line>" }` (the Notes tab opens the
    note at that line). None -> `no notes link here (<leader> t d
    writes one)`.
  - An end-of-line note on a definition line, `2 notes`, dim, when
    `[editor] note_links = true` (new, default off): from the same
    table, looked up per buffer on open and after each
    `notes/code_links` rebuild (the tab polls the table's generation
    the way `sync_shared` compares versions: a `notes/code_links`
    `_gen` row, bumped on rebuild). `Buffer::set_eol_note` is the
    mechanism (`g l` uses it); nothing per keystroke.
  - Here rows (`EDITOR_NORMAL_HERE`: `<leader> t d`, `t n`), the `t`
    sheet, `help_lists_every_...` tests, `docs/guides/editor.md`.
- Tests: `links::tests` (repo-qualified forms resolve through a fake
  `symbol_in_index`; the fallback), `templates` (the built-in decision
  template expands with links; a user `decision` note wins), the
  `notes/code_links` rows after a save / trash (`tab_tests`), the Notes
  `open_target` forms (`new:decision:..`, `note:<id>:<line>`), the
  editor's `t d` posts the action with the right symbol (a Python
  fixture, cursor in a method), `t n` lists the fake table's rows and
  `Enter` posts `OpenTabAt`, the eol note on and off.

## 3. Repo hubs, manifest edges, HEAD-change re-index

### kludge-kg (B1)

- **`kg/repos`** (KV, in `INDEX_TABLES`): `<canonical root>` -> JSON
  `RepoHub { name, root, package: Option<String> (the manifest's own
  name), languages: [(lang, files, lines)], layout: [String] (the
  top-level entries with file counts, <= 30 lines, from the dir map),
  entry_points: [(path, label)], deps: [Dep { name, version:
  Option<String>, kind: "runtime" | "dev", manifest: path }],
  symbols: usize, chunks: usize, indexed_at: i64 }`, written at the end
  of every `index_repo` run (the run already has the walk and the
  scans; the manifests are read then). `Index::hub(root) ->
  Option<RepoHub>`, `hubs() -> Vec<RepoHub>`.
- **Manifests** (`manifests.rs`, pure, tested per format): `Cargo.toml`
  (`[package] name`, `[dependencies]` / `[dev-dependencies]` keys and
  versions, `[workspace.dependencies]`; `toml`), `pyproject.toml`
  (`[project] name`, `dependencies` PEP 508 strings -> the name before
  the first of ` [<>=!~;(`; `[project.optional-dependencies]` as dev;
  `[tool.poetry.dependencies]` keys), `requirements*.txt` (one per
  line, comments and `-r` skipped), `package.json` (`name`,
  `dependencies`, `devDependencies`; serde_json), `go.mod` (`module`,
  `require` block). Top level of the root only, plus one level down
  for a monorepo (`packages/*/package.json`, `crates/*/Cargo.toml`).
- **Entry points** (`hub.rs`, a regex table, tested): Python `if
  __name__ == "__main__"`, `app = FastAPI(`, `app = Flask(`, `def
  main(`; TS / JS `express()`, `createServer(`, `package.json`
  `main` / `bin` / `scripts.start`; Rust `fn main`, `[[bin]]`; Go `func
  main`; a `Jenkinsfile`; `Dockerfile` `ENTRYPOINT` / `CMD` (the line).
  Label = the symbol or the line, <= 80 chars.
- **Edges**: kind `dep` from the repo node (`repo \0 \0`, as a file
  with no path) to `dep \0 <name>`; kind `depends` repo -> repo when a
  dep name equals another indexed root's `package` (both directions
  readable, `edges_in` on the target repo node lists who depends on
  it). Replaced per run with the hub.
- **`Index::watch_targets(root) -> Vec<PathBuf>`**: `.git/HEAD`, the
  file `HEAD` names when it is a `ref:`, `.git/packed-refs` (those that
  exist). **`IndexJobs`** (kludge-core, in `index_upgrade.rs`, the same
  worker as section 0): a queue of roots; `GitWatch` polls every
  indexed root's targets' mtimes every 30 s on the server loop (cheap
  stats, no I/O otherwise), a change -> the root queued after a 5 s
  debounce -> `index_repo(root)` on the worker. `[coder.index]
  watch_git = true` (new). Never on a file save; the editor's gutter
  check is unrelated. The status row shows `index: re-indexing api
  (branch changed)` while it runs. Test: a fixture repo indexed, its
  `HEAD` rewritten -> the root is queued once, the run happens, a
  second poll queues nothing.
- `kludge kg hub <root|--all> [--json]` (the hub as text: name, langs,
  layout, entry points, deps, who depends on it; JSON the struct) and
  `kludge kg deps [--json]` (every `depends` edge). Through the store
  directly (read).
- Tests: `manifests::tests` one fixture per format, `hub::tests` entry
  points, `index::root_tests::a_run_writes_the_hub_and_dep_edges`
  (two roots, one depending on the other's package -> the `depends`
  edge both ways), `stale_roots`, the probe reports the hub cost
  (should be sub-millisecond past the manifests).

### Notes (B2)

- **A hub note per repo**, `repo: <name>`, category `repos`, tags
  `repo:<name>` and `generated`: `kludge_tab_notes::hubs::materialise(
  store: &NoteStore, hubs: &[RepoHub]) -> usize` (public, called by
  kludge-core after every index run - the `KgIndex` handler, `!index`,
  the upgrade pass, the git watch - behind `tab-notes`; and by the
  Notes tab on its own refresh when the hub's `indexed_at` is newer
  than the note's `updated_at`). Body: `## Languages`, `## Layout`,
  `## Entry points`, `## Dependencies` (`depends on: [[repo: web]]`
  for an indexed one), `## Decisions` (`[[Title]]` of every note tagged
  `decision` and `repo:<name>`, newest first), then `## Notes` - the
  user's own section, kept verbatim from the existing note (everything
  from the `## Notes` heading on). A missing hub (root un-indexed /
  cleared) leaves the note. The vault writes `generated: true` in the
  front matter; an external edit above `## Notes` is overwritten by
  the next generation (the guide says so). `@ ` marks hub notes in the
  list and the graph.
- Test: materialise twice -> one note, the `## Notes` section kept, the
  decisions listed; a vault round-trip keeps `generated: true`.

## 4. The graph view's new nodes (B2)

`G` stays the text tree (`graph.rs`); rows gain a kind: `* ` the root
note, `-> ` / `<- ` notes, `@ ` a hub note (by its tags), `# ` a code
link's target (`[[repo:path#symbol]]`, the title shown as
`repo:path#symbol`), `? ` a missing note (today's `(missing)` tail
stays). A `#` row expands one level to its `uses` neighbours from
`kg/edges` (`edges_out` / `edges_in` through the `Arc<Index>`, at most
10 each, `# ` rows, depth capped as the tree's). `Enter` on a `#` row
-> `TabAction::OpenAt` (path, line from the symbol table); on an `@`
row the hub note; `1` / `2` / `3` set the depth (default 2; the Notes
tab's digit claim while the graph is up - `claims_digit_key`); the
filter line as today. Here rows and `help_here` for the graph state.
Tests: `graph::tests` with a note linking a symbol and a hub (rows,
prefixes, `Enter` targets), the depth keys, ASCII (the glyph guard's
`notes:graph` screen gets a code row).

## 5. The CLI for issei (B1, kludge-core)

`kludge notes add --title <t> [--template decision] [--link
<repo:path#sym>]... [--tag <t>]... [--category <c>] [--body-file <f>|-]`
(feature `tab-notes`; through the server when one runs -
`ClientMsg::NotesAdd { note }` -> `ServerMsg::NoteAdded { id }`, so the
resident model embeds it; else the store directly) and `kludge kg
links <repo:path#sym> [--json]` (the notes linking there, from
`notes/code_links`). `kludge --help` lists them. Tests: `notes_cmd`
against a temp store (the decision template filled, the tags), the
codec round-trip for the two messages.

## 6. The `\r` progress line in the debug console (B1: kludge-dap, kludge-tab-editor's `dap_console.rs`)

5.0.2 left a `\r`-driven bar as one console line per 150 ms flush. The
trace stays append-only; the console replaces. `DapTrace::log_output`:
a piece logged by `flush_partial_output` (no newline yet) gets the
prefix's tenth column `+` (`.. stdout+`, `.. stderr+`; `output_prefix`
takes a flag); when the next output of that category begins with `\r`
and the previous line of the category was a `+` line, the new line
gets `<` instead (`.. stdout<`): "replaces the previous line of this
category". `console_line` returns `(kind, body, replaces: bool)`;
`append_log` with `replaces` on a console line whose previous row is
the same kind drops that row first (`JsonDoc::truncate_lines(n)`, new:
`text.truncate(starts[n])`, `starts.truncate(n)`; the row's entry in
`dap_console_rows` goes with it; the cursor and `top` clamp). The
protocol view keeps every line. Test: `" 10%"`, flush, `"\r 50%"`,
flush, `"\r100%\n"` -> the console has one line `100%`, the protocol
view three; a `\r` line of another category does not replace.

## Not in K2

The neighbourhood retriever, `!design`, `!why`, `kludge kg
neighbourhood`, MCP (K3). A mention scanner. Tree-sitter.

## Gate

Each builder: `cargo test --workspace --no-fail-fast` exit 0, plain
`cargo build -p kludge-core`, `cargo check --no-default-features -p
kludge-core --tests`, `cargo check -p <each touched crate> --tests` on
its own, 0 warnings dev and release (all targets), the glyph and key
guards, `no_capital_bindings`. B1 reports the probe numbers (the
incremental run with a new symbol; the hub cost; the upgrade pass over
the fixture). The session merges B2 onto B1 by rebase, runs the gate on
the merge, and the mechanic's bundled-model check (1c) runs on the
merged tree before the tag.

## Verification by eye (mechanic, before the tag)

An isolated daemon (`XDG_RUNTIME_DIR=/tmp/kg2 KLUDGE_DB_PATH=/tmp/kg2/
kludge.db KLUDGE_CONFIG_PATH=...` with `backend = "bundled"` and two
fixture repos as `[coder.index] roots`, one depending on the other):
start the server on a store carrying a version-5 index (copy one made
by `v5.0.2`'s `kludge kg index`) -> the status row shows the upgrade
line, then `index upgraded`; `kludge kg hub --all`, `kludge kg deps`,
`kludge kg search` with a method name of a short class; `kludge notes
add --template decision --link ...`; the Notes tab's hub note and `G`
with a `#` row; the editor's `<leader> t d` / `t n`. Screens pasted
into "What shipped". Never against the owner's running server.

## What shipped (B1)

Branch `worktree-agent-a546d7a08c71e9bf9`, one commit `wip: K2 B1 -
library and server` on `5b8e7f5` (the `RepoHub` shape commit; the field
set is unchanged).

**0. Upgrades convert themselves.** `INDEX_VERSION` = `"6"`.
`Index::stale_roots()` (indexed roots - existing directories - whose
`index_version:<root>` differs; every indexed root when only the
index's own version is old; then the configured roots never indexed
that exist) and `Index::outdated_root_count()` (the same count from
store reads only, for the chat's line under its lock). A missing
(unmounted) indexed root no longer blocks the index-level version.
kludge-core `index_upgrade.rs`: `IndexUpgrade::new(on_run_done:
RunHook)` on `Services::index_upgrade` (a no-op hook today);
`maybe_start(now, &index, watch_git)` from every session's
`poll_async` **and once from `serve()` at server start** (so a `kludge
server restart` starts the pass before anyone attaches); the stale
check once a minute, `unavailable_reason()` -> the waiting line; one
worker `kludge-index-upgrade` running `index_repo` per queued root, the
hook after each. The hook is also called by the `KgIndex` handler and
on `!index`'s worker (`ChatPane::set_index_hook`), so B2's
materialisation follows every manual run too (not the chat's
save-watcher re-index). Status row: the update notice wins, else the
index line (`App::index_notice`, read in `poll_async`, a change
repaints). `kludge server status` prints it (`ServerStatus::index`,
**protocol 14 -> 15**; else `index: up to date (N roots)`). The chat /
CLI line is `chat::stale_index_line(n)`. The root `CLAUDE.md` rule is
in the working agreements.

**1a.** `hybrid.rs`: `Named::spans` (each named symbol's lines by
`(repo, path)`); a chunk holding a named symbol's lines whole gets the
boost and reports that symbol (`Hit.symbol` / `kind`; `Hit` has no
signature field, so the plan's "signature" has nowhere to go). **1b.**
`write_symbols` returns the old names; a run's `touched` names (defined
anew, or no longer defined - removed names too, so a name that becomes
unambiguous also links) that now name one definition in the repo are
looked up in `fts_kg_chunks` (200 rows) and those unchanged files get
`file_edge_pass`; over 50 names (or no full-text index), every file.

**3 (kg side).** `manifests.rs` (`Cargo.toml` incl. `[[bin]]` and
`[workspace.dependencies]`, `pyproject.toml` incl. poetry and scripts,
`requirements*.txt` - `dev` / `test` in the name makes them dev -,
`package.json` incl. `main` / `bin` / `scripts.start`, `go.mod` without
`// indirect`), read from the walked files at depth <= 2 directories
(the root's first: its package is the hub's). `hub.rs`: `FileHub {
lines, symbols, entries }` per file in the meta (a 5.0 meta has none:
read once, no re-cut), the entry-point table (a substring needle in
front of each regex: it kept the full-index cost at 1.3 s), `layout`,
`lang_label`, `write_hub` (**not rewritten when nothing in it changed,
so `indexed_at` only moves with a real change** - B2: a hub note keyed
on it is not rebuilt for every save), `watch_targets` (a worktree's
`.git` file and `commondir` followed). `edges.rs`: `DEP` / `DEPENDS`,
`SymbolId::repo_node` / `dep`, `write_repo_edges` (both directions
against every other hub, names normalised), `depends_edges()`.
`Index::clear` empties every table after the chunks (`kg/repos`
included). `toml = "0.8"` is a new kludge-kg dependency (already in the
tree via kludge-config: no new crate in the build). **IndexJobs /
GitWatch** are one queue on the same `IndexUpgrade` (the plan's two
names, one worker): every 30 s the targets' mtimes, a change queued
after 5 s, `index: re-indexing <name> (branch changed)` while it runs.
`[coder.index] watch_git = true` (kludge-config, `DEFAULT_TOML`).
`kludge kg hub [<root>|--all] [--json]` (default: this directory) and
`kludge kg deps [--json]`.

**5 (my half).** `kludge kg links <repo:path#sym> [--json]` over
`notes/code_links` (`parse_code_target`; path by suffix; a link stored
without a repo matches any; a file target lists every link into the
file; the `_gen` row skipped). `kludge --help` lists hub / deps /
links.

**6.** kludge-dap `trace.rs`: `output_prefix(category, mark)`, `+` on a
piece logged before its newline, `<` on the first line of output that
starts with `\r` (not CRLF) right after an open line of its category
(`Pending::open`, **kept across a session's end** - unlike the styles:
the session notes between two sessions' rows stop the console's
same-kind check, and keeping it lets a test flush with `ZERO`).
kludge-tab-editor `dap_console.rs`: `console_line -> (kind, body,
replaces)`, `console_batch(lines, prev)`, `append_log(.., drop_last)`.
kludge-buffer `JsonDoc::truncate_lines(n)` - **drops the newline before
line `n` too** (the plan's `text.truncate(starts[n])` would leave the
kept last line ending in `\n`; `truncate_lines_drops_the_tail` shows
the append after it). No `lib.rs` edit in kludge-tab-editor was needed.

**Tests added.** kludge-kg: `manifests::tests` (6), `hub::tests` (3),
`hybrid::tests::a_method_inside_a_short_class_is_found_by_name`,
`edges::tests::a_new_symbol_gets_edges_from_unchanged_files`,
`many_new_names_re_run_every_file`, `index::root_tests::
a_run_writes_the_hub_and_dep_edges`, `stale_roots_over_an_old_a_current_
and_an_empty_store`, `a_50_meta_gets_its_hub_facts_without_a_re_cut`.
kludge-core: `index_upgrade::tests` (4), `kg_cmd::tests::
hub_deps_and_links_parse`, `hub_and_deps_over_two_repos`,
`links_read_the_code_link_table`, `app::session_switch_tests::
the_index_notice_shares_the_update_slot`; updated `client::tests::
status_names_sessions_model_and_threads`, the chat / kg_cmd stale-line
tests. kludge-dap: `trace::tests::a_carriage_return_after_an_open_line_
replaces_it` (and `+` in four 5.0.x expectations). kludge-tab-editor:
`dap_console::tests::a_progress_line_replaces_its_console_row` (one
poll and one poll per piece). kludge-buffer: `json_view::tests::
truncate_lines_drops_the_tail`. kludge-config: `watch_git` in
`retrieval_defaults_fit_an_8k_window`. kludge-ipc: the codec round
trip carries `index`.

**Probe** (`cargo test -p kludge-kg --release -- --ignored probe_
--nocapture`, the 50,680-line fixture, `HashEmbedder`; before = 5b8e7f5
with the same incremental probe lines):

| What | Before | After |
| --- | --- | --- |
| Index run | 1,290 ms | 1,302 ms |
| Re-index, nothing changed | 3 ms | 3 ms |
| Incremental, one new symbol 100 unchanged files name | 6 ms, 0 edges | 140 ms, 4,713 edges, `svc_0.py -> Optional` |
| Incremental, one new symbol nothing names | 6 ms | 8 ms |
| Hub (manifests + row + edges) | - | 181 us first run, 162 us no-change run |
| Upgrade pass 5 -> 6 over the fixture | - | 51 ms, 0 files re-cut, 361 us hub, stale after: 0 |
| Hybrid search median (20 queries) | 2.17 ms | 2.35 ms |

**Gate (B1's tree).** `cargo test --workspace --no-fail-fast`: exit 0,
1,868 passed, 0 failed. Plain `cargo build -p kludge-core`: 0. `cargo
check --no-default-features -p kludge-core --tests`: 0. `cargo check -p
<crate> --tests` on its own for kludge-kg, -core, -dap, -tab-editor,
-buffer, -config, -ipc: 0 each. Warnings (all targets): dev 0, release
0. The glyph and key guards ran in the workspace tests. The new
`index_upgrade` tests and the status-row test: 15 runs, all green.
rustfmt: every touched file that was clean at 5b8e7f5 is clean; the
already-unformatted ones (app.rs, chat.rs, manager.rs, trace.rs,
client.rs, kludge-config lib.rs, proto.rs) have exactly their old
rustfmt diff count.

**Smoke, isolated** (`HOME`, `XDG_RUNTIME_DIR`, `KLUDGE_DB_PATH` under
`/tmp/kb1`; ollama `nomic-embed-text`; two fixture repos, `api`
depending on `web_lib`): `kludge kg index` both, `kg hub --all` (the
sections above, `depends on: web` / `depended on by: api`, the
`app = FastAPI()` entry point), `kg deps` (`api -> web`), `kg search
UserRepo.find` (first hit `api/app/users.py:6-16  method UserRepo.find`
- the class chunk, 1a with the real embedder), `kg links` (no notes:
the note line). Then `kg/meta` set to `"5"` with sqlite3: `kg search`
prints `index: upgrading in the background (2 repos left) - ...`;
`kludge server start` with no session attached: `server status` shows
`index: upgrading to 5.0 - 2 of 2 repos (web)`, then `index upgraded
to 5.0 (2 repos, 0s)`; `kg/meta` all `"6"`; the log has `index
upgrade: <root> (0 file(s) cut, 2 ms)` per root. (`5.0` is this
build's version; the release's `5.1` reads `5.1`.) Not seen by eye:
the TUI status row (the mechanic's check).

**For the merge.** B2's `NotesAdd` / `NoteAdded` messages bump the
protocol too: one bump to 15 for the release is enough. B2 codes the
hub-note materialisation into the `IndexUpgrade::new` closure in
`Services::with_embed` (`app.rs`).

## What shipped (B2)

Builder B2 (the tabs), on a worktree branch off `5b8e7f5`; merged onto
B1 by the session.

**The cross-tab contract** (`kludge-tab-api/src/code_links.rs`, pure):
`notes/code_links` key / value encoding (`key`, `parse_key`,
`encode_refs`, `decode_refs`, `decode_gen`, `rows_from`), the lookup the
editor runs (`lookup(rows, repo, rel, Some((name, qualname)))`: symbol
links, then file links; `path_matches` is equal-or-`/`-suffix), and the
Notes targets (`decision_target` / `parse_decision_target`,
`note_target` / `parse_note_target`, `link_text`). B1's `kludge kg
links` can read the table through the same functions.

**2. Decision notes.**
- `templates.rs`: `DECISION_TEMPLATE` (as planned), `expand_with_links`,
  `decision_title`, `decision_tags`; the picker leads with the built-in
  (`BUILTIN_DECISION_ID`) unless a template titled `decision` exists.
- `links.rs`: `LinkParts { repo, path }` (`split_repo`; `target` keeps
  the prefix so titles / backlinks are unchanged), `resolve` asks
  `CodeLookup::symbol_in_index` first, the workspace walk second;
  `CodeLookup` gained defaulted `symbol_in_index` / `file_symbols` /
  `code_node` / `uses`; `WorkspaceCode::with_index` implements them
  over `Index::symbol` / `symbols_in` / `indexed_roots` / `edges_*`.
  `[[file#` autocompletes the file's symbols (`complete_symbols`).
- `notes/code_links` (`kludge-tab-notes/src/code_links.rs`): rebuilt in
  `reload()` (and `add_note`), written only when it changed, `_gen` + 1.
- `[notes] decisions_category = "decisions"`, `[editor] note_links =
  false` (kludge-config: two fields, two defaults, two `DEFAULT_TOML`
  lines).
- `Tab::open_target` on the Notes tab: `new:decision:<repo>:<path>#<symbol>`
  (the template, the link, tags `decision` + `repo:<name>`, the
  category, the cursor under `## Context`) and `note:<id>:<line>` (the
  note, the detail focused on that line). Refused while a note is being
  edited (status line).
- Editor (`kludge-tab-editor/src/note_links.rs`): `<leader> t d` /
  `<leader> t n` (`LEADER_TREE`, `LEADER_GROUPS` `t` = `test / notes`,
  `EDITOR_NORMAL_HERE`, a help section), the enclosing symbol by
  `kludge_kg::symbols::scan` on the buffer text (depth 2, then 1; the
  file when none), the repo from `current_project_root` / the nearest
  `.git`; the `lsp_ui::Picker` lists `title  (line n)`; the eol note
  from `poll` (the `_gen` row once a second, per buffer once per
  generation). **New dependency: `kludge-kg` in kludge-tab-editor** (and
  in kludge-tab-notes) - already in the tree through kludge-agents, zero
  added bytes.

**3. Repo hubs, Notes side** (`kludge-tab-notes/src/hubs.rs`):
`materialise(store, hubs) -> usize` (public), `hub_id(root)`,
`hub_title`, `is_hub`; the note as planned (`## Notes` kept verbatim,
unchanged text not rewritten, a missing hub leaves its note);
`generated: true` in the vault front matter (`render_file`, and
`parse_file` restores the tag from it); `@ ` in the list. Call sites:
`Services::after_index()` (kludge-core `app.rs`) -> the `KgIndex`
handler and the `NotesAdd` handler (`server/mod.rs`); `!index` through
`ChatPane::set_after_index(notes_cmd::hub_hook(..))` on its
`spawn_blocking` worker; the Notes tab itself on build (`with_index`),
`R` (when `any_stale`) and after saving a decision note (forced), on a
`kludge-notes-hubs` thread.

**Left for the merge:** B1's `IndexUpgrade::on_run_done` (the upgrade
pass and the git watch) - pass `services.after_index()` (or a
`notes_cmd::hub_hook(..)` closure, whose type is `chat::AfterIndex =
Arc<dyn Fn(&Index) + Send + Sync>`) where `app.rs` builds it.

**4. The graph** (`graph.rs` rewritten): `RowKind::{Note, Hub, Code,
Uses, Missing}`, marks `* -> <- @ # ?` (`(missing)` kept; a code row
reads `(line N)` / `(not in the index)`, its neighbours `(uses)` /
`(used by)`, 10 each), `tree(root, depth, code)`, `1` / `2` / `3`
(claimed while the graph is up), `Enter` on `#` -> `TabAction::OpenAt`,
on `@` the hub note; the title shows the depth; Here rows; the glyph
guard's `notes:graph` has a `#` row (the guard note links
`[[guard:src/lib.rs#run]]`; the DB guard step skips the new
`notes/code_links` table with one more `j`).

**5. `kludge notes add`** (`notes_cmd.rs`): the flags as planned
(`--link` accepts `[[..]]` too), through the server when one runs
(`ClientMsg::NotesAdd { note: NoteDraft }` -> `ServerMsg::NoteAdded {
id }`, `PROTOCOL_VERSION` 14 -> 15, codec round trip), else
`kludge_tab_notes::add_note` on the store directly; `kludge --help`
lists it. A `--body-file` replaces the template's text and gets a
`## Links` for links it lacks.

**Deviations.**
- The brief said the Notes tab already had an `Arc<Index>` for Related
  code; it had none (Related read the chunk table through the
  `VectorStore`). Added `NotesTab::with_index`, called from `app.rs`'s
  Notes slot.
- `n` now always opens the template picker (`(blank)` first, Enter =
  the old blank note), since the built-in decision template is always
  offered - as the plan says; two existing tests press `n Enter` now.
- The eol note uses the one `Buffer::set_eol_note` slot (kludge-buffer
  is B1's): one note per buffer, on the first linked definition line,
  `(+N more linked here)` when there are more; line blame owns the slot
  while on. Several notes per buffer would need a `Vec` slot in
  kludge-buffer (a follow-up). The note is not recomputed on edits (on
  open and after a rebuild, as the plan says), so it can sit a line off
  after an insert above it until the next rebuild.
- `notes_cmd.rs` also hosts `materialise_hubs` / `hub_hook` (the
  kludge-core side of section 3); `client.rs` got `notes_add` and the
  `NoteAdded` arm, `main.rs` the help line.

**Tests added** (all pass): kludge-tab-api `code_links::tests` (2);
kludge-tab-notes `links::tests::{repo_qualified_links_resolve_through_the_index,
symbols_complete_after_the_hash, workspace_code_reads_a_real_index}`,
`templates::tests::the_decision_template_expands_with_links`,
`code_links::tests::code_links_are_keyed_by_repo_path_symbol`,
`hubs::tests::{materialise_twice_keeps_the_users_section,
the_vault_file_says_generated}`, `add::tests::{a_decision_note_from_the_cli,
a_users_decision_template_wins}`, `graph::tests::code_and_hub_rows`,
`tab_tests::{code_links_follow_a_save_and_a_trash,
open_target_makes_a_decision_and_opens_a_note_at_a_line,
n_offers_the_decision_template,
the_graph_shows_code_and_hub_rows_and_takes_the_depth_keys,
help_lists_the_k2_keys, autocomplete_lists_a_files_symbols_after_the_hash}`;
kludge-tab-editor `note_links::tests::{the_enclosing_symbol_prefers_the_method,
the_eol_note_counts_symbol_and_file_links,
the_repo_root_is_the_project_or_the_nearest_git,
t_d_asks_the_notes_tab_for_a_decision_on_the_method,
t_n_lists_the_linking_notes_and_enter_opens_one,
the_end_of_line_note_follows_the_table}`; kludge-core
`notes_cmd::tests::{add_args_parse, add_writes_a_decision_note_to_the_store}`,
`server::tests::notes_add_and_the_hub_notes_run_in_the_server`;
kludge-ipc's `control_messages_round_trip` / `welcome_carries_client_settings`
carry the two messages.

**Not done / not verified by eye:** the binary was not run (the
mechanic's by-eye pass is on the merged tree, per the plan); the hub
rows are B1's, so `materialise` is tested on hand-built `RepoHub`s and
a hand-written `kg/repos` row.

## Merged (the session)

B1 fast-forwarded onto `5b8e7f5`, B2 rebased on top. Two conflicts,
both resolved toward one hook type: the chat's `index_hook`
(`index_upgrade::RunHook`) stays and B2's `ChatPane::after_index` /
`chat::AfterIndex` are gone; `notes_cmd::hub_hook` returns a `RunHook`
and is the closure `Services::with_embed` hands `IndexUpgrade::new`
(under `tab-notes`; a no-op otherwise), so the upgrade pass, the git
watch, `!index`'s worker and the `KgIndex` handler all materialise the
hub notes through the same hook. The `KgIndex` handler's second call
(`Services::after_index()`) was dropped; the `NotesAdd` handler keeps
it. `PROTOCOL_VERSION` 15 once. Gate on the merged tree: 1,895 passed,
0 failed, 72 ignored; plain build, slim check, 0 warnings dev and
release. Released as v5.1.0.
