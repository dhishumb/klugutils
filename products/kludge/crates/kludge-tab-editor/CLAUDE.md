# kludge-tab-editor — Editor tab

The canonical place to work on files. Multi-buffer with arbitrary
recursive splits, vim modes, LSP diagnostics, DAP breakpoints, and a
line-number gutter. Inherits the host terminal's palette — no
painted background — so it blends with whatever theme you're
running.

## Keys

The user keys live in one place: `src/help.rs` - one
`kludge_tab_api::HelpTable` per state (`EDITOR_TABLES`: normal mode
first, then insert / completion / visual / block / search / the `:`
line, the normal-mode topics - buffers, splits, folding, the vim
groups, LSP, git, agent, notes, ship, search, `:set` options,
workspaces, other tabs, debug, breakpoints, debug sets - then the
empty state, the explorer, the tree prompts, the preview, the picker,
the rename prompt, the popup, the confirm, code actions and the debug
panel's pickers and panes). `help_sections`, `hints`, `hint_row` and
`help_here` are derived from them; `EditorTab::here` returns the
focused state's table. The generated reference is
[`docs/guides/keys.md#editor`](../../docs/guides/keys.md#editor). Don't
write key tables in this file: change a row in `help.rs`, then re-bless
`keys.md`. The which-key sheets (`LEADER_TREE`, `EXPLORER_LEADER_TREE`,
`LEADER_GROUPS`, `Z_TREE`, `goto::G_TREE`) stay exact chord lists with
short labels.

## Buffers (top bar)

The strip across the top lists every open buffer with its index (from
0, the number `:b N` takes), file name, and a `+` dirty marker. The
active pane's buffer is highlighted.

- `:e` / `:edit` with no path is vim's reload: refused on a dirty buffer
  (`<name> has unsaved edits: :e! reloads, :w writes`, `edit_reload`);
  `:e!` / `:edit!` is `Buffer::reload_from_disk`. `:w <path>` /
  `:saveas <path>` retarget the buffer and write.
- `:q` / `:bd` close the active **buffer** (the pane stays, showing the
  next); `:close` closes the **pane** (the buffer stays in the list).
- Every-buffer commands (`all_buffers.rs`): `:wa` / `:wall` write every
  dirty file buffer through `Buffer::write_file` (the `:w` path: save
  rules, shared-store publish, format on save), scratch skipped; one
  status line (`wrote 3 files`, `nothing to write`, `wrote 2 files,
  skipped 1 scratch`; a failure doesn't stop the rest: `wrote 2, failed
  1: <name>: <error>`). `:wqa` / `:xa` (`:wqall` / `:xall`): `:wa`, then
  - only when every write landed and no dirty scratch is left - close
  every buffer as `:q` does (an edit session ends with 0). `:qa`
  refuses while any buffer is dirty (`2 buffers have unsaved edits: :wqa
  writes, :qa! discards`); `:qa!` discards (outside an edit session the
  text stays in the shared store, as with `:q!`). `:cq` / `:cquit`:
  edit session only (`quit_with_error`, exit 1); elsewhere a status line
  says so and nothing closes.

## Modeline

Each pane has a vim/emacs-style modeline at its bottom:

```
[ NORMAL ]  src/app.rs [+]  42:7  git:phase4  E:0 W:1
```

- **Mode badge** colored by mode (NORMAL/INSERT/VISUAL/SEARCH).
- **Path** relative to cwd when possible (so long absolute paths
  don't blow out the line).
- `[+]` dirty marker, ` read-only` for read-only buffers (the viewer rule: `Buffer::readonly`).
- **Cursor position** (1-based row:col).
- **Git branch** when the file lives under a `.git` repo (walks up
  looking for `.git/HEAD`; shows `git:<branch>` or a 7-char SHA in
  detached HEAD).
- **LSP** error/warning counts, or `LSP ok` when clean.

The pane border itself is intentionally subtle (DarkGray for
unfocused, LightMagenta for focused) — most of the visual
identification work happens in the modeline rather than in a heavy
bordered title.

`:help` (or `:h`) pops up the global `?` overlay from inside the
editor — useful since the editor captures `?` as the vim
search-backward motion.

## Splits (recursive)

Pane focus is geometric (`move_focus`); `<leader> Tab` / `n` and
`<leader> S-Tab` / `b` cycle depth-first (`cycle_pane`, works while
maximized); `Shift + arrows` move the nearest matching ancestor
divider by 5% (`resize_active`). `<leader> 1..9` keeps the editor's
state.

- `<leader> <leader> e/g/h/c/n/s/f`: the global tab group
  (`leader_tab_pending`, then `GlobalChord::of_tab_code` ->
  `TabAction::ActivateTab`; the leader again keeps the group, anything
  else cancels). Also from the explorer sidebar. The top-level sheet
  shows it as a `+tab` row; the group's sheet is
  `kludge_tab_api::tab_sheet`.
- `<leader> <leader> q`: `of_tab_code('q')` -> `GlobalChord::Quit` ->
  `TabAction::RequestQuit`; the shell asks (naming `Tab::unsaved_buffers`
  = `unsaved_buffer_names`: the dirty buffers, a file's name or a
  scratch's `[label]`), or in an edit session calls `quit_all` (`:qa`).
  Tests: `daily_tests::the_double_leader_is_the_tab_group`,
  `all_buffers_tests::unsaved_buffers_name_the_dirty_files_and_scratches`.

The leader arms in normal mode, in a settled visual mode (the
selection chords `t a` / `t t` / `t c`), after a bare count (`5
<leader> =`: `Buffer::take_count` into `pending_count`), from the
explorer, the preview and a focused debug pane; `handle_leader_key`
acts on the whole `LEADER_TREE`. While a count / operator / find is
pending (`Buffer::awaiting_key`) the leader is a plain key, so
`f<Space>` finds a space. Configure via:

```toml
[editor]
leader = "space"          # or any single character
line_numbers = "absolute" # "absolute" | "relative" | "off"
```

## Clipboard

edtui's yank register *is* the system clipboard (`arboard`), so plain
vim covers it: `yy` / `Y` yank the line, `y{motion}` a span, `p` / `P`
put after / before (below / above for a linewise yank). The tab used to
intercept `Y` / `P` for a newline-less yank and a charwise paste; that
shadowed vim's `Y` = `yy` and `P` = put-before, so it's gone.

## Line numbers

Defaults to absolute. `:set nu` (absolute), `:set rnu` (relative —
counts distance from cursor, a closed fold counting as one line),
`:set nonu` to hide. Width auto-sizes to the file's line count.

The gutter is drawn **after** the buffer, from `Buffer::screen_rows()`
— the document row (and first-wrapped-segment flag) of every text row
the render just drew, at `Buffer::text_area()`'s y. It used to number
rows `1..height` from the top of the pane regardless of scroll, which
was wrong once edtui scrolled and would be wrong under every fold.
Columns: git sign (`+` / `~` / `_`, when `[editor] git_signs`), DAP glyph
(`*` breakpoint / `>` exec line), fold marker (`+` closed / `-` open,
when `[editor] fold_gutter`), number.

## Folding

The keys are `help.rs` `FOLDING`. `z` then anything else cancels; `Esc` too. The chord lives in
`kludge-buffer` (`vim.rs`), and the tab reports it to the which-key
sheet from `Tab::which_key` (`z_sheet`, rows in `Z_TREE`, kept equal to
`kludge_buffer::vim::Z_KEYS` by `z_level_lists_fold_and_scroll_keys`).

- **Only this tab folds.** `open_buffer` / `open_scratch` call
  `Buffer::set_folding(true)`; the Git commit / PR, Notes and Files
  inline editors keep it off, which keeps their render pixel-identical
  (`host_render_matches_pre_decorations_snapshot`).
- **Sources**, shown in the modeline: `fold:lsp`
  (`textDocument/foldingRange`, requested on open and 500 ms after
  edits, drained in `Tab::poll` via `Buffer::poll_folds` — never in
  `render`), `fold:indent` (vim `foldmethod=indent`) and `fold:md`
  (headings, fence-aware). A server that doesn't advertise
  `foldingRangeProvider` leaves the fallback in charge.
- **Per view.** Closed folds live on the `Buffer`, not in the shared
  document: two terminals on one file fold independently.
- **Jumps open folds.** Every place that moves the cursor for the user
  — go-to-definition (`consume_pending_jumps`), workspace-search hits
  (`open_path_at`), DAP stops (`seek_to_stopped`), `:N` — calls
  `Buffer::jump_to`, which opens any fold hiding the target. A new
  jump site must use it too, or the cursor lands on a hidden row and
  gets shown on the fold's header instead.
- A closed header draws a dim `  ... N lines` tail after its text.

## Vim motions

All bare keys (no Ctrl / Alt; `no_ctrl_or_alt_in_added_keys` checks).
Implemented in `kludge-buffer` (`vim.rs` grammar) over edtui actions
(`vendor/edtui/src/actions/kludge.rs`), so every vim-style box gets
them, not just this tab.

The keys are `help.rs`' `VIM_*` tables, `NORMAL`, `VISUAL` and
`BLOCK`. Notes for contributors:

- Redo is `U` (Helix-style; vim's line-undo `U` is dropped). edtui
  still binds `Ctrl+R` (redo in normal and insert mode, find-previous in
  search); it is not a kludge key and the help leaves it out.
- Comments (`gcc`, `gc{motion}`, visual `gc`): the syntax by grammar,
  extension, then file name (`Jenkinsfile` `//`, `Dockerfile` /
  `Makefile` / `.env` `#`); none -> `no comment syntax for <file>` in
  the modeline. List: `kludge-buffer` CLAUDE.md. Tests:
  `daily_tests::gcc_*`, kludge-core `app::editor_comment_tests`
  (through the shell: `3gcc` is a count, not a tab jump).
- More objects (`ip` / `ap`, `it` / `at`, `ia` / `aa`): kludge-buffer
  `textobj.rs`. Registers are one store for every buffer in the tab
  (`EditorTab::registers`, handed out by `prep`); global marks live in
  `global_marks` and the workspace blob (`WorkspaceData::marks`).
- `]c` / `[c`: the host sets the hunk rows (`Buffer::set_hunk_rows`).
  `<leader> =` / `-` is the tab's chord over `Buffer::increment`.

`K` (hover), `:`, `Z` (`ZZ` / `ZQ`) and the leader chords are
unchanged. While a count / operator / find is pending the tab doesn't
take the next key as its own (`Buffer::awaiting_key` gates
`is_normal_mode`), so `f<Space>` finds a space instead of arming the
leader.

## Daily-driver: LSP group, jump list, block mode (`src/daily.rs`)

The keys are `help.rs` `LSP`, `LSP_EXTRAS`, `PICKER`, `RENAME` and
`BLOCK`. Rename: `rename_prompt` (status line, prefilled with
`Buffer::word_under_cursor`), `Enter` -> `Buffer::request_rename`;
references / symbols / diagnostics go to the location picker
(`lsp_ui::Picker`); `<leader> v` is `Buffer::start_block`.

- **Answers drain in `Tab::poll`** (`poll_lsp_answers` ->
  `Buffer::poll_lsp_requests`, and every buffer's `refresh_lsp`:
  diagnostics, completion, hover, signature help, code actions), never
  in `render`. Until 5.13 `render_leaf` called `refresh_lsp` and the
  go-to-definition answer was consumed there (`consume_pending_jumps`,
  gone): the shell draws only within 1.5 s of a change, so a cold
  pyright / indexing rust-analyzer answer sat in its channel until the
  next keypress - "`<leader> r d` did nothing" (with `gd` unbound: "gd
  does not open definitions").
- **Go to** (`src/goto.rs`). `LspAnswer::Goto { kind, word, result }`
  from `poll`: `Found` -> `location_items`; one -> the jump list gets
  here, `goto_loc` there; several -> the picker (`definition (2)`,
  `implementation (2)`). `Nothing(why)` for a definition / declaration
  with a word: first this buffer's declarations (`kludge_kg::scan` of
  its text when `lang_of` knows the file: Python, TS / JS, Rust, Go,
  Groovy / Jenkinsfile, shell, SQL; `note_links::decl_row` for the row,
  the name's column), then the code index - `kludge_kg::symbols_named
  (kv, None, word)` over `EditorTab::kv` (exact qualname or name,
  `kg/names` -> `kg/symbols`, two prefix reads; no embedder, no vector
  store), kept when `repo/path` is under the canonical project root, at
  most 50, each row's line read through `text_of` (open buffer, shared
  store, disk). One hit jumps with the status `definition (this file;
  <why>)` / `definition (code index; <why>)`, several open the picker
  titled the same way with the count. Nothing anywhere: `no definition
  for `<word>`: <why>; not in this file or the code index`, where why
  is `the server had none`, `definition: <error>`, `the server has no
  definition`, `no language server: pyright-langserver not on PATH` or
  `no language server for this file`. Type definition / implementation
  have no fallback: `no type definition for `<word>`: <why>`.
- **`gf` / `gx`**: the buffer leaves a `HostRequest`, taken right after
  the key (`host_request`). `gf`: an absolute or `~/` name as is, else
  beside the buffer's file, then the project root, then the session's
  cwd; the first file wins (canonicalized, so no duplicate buffer), the
  jump list gets here, `:line[:col]` lands there (`goto_loc`), no line
  keeps the buffer's cursor (`open_or_focus`); a directory or nothing
  -> one status line. `gx`: `markdown::open_url(url, ctx.child_env())`
  (the OS opener, detached, the session's `PATH`; `url_launch`), the
  report (`opened <url> in open`) on the tab's status line from
  `poll_url_launch`.
- **The `g` which-key level**: while the active buffer's grammar waits
  after `g` in normal mode (`Buffer::g_chord_pending`), `which_key`
  returns `goto::g_sheet()` (`G_TREE`, the same keys as
  `kludge_buffer::vim::G_KEYS` - a test checks they agree), like the
  `z` level. Glyph screen `shell:which-key-editor-g`. A rename's
  `WorkspaceEdit` (`changes` or `documentChanges`) goes through
  `edit_path` per file: an open buffer takes it as one undo step
  (`set_text_undoable`, published to the shared store); a file another
  session has dirty is updated in the store (its view adopts it); else
  the disk file is written (and a clean store copy kept in step).
  `Tab::apply_replace` (the search modal's project replace) uses the
  same path. A server without the capability -> one status line.
- **The picker** owns every key while open (typing filters, `Up` /
  `Down` / `PgUp` / `PgDn`, `Enter` jumps and records the jump, `Esc`);
  it is drawn last, over everything, ASCII only (`ascii_clip`).
- **Jump list**: `JumpList<(PathBuf, row, col)>`, 100 entries, one per
  line. Pushed from each buffer's `take_jumps()` after every key (`G`
  `gg` `{n}G` `/` `n N * # %` `]d` `:N` `''`), by go-to-definition
  (`consume_pending_jumps`), a picker jump and a global-mark jump.
  `<leader> o` / `<leader> i` (vim's Ctrl-O / Ctrl-I spelling in the
  plan) were already the debug panel and focus-chat, hence `[` / `]`.
- **Editing aids**: `prep(buf, ..)` gives every buffer the shared
  registers, `[editor] auto_indent` / `auto_pairs` and
  `format_on_save.applies_to(ext)`; `config_changed` re-applies it.
- `LEADER_TREE` / `LEADER_GROUPS` have the `r` group, `v`, `[`, `]`
  (the `r` level is `leader_r_pending`).
- Tests: `daily_tests` - project replace on an open dirty buffer and an
  unopened file (undo per buffer), rename / references / formatting /
  symbols / `format_on_save` list / diagnostics + `]d` against a fake
  Python server (skipped without `python3`), a server without the
  capability, jump list + global marks across `:wsave` / `:wload`,
  shared registers, and `help_lists_every_new_key`. `goto_tests`
  (5.13, a child of `daily_tests`; nothing in it renders - every
  answer comes through `poll`): `a_late_definition_lands_by_poll_alone`
  (the fake server holds the answer until the test creates `gate`),
  `hover_lands_by_poll_alone`, `definition_declaration_type_and_implementations`,
  `null_and_error_answers_fall_back_then_say_why`,
  `a_missing_server_binary_is_named`,
  `no_server_files_jump_by_scan_then_by_the_code_index` (a Jenkinsfile,
  shell files, an in-memory `SqliteStore` indexed with `HashEmbedder`),
  `gf_opens_the_file_under_the_cursor`,
  `gx_hands_the_url_to_the_opener_on_the_session_path` (a fake opener
  on the child env's `PATH`), `case_operators_through_the_tab`,
  `the_g_level_has_a_which_key_sheet`. Through the shell: kludge-core
  `app::editor_goto_tests`. PROBE (`probe_goto_fallback_and_idle_poll`,
  `#[ignore]`, release): the poll that runs the no-server fallback over
  a 10,000-line Python buffer - median 3.8 ms, max 15 ms; an idle `poll`
  with 20 buffers open (each `refresh_lsp`) - median 7.5 us.

## Editor pass 2 (`src/pass2.rs`, `src/gutter_git.rs`)

The keys are `help.rs` `GIT`, `LSP_EXTRAS`, `AGENT`, `EXPLORER`,
`TREE_NAME` / `TREE_DELETE`, `OPTIONS`, `POPUP` and `CONFIRM`. Where
they land: `]c` / `[c` the grammar's `Command::HunkJump`; `<leader> g
r` asks through `Confirm::ResetHunk` (one undo step through
`edit_path`); `<leader> g l` is `Buffer::set_eol_note`; `gl` is
`Buffer::take_diag_float_request` after the key; `<leader> ,` reads
`mru` (kept by `track_mru` in `poll`); `<leader> t c` / `t f` go
through the tab's `OneShotAgent` (the diff in the popup, `y` refused
when the buffer moved since); `<leader> t a` / `t t` post
`TabAction::AttachToChat` / `SendToTerminal` with
`Buffer::selection_text` (the leader arms in visual mode:
`is_visual_settled`); the tree's `r` retargets open buffers
(`Buffer::retarget`, the shared doc moves, LSP close + open), `d` uses
`trash` on `PATH` else removes and closes its buffers
(`close_buffer_at`); `:colorscheme` is
`kludge_buffer::syntax::theme_named`; `:set lsp` is
`leave_plain_active`; `so` / `cuc` / `bri` go through
`apply_decoration_set`.

- **Git** shells out like the Git tab (never libgit2), on one worker
  thread per tab, `kludge-editor-git` (`GitWorker`: started on the first
  job, gone with the tab). A diff is the buffer's text against `git show
  :<path>`, in-process (`similar`), so signs follow unsaved edits: asked
  on open (`open_buffer` -> `git_refresh`), 300 ms after the text
  revision moves (`GitFile::due`), and when a repo's `.git/index` mtime
  changes (checked once a second). Results drain in `poll_git`; a stale
  revision's is skipped. Stage = `git apply --cached --unidiff-zero -`
  with a one-hunk patch (`gutter_git::patch_for`); blame = `git blame
  --porcelain -L n,n --contents -` (the buffer's text). Every call gets
  `ctx.child_env()`, and `git` is started by its full path on that env's
  `PATH` (`gutter_git::git_program`; a bare name under a changed `PATH`
  made std fork the whole server for every run - a frame hitch 300 ms
  into each burst of typing). No `git` / no repo / untracked: no signs, no error.
  `last_git_thread()` is the test's proof the diff never ran on the
  session thread.
- **The gutter** (`render_gutter(.., git)`): the git column first (when
  `[editor] git_signs`), then the DAP glyph, the fold marker, the
  number. Signs are ASCII, coloured green / yellow / red.
- **The popup** (`Popup { buf: Buffer::readonly, kind }`): hunk preview
  (`diff` grammar), the diagnostics float, the auto-comment diff
  (`PopupKind::CommentPreview`). It owns every key (checked first in
  `handle_event`): `q` / `Esc` close, in the comment preview `y` / `n`
  (only with nothing selected - visual `y` still yanks), everything else
  is the viewer's. Drawn last, `overlay::clear`ed. Here: `POPUP`;
  glyph screen `editor:popup`.
- **Per buffer** in `render_leaf`: plain mode drops bracket colours and
  hints; an `.editorconfig` `tab_width` / `indent_size` sets the render
  tab width (and so `>>`). `prep_buffer` hands every buffer the theme,
  trim-on-save, inlay hints and `textwidth`; `config_changed` re-preps.
- **Large files**: `Buffer::open_with(.., OpenOpts { large_file_kb,
  editorconfig })`; a plain buffer gets no folding and no git job.
- **Recent files** live in `WorkspaceData::recent` (per project),
  recorded by `open_or_focus` (`note_recent`), cleared on a project
  switch.
- **The agent** is `Option<Arc<dyn OneShotAgent>>`, set by kludge-core
  (`set_agent`, `agent_oneshot::RegistryAgent`); none -> one status line.
  The prompt names the language and its doc convention, the code and 10
  lines either side; `strip_fences` takes the code block out of the
  reply; the job drains in `poll_comment`.
- `LEADER_TREE` has `,` `=` `-` `g s/r/p/b/l` `r h/v/e/m` `t
  c/f/a/t/p`, `LEADER_GROUPS` `g` (the level is `leader_g_pending`).
  `t p` is the ship pipeline through a PR (`TabAction::ShipPipeline`).
- Tests: `pass2_tests` (git signs / `]c` / stage / reset / blame /
  `g l` against a fixture repo, the worker thread's name; no repo -> no
  signs; inlay hints + diagnostic text + the float against a fake
  Python server; the buffer picker and recent files across `:wsave` /
  `:wload`; file tree create / rename / delete with buffers following;
  the 3 MB plain open and `:set lsp` - its time is the `#[ignore]`d
  PROBE `probe_large_file_open`; auto
  comments with a fake agent; the selection to chat / terminal;
  `5 <leader> =`; `.editorconfig` + trim + `:colorscheme`;
  `help_lists_every_pass_two_key`), `gutter_git::tests`,
  `pass2::tests`.

## Notes about the code (`src/note_links.rs`, K2)

The keys are `help.rs` `NOTES`. `<leader> t d` posts
`TabAction::OpenTabAt { "Notes", "new:decision:<repo>:<path>#<symbol>" }`
(`code_links::decision_target`); `<leader> t n` fills the
`lsp_ui::Picker` (`title  (line n)`), `Enter` -> `OpenTabAt { "Notes",
"note:<id>:<line>" }`; `<leader> t w` posts
`TabAction::RunChatCommand("!why <repo>:<path>#<qualname>")` (`why.rs`;
the file when none), run on this session's chat view; `[editor]
note_links` draws `N notes` through `Buffer::set_eol_notes`.

- **The code here** (`code_here`, on the key press): the repo root is
  `current_project_root` when the file is under it, else the nearest
  ancestor with a `.git` (`repo_root`); the repo name is its last
  segment, the path is relative to it (absolute without a root). The
  symbol is `kludge_kg::symbols::scan` over the buffer text (the
  in-memory text, so unsaved edits count), the innermost around the
  cursor (`enclosing`: depth 2 before 1, the smallest span); none -> the
  file (`#` with an empty symbol). kludge-kg is a dependency of this
  crate for that (pure, already in the tree).
- **The table** is the Notes tab's `notes/code_links`
  (`kludge_tab_api::code_links`; this crate never depends on the Notes
  crate). `NoteLinks` keeps the rows and the `_gen` they were read at;
  `<leader> t n` re-reads them when `_gen` moved (one KV get) and runs
  `code_links::lookup(rows, repo, rel, Some((name, qualname)))` - symbol
  links first (a repo-less row matches by path suffix), then file links.
  The picker's items carry the Notes target in `PickItem::path`
  (`NoteLinks::picking` + the `note:` prefix route the `Enter` to
  `open_note_pick` instead of a jump); `Esc` / `Enter` clear the flag.
- **The end-of-line note**: `poll_note_links` from `Tab::poll`, with
  `[editor] note_links` on and line blame off: once a second
  (`CHECK_EVERY`) the `_gen` row; each buffer not yet noted for the
  current generation (`applied`) gets `eol_notes(..)` - one `N notes`
  per linked symbol, on its declaration row (`decl_row`: the first line
  of the symbol naming it; `start` counts docs and decorators), `<leader>
  t n` after it; a file link alone -> row 0, `N note(s) on this file`
  (since 5.2; before it one slot per buffer with `(+M more linked
  here)`). `Buffer::set_eol_notes(Vec<(row, text)>)`, shared with `g
  l`'s blame, which wins while on; turning blame off clears the slot, so
  `blame_seen` re-applies the notes. Not recomputed on edits: on open and after a rebuild only.
  `config_changed` -> `set_note_links`. Never in `render`.
- Rows: `LEADER_TREE` `t d` / `t n` / `t w`, `LEADER_GROUPS` `t` =
  `test / notes`, the table `NOTES` (`Editor - notes about the code`).
  `t w` lives in `why.rs` (`why_here`, over `note_links::code_here`);
  test `why::tests::t_w_runs_why_on_the_symbol`.
- Tests (`note_links::tests`): `the_enclosing_symbol_prefers_the_method`,
  `the_eol_note_counts_symbol_and_file_links`,
  `the_repo_root_is_the_project_or_the_nearest_git`,
  `t_d_asks_the_notes_tab_for_a_decision_on_the_method` (a Python
  fixture, the cursor in a method), `t_n_lists_the_linking_notes_and_enter_opens_one`,
  `the_end_of_line_note_follows_the_table` (on / off, a rebuild moves
  it); `which_key_tests::workspace_and_test_levels`,
  `pass2_tests::help_lists_every_pass_two_key`.

## Decorations


VS Code's reading aids, all inheriting the terminal palette. Built from
`[editor]` at construction (see
[`kludge-config`](../kludge-config/CLAUDE.md)) into a single
`RenderOpts` that's handed to `Buffer::render_with_opts` per pane —
**only** the Editor tab passes it, so the Git commit box, the PR body
editor and the Notes editor keep the plain look.

- Spaces `.`, tabs `> `, in VS Code's `renderWhitespace` modes. ASCII on
  purpose: `·` / `→` are ambiguous-width and shifted the pane border on
  every indented row in terminals that draw them two cells wide.
  `[editor] unicode_whitespace_glyphs = true` brings them back.
- Indent guides in leading whitespace: a guide is a shaded column under
  the dots (`Indexed(235)`, the cursor's own block `Indexed(237)`); a
  blank line inside a block carries the deeper neighbour's guides. The
  dots keep counting the spaces as in VS Code; a `│` is drawn only where
  no glyph is (whitespace glyphs off, a blank line). The cursor band
  wins on its row.
- The cursor's row is banded across the full pane width (focused panes
  only).
- Trailing whitespace gets a dark-red tint — except on the cursor row
  while in INSERT.
- `()[]{}` are coloured by nesting depth (yellow → magenta → cyan);
  an unmatched closer is red; the pair under the cursor is bold +
  underlined. Brackets inside strings, char literals, line comments and
  block comments are skipped, per language and carried across lines —
  see `crates/kludge-buffer/CLAUDE.md`.
- Ruler columns are tinted (default `[]` — off; set `rulers` or `:set cc=N`).

### `:set`

The options are `help.rs` `OPTIONS`. `list` restores **both**
`render_whitespace` and `indent_guides` from `[editor]` (with
`indent_guides = false` it leaves the guides off; `ig` turns them on);
`ws=<mode>` also becomes what `list` restores. Long forms:
`renderwhitespace=` `cursorline` `indentguides` `trailingwhitespace`
`bracketpairs` `colorcolumn=` `tabstop=` `scrolloff=` `cursorcolumn`
`breakindent`.

Unknown arguments report `:set <arg> unknown`; a recognised option with
a bad value reports its own error and leaves the options untouched.
`apply_decoration_set` is the pure state machine behind this and is
what the tests drive.

## File explorer sidebar

`<leader> e` (or `:Lex`) toggles a tree-view sidebar on the left.
`:Lex <path>` roots the tree elsewhere.

**Its root and the reveal (8.20.1).** Through 8.20.0 `<leader> e`
rooted the tree at the active file's folder (8d93dd49, 2026-05-12);
082c6179's project-root explorer covered only `open_path`'s retarget of
an open tree. Every creation path now goes through
`EditorTab::explorer_for(file)` = `explorer_root_for(file)` + a new
`Explorer` + `Explorer::reveal(file)`: `toggle_explorer`,
`debug_project_flip_column`, `open_path`'s retarget (width and hidden
kept), `workspace_load` (the saved root when it contains the rule's
root, else the rule's) and `:Lex <path>` (reveal only). The rule,
`explorer_root_rule(file, set_root, cwd)` (pure): the debug set's front
app root when the file is under it; else the session cwd when the file
is under it, the cwd is not `/` or `$HOME`, and the cwd is inside the
file's marker project (`project_root_for_detail`) or there is none - a
cwd above the project (`~/source` holding many repos) gives the
project; else that project; else the file's folder. No file: the set root, else the cwd.
`explorer_file` is the active non-scratch buffer, made absolute against
the cwd. `reveal` walks the file's components from the canonical root,
`activate`s each closed dir on the way and puts the cursor on the
deepest row shown (a hidden path stops at its last visible parent) -
work proportional to the depth, never a walk of the tree. Tests:
`explorer_root_tests.rs`; scenario `tests/scenarios/explorer.rs`
(kludge-core).

The keys are `help.rs` `EXPLORER` (and `TREE_NAME` / `TREE_DELETE` for
its prompts). Resizing is 12..80 columns.

The tree expands inline (`+` closed, `-` open). Multiple directories
can be open at once; collapse with `h` or `Enter` on an open dir.

**With no buffer open, an open explorer has the keys.** The 5.7.0
report: open a file from the explorer (`l` moves the keys to its pane),
`:q` it, and nothing answered - `layout == None` still drew the
explorer, but `explorer_focused` was false, `captures_input` false, and
the empty state's routing had no way in (`<leader> h` needed
`is_in_leftmost_leaf`, which needs a layout); only `<leader> e` twice
(close, reopen focused) recovered. Now `explorer_takes_empty` (layout
empty + explorer open -> focused) runs in every path that empties the
layout - `close_active_buffer` (`:q` / `:bd` / `:wq` and the `!` forms),
`close_active_pane` (`:close` on the last pane), `pass2::close_buffer_at`
(the tree's `d`) - and before each key's explorer dispatch (a restored
or otherwise unfocused state). In the empty state `Esc` and `<leader> l`
keep the focus (no pane to return to), `<leader> h` focuses it (and in
the explorer is a no-op - it fell through to `h`, up a directory),
`<leader> e` closes it, `l` / `Enter` on a file opens it and moves the
keys to the pane as before. Here: `EXPLORER` (`Here: explorer
sidebar`). Tests (`explorer_focus_tests`, a
`#[path]` file): `each_close_path_focuses_the_explorer`,
`enter_opens_a_file_and_esc_keeps_the_keys`,
`leader_e_closes_the_explorer`, `no_explorer_no_focus`.

## Workspaces (sessions)

A workspace bundles the open buffers + split layout + explorer
state + line-number mode under a name. Persisted in
`editor/workspaces` so they survive across kludge restarts.

**Shared across sessions.** The KV table is server-wide, so a workspace
saved in one terminal is loadable in another — that's the point of the
daemon. Two things make it work:

- The auto-workspace is re-persisted whenever the buffer list changes
  (`workspace_dirty` → `flush_auto_workspace` in `render`), not just on
  project switch and quit. A stale blob would mean another terminal
  opens the wrong file set.
- Buffer *text* is shared per path (see
  [`kludge-buffer`](../kludge-buffer/CLAUDE.md)), so switching to a
  workspace another terminal is editing shows its **unsaved** work, not
  the stale disk copy. Cursors stay per-view.

`:e` adopts the file's project root when none is set yet, so a session
that only ever uses `:e` still forms an auto-workspace other terminals
can find. When a root is already established `:e` keeps vim semantics
and just opens the file into the current workspace.

The keys are `help.rs` `WORKSPACES`. `:wsave` skips scratch buffers
(only on-disk paths persist) and saves each file buffer's cursor
(`WorkspaceData::cursors`, `#[serde(default)]`: an older row loads with
cursors at the top). `:wload` keeps unsaved file buffers in the shared
document store rather than blocking the switch, and refuses while a
scratch buffer is dirty. `<leader> w n` / `p` cycle by name (from the
current workspace, else the first); `<leader> w 1..9` is the Nth by
name (refused while a buffer is dirty, as `w n`), in a debug set the
set's Nth app. All three go through `listed_workspace_names` (8.14): a
debug set app's row (`<set>/<app>`, a set remembered in
`editor/debug_sets` - `ws_list::is_set_row`) is left out, since it is
only valid inside its set.

**The list, `<leader> w l`** (8.14, `src/ws_list.rs`; also in
`EXPLORER_LEADER_TREE`, and drawn with no buffer open). The editor's
`Picker` titled `workspaces`, footer verb `switch` (`Picker::with_verb`),
its rows read from `editor/workspaces` at each open, never cached
(`workspace_list_items`): `name  N buffers  (current)  (session 4)`, the
current row selected; `ws_list_open` routes the picker's `Jump` to
`workspace_list_pick`. Outside a set: every listed workspace. Inside a
set: its apps first, `1 api [attached]` (numbered as `<leader> w N`,
the state word `debug_set`'s `word`), then the other workspaces dimmed
(`Picker::with_dimmed`). `Enter` never calls `workspace_load` itself: a
set's app goes through `debug_set_switch`, any other row through
`workspace_switch_to` (`<leader> w N`'s path, the dirty refusal
included), so the list refuses exactly what the keys refuse. Empty:
`no workspaces saved`.

**`(session N)`** - `ws_list::OpenWorkspaces`, one per server
(kludge-core `Services::open_workspaces`, handed over by
`set_open_workspaces` in `tab_slots`): session id -> the workspace that
session's Editor has in front. `publish_workspace` (from `Tab::poll`;
one comparison when nothing moved, `ws_published`) sets it under
`SessionCtx::session_id`; the server removes the row when the session
ends - a quit, an error or a panic (`server::session`). Information only:
switching to a workspace open elsewhere is allowed, as `:wload` always
was (file text is shared). Its lock is held for a map insert / clone,
never I/O, and survives poisoning. No server (standalone, most tests): no
registry, no `(session N)`.

**A debug set holds only its apps** (8.14). Every flush saves what is
shown into the front app's row, so `workspace_load` in a set loads only
the front app's own row; another app's row goes through
`debug_set_switch`, and any other name is refused with ``x` is not an
app of debug set <s> - <leader> w 1..N switches its apps; to leave the
set end this session (<leader> <leader> q)`` (before, `:wload other`
inside a set overwrote the front app's row with another workspace's
buffers). `<leader> w n` / `p` in a set cycle its apps, wrapping
(`cycle_workspace`). Tests: `ws_list_tests`
(`the_list_opens_filters_switches_and_closes`,
`a_dirty_buffer_refuses_the_pick_as_w_n_does`,
`another_sessions_save_and_delete_show_on_the_next_open`,
`a_workspace_in_front_elsewhere_is_marked`,
`in_a_set_the_apps_come_first_and_switch_through_the_set`,
`outside_a_set_the_list_leaves_set_rows_out`), `ws_list::tests`,
`debug_set_tests::{a_set_refuses_loading_a_workspace_outside_it,
outside_a_set_the_keys_skip_set_rows}`; kludge-core
`server::ws_list_tests::the_workspace_list_marks_another_live_session`
(two live sessions of one in-process server) and the glyph guard's
`editor:workspace-list`.

To open a file: press `E` (capital) on it in the Files tab, or
`:e <path>` from any buffer, or use the explorer sidebar. Files-tab
`l`/Enter still does the in-place preview-edit in the Files tab
itself — choose whichever fits the moment.

**Indexing (one choke point).** Whenever the editor's project
root becomes a project, whatever set it, `TabAction::IndexProject(root)`
is posted once. The paths: `open_path`'s workspace switch, the first
file of a session with no root (`open_or_focus`: the explorer sidebar's
`l` / `o` / `Enter`, `:e`, `gf`, a picker jump - `kl e` in a repo, then
`<leader> e` and a file, the owner's everyday flow, which before this choke point
indexed nothing), `:wload` and the workspace picker
(`workspace_load` restores `project_root`), `restore_project`, a debug
set's front app. None of them queues anything itself:
`take_pending_action` (drained every loop) calls `note_root_change`
(`edit_session.rs`), which compares `current_project_root` with
`index_seen_root` - one comparison when nothing moved - and on a change
records it and calls `queue_index_for(root)`. A root carries no
detection reason by then (a restored one never had one), so
`queue_index_for` runs `project_root_for_detail` on the root itself and
queues only a `Marker` result (`.git` / `.kludge` / `.hg` / `.svn`; a
folder inside a repo queues the repo), never a fallback root - the
file's own folder, `~` for `~/.zshrc`, `/etc` for `/etc/hosts` - nor a
folder that is gone; the workspace switch itself still happens. Queued
roots wait in `pending_index_roots` (deduped) and go out one per
`take_pending_action`, after `pending_action`. **A debug set** queues
every app's project at `debug_set_open`, not only the front one's.
Once per root change, never per key or poll: loading the same workspace
twice queues once; leaving a root and coming back queues it again, and
the shell's `ChatPane::start_background_index` dedupes per root (an
unchanged root's run skips every file by mtime). `[coder] auto_index =
false` (followed by `config_changed`) and an edit session queue nothing
and record nothing, so turning `auto_index` on queues the root the
editor is in. Not a trigger: building the Editor in a repo with no file
open (the session's cwd is not adopted as a root). Tests:
`edit_session_tests::{only_a_project_root_is_indexed,
auto_index_off_posts_no_index,
a_file_opened_from_the_explorer_sidebar_queues_its_repo,
the_first_file_with_no_root_queues_its_project,
a_first_file_under_a_fallback_root_queues_nothing,
a_workspace_load_queues_its_root_once_per_change,
restore_project_queues_a_project_only,
no_path_queues_with_auto_index_off_or_in_an_edit_session}`,
`debug_set_tests::a_sets_app_roots_are_queued_for_indexing`.

## Edit sessions (`src/edit_session.rs`)

`kludge <file> ...` (kludge as `$EDITOR`): the shell calls
`set_edit_session(true)` before opening the files and `set_edit_set(paths)`
after (only the ones that opened count; none - a directory, an unreadable
file - leaves the session up on the error, `:cq` ends it). While it is
set: no `IndexProject`, and `open_path` neither saves, loads nor resets
an auto-workspace (`flush_auto_workspace` / `checkpoint` write nothing),
so the project's real workspace comes back untouched next time.
`take_pending_action` (drained every loop) posts `TabAction::EndSession
{ code: 0 }` once no buffer of the edit set is left, or no pane shows
anything - so `:q`, `:q!`, `:wq`, `:x`, `ZZ`, `ZQ`, `:bd`, `:bdo`, the
tree's `d`, `:close` on the last pane, `:wqa` / `:xa` and `:qa` / `:qa!`
all count; buffers opened
meanwhile (`:e other`) do not keep the session alive. A dirty edit-set
file refuses `:q` as always, and `:close` on the last pane while one is
dirty is refused too (`edit_close_refused`) instead of ending with the
edit hidden. `:cq` closes everything unsaved and posts code 1. A
discarded dirty edit-set file (`:q!`, `:cq`) also drops its shared
document entry (`forget_discarded_edit` -> `Buffer::forget_shared`), so
the next open of that path (the next commit message) starts from disk.
Esc never closes an Editor buffer, so it is not a close path here.
Tests: `edit_session_tests`; the every-buffer commands `all_buffers_tests`
(`wa_writes_every_dirty_file_and_skips_the_scratch`,
`a_failed_write_is_named_and_the_rest_still_land`,
`qa_refuses_a_dirty_buffer_qa_bang_and_wqa_close_all`,
`wqa_and_qa_bang_end_an_edit_session_with_zero`).

## Project search (`:grep`)

Search lives in the shell's workspace search modal now — see
"Workspace search" in [`kludge-core`](../kludge-core/CLAUDE.md). The
editor only opens it:

The keys are `help.rs` `NORMAL` (`<leader> f` / `<leader> /`) and
`WORKSPACE_SEARCH` (`:grep`). All of them post `TabAction::OpenSearch` (`root: Option<String>` carries
`--root` as typed; `parse_grep_args` splits it off, the shell resolves
it). The modal's root is the
editor's current project root (`Tab::search_root`), and Enter comes
back through `TabAction::OpenAt` → `open_path_at`, which opens the file
(switching auto-workspace like `open_path`) and puts the cursor on the
hit.

## Markdown preview (`src/preview.rs`)

The keys are `help.rs` `PREVIEW`.

`md_preview: Option<MdPreview { path, view: MarkdownView, rev, cursor_row
}>` lives outside the `SplitTree`: `render` splits the panes' area 50/50
and draws `render_preview_pane` at the right (bordered, ` preview:
<file>  L3/40 read-only `), so no leaf / buffer-index code knows about
it. It follows **its buffer** (by path): `poll` -> `sync_preview` pulls
the text only when `Buffer::text_rev()` moved (`set_source(text, rev)`;
the layout itself runs at the next frame, keyed on `(rev, width)`, code
fences cached) and, while it doesn't have the keys, calls
`follow_source_line(cursor row)` (top on the heading above it). Its
buffer gone -> it closes. `preview_focused` routes keys to
`preview_key` (after the explorer, before the leader): the viewer
vocabulary over the rendered rows, `:` opens the tab-level command line
(`handle_command` closes the preview on `:q` / `:close` / `:wq` while
focused), the leader works (`<leader> h` back). The leaf under it draws
unfocused. `<leader> m` is a group (`leader_m_pending`, `LEADER_TREE`
`m p` / `m o`, `LEADER_GROUPS` `m`); `:preview!` calls
`markdown::open_external` with `ctx.child_env()`: a terminal viewer is
posted as `TabAction::SuspendAndRun` (`md_viewer_running` keeps its
name; `after_resume` -> `md_viewer_resumed` first: `<name> exited with
an error` on a failed exit, nothing on a clean one), the OS opener runs
detached and reports through `poll` (`md_launch`). Here: `PREVIEW`. Tests (`preview::tests`):
`preview_opens_follows_an_edit_and_q_closes_it`,
`preview_refuses_a_non_markdown_buffer`, `preview_bang_launches_the_viewer`,
`probe_preview_rerender_per_keystroke` (PROBE: 0.38 ms mean in release
for a 500-line document); the glyph guard's `editor:md-preview`.

## Debugger

LSP-integration details live in
[`crates/kludge-lsp/CLAUDE.md`](../kludge-lsp/CLAUDE.md). DAP
session lifecycle / launch config / vscode-js-debug parent-child
flow live in [`crates/kludge-dap/CLAUDE.md`](../kludge-dap/CLAUDE.md).

Editor-side debug bindings (`<leader> d <action>` chord, F-keys,
breakpoint toggle, etc.) live in this tab's source; check
`lib.rs::handle_leader_key` and `handle_leader_d_key`.

**`F5` lists the `debug` document's entries and then
`.vscode/launch.json`'s.** `dap_launch_or_continue` reads
`kludge_dap::vscode::import_launch_json_with(root, env)` on the key
press (never in `render`), `root` = `current_project_root`, else the
active buffer's nearest ancestor with a `.vscode` directory (8 levels),
else `ctx.cwd_buf()`; `env` = the session's child env over the process
env. `vscode::merge` appends the imported configs (a duplicate name
defers to the document) and `DapPickerState.skipped` keeps what was
left out. An imported row carries ` .vscode` after its name; the
footer's second line reads `N from .vscode/launch.json, M skipped (?
why)`; `?` swaps the list for the skipped names and reasons (`?` /
`Esc` back; with nothing launchable the picker opens on that list). A
read / parse error is one status line (`.vscode/launch.json: <error>`)
and the document entries still show; with nothing at all the status
line names where it looked. The pickers draw with no buffer open too
(a launch.json program needs none). Python: the import resolves the
project's interpreter (settings, `$VIRTUAL_ENV`, `.venv`, `venv`,
pyenv - see the dap guide). Node: the debuggee's `node` / `npm` come
from the session's child env `PATH`, so an `.nvmrc` project sets `PATH`
in its profile's `[env]`. `kludge debug vscode [dir]` prints the same
conversion as `[[launch]]` TOML. `F5` while a launch is initializing or
a session is running (a stop still continues) puts a status line up
instead of returning silently: a session outlives its terminal, so a
stuck launch would otherwise make every later `F5` look dead. The
terminal may keep F5 (VS Code's integrated terminal: Start Debugging);
`<leader> d c` is the same launch (`dap_picker_tests::debug_chord_is_lowercase_d`). Tests: `dap_picker_tests`,
kludge-core's `f5_empty_state_tests` (through the shell: a workspace,
no buffer, the picker opens and stays open across idle loops).

**`r` in the picker runs the entry without the debugger
(`dap_run.rs`).** `dap_run_picked` resolves the row through
`dap_resolve_launch` (the substitution, the session's child env and the
unresolved-`${` check `dap_launch_picked` shares) and `dap_run_resolved`
calls `DapManager::run` (kludge-dap's "Run without the debugger": the
adapter -> command table, `pre_launch`, cwd / env, `PYTHONUNBUFFERED=1`
for debugpy). Stdin is not connected (`/dev/null`). The run lives in
`dap_run: Option<DapRun { name, handle, events }>`, never in
`dap_session`; `drain_run_events` (in `poll`, never `render`) puts each
`Output` on the status line through `dap_output_status` (the DAP
`Output` arm's code) - the console gets the lines from the trace, which
the manager writes, so nothing shows twice - and `Exited(code)` /
`Terminated` clear it: `run: <name> exited N` / `killed` (`-1`) / `did
not start`. **Mutually exclusive with a debug session**: `F5` with a run
in flight says `run: <name> is still running - S-F5 stops it` (no
picker); `dap_run_resolved` refuses while `dap_state != Idle` or a run
is live; `dap_launch_resolved` refuses while a run is live. A failed
`run_command` is `run: <name>: <err>` (an attach row: `an attach has
nothing to run`). `S-F5` / `<leader> d s` (`dap_terminate` ->
`dap_stop_run`) kill it (`RunHandle::kill`, the process group) - `run:
stopping <name>`. The last start is `dap_last_was_run` + `dap_last_run`
(`dap_last_launch` stays the last debug launch, so the install-and-retry
path and `dap_attaching` are untouched); `<leader> d r` after a run
(`dap_restart_run`) runs it again, killing it first with
`dap_rerun_pending` set when it still runs (the `Exited` arm reruns). A
run opens the panel (`run: <name> | <DAP_PANEL_ANNOUNCE>` when it was
closed, else `run: <name>`) and logs `--- run <name> ---`; the Output
pane's title reads `debug | run: <name>` while it runs and `debug | run:
<name> exited N` after (`dap_run_title`, while `dap_state` is Idle;
cleared by the next debug launch). The picker's title is ` debug | pick
a launch config | Enter debug  r run `, `DAP_LAUNCH` has `r`,
the debug help section `F5 then r`. Tests: `dap_run_tests`
(`r_runs_the_entry_and_its_output_reaches_the_console`,
`r_on_an_attach_row_runs_nothing`,
`a_second_run_and_f5_are_refused_and_s_f5_kills_it`,
`leader_d_r_runs_the_last_run_again`,
`leader_d_r_kills_a_running_run_and_starts_it_again`,
`the_picker_says_r_runs`).

**A stop brings the Editor forward.** DAP events drain in `Tab::poll`
(`drain_dap_events`), which the shell runs for every built tab, in
front or not. `apply_dap_event`'s `Stopped` arm opens the debug panel,
seeks the buffer and posts `TabAction::ActivateTab("Editor")` - only
into an empty `pending_action` (a key's pending `OpenInEditorTab` is
kept, not overwritten) - which the shell takes from this tab even
while another is in front: debug an endpoint from the HTTP tab and the
breakpoint hit puts you in the Editor on the line. A step (`F10` /
`F11`) also stops, with the Editor already in front: `activate_named`
is then a no-op. `Terminated` / `Exited` post nothing. The debug help
section and the normal-mode Here row say so. Tests:
`daily_tests::a_stop_posts_activate_tab`, kludge-core's
`debug_flow_tests::a_breakpoint_hit_in_the_editor_brings_it_forward_from_the_http_tab`
(a real adapter process: a Python fake over stdio).

**A file changed on disk (5.0.1).** `poll` -> `check_disk_changes` once
a second (`disk_check_at`, `DISK_CHECK`, the `.git/index` check's
cadence) runs `Buffer::check_disk` on every buffer (a `stat`; the file
is read only when `(mtime, len)` moved): `Reloaded` (clean: the new text,
cursor kept) -> `reloaded <name> (changed on disk)`; `Merged(n)` (dirty,
the file's changes clear of the edits: kludge-buffer's `merge3`, one
undo step, still dirty) -> `merged N change(s) from disk into <name> (u
undoes)` (Info); `ChangedWhileDirty` (a change of the file's touches an
edit) -> `<name> changed on disk: :e! reloads (your edits go), :w
overwrites` (Error); `Deleted` -> `<name> was deleted on disk (:w
recreates it)`. Scratch / host-persisted / read-only buffers follow
nothing. The reload publishes clean to the shared store, a merge dirty
with the file's text as the entry's `base`, so other sessions pull
either in `sync_shared` (and take the base: no second merge). Only this
tab calls `check_disk` (the Files inline edit follows nothing). Cost
(PROBE `check_disk_probe_twenty_unchanged_buffers`, release): 55 us per
check with 20 unchanged buffers, once a second. Tests: `disk_tests`
(`a_file_changed_on_disk_reloads_or_warns`,
`a_second_session_sees_the_reload`,
`a_dirty_buffer_merges_an_external_change`,
`an_overlapping_change_keeps_the_edits_and_warns`,
`bare_e_reloads_a_clean_buffer_and_refuses_a_dirty_one`,
`a_second_session_gets_the_merge_once`; the test sets `disk_check_at =
None` instead of waiting a second) and kludge-buffer's `disk_tests`.

**The debug panel** (`render_dap_panel`, below the buffers): height
`[editor] debug_panel_height` (14), `=` / `-` in a focused pane +-2 rows
for the session (`dap_resize_panel`, clamped 6 .. body - 4 by
`dap_panel_rows`; a reload resets it only when the setting changed).
Columns by the panel's width (`dap_panel_columns`): 140+ Stack | Output
| Watches | Variables; 80..139 Output | the focused side pane
(Variables when none; 40% clamped 30..60; its title says `Tab next pane`
while a pane has the keys); under 80 the focused pane alone (Output when
none). **Zoom** (`dap_toggle_zoom`, the one path): `f` in any focused
pane, `z` outside the Output pane, `<leader> d z` from anywhere - with
no pane focused it opens the panel and focuses Output first (it used to
say "focus a pane first"). The pane fills the body beside the explorer
(no buffer bar / buffers; in a set with no file, no note); each press
says `debug panel: <Pane> fills the body - f (or <leader> d z) again
restores` / `debug panel: zoom off`; leaving the panel unzooms. Every
focused pane's title says `f zoom`. Under 80 columns zoom still changes
the view (the strip or the panel under the note becomes the whole
body), so there is no "nothing to zoom" case. Tests:
`dap_panel_tests::zoom_works_from_anywhere_and_a_second_press_restores`
(120 and 70 columns), `debug_set_output_tests::zoom_fills_the_whole_body_in_a_set_with_no_file`. **The
Output pane has two views (5.0.1, `dap_console.rs`), each a stock
viewer** (`ViewerPane`, `DocView::wrap` on - `dap_log_pane`): the
**console** (`dap_console`, the default) and the **protocol** trace
(`dap_output`); `dap_view: DapView` says which is up, `t` in the focused
pane switches (`dap_output_key`, the whole read-only vocabulary over the
view in front, `dap_view_pane()`; yanks go to the tab's `registers`;
`Esc` / `q` / `Tab` are what it passes back). `poll` ->
`sync_dap_output` calls `DapTrace::flush_partial_output(150 ms)` and
appends what `DapTrace::lines_since(dap_trace_seen)` reports to both
(`append_log`: only the new lines, never in `render`): the protocol
view every line, the console what the pure `console_line(raw) ->
Option<(ConsoleKind, &str)>` keeps, as `kind.lead() + body`, with
`dap_console_rows: Vec<ConsoleRow { kind, segs }>` (one per row,
trimmed with the doc) for the row painter. **Colours (5.0.2)**: a trace
line keeps the program's SGR sequences (`kludge_dap::clean_output`);
`console_row(kind, body)` runs `kludge_dap::sgr_segments` on a body
with an `ESC` (others are copied: `bytes().any(|b| b == 0x1b)`), so the
doc gets the plain text (search, copy and `cut` see it) and `segs` the
byte ranges (shifted by the lead) as `ratatui::Style`s (`ansi_style`:
named 0..7 `Black .. Gray`, 8..15 `DarkGray .. White`, `Index(n)`
`Indexed(n)`, `Rgb`; bold / dim / italic / underline / reverse);
`ConsoleRow::paint` is the row's `kind.style()` patched by each range,
gaps at the base (stderr stays red where the program set no colour). The
protocol view's lines are appended with their SGR removed
(`protocol_line`). Neither doc ever holds an `ESC`: cells go to every
attached client as they are. **A `\r` progress bar is one row (5.1)**:
`console_line` returns `(kind, body, replaces)` - `replaces` for a
trace line whose prefix's tenth column is `<` (`+`, an open line, shows
as any other) - and `console_batch(lines, prev)` builds a poll's rows: a
replacing row takes the place of the batch's previous row of its kind,
or, first in the batch, of the console's last row when that one is of
its kind (`drop_last`: `append_log` drops it with
`JsonDoc::truncate_lines`, its `dap_console_rows` entry with it, the
cursor and the top clamp). The protocol view keeps every line. Test:
`dap_console::tests::a_progress_line_replaces_its_console_row` (` 10%`,
`\r 50%`, `\r100%\n` flushed in pieces: one console line `100%`,
the protocol view all three; another category's `\r` adds a row).
Console mapping: `.. stdout` plain (any unknown
category too), `.. stderr` / `!! stderr` LightRed, `.. console` /
`.. importa(nt)` LightMagenta, `.. telemet(ry)` dropped; `!! note` ->
`-- body` DarkGray, except `> expr` (LightCyan) and `= expr -> value`
(plain); `!! value` (a REPL answer, `DapTrace::log_value`) plain; `!!
error` -> `!! body` LightRed; `>>` / `<<` and `!! debug` (housekeeping:
the manager's every line, the editor's `Initialized` / `flushing N
breakpoint(s)` / `dispatching configurationDone`, `DapTrace::log_debug`)
left out - the protocol view colours `!! debug` like `!! note`. Run events the
console names (notes): `launched <name> (<program> | module m)` /
`attaching to ...` (`dap_note_launch`), `stopped: <reason> at
<file>:<line>` (`dap_note_stop`; a stop without a location waits in
`dap_stop_note` for the stack answer), the exception text (already an
error line), `exited with code N`, `terminated`, `debug session stopped`
(`<leader> d s`), a failed start (`!! launch <name>: <error>`). `dropped`
(a burst bigger than the 4000-line ring between two polls) rebuilds both
from the ring at the tail; the console keeps `DAP_CONSOLE_MAX_LINES`
(5000, trimmed to 4000), the protocol view `DAP_OUTPUT_MAX_LINES` (2000,
to 1500), when nothing is selected or half typed. Each follows the tail
while its cursor is on the last line (`dap_console_follow` /
`dap_output_follow`): `k` stops it, `G` resumes it, leaving the panel or
a REPL line resumes both (`dap_follow_tail`). Protocol colours:
`dap_trace_segs`. `z` is the viewer's chord prefix (`zz`, `za`) and `y`
its operator (`yy`), so the Output pane zooms on `f` and copies
everything on `Y`. Titles (`dap_panel_title_at(focused, width)`): focused
`debug | <state> | console | f zoom | t protocol | <mode> | / v y = - Tab q`;
under 70 columns of pane `debug | <short state> | console | f zoom | t
protocol` (`stopped :42`, `exception :42`); in a debug set the view word
names the front app (`api console`, `api protocol`); unfocused `debug | <state> | console |
<leader> d t focus | <leader> o hide`. **Hiding the panel drops its
focus**: `<leader> o` goes through `dap_toggle_panel` ->
`dap_hide_panel` (`dap_leave_panel` first), and the key gate in
`handle_event` gives a focused pane the keys only while the panel is on
screen (`dap_panel_open && dap.is_some()`), else it leaves it - a hidden
pane used to keep every key (`/` opened its prompt off screen). The
leader works from every focused pane. A launch that opens the panel says
how to use it (`DAP_PANEL_ANNOUNCE`). Here: `DAP_OUTPUT`
(`t`, `Home / End`) / `DAP_STACK` / `DAP_VARIABLES` / `DAP_WATCHES`.
Tests (`dap_panel_tests`): `the_output_pane_answers_the_viewer_vocabulary`
(both views, `t`), `the_console_shows_the_programs_output` (the mapping
through the tab, colours, a wrapped 300-column line, `End` / `Home`),
`the_console_keeps_the_programs_colours` (plain doc text, the cells'
colours across lines, `38;5`, `48;2`, the stderr base, `yy` plain),
`housekeeping_stays_out_of_the_console`,
`a_burst_past_the_ring_rebuilds_the_output`,
`the_console_trims_its_oldest_lines`, `hiding_the_panel_drops_its_focus`,
`the_title_reads_in_a_narrow_pane`,
`narrow_terminals_get_fewer_columns`, `equals_and_minus_resize_the_panel`,
`launch_announces_the_panel_keys`, `help_here_lists_the_debug_panel_keys`,
`debug_output_append_and_render_cost` (PROBE, with an every-line-coloured
variant since 5.0.2); `dap_console::tests`
(`console_line_maps_each_kind`, `the_trace_and_the_mapping_agree`);
glyph screens `editor:debug-output` (also `@200x40`, `@70x40`,
`@90x40`), `editor:debug-protocol` (also `@200x40`),
`editor:debug-stack`, `editor:debug-repl`, `editor:debug-variables`.

**While stopped (slice A, `dap_actions.rs`).** `<leader> d e`
(`dap_eval_at_cursor`): the visual selection (`Buffer::selection_text`,
visual ends), else `dotted_chain_at` (pure: the identifier at / after
the cursor joined over `.` / `->` both ways, `[` `(` end it) for py / js
/ ts / rs / go / c / cpp buffers, else `word_under_cursor`; `evaluate(..,
top frame, "hover")` into `dap_hover`, drained by `poll_dap_evals` in
`poll`: status `expr = value  (type)` (`status_text`, cut to
`last_width`), Info, plus the Output note `= expr -> value`; an error is
`expr: message` (Error) and an `!! error` line (`DapTrace::log_error`,
coloured like stderr by `dap_trace_segs`). The same expression pending
is not sent twice. `d a` pushes it as a watch (`persist_watches`). The
Output pane's `:` opens `dap_repl: ReplPrompt` (bottom row of the pane,
`render_dap_repl`; it owns every key but the debug F-keys, so the
leader / `q` / digits are text; title `... | repl | Enter eval | Up Down
history | Esc`; Here `DAP_REPL`, title `Here: debug repl`):
`Enter` logs `> expr` and sends `evaluate(.., "repl")` (the top frame
when stopped, else none), answers append in order from `dap_repl_rx`
(`DapTrace::log_value`: `!! value` lines, plain in the console);
`Up` / `Down` walk `dap_repl_history` (50, per session; not `k` / `j`,
which are text in an expression). `d h` (`dap_pause`): Running only,
`dap: pausing...`, else `dap: nothing to pause`. `d r` (`dap_restart`):
nothing remembered `dap: nothing to restart - F5 picks a launch`; with a
session `terminate()` and `dap_restart_pending` - the events receiver is
kept, and the Terminated / Exited arm's `dap_session_ended` relaunches
`dap_last_launch` through `dap_launch_resolved` (the code F5's pick and
the install-retry share); with none, at once. `dap_session_gen` (bumped
per launch) makes `drain_dap_events` drop what the old session still
had queued; a receiver gone with a restart pending counts as
Terminated. An exception stop (`DapEvent::Stopped { description, text
}`) logs `exception: <text - description>` and the title reads `stopped
(exception: <40 chars>)` (`DapState::Stopped::exception`);
`DapEvent::ExceptionInfo` appends `exception info: id: description` and
the stack lines (and fills the title when the stop had no text). `d u`
(`dap_run_to_cursor`): `dap_oneshot` joins the file's specs in
`push_breakpoints_for` (never `breakpoints`, KV or the gutter), then
`continue_()`; any `Stopped` takes it and flushes the file again,
Terminated drops it; a line with a breakpoint just continues. Tests
(`dap_slice_a_tests`, a Python fake adapter; `skipped: no python3`
without one): `evaluate_at_cursor_shows_the_value`,
`dotted_chain_under_cursor`, `repl_line_evaluates_and_keeps_history`,
`pause_is_a_no_op_unless_running`, `restart_relaunches_the_last_config`,
`an_exception_stop_names_the_exception`,
`run_to_cursor_sets_a_one_shot_breakpoint_and_clears_it`,
`the_leader_tree_lists_the_new_keys`, `help_here_lists_repl`.

**While stopped (slice B, `dap_vars.rs`).** The Variables pane is a
tree: `dap_var_rows: Vec<VarRow { var, depth, container, expanded, more
}>` (`container` = the `variablesReference` the row came from - the
scope's for depth 0, the parent's below; `more` = a `... N more` tail,
not a variable). The scope's answer (`dap_variables_rx: (ref, rx)`)
lands flat through `dap_vars_set_flat` (cursor clamped); a scope switch
(`s`), a new stop, `Continued`, a frame change (Stack `Enter`), a thread
switch and the session's end go through `dap_vars_clear` (rows, the
children requests, the pending sets and the prompt). `dap_variables_key`:
`l` / `Enter` on an expandable, closed row (`variables_reference > 0`)
sends `variables(ref)` into `dap_var_children_rx` (the same ref pending
is not sent twice); `poll_dap_vars` (in `poll`, after `poll_dap_evals`)
inserts the answer after the row at `depth + 1`, past
`VAR_CHILDREN_MAX` (200) one tail row. `Enter` on an open row and `h`
collapse it (`dap_var_collapse`: every following deeper row goes);
`h` on a closed child moves to its parent; at depth 0 nothing. Drawn
(`render_dap_variables`, moved here) as `depth * 2` spaces, `+ ` / `- `
/ two spaces, then `name :type = value` cut to the width; `y` copies
`name = value`, `Y` every row with its indent. `a` (`dap_var_watch`)
adds `Variable::evaluate_name`, else the name, through
`dap_push_watch` (shared with `d a`; status `watch added: <expr>`). `c`
(`dap_var_edit_start`) needs a stop and `dap_caps.set_variable` (from
`DapEvent::Capabilities`, reset per launch; without it `dap: this
adapter cannot set variables`), opens `dap_var_edit: VarEditPrompt {
buf, cursor, row }` on the pane's bottom row (prefilled with the value;
it owns every key but the debug F-keys: text, `Left` / `Right` / `Home`
/ `End`, `Backspace` / `Delete`, a paste's first line; `Enter` sends
`set_variable(container, name, value)` into `dap_var_set_rx`, `Esc`
cancels). The answer (`dap_var_set_landed`, found again by container +
name) collapses an open row, takes the value / type / reference,
re-evaluates the watches (`refire_watches`) and says `<name> = <value>`;
an error is `<name>: <message>` (Error) and an `!! error   set <name> ->
<message>` line. The focused title: `... | l expand | h collapse | c set
| a watch | y copy | Y all | ...` (`c set` only with the capability),
`| type value | Enter set | Esc cancel` while the prompt is up. An
attach launch (`dap_attaching`: `dap_last_launch.request`) reads
`debug | attaching...` in the panel title and `attaching...` in the
Variables / Stack placeholders while initializing (F5 then: `dap: still
attaching`); the F5 picker tags its row ` attach` (before ` .vscode`).
Here: `DAP_VARIABLES` (`l / Enter`, `h`, `c`,
`a`). Tests (`dap_slice_b_tests`, a Python fake adapter; `skipped: no
python3` without one): `expand_a_variable_fetches_its_children_and_h_collapses`,
`a_large_child_list_is_capped`, `a_scope_switch_rebuilds_the_list_flat`,
`set_value_updates_the_row_and_the_watches`,
`set_value_needs_adapter_support`, `a_variable_row_becomes_a_watch`,
`an_attach_config_sends_attach_and_stop_disconnects_without_killing`,
`help_here_lists_expand_set_and_watch`; glyph screen
`editor:debug-variables` (also `@200x40`; `show_sample_debug_variables`).

## Debug sets (`src/debug_set.rs`, 8.0)

`kludge debug --set <name> --app <app>=<root>:<port>:<adapter>...`
(kludge-core `debug_cmd.rs`; `docs/plans/debug-sets.md`, the contract
Pluck builds on) opens a session with `Tab::open_target("debug-set:<json>")`
(`kludge_tab_api::TARGET_DEBUG_SET`, `DebugSetOpen { name, apps: [{app,
root, port, adapter}] }`; no apps = the remembered ones). `merge_open`
(pure): with `--app` values those apps in order, a remembered app of the
same name keeping its `enabled`, a new one on, a remembered one not given
dropped from the run (its workspace row stays); the front is the
remembered front when still there, else the first. An unknown set:
`debug: no debug set `x`` on the status line, nothing opened.

**The state** (`debug_set: Option<DebugSetState>`): `apps: Vec<AppDbg {
cfg: DebugApp, slot: DapSlot, events, link: Link, .. }>`, `front`,
`also_stopped`, `normal` (the editor's own debugger, F5 outside a set,
while the set is open), `clock` (tests). Each app has its own
`DapManager` (`DapManager::sibling` of the session's: its own trace ring,
so the console shows that app's lines) and its own workspace row
`<set>/<app>` (`editor/workspaces`: buffers, splits, cursors; a new one
is the explorer at the app's root). **The front app's debugger is the
editor's**: `swap_dap_slot` swaps `dap`, `dap_session`, `dap_state`, the
exception filters, `dap_caps` and `dap_last_launch` between the tab and
the app's `DapSlot`, so the panel, the step keys, the REPL, the
variables are the single-session code. `debug_set_switch(i)` saves the
workspace left (`workspace_save_silent`), swaps the slots, loads `i`'s
workspace (`debug_set_load_workspace`: `reset_for_workspace_switch` +
`workspace_load`, `current_project_root` = the app's root; a dirty file
buffer survives in `SharedDocs`; a dirty scratch refuses the switch),
clears the panel and rebuilds the console from the new manager's trace
(`dap_panel_reset`), replays a stop (`debug_set_replay_stop`: the stack
and threads asked again, `seek_to_stopped`) and saves the set row. While
a set is open `open_path` never switches the project auto-workspace,
`flush_auto_workspace` / `checkpoint` save `<set>/<front app>` (and the
row), F5 with nothing attached says `debug set: <app> is <word> -
<leader> d d ...` (no picker), `S-F5` / `<leader> d s` is `<leader> d d`'s
off, `<leader> d r` detaches and attaches again
(`debug_set_restart_front`).

**Every app's events** drain in `poll_debug_set` (from `poll`, front or
not; `self.dap_events` stays `None` in a set): each tagged with the app's
`epoch` (bumped when a session ends or is replaced, so a dead session's
queued events are dropped). The front's go through `apply_dap_event`
(its `Initialized` arm pushes `front_breakpoint_paths()` - in a set only
the files under the front app's root); a background app's are handled
here: `Initialized` -> its files' breakpoints + `configurationDone`,
`ExceptionFilters` -> its defaults set, `Stopped` -> its state and, with
no location (kludge-dap never carries one), a `stackTrace` whose answer
(`stop_rx`) gives the file and line, then `debug_set_bg_stopped`: switch
to it (and `TabAction::ActivateTab("Editor")`) unless the front is
stopped or the previous stop was within `STOP_COALESCE` (250 ms) - then
`also_stopped` and `also stopped: <app> at <file relative to its
root>:<line> - <leader> d g goes there`. `Output` of a background app is
only in its trace (its console when it comes to the front: the switch's
`dap_panel_reset` rebuilds the console from that manager's ring).
`stdout` / `stderr` `Output` of the front app is not put on the status
line (`debug_set_event` drops it before `apply_dap_event`): it is in the
console, and a server's log stream would bury every status. What
arrives: the debugpy attach sends `redirectOutput: true`
(`attach_to_port`; observed with debugpy 1.8.22: no program output at
all without it; with it prints, `sys.stderr` writes and logging handlers
made after the attach, teed - the program's pipe keeps every line); a
handler made before the attach holds the original stream and is not
redirected. js-debug's attach sends `console.log` (stdout) /
`console.error` (stderr) on its own, not `process.stdout.write`. Tests:
`debug_set_output_tests::the_attach_asks_for_the_output_and_each_apps_console_keeps_its_own`,
kludge-dap `live_attach_tests` (ignored; real debugpy / node).

**Links** (`Link`): `Attaching` (connecting / handshake) -> `Attached`
(`Initialized`; `attached: <app> (127.0.0.1:<port>)` in its console);
`Terminated` / `Exited` / `Disconnected` / `ConnectFailed` / the receiver
gone -> `debug_set_ended`: `Waiting { at }` while enabled (a drop from
`Attached` after `REATTACH_EVERY` (1 s), each failed attempt doubling the
wait up to `REATTACH_MAX` (5 s)), `Off` when disabled; a drop of the
front from `Attached` runs the `Terminated` arm once (`terminated` in the
console) and says `debug set: <app> disconnected - attaching again when
it listens`; a never-attached attempt ends quietly. `poll_debug_set`
attaches every enabled `Waiting` app whose `at` has passed
(`debug_now()`: `DebugSetState::clock` in tests, else `Instant::now()`);
`DapManager::start` connects on the runtime. `AdapterMissing` (js-debug
not installed) and `StartFailed` (the program refused the attach -
debugpy holds one client: another session's set has it) ->
`debug_set_fail`: the session disconnected, `Failed`, `debug set: <app>:
<why> - <leader> d d twice tries again` (no retry).
Breakpoints: `push_breakpoints_for` routes by `debug_set_route(path)` -
every app that owns the file, whichever is in front: `owners_of` (pure)
gives the apps whose root holds it at the longest root (roots compared
by path components), **all of them when several share that root** (8.14:
Issei can hand over one folder run two ways - an app found from the
folder and one made from a VS Code launch config, each its own process
and debug port; before, `max_by_key` gave only the last of them, so the
first never got `setBreakpoints` and never stopped). A nested root still
wins alone. Each attached owner gets `setBreakpoints` for the file
(an owner not attached gets it on attach: the front's `Initialized` arm
through `front_breakpoint_paths`, a background one's through
`debug_set_bg_initialized`, both `owners_of(..).contains(i)`, so a
reattach re-sends to every tied app). `<leader> d u`'s one-shot line
rides only the front session's specs (the one it continues), never a
tied sibling's. A file under no app's root keeps its breakpoints and
says `breakpoint kept: <file> is under no app of set <name>`. Nothing
else maps a file to an app: a stop belongs to the app whose events
channel it came on (`poll_debug_set` tags each event with its app), so
the front becomes that app's workspace even when its root equals
another's; the header, `also stopped` / `<leader> d g` and the
workspace rows `<set>/<app>` go by app, so two apps with one root stay
two apps, two entries, two workspaces.

**Keys**: `<leader> w 1`..`9` (`workspace_nth`: the set's Nth app, else
the Nth saved workspace by name), `<leader> w n` / `p` (8.14: the set's
next / previous app, wrapping), `<leader> w l` (8.14: the apps with
their states, then the rest dimmed - see Workspaces; `:wload` of a
workspace outside the set is refused there), `<leader> d d`
(`debug_set_toggle_front`: off = `terminate()` - `disconnect {
terminateDebuggee: false }`, the app runs on - breakpoints kept,
`debug set: <app> off - breakpoints kept; <leader> d d attaches again`;
on = attach now), `<leader> d g` (`debug_set_go_stopped`); outside a set
`d d` / `d g` say `no debug set open - kludge debug --set <name> opens
one`. The explorer sidebar's leader takes the `w` and `d` groups too (a
new app's workspace is the explorer alone). All in `LEADER_TREE` /
`EXPLORER_LEADER_TREE`, the `Editor - debug sets` help section, the
normal Here row.

**The header**: while a set is open the buffer bar's row starts with `1
api [attached]  2 web [stopped]  3 worker [off]` (`debug_set_header`;
words `attached` / `stopped` / `off` / `waiting` / `failed` / `ended`
(8.15, with the reason: `[ended: <reason>]`), the front
black on LightCyan, the others coloured by state), then `│` and the
buffers; with no buffer open the empty state keeps that one row for it.
ASCII only; glyph screen `editor:debug-set-header`
(`show_sample_debug_set`).

**What a set opens on (8.15).** `debug_set_open` opens the debug panel
(`dap_panel_open = true`) and calls `debug_set_open_entry` (also after
each `debug_set_switch`): a workspace showing a buffer keeps it
(`Shown`); else the front app's `DebugApp::entry` (`--entry`, an
absolute path; serde-default, skipped when `None`, so an 8.14 row reads
unchanged; `merge_open` keeps a remembered one for the same root) goes
through `open_or_focus` - the `:e` path, `open_buffer` -> `prep_buffer`,
so the same grammar and theme - and the keys move to it (`Opened`, status
`debug set <s>: <file> open - F9 (<leader> d b) sets a breakpoint on the
cursor line; <leader> w 1..N switches apps`); a file not there is
`Missing` (`... entry file <f> not found - <CONSOLE_HAS_KEYS>;
<OPEN_A_FILE>`), none `Unknown` (`debug set <s>: <CONSOLE_HAS_KEYS>;
<OPEN_A_FILE>`); without a file the **Output pane has the keys**
(`dap_pane_focus = Output`, `explorer_focused = false`: the first key
acts on the panel; `Esc` / `q` -> `dap_leave_panel`, which calls
`explorer_takes_empty`, so the explorer has them; `<leader> d t` takes
them back). `captures_input` is true while a debug pane is focused and
on screen, so with no layout the shell's `q` / `Tab` / digits reach the
pane too (without it `Tab` cycled the tabs and `q` asked to quit;
kludge-core `app_debug_set_tests` checks it through `App`). With no buffer and a set open, `render` splits the area
right of the explorer into a note of `SET_NOTE_ROWS` (6, at most a third
of the body) and the debug panel filling the rest (`render_dap_panel`;
zoomed, the pane takes it all); `render_empty` draws, unpadded and not
centred, `debug set <s>: <app> - <the front's AppDbg::note()>`
(`waiting for api to listen on 127.0.0.1:<port>` / `api ended:
<reason>` / `api: <why>` / `api: debugger off - <leader> d d attaches`)
and `no file open: <OPEN_A_FILE>` - never `no buffer open`. `=` / `-`
there say `debug panel: it fills the body until a file is open (f zooms
one pane)`. Why the console and Variables (not Stack): before a stop
both are empty, and at a stop the file opens at the line, so the stack's
top is on screen already; the variables are what is looked at next. The
panel's title, the Stack
and Variables placeholders say the same note while the front is Idle or
retrying (`debug_set_front_note`), so the title does not flicker
between `attaching...` and `waiting` on each retry.

**Ended (8.15).** `Link::Ended(Option<String>)`: the launcher's word
(`kludge debug --set <s> --ended <app> [--reason -]`) reaches the
session through `DebugSetBoard` (one per server, kludge-core
`Services::debug_sets`, handed over by `set_debug_board`): `poll` ->
`poll_debug_board` publishes `(set name, app names)` under
`SessionCtx::session_id` when it changed (`debug_board_published`) and
takes the session's `EndedNote`s, each through `debug_set_app_ended`:
`epoch` bumped, events / `stop_rx` dropped, `also_stopped` cleared, the
session terminated (front: `dap_session`, `dap_state = Idle`,
`dap_panel_clear_session`; background: its slot), the console note
`<app> ended: <reason>` / `<app> ended (its launcher says so)`, status
(Error) `debug set: <that> - <leader> d d twice attaches again after a
new launch`. `poll_debug_set` only attaches `Waiting` apps, so an ended
app is never retried; `<leader> d d` turns it off, the second attaches.

**Relaunch, close, parking (8.15 rehearsal fixes).** The board's inbox
holds `SetNote::{Ended, Relaunch(Vec<DebugAppArg>), Close}`
(`DebugSetBoard::{deliver, relaunch, close, untaken}`).
`debug_set_relaunch`: each named app's spec replaced, its session
dropped (`debug_set_drop_session`: taken from wherever it lives,
`terminate()`d, events dropped, epoch bumped), enabled and attached
now (a closed port waits and retries); same spec and attached: left
alone; the row saved. `Close` goes through `debug_set_park`: every
session dropped (so every socket closed), live links back to
`Waiting`, `parked` set - `poll_debug_set` attaches nothing while
parked (a `--relaunch` clears it). **A client leaving parks nothing
(K5)** - a `kludge debug --project` launch is stopped when no client
can come back (`Tab::client_gone`, 8.19.1, "Debug a project");
`Tab::client_detached` only notes `no client attached; the
debuggers stay attached until the app ends` in the trace. 8.15.0 first
parked there, and debugpy's adapter exits on a `disconnect`, so nothing
listened any more and a client back (`kludge --attach`, a pane on the
set) sat at `waiting` for the rest of the run. A detached session still
polls its tabs (`App::run` -> `poll_async`), so the program's end frees
the port with or without a client. `debug_set_ended` (the
adapter's `terminated` / `exited` / a drop) also terminates the old
session, so a program that ended never keeps its port held. **K2**: a
set name reused with another root - `debug_set_open` drops each app's
workspace row that holds a buffer or an explorer outside the app's
root (`drop_foreign_workspace`), and an `--entry` given in this open is
always shown (`debug_set_open_entry(named)`). A `Continued` event takes
`stopped at line N` off the buffer status and turns a stop's tab status
into `dap: running`. Tests: `debug_set_close_tests` (a child of
`debug_set_roots_tests`; `DapFake::closed()` counts the connections
kludge closed): `terminated_disconnects_and_closes_the_socket`,
`ended_disconnects_and_closes_the_socket`,
`a_client_leaving_keeps_the_connection_and_a_client_back_stops_at_the_breakpoint`,
`the_app_ending_while_no_client_is_attached_closes_the_socket`,
`close_lets_every_debugger_go`,
`relaunch_after_ended_attaches_on_the_new_port`,
`relaunch_waits_until_the_port_listens`,
`a_set_name_reused_with_another_root_shows_the_entry`,
`a_continue_clears_the_stopped_line`; the roots tests' retries run on
`wait_ticking` (the injected clock moving, never frozen past a retry).
The header word is `ended` (LightRed), the label `1 api [ended: <reason
cut to HEADER_REASON 32>]`; `clean_reason` (pub) is the one rule: one
line, ASCII (arrows / dashes / quotes / ellipsis by code point, anything
else `?`), at most `REASON_MAX` (300) with `...`. Board errors: `no
running session has debug set `x` open`, `debug set `x` has no app `y`
(its apps: ...)`; its lock survives poisoning and holds no I/O.

**Remembered**: KV `editor/debug_sets` (`DEBUG_SETS_TREE`), key = the
name, `DebugSetRow { v: 1, name, apps: [{app, root, port, adapter,
enabled, entry?}], front }`, saved on open, a switch, `d d`, and checkpoint
(`debug_set_save`). `load_set` / `set_names` are the CLI's and the
completions' readers. Two sessions each with a set share nothing (the
managers are each session's siblings).

Tests: `debug_set::tests` (`merge_open`, `owners_of` - nested and tied
roots -, the row's JSON, the attach configs), `debug_set_roots_tests`
(8.14, a child of `debug_set_tests`; in-process Rust fake programs on
127.0.0.1 that record every request, no python3):
`two_apps_with_one_root_both_get_the_breakpoint_and_its_removal`,
`a_stop_brings_its_own_apps_workspace_forward` (both ways, then both
stopped at one line and `<leader> d g`),
`a_nested_root_wins_alone_over_a_shorter_one`,
`three_apps_two_tied_route_each_file`,
`reattach_resends_to_both_tied_apps`,
`run_to_cursor_goes_to_the_front_app_only`; `debug_set_ended_tests`
(8.15, a child of `debug_set_roots_tests`, the same Rust fakes):
`an_entry_file_opens_coloured_with_the_panel_waiting` (spans equal to a
plain `:e` of the file), `a_missing_entry_file_is_named_and_the_set_still_opens`,
`with_no_entry_the_panel_fills_the_body_and_the_console_has_the_keys`,
`waiting_attached_then_ended_with_its_reason_and_no_retry` (the clock
two hours on, the port listening: no attach; `d d` twice attaches),
`the_board_tells_only_the_session_with_the_set`; `debug_set::tests::
{an_entry_is_given_or_remembered_for_the_same_root,
a_reason_is_one_ascii_line, the_board_delivers_to_the_sessions_holding_the_set}`;
`debug_set_tests` (Python
fake programs listening on 127.0.0.1 with a control port; `skipped: no
python3` without one):
`a_set_attaches_both_routes_breakpoints_and_follows_stops`,
`off_on_and_reattach_after_a_restart`,
`a_second_stop_within_the_coalesce_window_stays`,
`a_set_is_remembered_by_name`, `two_sessions_do_not_share_debuggers`,
`a_refused_attach_is_failed`, `the_keys_outside_a_set`,
`the_header_is_one_ascii_row`; kludge-core's
`app_debug_set_tests::the_set_opens_and_its_keys_work_through_the_shell`
(the `OpenTab` target and `<leader> d d` / `w N` through `App`).

## Debug a project (`src/debug_project.rs`, `src/debug_launch.rs`, `src/debug_panel_bottom.rs`, 8.19)

`kludge debug --project <slug>` / `--profile <name>` (kludge-core
`debug_cmd.rs`; `docs/plans/kludge-debug-one-tab.md`) opens
`debug-project:<json>` (`DebugProjectOpen`); empty JSON (or `<leader> d
p`, the palette's "Debug a project...") opens the picker:
`debug_project_picker` runs `issei list --json` and `issei profile list
--json` on a `kludge-issei-list` thread, `poll_project_picker` fills the
`Picker` (`debug a project`, verb `debug`; rows `<slug>  (every app,
debugged)`, `<slug> / <app>` = `--debug-apps <app>`, `profile <name>`;
the target JSON in `PickItem::path`, `project_picking` routes the
`Jump` to `debug_project_pick`).

**The launch** (`debug_launch::IsseiLaunch::start`): the events file
`<run dir>/debug/issei-events-<kludge pid>-<n>.jsonl` (dir 0700,
`create_new` 0600; `sweep_stale` removes a dead pid's), then `<issei>
launch ... --force --events <file>` by its full path, `process_group(0)`,
`apply_env(child_env)`, stdin / stdout null, stderr lines as Notes. The
`kludge-issei-events` thread owns the `Child`, tails the file into
`LaunchLog` (events in order with a `seq`, output lines in a 10,000-line
ring), and at Issei's exit reaps it, sets `exited`, reads the rest and
removes the file. `parse_event` maps Issei's JSON (`planned`, `output`,
`spawned`, `up`, `done`, `exited`, `fail`, `debug_ready`, `debug_fail`,
`all_up`, `stopping`, `teardown`, `down`; `env` / `pre` / `preflight` /
`launch_json` as notes; a refusal's `preflight` has `app: null`); an
unknown type is skipped. Issei's order when a service fails (seen live,
Issei 7.3): the app's `output` lines (Python logs to stderr), `exited`,
`fail`, `teardown {culprits}`, the other apps' `exited` by signal 15,
`down`, Issei exit 1; a stop: `stopping`, `teardown {reason: stopped}`,
`exited`, `down`, exit 0.

**The state** (`project: Option<ProjectSession>`): the apps with their
words (`starting` `running` `done` `failed` `exited`; while its
debugger is attached, the debug set's word - `attached` / `stopped` /
`waiting`...; every one `stopped` after `down`), the OUTPUT viewer (rebuilt when the source changes, else
appended; `output_follow`), the ISSEI viewer, `source` (Front / App /
All - All tags each line `[app]`), `tab` (Output / Console / Issei),
`pinned`, `rows_delta`, `down`. `poll_debug_project` (from `poll`)
takes `LaunchLog::since(seen)`. `debug_ready` for a debugpy / node app
opens the debug set (`debug_set_open_with(.., launched: true)`, set name
by Pluck's rule) or adds the app (`debug_set_add`); the attach then
has no `redirectOutput` (Issei's events carry the output), and
`sync_dap_output` keeps the debugger's own `.. stdout` / `.. stderr`
out of the console. A `fail` of a planned app: `[failed]`, OUTPUT turns
to it; a `fail` of anything else (a refused launch): the ISSEI tab
comes forward. After `stopping` or `teardown` an app's `exited` is not
news: its word stays (`stopped` once `down` comes) and the status keeps
what explains the teardown; either way its debugger is `ended` (never
retried on a port nothing holds). `down` after a failed app says
`<app> failed - every app stopped, .env files restored`. Issei gone
with no `down`: the ISSEI tab and a status.

**The layout** (`render_project`, used instead of the normal render
while `project` is set): the header row (`project_header(p, width)`:
the name, `N app [word]`, then as many whole key hints as fit -
`fit_hints` drops a hint and every one after it, never cuts one; 8.19.1
cut `F5 continue  F10`), the middle, the
bottom panel across the whole width (`bottom_rows`: a third of the body
plus `rows_delta`, clamped 4 .. body - 3), the status row. **The middle
(8.20.0, VS Code's Run and Debug view)**: whether the debug column shows
is the pure `side_shown(SideInputs)`: a side pane focused - yes; the
apps down (`launch` gone or `down`) - only at a stop, so the file tree
is back; `ProjectSession::column` (`<leader> d k`,
`debug_project_flip_column`: flips from what is on screen at
`last_width`, opens the explorer at the project root for `Files`, gives
a focused side pane's keys back) `Files` no / `Debug` yes; unset - a
stop, or a tab of `WIDE` (100) columns or more. At `WIDE` and over
(`render_project_middle_wide`) the column is on the **left** in the
tree's place (`side_width` of the middle), the code right of it; the
tree shows there instead while it has the keys (`toggle_explorer`
focuses a tree the column hides rather than closing it unseen) or when
the column is not shown. Under `WIDE` it is 8.19.1's: explorer, code,
the column on the right (`side_width` 35% clamped 24..50, none when the
code would get under 50 columns - the explorer yields first unless it is
focused). Empty states (project only): Variables `VARIABLES_EMPTY`, Watch
`no expressions - <leader> d a to add` (`n to add` focused), Call Stack
`project_stack_lines` (`running` + `  1 api [attached]` per app),
Breakpoints `BREAKPOINTS_EMPTY`. Zoom (`f`)
gives the bottom panel, or a focused side pane, the whole body.
`project_bottom_key` (the panel focused, `dap_pane_focus = Output`):
`o` / `c` / `i` tabs, `s` source, `f` zoom, `=` / `-` size, the leader;
the Console tab is the old Output pane's keys (`render_dap_console_in`);
OUTPUT / ISSEI are `ViewerPane`s.

**Stop and detach.** `<leader> d q` (`debug_project_stop`):
`IsseiLaunch::stop` - one SIGTERM to Issei's pid, refused once sent,
after `down` or after Issei exited; the status waits for `down` (`apps
stopped, .env files restored`). `Drop` of the launch does the same, so
closing the tab or ending the session stops the apps. `<leader> d l`
(`debug_project_detach`) moves the launch into the server's
`DebugSetBoard::keep_launch(key)` and closes the view, no signal; a
later open with the same key (`project:<slug>@<env>` /
`profile:<name>@<env>`) takes it back (`take_launch`), replays its log
from the start and attaches again. No board (standalone): refused, `d q`
named. `<leader> d k` flips the debug column with the file
tree.

**Closing stops the apps (8.19.1).** `Tab::client_gone` ->
`debug_project_client_gone`: a project with a live launch (not after
`<leader> d l`, which moved it to the board) gets its one SIGTERM, the
status `debug <name>: its client went away - stopping the apps ...`;
the session stays, detached, and polls on, so `down` lands and the
header reads `[stopped]`. The shell calls `client_gone` when the
client's connection ends (a closed pane, a killed or crashed client)
with nobody on the session, and when a client that switched away from
it ends with nobody on it (kludge-core "A detach is not a client
gone"). A `Switch` to another session is only `client_detached`, which
stops nothing: the client can switch back. Only `<leader> d l` keeps
the apps through a client's end. `Tab::session_ending` (from `App::run`'s end: a quit,
`--end`, `--set --close`, the server's stop) -> `debug_project_end`:
the SIGTERM and up to `END_WAIT` (10 s) for `down` (`wait_down`).
**The board knows every launch from its start** (`DebugSetBoard`
`running: Vec<RunningLaunch>`, `track_launch` at the spawn, keyed by
kind + name + env; `LaunchHandle` = a clone of the launch's
`Arc<Mutex<LaunchLog>>`: `stop` (the one SIGTERM, shared with the
session's `d q`), `is_down`, `exited`, `is_live`, `terms`).
`stop_launches(LaunchTarget, appear, wait)` is `kludge debug --project
<slug> [--env e] --stop`'s server side: waits up to `appear` for a live
match, SIGTERMs each, waits for `down`, drops kept ones that ended;
`Err` `nothing is running for project acme` / `... still stopping after
N s` / `... issei ended (<how>) before writing down`.
`stop_every_launch` is the server's end. A project and a profile of
one name are two keys and two sets (`project_set_name`: a profile's is
`profile-<name>`). Events files go under `set_events_base` when a test
server sets it. **The client's environment** (`DebugProjectOpen::
client_env`, `ClientEnv`: `CLIENT_ENV_KEYS` = `PATH`,
`UV_PROJECT_ENVIRONMENT`, `ISSEI_HOME`, `KLUG_HOME`, captured by the
CLI, an unset one carried as a removal) is applied to Issei's command
before the session's child env, so the profile's `[env]` still wins;
its `Debug` names keys only. If Kludge is killed outright, Issei's own
parent watch (getppid every 500 ms) stops the apps and restores the
`.env` files; the events file left behind is swept at the next start.
`<leader> d k` flips the debug column with the file
tree; `<leader> w N` brings app N to the front (a set app) or shows
its output.

Help: `help.rs` `DEBUG_PROJECT`, `DEBUG_PROJECT_PANEL` (the Here table
while the bottom panel has the keys, except the Console tab). Tests:
`debug_project_tests` (a child of `debug_set_roots_tests`; a fake
`/bin/sh` issei that writes a scripted events file and answers SIGTERM
with `stopping` + `down`, the in-process `DapFake`s):
`output_before_debug_ready_shows_and_the_attach_asks_for_none`,
`a_failing_app_shows_failed_and_its_lines`, `all_apps_tags_each_line`,
`switching_the_front_app_switches_output_and_the_console`,
`follow_pauses_on_scroll_and_resumes_at_the_end`,
`quit_sends_one_sigterm_waits_for_down_and_removes_the_events_file`,
`detach_sends_none_and_a_new_open_takes_the_launch_back`,
`detach_without_a_server_is_refused`, `the_layout_at_three_widths`
(200 / 120 / 80 columns), `the_picker_lists_issei_projects_and_starts_one`,
`a_refused_launch_brings_the_issei_tab_forward`,
`a_failed_service_teardown_keeps_its_status_through_down`, 8.19.1's
`the_last_client_going_sends_one_sigterm_and_down_lands`,
`an_explicit_detach_then_the_client_going_sends_none`,
`stop_from_outside_before_debug_ready`,
`stop_from_outside_with_no_debuggable_app`,
`a_project_and_a_profile_of_one_name_are_kept_apart`,
`the_client_env_reaches_issei_and_the_profile_goes_on_top`,
`the_sessions_end_stops_the_apps_and_waits_for_down`, the ignored
`live_issei_the_client_going_stops_the_apps_and_restores_the_env`, and the
ignored live pair `live_issei_launch_shows_the_startup_line_and_stops`
(attach after the start-up lines, a stop in `tick`, `<leader> d q` ->
`down`, Issei exit 0, the events file gone, no app pid alive, `.env`
restored) and `live_issei_a_failing_app_shows_failed_with_its_lines`
(`KLUDGE_LIVE_PYTHON` = a venv's python with debugpy, linked as each
app's `.venv`; `KLUDGE_LIVE_ISSEI` = a DEBUG build of issei; `live_setup`
puts `HOME`, `ISSEI_HOME`, `KLUG_HOME` and the XDG dirs under the test's
dir, `ISSEI_TEST_KEY` keys the scratch store - a debug build never asks
the Keychain for a scratch home - and the login shell is `/bin/sh`;
`issei add` plus one `issei env set ... PORT` per app); `debug_launch::tests`,
`debug_project::tests`, `debug_panel_bottom::tests`.

## The Rust inside a Python app (`src/debug_native.rs`, 8.21)

A debug set's debugpy app may get a **second debugger**: lldb-dap
attached to the same interpreter (kludge-dap `native.rs` for the checks,
the adapter, the install). Per app, `AppDbg::native: Option<NativeDbg {
slot: DapSlot, events, link: NLink, epoch, pid, check_rx, explicit,
said_symbols, resumed }>`, `native_arg` (Issei 7.4's `debug_ready`
`native` object: `NativeArg { python_pid, crates, modules, symbols }`,
parsed by `native_arg_of`, carried on `DebugAppArg::native`; Issei's
`by` is ignored), `py_pid` (debugpy's `process` event), `native_declined`
(`<leader> d m` turned it off: no auto again). `NLink`: `Off`,
`Checking`, `Installing`, `Attaching`, `Attached`, `Failed(line)`.

**Which side is out.** The editor's debugger fields hold one session;
`DebugSetState::side` (`Side::Python` / `Native`) says which of the
front app's two is in them. `debug_set_side(side)` swaps the app's
`DapSlot` and the native `slot` through `swap_dap_slot`, resets the
panel and replays the stop, so the panel, the step keys, the REPL and
the variables are the single-session code for whichever side is
stopped. The native side is out only while Rust is stopped: a native
`Stopped` brings it out (and the app forward, as a python stop does);
after a native `Continued` the Python side comes back after
`STEP_SETTLE` (300 ms) unless a stop arrives first (`native_settle`;
a step sends `continued` then `stopped`, so the panel does not flicker).
A python `Stopped` / `Initialized` while native is out puts Python
back. Accessors: `py_out` / `py_session` / `py_state`, `native_session`
/ `native_state`. While Rust is stopped debugpy answers nothing (no
disconnect), so the python session's requests get `FROZEN_WAIT` (3 s,
`DapSession::set_request_timeout`) and a `NO_ANSWER` is the console's
`python is paused while rust is stopped`; cleared on continue / detach.
The app's link is never failed for it.

**When it attaches.** `native_auto(i)` (from the python `Initialized`
and `Process` arms): only an app with a `native_arg`, adapter debugpy,
not declined, `[native] mode` not `off`, a pid known (Issei's
`python_pid`, else debugpy's `process` event). `<leader> d m`
(`debug_native_toggle`): an install in flight -> cancelled; attached /
attaching -> off (`native_detach`, declined); else on (`explicit`, any
debugpy app, a node app refused with a line). Outside a set: one line
naming `kludge debug --set / --project` (a plain F5 session has no
second slot). `native_want` runs `native::check` on a
`kludge-native-check` thread (`DevToolsSecurity` and friends must not
run on the session thread); `poll_native` (end of `poll_debug_set`)
takes the verdict (`native_verdict`): `Ready` -> `native_attach`
(`attach_config`, `DapManager::sibling`, its own trace); `WillInstall`
(or `AskInstall` when explicit) -> `native_install` (one at a time:
`DebugSetState::install`, lines into the console as `install: ...`, the
end re-runs the check for every app waiting - **the permission again
before the attach**); a failure / cancel -> KV `editor/native`
`install_failed` (`native_remember_install`; `install_failed_in` reads
it, `kludge debug --native-check` too) and `Failed`, never retried by
itself (`<leader> d m` clears and retries). `Blocked` / `NotInstalled`
/ `BadConfig` -> `Failed(line)`. Each line is said once per app
(`native_say`: console + status), Python debugging untouched.

**Breakpoints** (`native_route`): a native source
(`native::is_native_source`) goes to the native session of the apps
that own it - `native_owners`: an app whose `native_arg.crates` hold the
file, else the app whose root holds it, else any app with a native
session; python files keep `owners_of`. `front_breakpoint_paths` and
`debug_set_bg_initialized` leave native sources out of debugpy's sets.
A `BreakpointChanged` verified later says `rust: breakpoint f:N
resolved`. **Symbols**: a `Module` event without symbols for one of the
app's modules says `no_symbols_line` once (`said_symbols`).

**Detach order.** `native_detach(i)` (a `disconnect`, never a kill;
epoch bumped, events dropped, the python timeout cleared, the side
back to Python) runs before every debugpy drop: `debug_set_drop_session`,
`debug_set_fail`, `debug_set_ended`, `debug_set_toggle_front`'s off,
`debug_set_restart_front`, `debug_set_app_ended`; `debug_set_close` /
park run `native_detach_all`. When Rust is out (`native_out(i)`),
`native_detach` also clears every buffer's exec line and drops a
`stopped at line N` buffer status: the app runs on once lldb lets go
(found by the real check: `<leader> d m` while stopped in Rust kept the
stale line). **A project stop lets Rust go first**:
`native_let_go()` (the live `EndGate`s of every native session, then
`native_detach_all`) runs before Issei's SIGTERM in `debug_project_stop`,
`debug_project_client_gone` (both through `project_stop_after_native`:
no gate -> `stop()` at once; else `ProjectSession::stop_after = (now,
gates)`, and `poll_debug_project` sends the one SIGTERM when every gate
`is_ended()` or `NATIVE_LET_GO` (3 s) passed) and `debug_project_end`
(the session's end: a 20 ms wait loop on the gates, capped at
`NATIVE_LET_GO`, then the SIGTERM and `END_WAIT`). The gate is
kludge-dap's: ended once lldb-dap has answered the `disconnect` (it
resumes and detaches the process) and exited or been killed. Before,
the SIGTERM could reach a process lldb still held stopped, and
`lldb-dap` outlived the apps (the container run's leftover). Test:
`stopping_while_rust_is_stopped_lets_rust_go_first_and_resumes`
(including no `stopped at line` after S-F5). **The native adapter dying**
(`Terminated` / `Exited` / disconnect / receiver gone on the native
channel) ends only the native side: `rust debugger ended (lldb-dap went
away) - python debugging carries on; <leader> d m attaches it again`.

**Header and keys.** `native_header_tag(i)` -> `[attached + native]`
(`native...` while checking / installing / attaching, `native off`
after a failure), `[stopped: rust]` / `[stopped: python]`;
`project_app_word` uses `native_stopped`. `<leader> d h`: the first
press pauses Python (`dap_pause`); a second while the app still runs
pauses Rust (`debug_native_pause`, `pause_asked`). `LEADER_TREE` /
`EXPLORER_LEADER_TREE` `d m`, `help.rs` `DEBUG_SETS`. Tests
(`debug_native_tests.rs`, a child of `debug_set_roots_tests`: Rust
`DapFake`s for debugpy and the native adapter on 127.0.0.1 via
`connect://`, a `TestHost` - devtools on / off with a counter, a
stand-in `brew` script on a scratch path; nothing real is attached or
installed): `a_native_app_gets_two_debuggers_and_a_rust_stop_says_rust`,
`developer_mode_off_no_attach_and_python_intact`,
`the_native_adapter_dying_keeps_the_app_and_python`,
`leader_d_m_and_close_detach_rust_first`,
`a_failed_install_is_said_remembered_and_not_retried`,
`leader_d_m_cancels_an_install`,
`after_an_install_the_permission_is_checked_before_the_attach`,
`no_brew_says_what_to_run_and_spawns_nothing`,
`a_plain_app_gets_no_rust_debugger`.

## The `?` Here section (`EditorTab::here`)

`EditorTab::here` returns the focused state's `HelpTable` in the order
`handle_event` hands out the keys: the popup (`POPUP`), the y / n
confirm (`CONFIRM`), the file tree's prompt (`TREE_NAME` /
`TREE_DELETE`), the location picker (`PICKER`), the rename prompt
(`RENAME`), a focused debug pane (`DAP_REPL` with the `:` line open,
`DAP_OUTPUT`, `DAP_STACK`, `DAP_VARIABLES`, `DAP_WATCHES`), the launch
picker (`DAP_LAUNCH`), the exception filters (`DAP_EXCEPTIONS`), the
explorer (`EXPLORER`), the preview (`PREVIEW`), a `:` line - the tab's
or the buffer's (`COMMAND`), no buffer (`EMPTY`), visual block
(`BLOCK`), else the buffer's mode: insert (`COMPLETION` while the list
is up, else `INSERT`), visual (`VISUAL`), `/` (`SEARCH`), normal
(`CODE_ACTIONS` while that popup is up, else `NORMAL`). The normal-mode
topic tables carry `Here: normal mode - <topic>` titles but are never
the Here section; no key is written in two of them
(`daily_tests::the_help_is_derived_from_the_tables`).

**The uniform leader.** `handle_leader_key` / `handle_leader_key_explorer`
first ask `kludge_tab_api::GlobalChord::of_code(code)`: the global chords
(`f` `/` `c` `s` `i` `p` `?` `1`..`9`) post the same `TabAction` the
shell performs in every other tab (`GlobalChord::action`), so `<leader>
p` opens the shell's profile picker here too
(`TabAction::OpenProfilePicker`) - the previous pane moved from
`<leader> p` to `<leader> N` and then, with no capital bindings, to
`<leader> b` (`<leader> w` was the plan's choice, but `w` is the
workspace group: `w n` / `w p`). Both trees list every global
chord (`the_global_chords_are_on_both_editor_trees`); the explorer
sidebar's sheet now has them too. The DAP exception-filter picker
toggles with `t` / `Enter` (was `Space` / `Enter`). The editor owns its
leader, so `Tab::allows_leader` stays `false`. Test:
`daily_tests::leader_p_is_the_picker_and_b_the_previous_pane`.
