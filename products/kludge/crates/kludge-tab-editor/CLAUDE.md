# kludge-tab-editor — Editor tab

The canonical place to work on files. Multi-buffer with arbitrary
recursive splits, vim modes, LSP diagnostics, DAP breakpoints, and a
line-number gutter. Inherits the host terminal's palette — no
painted background — so it blends with whatever theme you're
running.

## Buffers (top bar)

The strip across the top lists every open buffer with its index,
file name, and a `+` dirty marker. The active pane's buffer is
highlighted.

| Key                       | Action                                  |
| ------------------------- | --------------------------------------- |
| vim motions               | `h j k l w b e 0 $ gg G` via edtui, plus counts / operators / text objects / `.` — see "Vim motions" below |
| `i` / `a` / `o`           | Enter insert mode                       |
| `Esc`                     | Insert/visual → normal                  |
| `:w` / `:q` / `:wq` / `:x`| Save / close / save+close               |
| `:open`                   | Hand off to `$EDITOR` (saves first)     |
| `:e!` / `:edit!`          | Reload the file from disk, dropping unsaved edits (`Buffer::reload_from_disk`) |
| `:e` / `:edit` (no path)  | vim's: reload the file when the buffer is clean; dirty -> `<name> has unsaved edits: :e! reloads, :w writes` (`edit_reload`) |
| `ZZ` / `ZQ`               | Save+close / discard+close              |
| `:e <path>`               | Open a file (or focus if already open; creates if missing) |
| `:enew` / `:new`          | Empty unnamed scratch buffer (`:w <path>` to save) |
| `:w <path>`               | Save-as: rename buffer to `<path>` and write |
| `:bn` / `:bp` / `Tab` / `S-Tab` | Cycle the active pane through the buffer list |
| `:b <n>` / `:b <name>`    | Switch active pane to buffer N (or partial path) |
| `:q` / `:bd`              | Close the active **buffer** (pane stays open showing the next buffer). Last buffer → editor goes empty. |
| `:q!` / `:bd!`            | Force close — discard unsaved changes  |
| `:wq` / `:x`              | Save then close active buffer           |
| `:close` / `:close!`      | Close the active **pane** (buffer kept "hidden" — `:b N` brings it back) |
| `:bdl` / `:bdr` / `:bdo`  | Close all buffers to the left / right / except active |
| `:wa` / `:wall`           | Write every dirty file buffer the tab holds, in a pane or not, each through `Buffer::write_file` (the `:w` path: save rules, shared-store publish, format on save); scratch buffers are skipped. One status line: `wrote 3 files`, `nothing to write`, `wrote 2 files, skipped 1 scratch`; a failure doesn't stop the rest: `wrote 2, failed 1: <name>: <error>` (Error) (`all_buffers.rs`) |
| `:wqa` / `:xa` (`:wqall` / `:xall`) | `:wa`, then - only when every write landed and no dirty scratch is left - close every buffer as `:q` closes one (an edit session ends with 0) |
| `:qa` / `:qall`           | Close every buffer when none is dirty, else refuse: `2 buffers have unsaved edits: :wqa writes, :qa! discards` |
| `:qa!` / `:qall!`         | Close every buffer, discarding (an edit session ends with 0, like `:q!`; outside one the text stays in the shared store, as with `:q!`) |
| `:cq` / `:cquit`          | Edit session only (`kludge <file>`): close every buffer without saving and end the session with exit code 1, so the commit that started kludge as its editor aborts; elsewhere a status line says so and nothing closes |
| Append `!`                | Force form for any of the above (`bdl!`, `bdr!`, `bdo!`) |
| `K` (normal)              | LSP hover at the cursor                 |
| `<leader> r d` (normal)   | LSP go-to-definition                    |
| `<leader> a` (normal)     | LSP code-actions popup                  |
| `<leader> i` (normal)     | Focus the chat input (since `i` is captured as insert mode) |
| `Up` / `Down` (popup open)| Navigate completion / code-actions popup |
| `Enter` (popup open)      | Accept selected item                    |
| `Esc` (popup open)        | Dismiss popup                           |
| `(` / `,` (insert)        | Auto-trigger LSP signature help         |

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

