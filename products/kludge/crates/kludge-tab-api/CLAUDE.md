# kludge-tab-api — the Tab contract

Tiny stable crate every tab depends on. Defines `Tab`, the trait
the app shell calls into, plus the cross-tab message + context
types. Pulled out of `kludge-core` during the Phase 1.3 revamp so
tab crates don't have to learn the whole app shell to compile.

## Types

- **`Tab`** — render / event / role / chat-context surface. Default
  impls keep additions backwards-compatible (e.g. `actions()` /
  `as_any_mut()` were added without breaking existing tabs).
- **`TabAction`** — outgoing requests a tab can post for the shell
  to perform between events (e.g. `OpenInEditorTab`, `SuspendAndRun`,
  `FzfSelect`, `RunChatCommand`, `IndexProject`). The shell drains
  one per built tab per tick via `take_pending_action`, the tab in
  front first - so a tab behind another can post one (the editor's
  `ActivateTab("Editor")` on a breakpoint hit).
- **`Tab::poll` / `Tab::polls_in_background`** — `poll` runs every loop
  on every built tab, in front or not; only the front tab's `true` asks
  for a redraw. A tab whose `poll` starts work that only makes sense
  while shown answers `polls_in_background() -> false` (the Cloud tab);
  default `true`.
- **`TabRole`** — stable identity for the role-y tabs (`Editor` /
  `Explorer` / `Git`). The shell builds `HashMap<TabRole, usize>`
  once at registration so role-keyed routes (e.g.
  `OpenInEditorTab`) survive addon-tab feature flips and tab
  reordering.
- **`TabSpec { key, name, role }`** — what the shell knows about a tab
  before it is built: the `[ui] tabs` name, what `Tab::name` will
  return, the `TabRole` (must match `Tab::role`). Tabs are built on
  first visit; the shell registers a spec + constructor per tab and
  builds the role map, the palette rows, the digits and the tab chords
  from specs.
- **`TabAction::ActivateTab(name)`** — bring the tab with that `[ui]
  tabs` name forward, building it on first use: what the editor posts
  for `<leader> <leader> <letter>` (`GlobalChord::GoTab`).
- **`TabAction::EndSession { code }`** — end this session as `q` + `y`
  does, the client exiting with `code`: the Editor posts it in an edit
  session (`kludge <file>`) when the last requested file closes (0) or
  on `:cq` (1).
- **`TabAction::AttachToChat(Attachment)`** — queue context on this
  session's chat view and focus the chat (the Ask modal's `F2` path; the
  editor's visual `<leader> t a`). **`TabAction::SendToTerminal(text)`**
  — paste into this session's inline terminal (bracketed when the
  program asked), opening it (`<leader> t t`).
- **`OneShotAgent`** (`ask(prompt) -> Result<Receiver<OneShotMsg>,
  String>`; `OneShotMsg::{Agent, Token, Done, Error}`) — a one-shot
  agent answer for a tab, never through the chat lock. kludge-core
  implements it over the shared registry (`agent_oneshot::RegistryAgent`)
  and hands it to the editor (`EditorTab::set_agent`) for auto comments.
- **`ChatContext` + `Attachment`** — snapshot the focused tab hands
  to the chat agent so prompts can reference what's on screen. No
  I/O during the call.
- **`HelpSection`** — `(title, Vec<(key, desc)>)` rows surfaced in
  the `?` overlay and stitched into the chat agent's help system
  prompt.