| Key                       | Action                                  |
| ------------------------- | --------------------------------------- |
| `:sp [path]`              | Horizontal split (top / bottom)         |
| `:vsp [path]`             | Vertical split (left / right)           |
| `:only`                   | Close all panes except the active one   |
| `<leader> h/j/k/l`        | Geometric pane focus (leader = `space` by default; configurable) |
| `<leader> Tab` / `<leader> S-Tab` | Depth-first cycle through **panes** (works in maximized too) |
| `<leader> n` / `<leader> b` | Same as above (next / previous pane; `<leader> p` is the profile picker, as in every tab) |
| `Shift + ←/→/↑/↓`         | Resize the nearest matching ancestor divider by 5% |
| `<leader> z`              | Toggle maximize the active pane         |
| `<leader> 1..9`           | Jump to top-level kludge tab N. Editor state (open buffers, splits, explorer, workspace) is kept — switching back returns you exactly where you were. |
| `<leader> <leader> e/g/h/c/n/s/f` | The global tab group: bring Editor / Git / HTTP / Cloud / Notes / Settings / Files forward (`leader_tab_pending`, then `GlobalChord::of_tab_code` -> `TabAction::ActivateTab`; the leader again keeps the group, anything else cancels). Also from the explorer sidebar. The top-level sheet shows it as a `+tab` row; the group's sheet is `kludge_tab_api::tab_sheet` |
| `<leader> <leader> q`     | Quit: `of_tab_code('q')` -> `GlobalChord::Quit` -> `TabAction::RequestQuit`; the shell asks (naming `Tab::unsaved_buffers` = `unsaved_buffer_names`: the dirty buffers, a file's name or a scratch's `[label]`), or in an edit session calls `quit_all` (`:qa`). Test: `daily_tests::the_double_leader_is_the_tab_group`, `all_buffers_tests::unsaved_buffers_name_the_dirty_files_and_scratches` |

`<leader>` only intercepts in NORMAL mode and only when followed by
a leader-aware key (`h/j/k/l/z`, the leader itself for the tab group);
single-pane usage of `<space>` motion is preserved. Configure via:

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

| Key         | Action                                                       |
| ----------- | ------------------------------------------------------------ |
| `za`        | Toggle the innermost fold at the cursor                      |
| `zo` / `zc` | Open / close it; `zc` on a line in no fold sets a status note |
| `zR` / `zM` | Open all / close all                                         |
| `zj` / `zk` | Next / previous fold header, open or closed — only headers on screen, so after `zM` one hop per top-level fold |
| `zJ` / `zK` | Next / previous *closed* fold header                         |
| `zv`        | Open every fold around the cursor (its own header's too)     |
| `]z` / `[z` | Last line / header of the innermost open fold around the cursor (the old `zj`/`zk` edge moves) |
| `zz` / `zt` / `zb` | Scroll the cursor line to centre / top / bottom (every buffer, not just this tab) |

`z` then anything else cancels; `Esc` too. The chord lives in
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

| Group        | Keys |
| ------------ | ---- |
| Counts       | `{n}` before any motion or operator (`5j` `3w` `2dd` `4x` `3>>`); `{n}G` / `{n}gg` go to line n. One undo step. |
| Find in line | `f` `t` `F` `T` + char, `;` / `,`; as an operator target too (`dt)`, `cf,`) |
| WORD motions | `W` `B` `E`, `ge` (and `gE`), `^` |
| Screen       | `H` `M` `L`; `zz` `zt` `zb` |
| Operators    | `d` / `c` / `y` / `>` / `<` + motion (`dw` `de` `db` `d$` `d0` `dG` `dgg` `dj` `dk` …); `dd` `cc` `yy` `>>` `<<`; `C` = `c$`, `s` = `cl`, `S` = `cc`, `Y` = `yy`, `D` = `d$` |
| Text objects | `i` / `a` + `w` `W` `"` `'` `` ` `` `(` `)` `b` `{` `}` `B` `[` `]` `<` `>` after `d` / `c` / `y` and in visual mode |
| Repeat       | `.` — the last change's keys, inserted text included; `3.` overrides the count |
| Search word  | `*` / `#` (whole word); `n` / `N` continue, backward after `#` |
| Indent       | `>>` / `<<` with a count, visual `>` / `<`; one `tab_width` of spaces, a tab in a tab-indented file |
| Small edits  | `r{c}` (`3rx`), `~` (`3~`), `P`, `J` (vim join, one space) / `gJ` (no space) |
| Case         | `gu` / `gU` / `g~` + motion / object (`gUiw` `gu3w` `g~ip`), `guu` `gUU` `g~~` (`3gUU`, `gugu`), visual `u` `U` `~`; one undo step, `.` repeats |
| Go to        | `gd` definition, `gD` declaration, `gy` type definition, `gr` references (see "Go to" below); `gf` the file under the cursor, `gx` the URL under the cursor |
| Redo         | `U` (Helix-style; vim's line-undo `U` is dropped). `Ctrl+R` still works if it gets through. |
| Comments     | `gcc` (`3gcc`), `gc{motion}` (`gc3j` `gcip` `gcG`), visual `gc`; the syntax by grammar, extension, then file name (`Jenkinsfile` `//`, `Dockerfile` / `Makefile` / `.env` `#`); none -> `no comment syntax for <file>` in the modeline. List: `kludge-buffer` CLAUDE.md. Tests: `daily_tests::gcc_*`, kludge-core `app::editor_comment_tests` (through the shell: `3gcc` is a count, not a tab jump) |
| Surround     | `ys{motion}{char}`, `yss{char}`, `cs{old}{new}`, `ds{char}`, visual `S{char}`; `t` / `<` take a tag |
| More objects | `ip` / `ap`, `it` / `at`, `ia` / `aa` (kludge-buffer `textobj.rs`) |
| Substitute   | `:s` `:%s` `:'<,'>s` `:N,Ms`, flags `g c i` (`c` asks `y/n/a/q/l`) |
| Registers    | `"a` `"A` `"0` `"_` `"+` `"*`; `:reg`. One store for every buffer in the tab (`EditorTab::registers`, handed out by `prep`) |
| Macros       | `q{a-z}` ... `q`, `@{a-z}` (`3@a`), `@@` |
| Marks        | `m{a-z}` buffer-local; `m{A-Z}` global, kept in `global_marks` and the workspace blob (`WorkspaceData::marks`); `'x` / `` `x ``; `''` |
| Diagnostics  | `]d` / `[d` (wrapping), `gl` the line's float |
| Hunks        | `]c` / `[c` (wrapping; the host sets the rows) |
| Reselect, last insert, changelist | `gv`, `gi`, `g;` / `g,` (`3g;`) |
| Matching     | `%` bracket (from before one: the first on the line), quote, `{n}%` |
| Reindent, reflow | `={motion}` `==` visual `=`; `gq{motion}` `gqq` `gqgq` visual `gq` (`textwidth`) |
| Line ex      | `:g` / `:g!` / `:v` with `d` / `s` / `norm`, `:norm`, `:sort[!] [u] [n] [i]` |
| Increment    | `<leader> =` / `<leader> -` (the tab's chord over `Buffer::increment`) |
| Snippets     | insert: `Tab` / `S-Tab` between placeholders while a snippet session is live |

`K` (hover), `:`, `Z` (`ZZ` / `ZQ`) and the leader chords are
unchanged. While a count / operator / find is pending the tab doesn't
take the next key as its own (`Buffer::awaiting_key` gates
`is_normal_mode`), so `f<Space>` finds a space instead of arming the
leader.

## Daily-driver: LSP group, jump list, block mode (`src/daily.rs`)

| Key | Action |
| --- | --- |
| `<leader> r n` | Rename: `rename_prompt` (status line, prefilled with `Buffer::word_under_cursor`), `Enter` -> `Buffer::request_rename` |
| `<leader> r r` / `gr` | References -> the location picker (`lsp_ui::Picker`) |
| `<leader> r f` | Format (`Buffer::request_format`; applied in the buffer, one undo) |
| `<leader> r d` / `gd` | Go to definition (was `<leader> d`, which is the debug group now) |
| `gD` | Go to declaration (the definition on a server without declarations) |
| `<leader> r t` / `gy` | Go to the type definition |
| `<leader> r i` | Implementations: one jumps, several open the picker |
| `<leader> r s` / `<leader> r w` | Document / workspace symbols picker |
| `<leader> r l` | Diagnostics of every open buffer in the picker |
| `<leader> v` | Visual block (`Buffer::start_block`) |
| `<leader> [` / `<leader> ]` | Jump list back / forward |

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
- Here tables: `EDITOR_LSP_PICKER_HERE`, `EDITOR_RENAME_HERE`,
  `EDITOR_BLOCK_HERE`; `LEADER_TREE` / `LEADER_GROUPS` have the `r`
  group, `v`, `[`, `]` (the `r` level is `leader_r_pending`).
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

| Key | Action |
| --- | --- |
| `]c` / `[c` | Next / previous git hunk, wrapping (`Buffer::set_hunk_rows`, the grammar's `Command::HunkJump`) |
| `<leader> g s` / `g r` / `g p` | Stage the hunk under the cursor / reset it to the index (asks `y` / `n`: `Confirm::ResetHunk`, one undo step through `edit_path`) / preview it in the popup |
| `<leader> g b` / `g l` | Blame the line on the status line (`author  date  summary  sha`) / toggle the cursor line's blame as end-of-line text (`Buffer::set_eol_note`) |
| `<leader> r h` / `r v` / `r e` / `r m` | Toggle inlay hints / the diagnostic text, the line's diagnostics float, this project's recent files |
| `gl` | The diagnostics float (`Buffer::take_diag_float_request` after the key) |
| `<leader> ,` | Buffer picker, last used first (`mru`, kept by `track_mru` in `poll`) |
| `<leader> =` / `<leader> -` | `Buffer::increment(+/-n)`; a count typed before the leader is stashed (`pending_count`, `Buffer::take_count`) |
| `<leader> t c` / `t f` | Auto comments (the function / type at the cursor or the selection / the whole file) through the tab's `OneShotAgent`; the reply's diff in the popup, `y` applies (one undo, refused when the buffer moved since), `n` discards |
| `<leader> t a` / `t t` (visual) | `TabAction::AttachToChat` / `TabAction::SendToTerminal` with `Buffer::selection_text`; the leader arms in visual mode (`is_visual_settled`) |
| `a` / `r` / `d` / `y` (file tree) | New file or directory / rename (`Buffer::retarget` for open buffers, the shared doc moves, LSP close + open) / delete (`trash` on `PATH`, else remove; its buffers close: `close_buffer_at`) / copy the path (`tree_prompt`, drawn on the status line) |
| `:colorscheme <name>` | `kludge_buffer::syntax::theme_named`, every buffer `set_theme` |
| `:set tt` / `nott`, `:set lsp`, `:set so=N` / `cuc` / `bri` | Trim on save; leave plain mode (`leave_plain_active`); scrolloff / cursor column / breakindent (the last three in `apply_decoration_set`) |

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
  `ctx.child_env()`. No `git` / no repo / untracked: no signs, no error.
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
  is the viewer's. Drawn last, `overlay::clear`ed. Here:
  `EDITOR_POPUP_HERE`; glyph screen `editor:popup`.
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
- Here tables: `EDITOR_POPUP_HERE`, `EDITOR_TREE_PROMPT_HERE`, new rows
  in `EDITOR_NORMAL_HERE` / `EDITOR_VISUAL_HERE` / `EDITOR_INSERT_HERE`
  (snippet `Tab`) / `EDITOR_EXPLORER_HERE`; `LEADER_TREE` has `,` `=`
  `-` `g s/r/p/b/l` `r h/v/e/m` `t c/f/a/t/p`, `LEADER_GROUPS` `g` (the
  level is `leader_g_pending`). `t p` is the ship pipeline through a PR
  (`TabAction::ShipPipeline`, was `t S`).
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

| Key | Action |
| --- | --- |
| `<leader> t d` | A decision note for the symbol under the cursor: `TabAction::OpenTabAt { "Notes", "new:decision:<repo>:<path>#<symbol>" }` (`code_links::decision_target`) |
| `<leader> t n` | The notes linking the symbol (then its file) in the `lsp_ui::Picker` (`title  (line n)`); `Enter` -> `OpenTabAt { "Notes", "note:<id>:<line>" }` |
| `<leader> t w` | `!why` on the symbol under the cursor (K3): `TabAction::RunChatCommand("!why <repo>:<path>#<qualname>")` (`why.rs`; the file when none) - the shell runs it on this session's chat view, which prints the card |
| `[editor] note_links` | `N notes`, dim, at the end of every linked definition line (`Buffer::set_eol_notes`) |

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
  `test / notes`, `EDITOR_NORMAL_HERE` `<leader> t d` / `<leader> t n` /
  `<leader> t w`, the help section `Editor - notes about the code`.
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

| Argument                     | Effect                                            |
| ---------------------------- | ------------------------------------------------- |
| `list` / `nolist`            | Glyphs off, or back to what `[editor]` configured — **both** `render_whitespace` and `indent_guides`. With `indent_guides = false`, `list` leaves the guides off; `ig` is how you turn them on. |
| `ws=<mode>` (`renderwhitespace=`) | `none`/`boundary`/`trailing`/`selection`/`all`, and this becomes what `list` restores |
| `cul` / `nocul`              | Cursor-line band (`cursorline`)                   |
| `ig` / `noig`                | Indent guides (`indentguides`)                    |
| `tws` / `notws`              | Trailing-whitespace tint (`trailingwhitespace`)   |
| `bp` / `nobp`                | Bracket-pair colours (`bracketpairs`)             |
| `cc=80,120` / `cc=`          | Ruler columns / clear them (`colorcolumn=`)       |
| `ts=N`                       | Tab width, 1..16 (`tabstop=`)                     |
| `wrap` / `nowrap`            | Wrap long lines / scroll horizontally             |

Unknown arguments report `:set <arg> unknown`; a recognised option with
a bad value reports its own error and leaves the options untouched.
`apply_decoration_set` is the pure state machine behind this and is
what the tests drive.

## File explorer sidebar

`<leader> e` (or `:Lex`) toggles a tree-view sidebar on the left
rooted at the current working directory. `:Lex <path>` roots the
tree elsewhere.

| Key                 | Action                                  |
| ------------------- | --------------------------------------- |
| `<leader> e`        | Toggle the explorer (focuses it on open) |
| `<leader> h`        | Focus explorer from the leftmost pane   |
| `<leader> l`        | Leave explorer → focus first pane       |
| `Esc` (in explorer) | Same as `<leader> l` (with no buffer open the explorer keeps the keys) |
| `j` / `k`           | Move cursor in the tree                 |
| `l` / `o` / `Enter` | Open file (in active pane), or expand dir |
| `h`                 | Collapse dir, or move to parent         |
| `g` / `G`           | Top / bottom of tree                    |
| `u`                 | Refresh tree from disk (was `R`; `r` is rename) |
| `.`                 | Toggle hidden files                     |
| `a`                 | New file in the selected directory (trailing `/`: a directory); a file opens |
| `r`                 | Rename; open buffers of the file (or under a renamed directory) follow |
| `d`                 | Delete after `y` (`trash` when on `PATH`, else removed); its buffers close |
| `y`                 | Copy the path                            |
| `Shift + ←/→`       | Resize sidebar (12..80 columns)         |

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
keys to the pane as before. Here: `Here: explorer sidebar (no buffer
open)` over `EDITOR_EXPLORER_HERE`. Tests (`explorer_focus_tests`, a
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

| Command              | Action                                   |
| -------------------- | ---------------------------------------- |
| `:wsave <name>`      | Save the current state under `<name>`. Scratch buffers are skipped (only on-disk paths persist). Each file buffer's cursor is saved too (`WorkspaceData::cursors`, 8.0; `#[serde(default)]`, an older row loads with cursors at the top). |
| `:wload <name>`      | Restore. Unsaved buffers are kept in the shared document store rather than blocking the switch — re-open the path to get back to them. |
| `:wlist`             | Show all saved workspace names           |
| `:wdel <name>`       | Delete a workspace                       |
| `<leader> w n`       | Cycle to next workspace (sorted by name). Starts from current if loaded, else first. |
| `<leader> w p`       | Cycle to previous workspace              |
| `<leader> w 1`..`9`  | The Nth workspace in that same name order (refused while a buffer is dirty, as `w n`); in a debug set, the set's Nth app instead (below) |
| `<leader> w` then `Esc` | Cancel the chord                      |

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

| Key                 | Action                                   |
| ------------------- | ---------------------------------------- |
| `<leader> f`        | Search modal, Files mode (fuzzy path)    |
| `<leader> /`        | Search modal, Text mode (grep)           |
| `:grep <pattern>`   | Search modal, Text mode, pre-filled (bare `:grep` opens it empty) |
| `:grep --root <dir> <pattern>` | The same over `<dir>` (`--root=<dir>` too); `~`, `..` and paths relative to the project root work |

All of them post `TabAction::OpenSearch` (`root: Option<String>` carries
`--root` as typed; `parse_grep_args` splits it off, the shell resolves
it). The modal's root is the
editor's current project root (`Tab::search_root`), and Enter comes
back through `TabAction::OpenAt` → `open_path_at`, which opens the file
(switching auto-workspace like `open_path`) and puts the cursor on the
hit.

## Markdown preview (`src/preview.rs`)

| Key | Action |
| --- | ------ |
| `:preview` / `<leader> m p` | Open the active markdown buffer's rendered view in a split at the right (again: move the keys to / from it) |
| `<leader> l` (rightmost pane) | Give the preview the keys |
| `:q` (preview focused) | Close the preview |
| `Esc` / `h` at col 0 / `<leader> h` (preview focused) | Back to the buffer |
| `:preview!` / `<leader> m o` | Open the file in `[ui] markdown_viewer` (default `mdx`) on the user's terminal; missing or empty: the OS opener, detached |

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
detached and reports through `poll` (`md_launch`). Here: `EDITOR_PREVIEW_HERE`. Tests (`preview::tests`):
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
a launch config | Enter debug  r run `, `EDITOR_PICKER_HERE` has `r`,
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
none). `<leader> d z` / `z` (`f` in the Output pane) zooms. **The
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
`debug | <state> | console | t protocol | <mode> | / v y f = - Tab q`;
under 70 columns of pane `debug | <short state> | console | t protocol`
(`stopped :42`, `exception :42`); unfocused `debug | <state> | console |
<leader> d t focus | <leader> o hide`. **Hiding the panel drops its
focus**: `<leader> o` and `<leader> d p` go through `dap_toggle_panel` ->
`dap_hide_panel` (`dap_leave_panel` first), and the key gate in
`handle_event` gives a focused pane the keys only while the panel is on
screen (`dap_panel_open && dap.is_some()`), else it leaves it - a hidden
pane used to keep every key (`/` opened its prompt off screen). The
leader works from every focused pane. A launch that opens the panel says
how to use it (`DAP_PANEL_ANNOUNCE`). Here: `EDITOR_DAP_OUTPUT_HERE`
(`t`, `Home / End`) / `_STACK_` / `_VARIABLES_` / `_WATCHES_HERE`.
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
history | Esc`; Here `EDITOR_DAP_REPL_HERE`, title `Here: debug repl`):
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
Here: `dap_vars::EDITOR_DAP_VARIABLES_HERE` (`l / Enter`, `h`, `c`,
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
only in its trace.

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
the app whose root holds the file (`owner_of`, the longest root when
roots nest), whichever is in front; a file under no app's root keeps its
breakpoints and says `breakpoint kept: <file> is under no app of set
<name>`; a reattach re-sends them on `Initialized`.

**Keys**: `<leader> w 1`..`9` (`workspace_nth`: the set's Nth app, else
the Nth saved workspace by name), `<leader> d d`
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
words `attached` / `stopped` / `off` / `waiting` / `failed`, the front
black on LightCyan, the others coloured by state), then `│` and the
buffers; with no buffer open the empty state keeps that one row for it.
ASCII only; glyph screen `editor:debug-set-header`
(`show_sample_debug_set`).

**Remembered**: KV `editor/debug_sets` (`DEBUG_SETS_TREE`), key = the
name, `DebugSetRow { v: 1, name, apps: [{app, root, port, adapter,
enabled}], front }`, saved on open, a switch, `d d`, and checkpoint
(`debug_set_save`). `load_set` / `set_names` are the CLI's and the
completions' readers. Two sessions each with a set share nothing (the
managers are each session's siblings).

Tests: `debug_set::tests` (`merge_open`, `owner_of`, the row's JSON, the
attach configs), `debug_set_tests` (Python fake programs listening on
127.0.0.1 with a control port; `skipped: no python3` without one):
`a_set_attaches_both_routes_breakpoints_and_follows_stops`,
`off_on_and_reattach_after_a_restart`,
`a_second_stop_within_the_coalesce_window_stays`,
`a_set_is_remembered_by_name`, `two_sessions_do_not_share_debuggers`,
`a_refused_attach_is_failed`, `the_keys_outside_a_set`,
`the_header_is_one_ascii_row`; kludge-core's
`app_debug_set_tests::the_set_opens_and_its_keys_work_through_the_shell`
(the `OpenTab` target and `<leader> d d` / `w N` through `App`).

## The `?` Here section (`EditorTab::here`)

`hint_row` / `help_here` from one `HereKey` table per state, first match
wins: a debug picker (`EDITOR_PICKER_HERE`), a focused debug panel pane
(`EDITOR_DAP_*_HERE`, titles `Here: debug output` / `call stack` /
`variables` / `watches`), the popup
(`EDITOR_POPUP_HERE`), the file tree's prompt
(`EDITOR_TREE_PROMPT_HERE`), the location picker, the rename prompt,
visual block, the explorer sidebar
(`EDITOR_EXPLORER_HERE`), the tab-level `:` line (`EDITOR_COMMAND_HERE`),
no buffer open (`EDITOR_EMPTY_HERE`), else the active buffer's mode -
insert (`EDITOR_INSERT_HERE`), visual (`EDITOR_VISUAL_HERE`), `/` search
(`EDITOR_SEARCH_HERE`), normal (`EDITOR_NORMAL_HERE`: `i/a/o`, `v/V`,
`:w`/`:q`, `u`/`U`, `/ n N`, `dd yy p`, folds, `<leader> r d a f / e
h/j/k/l p 1..9`, the debug F-keys, `<leader> ?`). Titles `Here:
<state>`.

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