- **`HelpTable` + `Tab::help_tables` / `Tab::here_table`** - the one
  source of a tab's help (docs/plans/help-one-source.md). A
  `HelpTable { title, here, keys: &'static [HereKey] }` is one pane's or
  state's keys (`HereKey = (key, short, full)`), most useful first;
  `title` is its reference section (`Files - browse`), `here` its Here
  title (`Here: browse`). A converted tab answers only
  `help_tables()` (every table, the main pane first) and
  `here_table()` (the focused state's); the trait derives the rest -
  `help_sections()` (one section per table: the `?` modal's
  categories, the chat's key reference, the generated
  `docs/guides/keys.md`), `hints()` (the first `MOST_USED` short pairs
  of the first table: the modal's "most used"), `hint_row()` and
  `help_here()` (the `here_table`'s short / full rows; the modal opens
  on it). It must not override those four, and no row repeats a table
  row. Called on the key path: no I/O.

  **Converting a tab** (phase 2 recipe; the Files tab is the worked
  example, `kludge-tab-explorer` `FILES_TABLES`):
  1. Turn each `HereKey` table into a `const X: HelpTable` and list them
     in one `const TABS: &[&HelpTable]`, main pane first.
  2. Fold every row of the old `help_sections()` / `hints()` literals
     into the table of the state it belongs to (a row only
     `help_sections` had - `R`, an alias, `Home` / `End` - joins the
     table; one only `hints()` had too). Check each against the
     handler: the code is the truth.
  3. Delete the tab's `hints`, `hint_row`, `help_here` and
     `help_sections` overrides; implement `help_tables` (`TABS.to_vec()`,
     or concatenated with a child view's, as Notes will do with the DB
     view's `help_tables()`) and `here_table` (the state's table).
  4. Update the tab's tests that named old section titles / keys; add a
     "derived" test like `pass_tests::the_help_is_derived_from_the_tables`.
  5. Re-bless `docs/guides/keys.md` (`KLUDGE_BLESS=1 cargo test -p
     kludge-core --bin kludge keys_md_is_current`), then fix every
     `docs/slm/*.jsonl` source naming an old section (the `slm_cmd`
     tests list the ones that no longer resolve) and remeasure
     (`measure_help_recall`, `measure_key_search`).
  6. Rewrite the tab's guide as walkthroughs (short paragraphs or
     `###` subsections - a chunk is ~80 words, a list item cut mid-way
     loses its key), linking `keys.md#<tab>`; take it off
     `guide_scan::KEY_TABLE_ALLOW`.

  A tab not converted yet keeps its overrides: with no `here_table`,
  `hint_row` defaults to the first eight of `hints()` and `help_here`
  to those under `Here`. The shared profile grid's keys are the
  `profile_grid_keys![host rows...]` macro: the grid's own rows, then
  the host's, as one `HelpTable`'s `keys` (the Settings tab's profile
  grid and the HTTP tab's Profiles grid both use it).
- **`TabAction::OpenTabAt { name, target }` + `Tab::open_target`** —
  bring the tab called `name` (any case) forward and hand it `target`;
  the Settings tab opens `profile:<name>`. Posted by the Cloud tab's
  "not configured" `e`. Default `open_target`: ignore. A client's
  `OpenTab { name, targets }` (7.4) hands its targets the same way
  (`App::open_tab_with`): `TARGET_PIN` (`pin:<p>`) and `TARGET_REQUEST`
  (`request:<collection/folder/name>`) are the HTTP tab's, from `kludge
  --tab http --profile <p> --request <path>` / `kl http open`.
- **`valkey`** - `ValkeyReader` (`scan(conn, pattern)` a full SCAN
  capped at `SCAN_CAP` 10 000, `read(conn, key, field)` = `GET` / `HGET`,
  `key_type(conn, key)`, `set_profile(name)` default no-op), each
  returning a `Reply<T>` (`mpsc::Receiver<Result<T, String>>`) at once;
  the host drains it in `poll`. `conn` is a Valkey connection alias or a
  `redis[s]://` URL. kludge-core implements it over the Cloud hub
  (`valkey_reader.rs`); the HTTP tab's providers list uses it.
  `MockValkeyReader` (strings and hashes in memory, `calls()` log,
  `fail_with`) is not `cfg(test)`: kludge-core's tests and the glyph
  guard use it. `glob_match` is Valkey's `MATCH` (`*`, `?`, `\`).
- **`code_links`** (K2) — the `notes/code_links` contract between the
  Notes tab (writer: rebuilt whole with its backlinks, `_gen` bumped)
  and the Editor (reader: `<leader> t n`, the `[editor] note_links`
  end-of-line note). Pure: `key(repo, path, symbol)` / `parse_key`,
  `encode_refs` / `decode_refs` (`[{"id","title","line"}]`),
  `decode_gen`, `rows_from`, `path_matches` (equal or a `/`-boundary
  suffix), `lookup(rows, repo, rel, Some((name, qualname)))` (symbol
  links, then file links; a repo-less row matches by path),
  `link_text`; and the Notes targets `decision_target` /
  `parse_decision_target` (`new:decision:<repo>:<path>#<symbol>`) and
  `note_target` / `parse_note_target` (`note:<id>:<line>`).
- **`TabAction::RequestQuit`** + **`Tab::unsaved_buffers()`** (8.2) —
  `<leader> <leader> q` (`GlobalChord::Quit`), posted by the editor (it
  owns the leader in a buffer): the shell's `q` confirm, which names
  every built tab's `unsaved_buffers()` (the editor's dirty buffers: a
  file's name, a scratch's `[label]`; default none); in an edit session
  the shell runs the Editor's `quit_all` (`:qa`) instead.
- **`TabAction::OpenProfilePicker`** — the shell's profile picker, for
  the editor's `<leader> p` (it owns the leader in a buffer).
- **`TabAction::OpenSessionSwitcher`** — the shell's session switcher
  (`GlobalChord::SessionSwitch`'s action). Nothing posts it yet: the
  editor's leader keeps the tab group on a third press; wiring its
  `<leader> <leader> <leader>` to this is the follow-up.
- **`leader`** — the global `<leader>` chords, one table and one state
  machine for every tab. `GLOBAL_LEADER_TREE` (`?` `/` `1-9` `c` `f`
  `i` `p` `s`: the which-key rows; no shifted `P` - no capital
  bindings), `TAB_LEADER_TREE` (the tab
  group after a second leader: `c` cloud, `e` editor, `f` files, `g`
  git, `h` http, `n` notes, `s` settings - the letter -> tab map
  `tab_for_arg` and the build's tab filters read, so it holds tabs only),
  `TAB_GROUP_EXTRA` (the group's other rows: `q` quit; `tab_sheet` lists
  both), `GlobalChord` (`of(&KeyEvent)`,
  `of_code(KeyCode)`, `of_tab_code(KeyCode)` -> `GoTab(name)` / `Quit`
  for `q`,
  `action() -> TabAction`), `Leader { key, pending, tabs, synthetic }`
  with `feed(&KeyEvent) -> LeaderOutcome { Consumed |
  Global(GlobalChord) | Replay(leader, key) | Pass }` (`Esc` cancels,
  the leader twice opens the tab group and a third is
  `GlobalChord::SessionSwitch` -> `TabAction::OpenSessionSwitcher`, a
  non-chord key replays the typed leader - a `keys`-armed synthetic one
  is dropped instead), `tabs_pending()`, `sheet()` (the first level
  carries a `+tab` row spelled with the leader, `with_tab_group` /
  `tab_group_entry`; the group is `tab_sheet`, level `leader/leader`,
  plus `session_switch_entry` (`Space  sessions`) in the shell's
  `Leader::sheet` only - `tab_sheet` itself, which the editor shows,
  leaves it out: the editor's own leader keeps the group on a third
  press),
  `take()` (a paste mid-chord), `arm_synthetic` / `cancel` / `set_key`;
  `leader_label`; `tab_for_arg(word)` (a `TAB_LEADER_TREE` letter or
  tab key, any case -> the key: `kl <tab>` / `kludge --tab`). Pure,
  unit-tested here. The shell's `App` holds one
  per session; the editor calls `GlobalChord::of_code` from its own
  leader handler, and `of_tab_code` after its own `<leader> <leader>`.
- **`Tab::allows_leader()`** — while `captures_input()` is true, whether
  the shell still runs the global leader ahead of the tab (every other
  key still goes to the tab): true where the tab captures for its own
  keys but nothing is typed - the Git review (no `/` search, no chord,
  no popup), the Cloud tab's full-size detail, the HTTP runner / full
  response / diff, the Settings history and copy-to picker. False while
  a field, a form, a vim buffer, a confirm or a chord prefix has the
  keys, and for the editor (it owns the leader). Default `false`. The
  `keys` pin treats a tab that allows the leader like one that doesn't
  capture (the shell arms its own leader).
- **`Tab::profile_pin_label` / `Tab::pin_profile`** — a tab with a
  profile of its own (the HTTP tab's `{{KEY}}` one) returns
  `Some("HTTP")`: the palette then offers "Set HTTP profile...", and the
  picker's pick goes to `pin_profile(name)`. Defaults: `None` / ignore.
- **`whichkey`** — the which-key sheet's *content* layer:
  `WhichKeySheet` / `WhichKeyEntry`, `which_key_rows` (one level of a
  tab's chord tree), `wk_transition` (`Clear` / `Arm` / `Pin` /
  `Keep`), and the one-line layout (8.16; `which_key_layout`'s columns
  are gone): `sheet_line(sheet, width, page) -> SheetLine` lays a level
  out through `klug_help::one_line` - title, `key word` / `+group`
  entries, `... n/m  Right more` when paged, the tail `help_tail(?)`
  (`? keys` when `?` is a chord of the level, else `F1 keys`) -
  `sheet_pages` counts its pages and `check_sheet_line` is the tests'
  check (one line, no wider than the width, tail last). `PAGE_NEXT` /
  `PAGE_PREV` (`Right` / `Left`) page and `BACK_KEY` (`Backspace`) goes
  back a level; the tests hold all three out of every tree.
  `Tab::which_key_back()` (default `false`) is a tab's answer to
  `Backspace` while it owns the pending chord (the editor). `table_line(rows,
  width, tail)` is the same fitter for a state's `HelpTable` rows - the
  one-line footers (Git review, DB view, HTTP Profiles, the shell's
  pickers); `Hint` / `HintLine` are `klug_help`'s, re-exported. All
  pure. A tab with chords declares a `&[(chord, desc)]` tree plus group
  names and reports its pending level from `Tab::which_key`; the shell
  owns the clock, the page and the drawing. Prose help strings are not
  parsed for this - the tree is the exact source of truth.
- **`Tab::leader_rows()`** — a tab's own `<leader>` chords, `(key,
  desc)`, for a tab that doesn't own the leader: the shell replays a
  non-chord leader to the tab and then the key, so a tab can act on
  "leader then `d`" (the Notes tab's daily note) by comparing against
  its configured leader key (never a `Char(' ')` literal). The shell
  appends these rows to its leader sheet (`which_key_pending`), so the
  sheet lists every key that means something after the leader. Default
  empty.
- **`Tab::which_key_pin(on)`** — the other half of the same hook, for
  the explicit `keys` action (palette word / `which_key.pin`). The
  shell arms *its own* `<leader>` when nothing is pending — but on a
  tab where `captures_input()` is true the shell's leader block never
  runs, so that flag could never resolve: it would show the shell's
  `c`/`s` rows instead of the tab's tree, the sheet would stick, and
  the stale flag would replay a leader into the next tab. So for an
  input-capturing tab the shell calls `which_key_pin(true)` instead and
  the tab arms its own prefix, returning `false` if it can't right now
  (mid-`:` command, a picker open, not in normal mode) — in which case
  no sheet opens. `which_key_pin(false)` cancels, and is what closing a
  pinned sheet calls. Default is `false` / no-op, which is correct for
  every tab that doesn't capture input.
- **`SearchMode` + `Tab::search_root` / `Tab::open_path_at`** — the
  workspace search modal's hooks. `search_root()` says which directory
  "the workspace" is while the tab is in front (default `None` → the
  shell uses the repo root of the session cwd). `TabAction::OpenSearch
  { mode, query }` opens the modal from an input-capturing tab;
  `TabAction::OpenAt { path, line, col }` (1-based) is routed to the
  `Editor`-role tab's `open_path_at`, whose default ignores the position
  and calls `open_path`.
- **`Tab::follow_root(&Path)`** — called by the shell when it brings a
  `TabRole::Git` tab forward, with the previous tab's `search_root()`
  (skipped when that is `None`). Every switch path goes through one
  helper, `App::activate`, so digits, `<leader> N`, `Tab` / `S-Tab`,
  the palette and `TabAction::SwitchTab` / `CycleTab` all follow.
  Default is a no-op; keep implementations to cheap stats — it runs on
  the key path.
- **`Tab::activated()`** — called at the end of every `App::activate`
  (after `follow_root`) for the tab now in front, and by
  `App::tick_attach` when a client reattaches (or a session switch
  lands) with the tab in front. Default no-op; Git dispatches a status
  refresh unless one is already out and re-lists a work-tree review.
  Key path: dispatch work, never do it here.
- **`Tab::config_changed(&Arc<Config>)`** — the shared config was
  reloaded (`!reload`, a CLI import, a Settings-tab save). Called on
  every session, from `App::sync_config`, when the hub's generation
  moved. Re-read what can change live and say so in the tab's own
  status line (the editor: leader, line numbers, fold gutter,
  decorations; Git: rescans `[git] repos`); the default is a no-op.
  This is why `kludge-tab-api` depends on `kludge-config` (serde +
  toml, in-repo). `TabAction::ConfigChanged` is the other direction:
  a tab that saved a config document asks the shell to reload.
- **`Tab::profile_changed(&str)`** — this session's active profile is
  now `name`: called on every tab of the session by `App::new_session`
  (the `[profiles] active` start) and `App::set_profile` (after a
  `TabAction::SetProfile`). Default no-op; the HTTP tab re-reads its
  profiles (off the render path), the Settings tab marks the active
  one. `TabAction::SetProfile(name)` is the other direction: `Enter` in
  the HTTP sidebar's Profiles view and the Settings tab's `s` ask the
  shell to switch. Per session by design — another session's tabs
  never hear it. (Was `env_changed` / `SetEnv` before v3.11.)
- **`TabAction::OpenScratch { name, text, ext }`** — open `text` in the
  `Editor`-role tab as an unnamed scratch buffer labelled `[name]` (made
  unique), highlighted as `ext`, and bring it forward. The shell routes
  it by role to **`Tab::open_scratch(name, text, ext)`** (default no-op;
  the editor's `open_scratch_text`, over `Buffer::scratch_with_text`: a
  clean buffer, `:w <path>` saves it). A build without the editor drops
  it. Posted by the HTTP response view's `o`.
- **`Tab::apply_replace(&ReplaceSpec) -> Option<String>`** - the search
  modal's project replace (`ReplaceSpec { pattern, literal, replacement,
  files: Vec<ReplaceFile { path, rows }> }`), routed by the shell to the
  `Editor`-role tab, which applies it (open buffers one undo step each,
  another session's dirty copy through the shared store, unopened files
  written) and returns `N files, M replacements`. Default: `None`.
- **`Tab::claims_tab_key()`** — when true, a plain `Tab` / `Shift+Tab`
  goes to the tab instead of cycling kludge's tabs (`<leader> N`
  still switches; there is no Alt binding). The HTTP tab claims it while its request or response pane
  has focus, for their sub-tabs. Called on the key path: no I/O.
  Default `false`, so every other tab keeps the old behaviour.
- **`Tab::claims_digit_key(c)`** — when true, a plain digit goes to
  the tab instead of jumping to tab `c` (`<leader> N` still jumps). The
  Cloud tab claims `1`..`3` (its views) while no popup is up. Called on
  the key path: no I/O. Default `false`.
- **`Tab::claims_help_key()`** — when true, a plain `?` goes to the tab
  instead of opening the help modal (`F1`, `Alt+?` and `<leader> ?`
  still open it). The Cloud tab claims it in its Valkey view (the value
  search). Called on the key path: no I/O. Default `false`.
- **`Tab::checkpoint()`** — the session is ending: persist what a later
  session in the same place should find (the HTTP request strip). The
  shell calls it on every tab from `App::checkpoint_session`, before the
  editor's auto-workspace flush. Default no-op.
- **`Tab::profile_note()`** — text the shell appends to the tab bar's
  `profile:<name>` (after a space) while it is `Some`: the HTTP tab's
  `http:<name>` when its `{{KEY}}` profile is pinned to another one.
  Called every render; no I/O. Default `None`.
- **`qos`** (8.2) — thread QoS on macOS (no-ops elsewhere; `KLUDGE_QOS=off`
  turns it off): `background_work()` / `background_scope()` (restores
  the thread's class on drop - for work on a shared pool) put work
  nobody waits on frame by frame at `UTILITY`; `current()` /
  `restore()`. A thread does not inherit its creator's class (a pool's
  threads are classed in its start hook); a spawned process starts the
  same from any thread. No `interactive()`: a CLI process's interactive
  threads measured no edge. Tests: `qos::tests`. Who runs at what:
  kludge-core's "Scrolling: the frame path".
- **`paste`** — `paste_line(text)` (a terminal paste for a single-line
  input: the first line - leading newlines skipped -, a tab as a space,
  other control characters dropped) and `paste_text(text)` (multi-line:
  `\r\n` / `\r` folded to `\n`). Every tab's single-line prompt uses
  these so the rule is one rule.
- **`cursor`** — the real terminal cursor (no input paints a reversed
  cell any more). `place_cursor(frame, area, x, y)` clamps into `area`
  and calls `Frame::set_cursor_position`; `place_cursor_at_col(frame,
  row, col)` for a one-row prompt; `spans_width`. For a field edited
  inside rows built before drawing, put `cursor_mark()` (a zero-width
  span with a style no builder produces) where the cursor goes and call
  `place_cursor_at_mark(frame, area, &lines, wrapped)` (a wrapped row
  counts `ceil(width / area.width)` rows). ratatui keeps the **last**
  position a draw sets and hides the cursor when none was set, so an
  input places it only while it has the keys, and the shell renders
  whatever does not have them inside `without_cursor(true, ..)` (a
  thread-local, restored on unwind; `cursor_suppressed()` reads it):
  the tab body while chat, the inline terminal, an overlay (search,
  picker, help, `~`, palette) or the which-key sheet is up; chat while
  an overlay is. Overlays render last, so an open one's input wins.
  `CursorProbe` (a `TestBackend` that reports visibility) and
  `cursor_of(w, h, draw)` are the test helpers.
- **`form`** — the compact form popup (also the Cloud tab's Valkey
  connection form: alias, section, host, port, user, password, timeout,
  TLS) (`Form`, `FormOutcome`, `FieldKind`): one or
  more single-line fields in a `fields + 3`-row box (borders, a hint
  line: `Enter <verb>   Tab next field   Esc cancel`), centred, 52..=76
  columns, cleared through `overlay::clear`. Typing inserts
  (control characters are dropped), `Left`/`Right`/`Home`/`End`,
  `Backspace`/`Delete`, `Tab`/`S-Tab`/`Up`/`Down` change field, `Enter`
  -> `Submit`, `Esc` -> `Cancel`; `paste` takes the first line
  (`paste_line`), masked fields too (drawn as `*`s like typed text).
  `masked_field` always draws `*`s; `mask_when(key, value, rule)` masks
  the value field while `rule(key text)` holds (a secret-looking key).
  Pure state + `rect(area)` + `render` (the terminal cursor on the
  focused field's cursor cell, after the horizontal scroll; after the
  last `*` in a masked field) - the host decides what submit means.
  Two more field kinds: `toggle(label, on)` (drawn `[x]` / `[ ]`;
  `t` / `Left` / `Right` flip, `y` on, `n` off - never `Space`, the
  leader; `is_on(i)` /
  `set_on`; the cursor on the box's `x` cell) and `choice(label,
  options, selected)` (drawn `[aws] manual`; `t` / `Right` next,
  `Left` previous; `value(i)` is the chosen option; the cursor on its
  first letter); typing and pastes into either are ignored, and while
  one is focused the hint reads `t flips   Enter <verb>   Tab next
  Esc cancel`. `set_disabled(i, Some(note))` draws a field as its note
  (a toggle keeps its box: `[x] note`), ignores its keys and pastes,
  and `Tab` / `S-Tab` skip it (`None` enables). `set_status(msg)` draws
  `msg` (red) in place of the hint line until the next key - the
  host's validation errors, with the form kept open.
  Used by the Settings config grid (`a`, `A`, `Enter`) and the profile
  grid.
- **`profile_grid`** — the shared profile editor (`ProfileGrid`,
  `GridOutcome`, `GridView`, `Clip`, `profile_grid_keys!`,
  `render_confirm`): one `EnvProfile` as two foldable sections
  (`GridRow::Header(Section)` / `Var(Section, i)`), stored + working
  copy (`dirty()` = `!same_vars`), reveals keyed `(Section, key)`,
  cursor / scroll / `V` anchor, its own popups (the add / edit / import
  / export / name forms, the delete / import / delete-profile
  confirms). `handle_key(key, clip)` edits the working copy and returns
  `Ignored` (host key: `w`, `R`, `u`, `s`, `c`, focus moves), `Handled`
  (maybe a `take_note()` for the status line), or work for the host to
  run off the render path: `Import { path, section }` (host reads +
  `parse_sections`, then `offer_import`), `Export { path, text, count
  }`, `NewProfile`, `CloneProfile`, `DeleteProfile`. `raw_text()` /
  `apply_raw()` give the host's raw `.env` buffer both parts under
  markers. `render(frame, area, view)` + `render_popup(frame, area)`;
  `captures_input()` while a popup, a `V` range or a pending `z` is up.
  `handle_paste(text)` is a terminal paste (never the clipboard): into
  the open form's field; swallowed by a confirm; on the bare grid,
  multi-line text goes through `p`'s logic (`paste_text`: merge with
  `added N, replaced M`) and a single `KEY=value` line adds that pair,
  anything else is refused with a note (a stray paste must not
  overwrite the value under the cursor). It always consumes, so hosts
  call it only when the grid is in front (HTTP: the Profiles view with
  the grid focused, or a popup; Settings: the env grid side or a
  popup; collection vars: the sidebar with the grid focused).
  Used by the Settings tab and the HTTP tab's sidebar - neither depends
  on the other.
  A placeholder var (a key created in another profile, copied empty -
  see `kludge-profiles`) draws `PLACEHOLDER_TEXT` (`(unset)`) dimmed, is
  never "hidden" (its edit form starts empty and an empty submit is an
  edit that clears the flag), and keeps a plain `[secret]` tag.
  `ProfileGrid::single(p, section, owner, label)` shows one
  part only, headed `[label]` and titled `<owner>: <name>` (the HTTP
  tab's collection vars: `collection: api`, `[vars]`); there `I` / `E` /
  `n` / `C` / `D` come back `Ignored` and a multi-line paste lands every
  pair in that part. `label_of(section)` is the name forms use. The model it edits is `kludge-profiles` (pure: serde +
  regex), which is why this crate depends on it; `kludge-storage`
  (SQLite) and `kludge-buffer` (a cycle: it depends on this crate) stay
  out, so raw mode's vim buffer is the hosts'.
- **`Tab::session_ending()`** (8.19.1) — the session's loop is ending
  (a quit, `--end`, the server's stop): called on every built tab before
  `checkpoint_session`; a tab that started an outside process stops it
  and may wait a bounded time (the editor: its `issei launch`, up to
  10 s for `down`). Default no-op.
- **`Tab::client_detached()` / `Tab::client_attached()`** (8.15) — the
  session's last client went away / one is back (`App::tick_attach`,
  on every built tab; `client_attached` before `activated`). Default
  no-op. Not for a debugger: a client may come back (`--attach`), so a
  debug set keeps its connections (K5; the editor only notes the detach
  in its trace). A switch to another session is a detach too.
- **`Tab::client_gone()`** (8.19.1) — no client can come back on its
  own: the connection of the client that last showed the session ended
  (a pane closed, a client killed, crashed or quit) with none attached,
  or a client that switched away from it ended with nobody on it. After
  `client_detached`; a switch away alone never calls it. Stop what would
  be orphaned (the editor's `issei launch`). Default no-op.
- **`Tab::shed_caches()`** — drop render-only caches that rebuild on
  the next draw. The shell calls it once a session has been detached for
  `[editor] detached_shed_minutes` (`App::tick_attach`). Default no-op;
  the Editor (every buffer's `Buffer::shed_caches`) and Files (preview,
  reloaded on the next render) implement it. Never drop state the user
  would notice — text, cursors, open files, closed folds.
- **`Tab::shed_idle()`** — the memory rule's deeper shed: the session
  had no input for 24 hours (`App::tick_idle`, after `shed_caches`, once
  per idle spell). Drop what comes back by itself on next use: the Git
  tab's viewed-marks memo and review diff caches, the editor's git state
  for closed buffers. Default no-op; the same never-drop list as
  `shed_caches`.
- **`overlay`** — opaque popup backgrounds. `overlay::clear(frame,
  area)` renders `Clear` and then fills `area` with the `[ui]
  overlay_background` colour when one is set (the default is `"none"`
  since 4.0.3: popups sit on the terminal's own background like the
  tabs; a colour is for transparent terminals). Every popup / overlay
  clears through it; `set_thread_background` overrides the colour for
  renders on one thread (the glyph guard, which paints many screens
  while other tests build their own `Services`). A bare
  `render_widget(Clear, ..)` anywhere under `crates/*/src` fails the
  `no_bare_clear_renders_outside_overlay_rs` scan. The colour is a
  process-wide `RwLock` (config is shared by every session), set by
  `set_background` from `Services::new` and `!reload`; unset (tests,
  `"none"`) means plain `Clear`. `clear_buf` is the pure form.
  `overlay::clear_plain(frame, area)` resets without the fill: for a
  popup that hosts a full editor (the Notes editor, the Git commit / PR
  body), which inherits the terminal palette like the Editor tab.
  Pickers and viewers keep `clear`.
- **`SessionCtx`** — the directory and shell a session was launched
  from, plus its **child env**. Cheap to clone (`Arc` inside); cwd and
  shell are fixed. `child_env()` is the active profile's `[env]` part,
  replaced by the shell (`set_child_env`) on `SetProfile` and when the
  store changes; every clone of one session's ctx sees it, no other
  session's does. `apply_env(cmd, env)` / `ctx.apply_child_env(cmd)`
  put it on a `std::process::Command` (a `tokio` one via
  `as_std_mut()`): a value overrides, an empty value unsets. Apply it
  at every spawn a session makes for the user (terminal, `!sh`, debug,
  git, scripts); not for shared processes (LSP, agents).
  `session_id()` (8.14) is the server's id for the session (`kludge
  --list`'s), set once by `server::session::spawn_session` through
  `set_session_id` before the `App` is built (a `OnceLock`: a second
  set is ignored); `None` standalone and in most tests. The Editor keys
  the server's workspace note by it (`<leader> w l`'s `(session N)`).
  Test: `session_id_is_set_once_and_shared_by_clones`.

## Never read the process cwd

`std::env::current_dir()` and `$SHELL` are *process*-global. Under the
daemon one server serves many clients, each launched from a different
terminal in a different directory, so the process values belong to
whichever shell happened to start the daemon — not to any user.

Take a `SessionCtx` at construction and read `ctx.cwd()` / `ctx.shell()`
instead. `SessionCtx::from_process_env()` seeds one for standalone mode
and tests, which is why the change was behaviour-preserving.

## Design rules

- **No tab-to-tab deps.** Cross-tab communication routes through
  `TabAction`. Tab crates never import each other.
- **Add traits methods with defaults.** Anything new lands as a
  default impl so existing addons don't break (see `as_any_mut`,
  added in v2.0 to enable typed downcast from `Box<dyn Tab>` for
  session restore).
- **Cheap snapshots.** `chat_context()`, `hints()`, `hint_row()` and
  `help_here()` run on the key path — no I/O, no allocation churn.

## When to edit this crate

- Adding a new cross-tab message → new `TabAction` variant, then
  match it in `crates/kludge-core/src/app.rs::App::run`.
- Adding a new tab role → new `TabRole` enum variant, then hook
  registration in `App::new` and update consumers.
- Adding a global hook every tab might opt into → trait method with
  a sane default impl.
