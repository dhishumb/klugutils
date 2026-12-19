# kludge-buffer — vim-modal text buffer

Shared `Buffer` used by anything that needs a vim-style modal
editor pane: the Editor tab, the Git tab's commit message + PR
body editors, the Notes inline editor, and the HTTP tab's
freeform body / scripts (where its parsing helpers are used even
though those panes don't pop the modal `Buffer` itself).

Wraps [`edtui`](https://crates.io/crates/edtui) — **vendored** in
`vendor/edtui` with kludge patches, see below — with kludge-side
plumbing: file open / save, dirty tracking, LSP-attached
diagnostics + completion, DAP exec-line marker, ex-command
parsing, status line, the vim grammar edtui lacks (`src/vim.rs`) and
code folding (`src/folds.rs`).

## Types

- **`Buffer`** — single document. Owns the `edtui::EditorState`,
  cursor, mode (`Normal` / `Insert` / `Visual` / `Search`), the
  on-disk path (if any), dirty flag, LSP attachments, breakpoint
  + exec-line markers.
- **`EditOutcome`** — what an event handle yielded:
  `Continue` / `Save` / `Quit { force }` / `OpenFile` /
  `Pending(action)`. Hosts (Editor tab, Notes modal, …) drain it.
- **`StatusKind`** — the buffer's status-line severity badge
  (`Info` / `Error`). Used by hosts that surface buffer messages
  in their own status row.
- **`LspAnswer::Goto { kind, word, result: GotoResult }`** — a go-to
  request ended (`GotoResult::Found(locations)` or `Nothing(why)`);
  from `poll_lsp_requests`, for the host to jump / pick / fall back.
  (`PendingJump` and `take_pending_jump`, drained by the Editor's
  render, are gone in 5.13.)
- **`HostRequest`** — `gf` (`OpenFile(goto::FileTarget)`) / `gx`
  (`OpenUrl`), taken by the host after the key
  (`Buffer::take_host_request`).

## Terminal paste (`Buffer::paste`)

`Event::Paste` (bracketed paste: the whole text at once) is handled
before any key logic: the `:` line and edtui's `/` search take its
first line; insert mode inserts the whole text **at** the cursor,
normal mode **after** the cursor character (vim's `p` for charwise
text; column 0 on an empty line - so `$` on `KEY=` then a paste gives
`KEY=value`) and leaves the cursor on the last pasted character (a
trailing newline's: the end of the row it ended); newlines included;
visual mode and read-only buffers ignore it. It is one undo step: the
insert is bracketed by `SwitchMode(Normal)` then `SwitchMode(Insert)` -
entering insert from normal is where edtui takes its snapshot
(`capture` is crate-private; `InsertChar` / `LineBreak` take none), the
after-the-cursor shift comes after the snapshot so `u` puts the cursor
back - and the mode is restored after. `u` reaching the buffer through
each host (Settings raw TOML / raw `.env`, the HTTP body editor, Notes)
is pinned by a test in that host's crate. edtui's own
`PasteEventHandler` is not used: it overwrites the yank register
(`state.clip`, the system clipboard here). Folds touching the cursor
row open first; `text_rev` / `dirty` / `decor_dirty` move like any
edit. Tests: `buffer::paste_tests`.

## The terminal cursor

`render_with_opts(.., focused, ..)` places the real terminal cursor
(`kludge_tab_api::place_cursor`) when the pane is `focused`, the shell
has not turned the cursor off (`cursor_suppressed()`), and it is being
typed into: **insert mode** -> on edtui's cursor cell
(`EditorState::cursor_screen_position()`, which edtui already records
during its render with the gutter, hidden rows, wrap and the horizontal
viewport accounted for - no vendor patch was needed), with edtui's
painted block turned off for that draw so there is one cursor; a **`:`
command** or **`/` search** -> after it at the end of the modeline (the
modeline now shows `/<pattern>` while searching; the command / search
is always its last span). Normal and visual mode set none: edtui's
styled block cell stays, vim-like. `Buffer::render` passes
`focused = false`, so a host that wants the cursor calls
`render_with_focus(.., true)` while its buffer has the keys (Notes and
the Files inline edit do now). With splits, only the focused split's
buffer passes `true`.

## Esc-to-close (host modals)

`Buffer::handle_event_closing_on_esc` is `handle_event` for modals where
a plain `Esc` closes (Files `I` inline edit, Notes editor — *not* the
git commit / PR boxes, where Esc would have to pick commit vs abort).
The decision is the pure `esc_closes(mode_was_normal, pending, clean) ->
EscOutcome`: not normal or anything pending → `PassThrough` (Esc keeps
its vim meaning); clean → `Close`, which runs `:q` itself; dirty →
`WarnDirty` (status `ESC_DIRTY_MSG`, nothing discarded).

- **Clean** is `has_unsaved_changes()`, the same check both `:q`
  branches use — one definition.
- **Pending** is `has_pending_input()`: `:` prompt, `Z` chord, a
  pending vim sequence (count, operator, find-char, `r`, `g`, `z` —
  `VimKeys::is_pending`), any LSP popup, or an edtui operator chord.
  edtui keeps its partial key sequence private, so `edtui_chord_pending`
  probes a *clone* of the handler with `i` on a scratch `EditorState` —
  insert means nothing was pending. (In normal mode kludge now owns
  every multi-key prefix — `d c y g z` — so the probe rarely fires.) `edtui_chord_probe_tracks_operator_pending` pins that
  against the real keymap, so an edtui upgrade fails loudly.

## Vim grammar (`src/vim.rs`)

edtui's keymap is an exact-sequence lookup: no count slot, no "any
character" slot, and a sequence that is also a prefix of a longer one
never fires. So the key-level grammar lives here, in front of edtui,
and the *actions* live in edtui (`vendor/edtui/src/actions/kludge.rs`)
where they get undo capture and the yank register for free.

- `VimKeys::feed(key, visual) -> Outcome` is a pure state machine:
  counts (a leading `0` stays a motion; `2d3w` multiplies), operators
  `d c y > <` + motion / text object / find / doubled form, `f t F T`
  + `; ,`, `r{c}`, the `g` prefix (`gg`, `ge`, `gJ`, `gj`, `gk`, `{n}gg`;
  every second key is `vim::G_KEYS`, the which-key sheet's list), the `z`
  prefix, `[z` / `]z`, `.`, and the aliases `Y S C s D J` (parsed here so their
  counts are native). Before 5.13 the `g` level cancelled every key it
  did not know - `gd` did nothing at all. Now (normal mode only; a
  visual `gd` cancels): `gd` `Command::Definition`, `gD` `Declaration`,
  `gy` `TypeDefinition`, `gf` `FileUnderCursor`, `gx` `UrlUnderCursor`;
  and the case operators `gu` / `gU` / `g~` (`AnyOp::Case(vim::Case)`:
  motions, objects, counts `2gu3w` = 6, doubled `guu` / `gugu` / `3gUU`)
  -> `Command::Case { case, target, count }`, visual `u` / `U` / `~` and
  `gu` / `gU` / `g~` -> `CaseVisual(case)`. `Case::apply` maps one char
  to one char. Anything else is `PassThrough { count }`: fed to
  edtui `count` times inside one undo group, stopping once it enters
  insert / search (`3i` inserts once).
- `Buffer::dispatch_key` runs one key through it; `handle_event` wraps
  that with the text-change bookkeeping. `.` replays through
  `dispatch_key` too, so a replay is exactly the recorded keys.
- `DotRecorder`: a recording starts when a key arrives with the buffer
  *settled* (normal mode, nothing pending, no `:` prompt, no `Z`) and
  ends when it is settled again; if `text_rev` moved, those keys are
  the last change. An insert is recorded whole because the buffer isn't
  settled until `Esc`. `u` / `U` / `Ctrl+R` / `.` / `:` don't count.
  `with_count` swaps the leading count for `3.`.
- **Undo groups**: `EditorState::begin_undo_group` makes only the
  *first* `capture()` in the group push a snapshot, so `3dd`, `4x`
  and `100.` undo in one step, and a group that enters insert still
  keeps the snapshot `SwitchMode(Insert)` took. Nested begins are
  no-ops (it returns false; only the opener ends it).
- `normalize` fixes Shift on character keys (uppercase letters get it,
  everything else loses it) because edtui's keymap needs `G` with Shift
  and `$` without, and terminals disagree.
- A pending sequence owns the next key: the `:` / `Z` / `K` / read-only
  prelude only runs when `VimKeys` is idle (`f:` finds a colon), and
  `Buffer::awaiting_key()` tells the Editor not to take `Space` as the
  leader mid-sequence.
- New keys: plain characters only. `no_ctrl_or_alt_in_added_keys`
  walks edtui's `kludge_key_sequences()` and feeds the grammar's keys
  with Ctrl / Alt to prove they fall through.

## Wrapped buffers: display-row `j` / `k` (`src/wrapmotion.rs`)

With `wrap` on (`RenderOpts::default()`, so every host editor, and the
Editor unless `:set nowrap`), `j` / `k` / `Down` / `Up` - and `Down` /
`Up` in insert mode - step one **screen** row, like vim's `gj` / `gk`;
`gj` / `gk` (`Command::DisplayRow`) are the explicit form and are plain
`j` / `k` without wrap. `render_with_opts` records the geometry it drew
with (`view_geom`: the `EditorView` rect width, `tab_width`, `wrap`,
`break_indent`); until the first render, with `wrap` off, in block mode
or with the cursor in a hidden row the motion is edtui's logical one.
`wrapmotion::display_segments` is edtui's wrap rule (greedy,
`char_width`, break-indented rows narrower and shifted) and
`ScreenMap::build_full` lays its rows out from it, so the drawing and
the motion share one rule. `wrapmotion::step` is pure: rows of the same
line first, then the next / previous visible line (`HiddenRows::
next_visible`, as `MoveDown` / `MoveUp`), the target column under the
same screen x (normal / visual clamp to `len - 1`, insert may sit on
`len` on a line's last row). The sticky x (vim's `curswant`) is kept in
`disp_want` with the cursor and `text_rev` it left - any other motion
or edit invalidates it. The intercept is in `run_command`'s
`PassThrough` (normal / visual / read-only) and before edtui in insert
mode; operators never reach it (`dj` / `yk` stay linewise). Visual
selection follows through `edtui::actions::kludge::MoveTo` (vendor
patch, `motions`). Tests: `wrapmotion::tests`, `buffer::wrap_motion_tests`.

## Daily-driver keys (`src/daily.rs` + the pure modules)

`daily.rs` is a child module of `buffer.rs` (`#[path]`), so it reaches
`Buffer`'s private fields; its state is one field, `Buffer::x:
daily::Extras`. The logic lives in pure modules with their own tests;
`daily.rs` only wires them to keys. Nothing here runs per render.

| Module | What |
| --- | --- |
| `indent.rs` | `plan_enter(row, col, unit, ext)` (Enter: copy indent, +1 after `{ ( [` / `:` in py/yaml, `{|}` -> three lines, blank-row indent dropped), `open_line_indent` (`o` / `O`), `indent_unit` (tab vs `detect_indent_width` spaces) |
| `pairs.rs` | `on_char(c, prev, next, ext, next_is_auto) -> Pair / StepOver / Plain`, `on_backspace`; `'` skipped after a word char and in `rs`; Markdown pairs only `` ` `` |
| `comment.rs` | `style_for(scope, ext)`: table keyed by syntect scope (`source.rust` -> `//`; case-insensitive, a prefix matches only at a `.`, so `source.c++` has its own row), extension fallback; `style_for_path(scope, path)` adds the whole file name (`style_for_name`: `Jenkinsfile*` -> `//`; `Dockerfile*` `Containerfile` `Makefile` `GNUmakefile` `.env*` `.gitignore` `.bashrc` `.zshrc` `.profile` ... -> `#`); `toggle(lines, style)` (all commented -> uncomment, else comment at min indent; blank lines untouched; HTML / CSS wrap per line) |
| `surround.rs` | `delimiters` (opener pads, closer tight, `b B r a` aliases, tags), `add`, `delete_pair`, `replace_pair`, `quote_positions` |
| `textobj.rs` | `KObject::{Paragraph, Tag, Argument}` -> edtui `Span`; `elements` (tag matcher, quotes / comments aware), `enclosing_element` |
| `substitute.rs` | `parse` (`:s` / `%` / `'<,'>` / `N,M` / `.,$`, flags `g c i`, any delimiter, empty pattern = last `/`), `hits`, `expand` (`&`, `\1`, `\r`), `apply` |
| `registers.rs` | `Registers` (an `Rc` store; the Editor shares one) + `RegisterClipboard`, the `ClipboardTrait` installed on edtui: `begin(reg, yanking)` / `end()` around each command route edtui's yank / put; unnamed / `+` / `*` = the system clipboard (made lazily), `a-z`, `A-Z` append, `0` last yank, `_` blackhole; macros kept here |
| `marks.rs`, `jumps.rs`, `macros.rs` | local marks (shifted by `changed_rows` on each text change), `MarkRequest` for `A-Z` (the host keeps those), `JumpList<L>` (back / forward / dedupe per line / cap), `MacroRecorder` |
| `block.rs` | `Block` (anchor + `$`), `Rect`, `yank` / `delete` / `insert` on rectangles |
| `edits.rs` | `CharEdit` + `apply`, `from_lsp` (UTF-16), `replace_rows` / `search_regex` (project replace) |
| `merge3.rs` | `merge3(base, ours, theirs) -> Merge3::{Clean(text, applied), Conflict { ours_hunks, theirs_hunks }}`: the line-level three-way merge a dirty buffer runs with its changed file (`similar` line diffs; the rule is under "Following the disk"); `map_row(from, to, row)` (where a row's line went) |

Wiring, in `buffer.rs`:

- **Clipboard.** Every constructor goes through `Buffer::installed`,
  which puts `RegisterClipboard` on the `EditorState`; anything that
  rebuilds the state calls `reinstall_registers`. A test that calls
  `editor.set_clipboard(..)` afterwards simply opts out of registers.
- **`dispatch_key`** takes the register a `"x` prefix named
  (`VimKeys::take_register`) and calls `registers.begin` / `end` around
  `run_command`; records a jump origin when `daily::is_jump` and the
  cursor moved (`take_jumps()` for the host; `''` uses
  `last_jump_from`); remembers where a `/` search started.
- **Insert mode** runs `snippet_key` then `insert_hook` before edtui
  (a snippet session, auto-indent, auto-pairs, finishing a block insert
  on `Esc`). On in every buffer (`BufferOpts::vim_full`, set by
  `installed`); `set_auto_edit(indent, pairs)` / `set_opts` opt out -
  the Editor follows `[editor] auto_indent` / `auto_pairs`.
- **Comments** (`comment_rows`): the scope is the render's grammar, or
  before a first render the same resolution `refresh_syntax` runs
  (extension, whole file name, first line); then `style_for(scope,
  syntax_ext)`, then `style_for_path(None, path)` (the file-name rule).
  None -> status `no comment syntax for <file name>`, text untouched.
  Languages: `//` Rust, C / C++ / Obj-C, C#, JS / TS (`mjs` `cjs`),
  Go, Java, Kotlin, Swift, Scala, Dart, Zig, proto, Groovy (`gradle`,
  `Jenkinsfile`), PHP, SCSS / Sass / Less, JSON / JSONC / JSON5 (VS
  Code's `//`); `#` Python, shell / fish, TOML, YAML, Ruby, Perl, R,
  Julia, Elixir, PowerShell, CMake, Makefile, Dockerfile, Nix,
  Terraform / HCL, GraphQL, nginx, `.properties`, `.env`, `.gitignore`;
  `--` Lua, SQL, Haskell, Elm; `;` Lisp / Clojure / Scheme, INI (`.cfg`
  too: its grammar is INI), asm; `%` TeX, Erlang, MATLAB; `"` vim;
  `<!-- -->` HTML / XML / Markdown / Vue; `/* */` CSS. The modeline
  shortens its path from the left (`fit_modeline`) when the line is
  wider than the pane, so the message is never pushed off. Tests:
  `comment::tests`, `daily_tests::every_comment_form_per_language`,
  `gcc_by_file_name`, `gcc_without_a_syntax_names_the_file`,
  `the_comment_status_survives_a_long_path_in_a_narrow_pane`.
- **New commands** (`Command::Comment`, `Surround*`, `KOperate`,
  `SelectK`, `Mark`, `GotoMark`, `MacroStart` / `MacroPlay`,
  `DiagJump`, `References`) go to `run_daily`. Each edit takes one
  `EditorState::capture_undo()` snapshot (the vendor patch below), so it
  undoes in one step; macro replay feeds `handle_event` with
  `macro_playing` set (no `.` recording, no re-recording).
- **Writing**: `Buffer::write_file() -> Result<(), String>` is the `:w`
  path (`save` is `write_file().is_ok()`), public so the Editor's `:wa`
  writes each buffer exactly as `:w` would. `:wa` / `:wqa` / `:xa` /
  `:qa` / `:qa!` (and the `-all` spellings) are never the buffer's: they
  come back as `EditOutcome::Command`, host-persisted buffers included
  (`all_buffer_command_tests`).
- **Ex commands**: `:reg`; anything else that parses as `:s` runs
  `try_substitute` (rebuilds the text once, `commit_text_change` does
  the bookkeeping). `:'<,'>` is filled in by `:` from visual mode.
  `:s///c` keeps a `SubstConfirm` that owns every key until done.
- **Block mode** (`start_block`, the Editor's `<leader> v`): edtui stays
  in visual mode with no selection (motions work), `block_key` handles
  `I A c d x y $ o Esc`, and `daily_highlights` paints the rectangle
  (and the `:s///c` match) into the render's `extra` highlights.
- **LSP requests** (`request_rename / references / format /
  document_symbols / workspace_symbols`, and `request_goto(Goto)` /
  `request_definition` for `gd` `gD` `gy`): answers drain in
  `poll_lsp_requests` (the host's `Tab::poll`) as `LspAnswer`s; a
  formatting answer is applied here (one undo; skipped when the text
  moved since the request). A go-to request remembers the word under
  the cursor (`x.goto_word`); with no LSP doc, or a server that failed
  to start (`LspDoc::server_failure`), it says so on the status line at
  once and queues the answer (`x.goto_ready`: `Nothing("no language
  server for this file")` / `Nothing("no language server: <why>")`) for
  the next poll, so the host can still look elsewhere. `goto_answer`
  turns the reply into `Found` / `Nothing(why)` (`the server had none`,
  `the server has no <cap>`, `<label>: <error>`, `no language server:
  <why>`) and sets `no <label> for `<word>`: <why>` until the host says
  more. **`refresh_lsp`** (diagnostics, completion, hover, signature
  help, code actions; returns whether anything arrived) is also the
  host's `Tab::poll`'s - no render path calls it (the Editor's
  `render_leaf` and the Files inline edit's render used to, so an
  answer after the 1.5 s settle window waited for a keypress).
- **Case operators** (`Command::Case` / `CaseVisual`, `recase`): the
  span from `target_span(Yank, ..)` (so `g~b` is exclusive like `yb`),
  each char through `Case::apply`, one `capture_undo` only when a char
  changed; `.` repeats (the keys are recorded like any change); a
  read-only buffer drops them (`run_daily`'s mutating guard; visual `u
  U ~` are in `VISUAL_EDIT_KEYS`).
- **`gf` / `gx`** (`goto.rs`, pure): `file_target(row, col)` - the
  `isfname` run under (or after) the cursor, trailing `.,:;` dropped,
  `:line[:col]` split off, `file://` stripped; `url_at(row, col)` -
  `http(s)://` / `file://` in the non-blank run, unbalanced closing
  brackets and trailing punctuation dropped. The buffer leaves a
  `HostRequest`; nothing found -> `gf: no file name under the cursor` /
  `gx: no URL under the cursor`. `markdown::open_url(url, env)` is the
  detached OS-opener launch `gx` hosts use (`launch_detached` now takes
  the target and the name its report shows). `set_format_on_save(true)` asks for
  formatting after a successful `:w` and writes again when it lands.
  `]d` / `[d` read the doc's diagnostics.
- `apply_char_edits` / `apply_lsp_edits` / `set_text_undoable` are the
  host's way in for cross-file edits (rename, project replace).

Tests: `daily_tests` (plan tests 1-6, 9; `percent_s_on_ten_thousand_lines`
checks the result, the PROBE `probe_percent_s_on_ten_thousand_lines` and
`auto_edit_probe_typing_p99` are `#[ignore]`d;
5.13: `case_operators_motions_counts_undo_and_dot`, `visual_case_keys`,
`case_keys_do_nothing_in_a_viewer`,
`goto_keys_without_a_server_answer_on_the_next_poll`) plus each
module's own (`vim::tests::g_maps_the_goto_family_files_urls_and_case`,
`case_applies_per_char`; `goto::tests`).

## Every editable buffer is a full vim buffer

The rule: whichever host builds a `Buffer`, it gets the whole vim basic
set - `%` on brackets and quotes, auto-pairs (by the host's declared
`syntax_ext`: JSON / JS / Python / Rust / TOML / YAML pair brackets and
quotes, Rust skips `'`, Markdown pairs only backticks), auto-indent on
`Enter` / `o` / `O`, surround (`ys` `yss` `cs` `ds`, visual `S`), the
text objects (`iw aw i" a" i( a( i{ a{ i[ a[ it at ip ap`), `>` / `<`
with motions and counts, `=` / `==` / visual `=` (reindent by the
buffer's rules: `indent::reindent`), `gq` / `gqq` / visual `gq` (reflow
to the text width: `format::reflow`), `J` / `gJ`, `.` and `u` / `U`.

The mechanism is the constructors, so no host can forget it: every one
goes through `Buffer::installed`, which sets `BufferOpts::vim_full()`
(`auto_indent`, `auto_pairs`, `textwidth: 80`). A host opts out only
where it must (`set_opts`; the Editor maps `[editor] auto_indent` /
`auto_pairs` / `textwidth` onto it). The `:` line and edtui's
single-line mode never split on `Enter` anyway.

| Host | Constructor |
| --- | --- |
| Editor (files) | `Buffer::open_with` |
| Editor (`:enew`, `OpenScratch`) | `Buffer::scratch`, `Buffer::scratch_with_text` |
| Files inline edit | `Buffer::open` (shared docs) |
| Git commit / PR body | `Buffer::open_plain` |
| Notes editor | `Buffer::scratch_host_persisted` + `syntax_ext = "md"` |
| HTTP body / script / settings / raw `.env` | `Buffer::scratch_host_persisted` + `syntax_ext` |
| Settings raw TOML / raw `.env` | `Buffer::scratch_host_persisted` + `syntax_ext` |
| DB row editor | `Buffer::scratch_host_persisted` + `syntax_ext` |

The enforcement is `host_vim_table::every_editable_buffer_is_a_full_vim_buffer`:
one row per host constructor, one case per basic, each run as that host
builds its buffer; a constructor that loses a feature fails there.

## Editor pass 2 (`src/pass2.rs` + the pure modules)

`pass2.rs` is a child module of `buffer.rs` (`#[path]`, like
`daily.rs`); its state is one field, `Buffer::p2: pass2::State`.

| Module | What |
| --- | --- |
| `snippet.rs` | `parse(src) -> Snippet { text, stops }`: `$1`, `${1:ph}` (nested), `${1|a,b|}`, `$0` (implicit at the end), variables (default or nothing), `\$` `\}` `\\` escapes; mirrors are one stop with several ranges |
| `changelist.rs` | `ChangeList` (100, one entry per line, `older` / `newer`, `shift` with edits) |
| `exg.rs` | `parse` for `:g` / `:g!` / `:v` (`GCmd::{Delete, Subst, Normal, Count}`), `:norm[al]`, `:sort[!] [u] [n] [i]`; `matching_rows`, `delete_rows`, `sort_rows`, `parse_keys` (`<Esc>` `<CR>` `<Tab>` `<BS>` `<lt>`) |
| `number.rs` | `increment(line, col, delta)`: the number at or after the cursor - decimal (a `-` right before it is the sign), `0x` (case and width kept, wraps), `0b`, leading zeros kept |
| `editorconfig.rs` | `parse`, `Doc::apply`, `section_matches` / `glob_match` (`*` `**` `?` `[..]` `{a,b}` `{1..3}`), `resolve(file)` (walks up to `root = true`), `Props` (`indent_unit`, `render_tab_width`, `apply_save_rules`), `trim_trailing` |
| `format.rs` | `reflow(lines, width)`: paragraphs re-wrapped, the indent + comment leader kept, list items hang |
| `indent.rs` | `reindent(rows, a, b, unit, ext)` (vim's `=`) next to the Enter rules |
| `syntax.rs` | `THEME_NAMES`, `theme_named` (two-face's bundled themes, the in-crate `themes/github-dark.tmTheme`, or a `.tmTheme` path; loaded once per name and leaked), `ThemeRef`; `SyntaxCache::set_theme` clears the cache |

Wiring in `pass2.rs`:

- **Keys** (`run_pass2`, routed from `run_command`): `gv` (`last_sel`,
  recorded when visual mode is left - `dispatch_key` wraps
  `dispatch_key_inner` and calls `note_mode_exit`), `gi` (`last_insert`,
  the cursor when insert was left), `g;` / `g,`, `gl` (sets
  `diag_float` for the host), `]c` / `[c` (over the host's
  `set_hunk_rows`), `%` (`matching_quote`; else edtui's `%`, from the
  first bracket on the line when the cursor is before one; `{n}%`).
  `=` / `gq` are `Command::Reindent` / `Format` (+ visual) in `run_daily`
  (`op_rows`, then `reindent_rows` / `format_rows`, one
  `capture_undo` each).
- **Text changes** call `track_change` (from `handle_event_inner` and
  `commit_text_change`): marks, the changelist and inlay rows shift
  (only when the line count moved or marks exist), the cursor goes on
  the changelist, inlay hints are due 500 ms later. The LSP hears every
  change through `lsp_changed(new)` -> `LspDoc::did_change_edit(old,
  new)` (incremental servers get the range).
- **Snippets**: `accept_completion` with `insertTextFormat = 2` calls
  `insert_snippet` (absolute `(row, a, b)` per stop); `snippet_key` runs
  before `insert_hook` in insert mode: `Tab` / `S-Tab` move, a typed
  char replaces a fresh placeholder or grows it (`snippet_replace` with
  the owning range; others on the row shift), mirrors copy it
  (`snippet_mirror`), `Esc` / anything else ends it; the current
  placeholder is highlighted (`snippet_highlights`). Undo: one insert
  session.
- **Inlay hints**: `set_inlay_hints(on)`, `poll_inlay` (the host's
  `Tab::poll`: drains the answer, asks for the rows the last render
  showed - `p2.view` - when due or scrolled; `LspDoc::request_inlay_hints`
  sends nothing to a server without `inlayHintProvider`).
  `set_inlay_rows` for tests.
- **End-of-line virtual text** (`paint_eol_text`, a post-pass over the
  `ScreenMap` after the glyph pass): hints (`opts.inlay_hints`), the
  line's worst diagnostic (`opts.diagnostic_eol`), the host's notes
  (`set_eol_notes(Vec<(row, text)>)`, one per row - the Editor's `N
  notes` on every linked definition; `set_eol_note(Option<..>)` is the
  one-item wrapper the blame uses; test
  `several_eol_notes_draw_on_their_rows`). Two cells after the row's last
  drawn char, only blank cells, ASCII (`?` otherwise), cut to the pane,
  skipped when the row's end is scrolled off. Never moves text or the
  cursor (`inlay_hints_draw_after_the_line_and_never_move_the_cursor`).
- **`scrolloff`** (`apply_scrolloff`, before the view renders, only when
  the cursor moved - so `zt` / `zb` and a wheel scroll stand), counted in
  visible rows; the file's end may sit at the bottom.
- **`:set cuc`** (`paint_cursor_column`), **breakindent**
  (`EditorView::break_indent`, `ScreenMap::build_full(.., true)`).
- **Save rules**: `save()` runs `trim_before_save` (one undo step when
  `trims_on_save`: `[editor] trim_trailing` unless an `.editorconfig`
  says otherwise) and writes `disk_text` (final newline, line endings:
  disk only, the buffer keeps `\n`). `indent_unit_now` takes the
  `.editorconfig` unit first.
- **Large files**: `Buffer::open_with(lsp, path, docs, &OpenOpts)` -
  over `large_file_kb` no LSP doc and no grammar (`refresh_syntax`
  resolves none while `p2.plain`); the modeline says `large file (N MB):
  plain mode`; `leave_plain(lsp)` undoes it.
- **Host helpers**: `retarget(new, lsp)` (a renamed file: the shared doc
  moves, LSP close + open), `selection_text()` / `end_visual()`,
  `diagnostics_on_row`, `count_pending` / `take_count`, `increment`.
- Tests: `pass2_tests` (gv, gi, g;, `:g` / `:v` with d / s / norm,
  `:norm`, `:sort`, increments, `%`, `]c`, trim + `.editorconfig` save
  rules, `.editorconfig` indent, scrolloff, inlay hints never moving the
  cursor, cursor column + breakindent, snippets accept -> type -> Tab ->
  $0 and mirrors; `pass2_probe_typing_p99` is `#[ignore]`d),
  `host_vim_table`, each pure module's own, `syntax::tests::
  themes_switch_the_span_colours`, `decorations::tests::
  screen_map_matches_edtui_break_indent`.

## Folds (`src/folds.rs`)

- `FoldRange { start, end }` — inclusive, 0-based; `start` is the
  header, which stays visible. `FoldState { ranges, closed, source }`:
  closed folds are keyed by header row.
- **Per view, not per document.** `Buffer::fold` (`FoldView`) sits next
  to the cursor; the shared text never carries it (the "for whom?"
  rule). edtui only learns `EditorState::hidden`, rebuilt by
  `sync_hidden` from `FoldState::hidden_rows()` (outermost closed
  folds, `start+1..=end`).
- **Off unless the host turns it on** (`set_folding(true)` — only the
  Editor tab). Host editors keep the exact pre-folding render and
  modeline.
- **Sources**: LSP ranges when present (`poll_folds`, from the host's
  `Tab::poll`; requested on `set_folding` and 500 ms after an edit),
  else `markdown_folds` for `md`, else `indent_folds`. `from_lsp` drops
  ranges that hide nothing and `comment` / `imports` ranges that hide
  fewer than two lines; LSP lines are 0-based like ours.
- **Recompute once per text change**, keyed on `text_rev` (bumped at
  every mutation point: key handling, paste, `adopt_text`, completion,
  code actions, the markdown helpers, `replace`) — *not* on the
  over-set `decor_dirty`. `fold_computes()` is the test hook. A full
  pass (line hashes + ranges + hidden rows) is ~0.6 ms on 10k lines in
  release. A key's edit (`fold_log`, a `rowedit::ChangeLog` taken with
  `take_strict`: any revision bump not noted with its rows reads as
  `Unknown`) re-hashes only its rows, and the indent and Markdown
  fallbacks keep each row's signature and their ranges
  (`FoldView::fallback_cache`, `folds::FoldCache` / `FallbackKind`: the
  indent, or fence / blank / heading level): only the edit's rows are
  measured again, and an edit that moved no row and no signature (typing
  inside a line) leaves the fold state and hidden rows as they are -
  recomputing sorted every range of the file per key, and `set_ranges` /
  `sync_hidden` walked them all again. Test:
  `window_tests::fallback_folds_follow_typing_like_a_rescan`.
- **Closed folds survive edits**: `first_change(old_hashes, new)` gives
  the first changed row and the line delta; `shift_for_edit` moves
  headers at or below it (dropping ones inside a deletion), then
  `set_ranges` keeps a header only if a range still starts there.
- **Edits open folds first.** Before any mutating key / operator span /
  `r` / `J` / insert-mode key touches a closed fold's rows,
  `open_folds_touching` opens it; `adopt_text` does the same for the
  rows a remote change touched (`changed_rows`). Nothing edits text the
  view can't see.
- **Jumps open, motions snap.** `after_dispatch`: a cursor inside a
  hidden row opens the fold when the command was a jump (search Enter,
  `n N * #`, `{n}G`), otherwise it's moved to the fold's header.
  `jump_to(row, col)` is the host-facing jump (go-to-def, search hits,
  DAP stops, `:N`).
- **Fold hops go header to header.** `zj` / `zk` → `next_header` /
  `prev_header` (any state); `zJ` / `zK` the same with `closed_only`.
  Only *visible* headers count (`header_visible`: no closed fold above
  hides it) — landing on a hidden nested header would just snap back,
  so with `zM` each hop is one top-level fold. `]z` / `[z` (a
  `Pending::Bracket` in `vim.rs`, `Command::FoldEdge`) go to the last
  line / header of the innermost *open* fold around the cursor
  (`open_fold_end` picks one ending below the cursor, so a repeat walks
  outwards) — the old `zj`/`zk` "fold edge" moves. `zv` opens every
  closed fold containing the cursor row, its own header's included
  (`open_touching(row, row)`). `vim::Z_KEYS` lists the `z` second keys
  for the which-key sheet. Tests: `zj_and_zk_hop_header_to_header_*`,
  `capital_zj_zk_skip_open_folds`, `bracket_z_lands_on_the_edges_*`.
- Rendering: `ScreenMap::build_with_hidden` skips hidden rows exactly
  as the patched `EditorView` does (`screen_map_matches_edtui_closed_fold`
  pins it); the post-pass paints `  ... N lines` after each closed
  header (`paint_fold_tails`); `screen_rows()` / `text_area()` hand the
  Editor's gutter the rows actually drawn.

## The vendored edtui patch (`vendor/edtui`)

edtui 0.11.3, copied from crates.io with its LICENSE (MIT), wired in by
`[patch.crates-io] edtui = { path = "vendor/edtui" }` in the root
`Cargo.toml`, and a workspace member so `cargo test --workspace` runs
its tests. Not vendored: `examples/`, `resources/`, `.github/`,
`Cargo.lock` (the `[[example]]` entries are dropped from its
`Cargo.toml`). Every change carries a `KLUDGE-PATCH: folding`,
`KLUDGE-PATCH: motions`, `KLUDGE-PATCH: daily-driver`,
`KLUDGE-PATCH: breakindent` or `KLUDGE-PATCH: undo-snapshot` comment.

**Folding** — hidden rows, nothing else:

| Where | What |
| ----- | ---- |
| `state/hidden.rs` (new) | `HiddenRows`: sorted disjoint ranges; `is_hidden`, `next_visible`, `snap`, `visible_between`, `step`. Tests for plan items 3–5 live here. |
| `state.rs` | `pub hidden: HiddenRows` on `EditorState` |
| `view.rs` | render loop skips hidden rows; the cursor of a hidden row is drawn on its header |
| `state/view.rs` | `update_viewport_vertical` / `_wrap` take `&HiddenRows` and measure in visible rows; `scroll_down_hidden` |
| `actions/motion.rs` | `MoveUp` / `MoveDown` step with `next_visible` |
| `events/mouse.rs` | click-to-row and wheel scroll count visible rows |
| `lib.rs` | `pub use state::hidden::HiddenRows` |

**Daily-driver** (`KLUDGE-PATCH: daily-driver`) — additive:

| Where | What |
| ----- | ---- |
| `state/undo.rs` | `pub fn capture_undo()`: kludge-side edits (comment, surround, `:s`, block mode, LSP edits) take a snapshot like edtui's own actions, honouring undo groups |
| `actions/kludge.rs` | `Target::Span(Span)` and its `operator_span` arm: an operator over a span kludge resolved (`dip`, `cit`, `daa`) |
| `lib.rs` | `pub use state::selection::Selection` (visual `ip` / `it` / `ia`) |

**Undo snapshot** (`KLUDGE-PATCH: undo-snapshot`) — `state/undo.rs`:
`UndoState` keeps the text flat (`Flat { chars, lens }`, two
allocations) instead of a `Lines` clone (one allocation per row, freed
the same way when it falls off the 100-deep stack); vim mode snapshots
on every insert-mode Backspace / Delete. Same text back on `u` / `U`
(`flat_snapshots_undo_and_redo_to_the_same_text`).

**Breakindent** (`KLUDGE-PATCH: breakindent`) — wrapped continuation
rows start at the line's indent (off unless `EditorView::break_indent(true)`):

| Where | What |
| ----- | ---- |
| `view/line_wrapper.rs` | `break_indent_width` (the leading whitespace, 0 when fewer than `BREAK_INDENT_MIN_WIDTH` = 20 cells would remain), `wrap_spans_indent` / `wrap_line_indent` (rows after the first `indent` narrower; the old names call them with 0), `row_count` |
| `view/render_line.rs` | `RenderLine::Wrapped(rows, indent)`: continuation rows drawn shifted |
| `view/internal.rs` | `find_position_in_wrapped_spans_indent` (the cursor cell) |
| `view.rs` | `EditorView::break_indent`; the indent per line in the render loop |
| `state/view.rs` | `ViewState::break_indent`; `scroll_down` / `scroll_down_hidden` count rows with `row_count` |
| `events/mouse.rs` | click-to-position wraps the same way |
| `lib.rs` | `pub use view::line_wrapper::{break_indent_width, BREAK_INDENT_MIN_WIDTH}` |

`ScreenMap::build_full(.., break_indent)` mirrors it
(`screen_map_matches_edtui_break_indent`).

**Motions** — additive:

| Where | What |
| ----- | ---- |
| `actions/kludge.rs` (new) | `Motion` / `MoveBy`, `Operate` + `operator_span`, `TextObject` / `SelectObject`, `ReplaceChars`, `ToggleCase`, `PasteBefore`, `JoinLines`, `ShiftSelection`, `SearchWord`; vim's `fwd_word` / `bck_word` / `end_word` / `bckend_word` ported; `begin_undo_group` / `end_undo_group` / `undo_depth` |
| `actions.rs` | `pub mod kludge`, re-exports, the new `Action` variants |
| `events/key.rs` | `kludge_keybindings()` merged into `vim_keybindings()`; `kludge_key_sequences()` for the no-modifier test |
| `events/mod.rs` | re-export `kludge_key_sequences` |
| `state.rs`, `state/undo.rs` | `undo_group` field; `capture()` honours it; `Stack::depth` |
| `state/search.rs`, `actions/search.rs` | `reverse` flag set by `#` (and `?`), so `n` / `N` swap direction; `first()` starts *after* the cursor, as vim's `/` does (a match under the cursor comes last) |
| `state/search.rs` | `trigger_search` is **smart case** (5.0.1): no capital in the pattern -> case-folded (`char::to_lowercase().next()`), a capital -> exact, through `find_all(lines, pattern, fold)` (per row, non-overlapping; jagged's `match_indices` folded case always, so `/Port` matched `PORT`). `?` / `n` / `N` use the same matches. `state.rs`: `pub(crate) mod search` for it. Test: `pass2_tests::slash_search_is_smart_case` |
| `actions/kludge.rs` | `SearchWord` (`*` / `#`) matches exactly (`find_all(.., false)`; vim's smartcase leaves `*` alone) |
| `events/key.rs` | Search mode takes a Shift+character as text, as insert mode does: terminals send a capital as Shift+letter, and edtui dropped it (`/PORT` typed nothing) |
| `actions/kludge.rs` | `ReverseSearch`: `?`'s `Enter` - the match before the start, `reverse` set |
| `actions/kludge.rs` | `MoveTo(Index2)`: the cursor to a position kludge resolved (display-row `j` / `k`), the visual selection following |

Behaviour changes to edtui keys, all in the registrations: `w` / `b` /
`e` use vim's word classes (`_` and non-ASCII letters are word
characters; edtui treated `_` as punctuation); `J` joins with one space
and drops the next line's indent (edtui concatenated); visual `i…`
objects are the multi-line kludge ones.

**Rebasing onto a new edtui:**

1. `cp -R ~/.cargo/registry/src/index.crates.io-*/edtui-<new>/src` into
   a scratch dir; diff `vendor/edtui/src` against the *old* upstream
   (`edtui-0.11.3`) to get the kludge hunks: `diff -ru <old>/src
   vendor/edtui/src`. Every hunk should contain `KLUDGE-PATCH`
   (`folding`, `motions`, `daily-driver`, `breakindent` or
   `undo-snapshot`).

2. Replace `vendor/edtui` with the new release (keep its LICENSE, drop
   `examples/` / `resources/` and the `[[example]]` tables), then
   re-apply the hunks. `hidden.rs` and `kludge.rs` copy over whole.
3. Re-check what the hunks lean on: the render loop in `view.rs`, the
   viewport maths in `state/view.rs`, `MoveUp` / `MoveDown`, the keymap
   builder, `capture()`, `SearchState`. If upstream grew a new vertical
   motion or a new viewport path, it needs the same `hidden` treatment.
4. `cargo test -p edtui -p kludge-buffer` — the hidden-row tests, the
   `screen_map_matches_edtui_*` fixtures (including the closed fold),
   `host_render_matches_pre_decorations_snapshot` and the vim tests
   fail loudly if anything drifted.

## Shared documents (daemon)

Under the daemon the same file can be open in several sessions.
`src/shared.rs` holds one `DocEntry { text, version, dirty, base }` per path,
shared by every session; each view keeps its own `EditorState`, so
**cursor, mode and selection stay per-view** while the text is common.

- `Buffer::open(lsp, path, docs)` joins the shared entry. If another
  session has unsaved work in that file, **that text wins over disk** —
  otherwise opening it here would show stale content and saving would
  clobber their edits. `original_text` stays the on-disk bytes so
  `dirty` keeps its meaning.
- Publishing hooks into the three places that already recompute
  `dirty`, so the text is materialized once and reused.
- `sync_shared()` is called once per render by `EditorTab`. The common
  case is an integer version compare, so an idle buffer costs nothing.
- `adopt_text` assigns `editor.lines` rather than rebuilding
  `EditorState` — that's what preserves the cursor and vim mode — then
  clamps the cursor, since the new text may be shorter.

**How long an entry lives** (the memory rule). The store counts the
views on each path (`open` adds one, `Buffer`'s `Drop` calls
`DocStore::close`): a **clean** entry goes when its last view closes,
or after `kludge_idle::MAX_IDLE` (24 h) unused (`DocStore::sweep`, the
server's hourly `docs` sweep), and clean text is capped at
`CLEAN_BYTES_CAP` (256 MB; least recently used first, entries with a
view last; the one being opened never). A **dirty** entry is the user's
unsaved work: never dropped by any of the three. A version counter
(`seq`) is never reused, so an entry made again after a drop never
repeats a version a view has seen. The clock is injectable
(`DocStore::with_clock`). Tests: `shared::tests::
{the_sweep_releases_clean_entries_unused_for_a_day_never_dirty_ones,
the_last_view_closing_releases_a_clean_entry_and_keeps_a_dirty_one,
the_clean_cap_holds_after_many_opens_and_spares_dirty_text,
a_recreated_entry_never_repeats_a_version}`, `disk_tests::
closing_the_last_view_releases_a_clean_entry_and_keeps_unsaved_work`.

Pass `None` for `docs` when the buffer isn't a shared document: scratch
buffers, host-persisted ones (Notes, commit messages), and the
explorer's inline preview edit.

`sync_shared` adopting a **clean** entry also takes its text as
`original_text`: a clean entry is what is on disk (another view saved or
reloaded it), so this view's `dirty` baseline moves with it.

**Following the disk (`src/disk.rs`, 5.0.1).** `Buffer::disk_stamp:
Option<(SystemTime, u64)>` (mtime, len) is recorded at open, after a
successful `save` and after a reload. `Buffer::check_disk() ->
DiskChange::{None, Reloaded, ChangedWhileDirty, Deleted}` stats the path
and returns at once when the stamp is equal (no read); on a change it
records the new stamp and reads the file: the same text as
`original_text` (or its save-rules form: a touch, our own `:w`) is
`None`; a clean buffer adopts it (`adopt_text`: cursor kept and
clamped, folds / LSP; `original_text`, `dirty = false`, published clean
so other sessions pull it); a dirty one merges (`merge_disk`, below) or
keeps its text (`ChangedWhileDirty`); a vanished file is `Deleted` (text
kept). Each change is reported once. `follows_disk()`: not scratch,
host-persisted or read-only. `reload_from_disk()` is `:e!` / `:edit!`
(was a `$EDITOR` hand-off, which `:open` keeps); the Editor's bare `:e`
calls it on a clean buffer. The host calls `check_disk` from
`Tab::poll` (the Editor once a second; no other host calls it).

**A dirty buffer merges (`merge_disk`, `src/merge3.rs`, 5.6).** Base =
`original_text`, ours = the buffer, theirs = the file, all three in the
buffer's line form (`buffer_form`: `\r\n` read as `\n`, as
`Lines::from` does, so a CRLF file merges line by line; a final newline
is part of its line). `merge3` diffs base -> ours and base -> theirs
by lines (`similar`, Myers, a 250 ms deadline per diff - past it the
diff is coarser, so more conflicts, never a wrong merge); a hunk is a
replaced range of base lines (an insert: an empty range; a delete next
to an insert is one hunk). A theirs hunk equal to an ours hunk (same
range, same lines) is dropped (both sides made the fix; not counted). A
remaining theirs hunk is clear when no ours hunk is within one line -
at least one untouched base line between them; touching is overlap.
**All or nothing**: every theirs hunk clear -> `Clean(base with both
sides' hunks applied, n)`, else `Conflict` and nothing changes. Clean
with `n > 0`: `capture_undo` then `adopt_text(merged)` (one undo step:
`u` gives the pre-merge buffer back; folds on the changed rows open;
the cursor row follows its line, `map_row`), `original_text` = the file
text (raw), `dirty` = merged differs from the file, published with
`DocStore::publish_merged` (the file text as the entry's `base`) ->
`DiskChange::Merged(n)`. `n == 0` (all theirs already ours, or only the
line endings moved): the new baseline, `None`. `DocEntry::base`: kept
while the entry is dirty, cleared by a clean publish; `sync_shared`
adopting a dirty entry with a base takes it as `original_text`, and
`Buffer::open` joining one does too (no stamp when the file has moved
past the base, so its first check merges the rest) - so a second view
never merges the same change again. Measured (release): `merge3` on 10k
lines, 3 hunks a side, 3.5-4.9 ms; `map_row` on the same 2.4 ms
(`merge3::tests::merge3_probe_ten_thousand_lines`, `#[ignore]`).

Tests: `disk_tests` (clean follows with the cursor kept; an unchanged
stat reads nothing - new same-length text under the old mtime stays
unseen; an overlapping change kept then `:e!`; a change clear of the
edit merged, the cursor on its line, `u` undoes, `U` + `:w`; a CRLF
file merges, a line-ending-only rewrite is nothing; a second view takes
the merge and its base once, a later joiner too, and merges what the
file did since; our own write and a touch; deleted then recreated; a
second view pulls the reload; scratch / host-persisted follow nothing),
`merge3::tests` (theirs above / below / between ours, several hunks a
side, the same edit both sides, overlap / touching / same-point
inserts, one line between, appends while ours edits the top, a deleted
block, a missing final newline, empty texts, `map_row`),
`shared::tests::a_merge_base_is_kept_while_dirty`.

**Why not share the whole `Buffer`?** `edtui::EditorState` holds an
`Rc<RefCell<dyn ClipboardTrait>>` and so is `!Send` — it can't cross the
session threads. Sharing only the text turned out better anyway: it's
what gives each frame its own cursor.

**Limits.** Sync is whole-text, so two sessions editing the same file
simultaneously is last-writer-wins, not a merge; sequential handoff is
exact. Adopting a remote change rebuilds the local rope, so undo history
for those edits doesn't survive in the view that didn't make them. The
store is memory-only — unsaved work still dies with the server.

## Construction modes

- **`Buffer::open(lsp, path, docs)`** — join the shared document (or
  read from disk if nobody has it), attach LSP, ready to edit. Used by
  the Editor tab.
- **`Buffer::scratch_host_persisted(label, initial_text)`** —
  in-memory only, no file path. Caller persists via its own
  storage (e.g. Notes upserts to the store on `:wq`). Used by Notes,
  Git commit message, PR body, the HTTP tab's body / script editor.
- **`Buffer::scratch_with_text(label, text, ext)`** — an ordinary
  scratch (like `:enew`) that starts clean with `text` and the `ext`
  grammar; `:w <path>` saves it. The Editor's `TabAction::OpenScratch`.

`Buffer::set_text_edited(text)` replaces the whole text as an edit (the
HTTP body editor's `=` reformat): cursor clamped, `dirty` against the
saved text, folds / highlighting refreshed. It is one step and not
undoable - edtui's undo capture is `pub(crate)`. `folds::HiddenRows`
re-exports edtui's type for hosts that walk visible rows themselves (the
HTTP response view).

## Decorations (`src/decorations.rs`)

Whitespace glyphs / indent guides / cursor line / trailing whitespace /
rainbow brackets / rulers. Only the Editor tab asks for them:
`Buffer::render_with_opts(frame, area, focused, opts)` takes a
`RenderOpts`, and `Buffer::render` / `render_with_focus` pass
`RenderOpts::default()`, which is every feature off plus edtui's own
`tab_width: 2` / `wrap: true`. That default is what keeps the git
commit / PR / notes editors pixel-identical —
`host_render_matches_pre_decorations_snapshot` in `buffer.rs` pins it
to a snapshot taken before decorations existed.

**Two mechanisms, chosen by what the feature changes.**

- **Style only → an `edtui::Highlight`** appended before the
  `EditorView` render and truncated back off after (trailing
  whitespace, bracket colours). Document coordinates are wrap-aware for
  free, and edtui already splits syntax spans around highlights.
- **A different symbol → a post-pass over the ratatui cells**
  (`·`, `→`, guide `│`, the cursor band, the ruler tint). A
  `Highlight` cannot change a symbol, so this needs a screen map:
  which source `(row, col)` each cell shows.

**A guide is a shaded column under the dots** (`paint_glyphs`). A cell
holds one glyph, so the guide is a background: at a guide column the
cell gets `GUIDE_BG` (`Indexed(235)`, the ruler's shade;
`ACTIVE_GUIDE_BG`, `Indexed(237)`, on the cursor's block) when nothing
painted its background. The glyph stays the whitespace glyph - a space
its dot, a tab its arrow, both `GLYPH_FG` - so the dots count the spaces
as VS Code's do; the `│` is drawn only where no glyph applies:
whitespace `none`, `trailing` / `selection` outside their run, a blank
line's guides past its end (those are shaded too). The cursor band is
painted after and wins on its row (it overwrites the two guide shades,
not other tints). Tests: `a_guide_column_keeps_its_dot_on_the_guide_shade`,
`guides_still_draw_where_no_glyph_applies`.

**The screen map replicates edtui's layout, and a test proves it.**
`ScreenMap::build` re-implements `wrap_spans`' greedy break rule
(through `wrapmotion::display_segments`, shared with the display-row
motions)
(break when `width + char_width(ch) > max_width`, `char_width` =
`tab_width` for `\t`, else unicode width) and, for `wrap = false`, the
`col_skips` *char* skip. `decorations::tests::screen_map_matches_edtui_*`
renders each fixture through the real `EditorView` into a
`ratatui::buffer::Buffer` and asserts every resolved cell's symbol —
so an edtui upgrade fails loudly instead of drawing dots in the wrong
column. Fixtures: plain ASCII, tabs at width 2 and 4, a wrapped long
line, a `nowrap` line scrolled right, and one with `🦀` + `é`.

The map assumes the `EditorView` is given the rect with **no** edtui
block, status line or line-number gutter — kludge draws its own gutter,
so `content_main == area` inside edtui. If that ever changes, the map
has to subtract the gutter.

Two edtui facts worth knowing before touching this:

- edtui applies a highlight by replacing the **whole** style, and its
  own syntect path re-parses each line with fresh state (docstrings,
  block comments and fenced code lose their colour). So kludge does not
  hand edtui a real highlighter. `syntax.rs` owns the syntax set
  (two-face / bat grammars) and a per-buffer `SyntaxCache` of parser
  state; `syntax_overlay::flatten` merges syntax spans with the
  buffer's highlights and `decoration_highlights` into one **disjoint**
  set for the visible window, each run `.patch()`ed in order, and
  swaps it into `editor.highlights` only for the render. Overlays
  therefore layer on the token colour instead of wiping it. Don't
  re-add `EditorView::syntax_highlighter` with a real grammar, and
  don't parse from row 0 per render — `syntax_parses()` is the check.
  `decoration_highlights` still skips positions the buffer's own
  highlights cover, and the cursor-line band stays in the post-pass.
- The post-pass only writes a cell when the cell still holds the symbol
  the map predicts, and only sets a background where the existing one
  is `Color::Reset`. That is what keeps the cursor block, DAP line
  tints and diagnostics intact.

**The bracket scanner carries state across lines.** `scan_line(chars,
ScanState, Lang) -> (hits, ScanState)`, where `ScanState` is `{ depth,
in_string: Option<Quote>, in_block_comment }`. Resetting it per line
made a bracket inside a docstring, a block comment or a multi-line
string count as code — and because the depth table is cumulative, one
such bracket shifted every colour for the rest of the file and painted
a spurious red closer. `BracketCache` stores the state *after* each
line (`state_before(row)` reads it back); `decoration_highlights` seeds
the visible window from it, and `cursor_bracket_pair` seeds every row
it scans from it too, so the partner search doesn't match a `}` sitting
inside a comment.

`lang_for(ext) -> Lang` is the whole language table — what each
extension skips:

| Extensions | Line | Block | `'…'` | `"""…"""` |
| ---------- | ---- | ----- | ----- | --------- |
| `rs` `c` `cpp` `h` `js` `ts` `go` `java` `kt` `swift` `css` | `//` | `/* */` | char literal only | — |
| `py` | `#` | — | string | yes |
| `rb` `sh` `toml` `yaml` | `#` | — | string | — |
| `lua` | `--` | `--[[ ]]` | string | — |
| `sql` `hs` | `--` | — | — | — |
| anything else | — | — | — | — |

A plain `"…"` / `'…'` still open at end of line only carries into the
next line where `Lang::multiline_plain_strings` says it can — true for
`rs` / `rb` / `sh` / `sql` / `hs` and unknown extensions, false for
`py` / `js` / `ts` / `go` / `java` / `kt` / `swift` / `c` / `cpp` / `h` /
`css` / `lua` / `toml` / `yaml`, so that typing `x = '` in a Python file
doesn't de-colour every bracket below it until the quote is closed
(triple quotes and block comments still carry).

Two rules that are easy to get wrong: the **block** opener is checked
before the line-comment leader (lua's `--[[` starts with its own `--`),
and in a language *without* single-quoted strings `'` is not a string
delimiter — Rust lifetimes would otherwise swallow the rest of the file.
There, only a literal of the shape `'x'` / `'\x'` / `'\''` is stepped
over and a bare `'` is an ordinary character.

`decor_dirty` is set wherever `Buffer` mutates text (and, in
`handle_event`, only when the key really changed it). `render_with_opts`
consumes it once at the top — *before* either pass, since which passes
run depends on `RenderOpts` — and invalidates the syntax cache from the
first changed row, the bracket table from the same row
(`mark_dirty_from`) and the auto-detected indent width (`O(file)` when
nothing in the buffer is indented). The indent-width cache also keys on
`tab_width`, because `:set ts=` changes the answer for a tab-indented
file. A missed set costs a stale colour, never a crash; an over-set is
no longer free on a big file (it re-hashes the syntax prefix), so don't
set it for cursor moves.

`decoration_highlights` narrows the buffer's own highlights to the
visible window once (`overlapping`) before the per-candidate `covered`
check. `existing` is the LSP diagnostic list and can run to hundreds of
entries, none of them near the window.

## The windowed syntax cache (`src/syntax.rs`)

Memory follows the screen, not the file. `SyntaxCache` keeps, per row
of the parsed *prefix*, only a `u64` hash of the text it parsed; every
32 rows (`CHECKPOINT_EVERY`) a `(ParseState, HighlightState)`
checkpoint; and `frontier`, the state where the prefix ends. Token
spans are **materialised** in a `BTreeMap<row, Vec<SynSpan>>` only for
the windows the last `ensure(lines, windows)` asked for, plus
`SPAN_SLACK` (16) rows each side so a one-row scroll back up doesn't
re-parse; everything else is dropped at the end of `ensure`.

- `ensure` first extends the prefix to the furthest window (the first
  `G` on a big file parses every row once — that's the "first pass"),
  materialising window rows on the way; then fills each gap inside a
  window from the nearest state at or before it: `tail` (where the last
  fill stopped, so scrolling down one row parses one row) or the
  checkpoint. A jump therefore costs its window plus < 32 rows.
- Output is identical to keeping everything, because a row's spans are
  a pure function of the parser state at its start.
  `window_tests::windowed_cache_renders_identically_and_stays_bounded`
  pins it cell-for-cell against a `set_unbounded(true)` cache (test
  only: materialise every prefix row, the old behaviour) at the top,
  middle and end of a 10k-line file and across `G` / `gg` / `{n}G`;
  `edits_mid_file_match_the_unbounded_cache` does the same after an
  edit that opens a `/*`.
- `syntax_span_rows()` (Buffer) / `span_rows()` is the bound check:
  at most three windows' worth (≈ 2 × viewport + slack at the end of a
  file). `syntax_parses()` still counts every parsed row.
- `invalidate_changed` returns how many leading rows are known
  unchanged; the bracket table resumes from there (below).
- `shed()` drops spans and `tail`, keeps hashes and checkpoints — the
  next frame re-parses at most one interval before its window.

**Invalidation keys on real text changes.** `handle_event` sets
`decor_dirty` only when the text changed (it used to on every key, and
consuming it rehashed the syntax prefix and rescanned the bracket table
— two `O(file)` passes per `j`). Code that assigns `editor.lines`
directly must still set `decor_dirty` itself.

**A key that changes no text copies nothing (8.2).** `seen_lines:
Option<(text_rev, Lines)>` holds the rows of `last_sent_text`; after a
key, rows equal to it at the same `text_rev` mean no change - one
compare of the rows instead of copying the document into a `String` and
comparing it twice (1.2 ms of every `j` on the repo's 11,800-line file,
the biggest item in the key's frame). Anything else takes the old path
(`lines_text`, no intermediate row copy) and retakes the snapshot. The
rule that keeps it right: every writer of `last_sent_text` bumps
`text_rev` (they all do: `adopt_text`, `set_text_edited`,
`commit_text_change`, the replace / code-action / LSP-edit paths), and
the rows themselves are compared, so a paste or a host's direct
`editor.lines` write is seen by the next key. `shed_caches` drops it.
Test: `seen_lines_tests`.

**A key that changes text costs its rows (unreleased; `src/rowedit.rs`,
`Buffer::note_key_change`).** `seen_lines` is a `Vec<Vec<char>>`; after
a key `row_diff` (top and bottom runs of equal rows, a compare per row)
gives the `RowEdit { first, old_end, new_end }`, and everything that
used to take a whole pass takes the rows instead: `text_splice` puts the
new rows into `last_sent_text` (`replace_range`, a newline count to find
the byte offset - memory speed), `splice_rows` into the snapshot (no
clone of every row), `track_rows` gets the rows and the newline delta,
the LSP gets `kludge_lsp::text_edit_spliced` (exactly
`text_edit_between`'s answer, scanning from the splice) through
`LspDoc::did_change_known` (the whole text is built only for a server
that syncs whole documents or is starting; nothing for a failed one),
and the edit is noted on `decor_dirty` and `fold_log`
(`ChangeLog::rows`). `dirty` and the shared-store publish still compare
/ copy the text (memcmp / memcpy). With no valid snapshot it is the
whole-text path (`note_key_change_whole`, the old code). `text()` is a
copy of `last_sent_text` while the rows still equal the snapshot.
`decor_dirty` is a `ChangeLog` (`unknown()` at every other text change -
the type makes each site say so) consumed by `render_with_opts`: rows ->
`SyntaxCache::edit_rows` + `BracketCache::edit_rows` (each redoes the
rows and stops where its state meets the old one; typing inside a line
re-parses one row - rolling back to a checkpoint re-parsed to the end
of the screen, ~100 rows, 2-3 ms of syntect a key); `Unknown` ->
`invalidate_changed` + `mark_dirty_from` as before. Tests:
`rowedit::tests` (random edits: the splices equal a rebuild, `then`
covers both edits), `syntax::tests::edit_rows_spans_match_a_fresh_parse_under_random_edits`,
`decorations::tests::bracket_edit_rows_matches_a_rescan_under_random_edits`,
`window_tests::typing_redoes_only_its_rows_and_draws_what_a_rescan_draws`
(every frame cell-for-cell against a twin whose changes are all
`unknown()`; one parse per typed letter; no whole-text pass in an
insert), kludge-lsp `the_spliced_edit_is_the_whole_text_edit`.

**The bracket table is a packed, lazy prefix.** `BracketCache` stores
one `u32` per row (`pack_state`: depth << 4 | quote << 1 | comment),
`mark_dirty_from(row)` keeps the rows above an edit, and
`ensure_upto(lines, ext, upto)` scans forward only as far as the window
start or `cursor + PARTNER_LOOKAROUND`, whichever is further.
`bracket_table_resumes_from_the_first_changed_row` checks the result
equals a full rebuild.

## Shedding (`Buffer::shed_caches`)

Called through `Tab::shed_caches` when a session has been detached for
`[editor] detached_shed_minutes`. Drops the syntax spans, the bracket
table, the auto indent width, the gutter's `screen_rows`, and — only
when no fold is closed, so nothing depends on them — the fold ranges
and line hashes (`computed_rev = None`). Text, cursor, mode, undo and
closed folds stay. `handle_event` calls `refresh_folds()` first, so a
`z` key arriving before the next render still sees ranges. Tests:
`shed_caches_drops_and_rebuilds_to_the_same_frame`,
`shed_caches_keeps_closed_folds`, `keys_after_a_shed_rebuild_folds_first`.

Text storage is still edtui's `Vec<Vec<char>>` (4 B per char plus a
24 B `Vec` header per row) — replacing it is an edtui-level change.

**Undo has a byte budget** (`KLUDGE-PATCH: memory`,
`vendor/edtui/src/state/undo.rs`): beside the 100-snapshot count, a
stack holds at most `MAX_BYTES` (64 MB, a snapshot's `chars` + `lens`
capacity), dropping the oldest first and never the newest (one
snapshot over the whole budget is kept alone). A new change ends the
redo history, as in vim: `undo` / `redo` mark the text they left
(`text_hash`), and a capture or a `redo` that finds other text clears
redo. Entering insert mode captures with no change, so `u i Esc U`
still redoes. Tests (edtui): `the_stack_holds_its_count_and_byte_budget_and_keeps_the_newest`,
`a_new_change_ends_the_redo_history`.

## JSON text and the read-only viewer (`src/json.rs`, `src/json_view.rs`)

Moved here from `kludge-tab-http` so the HTTP response view and the
Cloud tab's detail pane share one implementation (tab crates can't
depend on each other, and `kludge-tab-api` can't hold it: the fold
model is this crate's and this crate depends on `kludge-tab-api`).

- **`json`**: `pretty` (order-preserving 2-space re-indent that also
  yields line starts and object / array folds in one pass), `error_at`,
  `line_starts`, the path parser `Seg` / `parse_path` (`.a.b[0]["a
  b"]`), `value_range` (a value's byte range without a tree) and
  `Index` (cached child scans for many lookups into one body).
- **`json_view`**: `JsonDoc` (text, line starts, folds, `json`, `ext`;
  `build(body, headers)`, `plain`, `append` for streams,
  `truncate_lines(n)` - the debug console's replaced progress row),
  `DocView`
  (cursor row, top, hscroll, `FoldState` + `HiddenRows`, `keys:
  ViewerKeys` - the column, the `v` / `V` selection, a pending count /
  chord -, `Search` (with `back` for `?`), the `/` / `?` input, `full`,
  `built`) with `rows`, `step`, `to_end`, `scroll_to_cursor` /
  `scroll_to_cursor_in(doc, h, w)` (rows, and sideways when the cursor
  moved since the last frame, so `zh` / `zl` scroll freely), `fold`,
  **`wrap`** (off by default, so every other host draws as before; the
  debug panel's panes turn it on): a line takes `wrapped_rows(line, w)`
  = `ceil(chars / w)` screen rows (`cut(text, segs, k * w, w, ..)` for
  row `k`, so the search / selection / cursor overlays land on the right
  one, a closed fold's tail on the last), `scroll_wrapped` keeps the
  rows `top ..= cursor` inside `h` screen rows (the cursor's line whole
  when it fits; a line taller than the window scrolls by `wrap_skip` to
  the cursor's row), `zz` counts screen rows, `hscroll` stays 0 and `zh`
  / `zl` do nothing,
  `search` / `search_dir` / `next_hit`, `yank_range`, `handle_key(doc,
  key) -> DocKey` (the viewer vocabulary below + the prompt + `z`
  chords; `DocKey::{Pass, Done, Copy, CopyAll, Hits, NoSearch, Chord}`
  for the host), `mode_label`, and the painters `body_lines(doc, h,
  width, focused, ascii)` / `body_lines_with(.., segs)` (the host's row
  colours; search hits, the selection and the cursor cell overlaid -
  `overlay`, `byte_at`) - only the window's rows are built; `ascii` maps
  non-ASCII to `?` (the Cloud tab's rule). `ViewerPane` = a doc + its
  view + the `/` prompt row + yanks into `Registers` (`key(key, regs) ->
  PaneKey`, `render(frame, area, focused, ascii, segs)`, `busy`,
  `at_left_edge`): the DB detail, the Notes detail and the Files preview
  are one each. `hits_message` is the shared `/q: 1/3` line.
- Tests: `json::tests` (the pretty printer against serde_json for
  ordered input, numbers as written, error positions, `value_range` vs
  `Index`), `json_view::tests` (folds + search, ASCII cut, the window;
  wrap: `wrap_lays_long_lines_out_on_screen_rows`,
  `wrap_scrolls_inside_a_line_taller_than_the_window`,
  `no_wrap_is_the_default`).

## Read-only viewers (`src/viewer.rs`, the root `CLAUDE.md` rule)

Every pane that shows text answers one vocabulary. `ViewerKeys` is the
pure key machine: `key(key, &mut row, &dyn ViewLines, page) ->
ViewerAct`. `ViewLines` is the document as rows (`line_count`,
`line_text`, `step_row` / `snap_row` for folds, `block_end` - a closed
fold's header yanks its block); `Vec<String>`, `json_view::DocLines`,
the Git tab's `DiffView` and `ReviewUi` implement it.

- Keys: counts (`0` only continues one; capped at 100k), `h j k l`
  (arrows), `w b e W B E` (vim's classes: word = alphanumeric / `_`,
  punctuation runs, whitespace; an empty line is a `w` / `b` stop),
  `0 ^ $` (`$` sticky for `j` / `k`), `gg` / `G` (`{n}gg`, `{n}G`), `{
  }` (blank lines), `Home` / `End` (as `0` / `$`, `End` count-aware), `%`
  (the first bracket at or after the cursor,
  across lines), `PgUp` / `PgDn` (the window), `v` / `V` (toggle;
  switching kind keeps the anchor), `y` (a selection - the cursor goes
  to its start -, `yy`, `{n}yy`, `y` + a motion: `j k G gg { }`
  linewise, `e $ %` inclusive, the rest exclusive and kept on the line),
  `Y` (`YankAll`: the host has the whole text), `"x` (the register the
  next yank names - `take_register`), `/` `?` (`Search { back }`), `n` /
  `N` (`Next { back }`: relative to the search's direction), `Esc`
  (drops the selection / a pending count or chord; `Pass` when there was
  nothing). `z` + key, `g` + anything but `g`, `y` + a non-motion are
  `Chord(prefix, key)` for the host (folds, `zz`, `gb` blame, HTTP `yh` /
  `yc`). Ctrl / Alt pass. The edit keys (`EDIT_KEYS`: `i a o d c x p u`)
  are `Pass`: the host leaves them inert or gives them a non-editing
  meaning. Columns are characters; nothing allocates per frame.
- **Read-only `Buffer`** (`Buffer::readonly(label, text, ext)`): edtui's
  keys with `readonly`: insert is refused, visual mode is allowed (`v`
  / `V` / `y`), visual edits (`VISUAL_EDIT_KEYS`) are dropped, normal
  `u` / `U` / `X` join the refused set, `Y` yanks the whole text into the
  registers, and the modeline says ` read-only` (was ` [RO]`). `?` (any
  buffer, from settled normal mode) starts edtui's `/` with
  `Extras::search_back`, and `Enter` runs `ReverseSearch` (vendor
  patch): the match before the start, `n` / `N` reversed.
- `Registers::in_memory()`: a store over an in-memory clipboard, for
  hosts' tests (`get(None)` reads back a viewer's yank).
- Tests: `viewer::tests` (the motions, `%`, yanks incl. registers, the
  chords and edit keys) and `viewer_vocabulary` (plan test 5: one table
  of keys -> cursor / clipboard against a `DocView` and a read-only
  `Buffer`, PgDn / PgUp / `zz`, `Esc`, the edit keys inert in normal
  and visual mode, `read-only` in the mode).

## Rendered markdown (`src/markdown.rs`)

One renderer for the Files preview, the Editor's `:preview` split and
the Notes detail. No dependency: a small block parser - ATX / setext
headings (H1 / H2 get a `=` / `-` underline row), paragraphs joined and
soft-wrapped to the width (hard breaks: two trailing spaces or `\`),
bullet / numbered lists with nesting (`-` for every bullet, the number
as written, `[ ]` / `[x]` boxes, wrapped rows hang under the text, loose
lists keep their blank rows), block quotes (`| ` bar, nested, lazy
continuation), fenced code (indented two columns, not wrapped,
highlighted by `syntax_set().find_syntax_by_token(lang)`) and indented
code, tables (`│` / `─┼─`, column alignment from the delimiter row),
rules (`-` x width, at most 80) - and inline: code spans, `**` / `__`
bold, `*` / `_` italic (`_` not intraword), `~~` strike, `\` escapes,
`[text](url)` -> `text (url)` (just the url when they match), `<url>`
autolinks, `![alt](..)` -> `[image: alt]`, `[[wiki]]` kept verbatim
(cyan). Everything the renderer adds is ASCII or box drawing.

- `layout(src, width) -> Rendered`: `text` (the rows joined by `\n` -
  what the viewer shows and yanks), `segs` (each row's styled byte
  ranges, covering it), `src` (each row's source line, non-decreasing;
  a blank separator row maps to the blank source line, so a block's own
  line finds the block), `headings` (rows). `row_of_source`,
  `source_of_row`, `heading_at_or_before`. `render(src, width) ->
  Vec<Line>` for simple hosts (the Notes image layout's text runs).
- `MarkdownView`: the source, its layout and a `ViewerPane` over the
  rows (the viewer rule: motions, `/`, `V y`). Re-laid out only when
  the `(revision, width)` key moves (`set_source(text, rev)`,
  `ensure(width)`; `render` calls `ensure` with the pane's width); the
  cursor and top stay on their source lines across a re-layout.
  `follow_source_line(line)`: the cursor to that line's row, the top to
  the heading above it when it fits (the Editor's follow). `CodeCache`
  keeps highlighted fences by `(lang, code)` (256 entries), so an edit
  outside a fence highlights nothing; per layout at most 1 MiB of code is
  highlighted, a block over 256 KiB stays plain. `render(.., extra)`
  overlays a host's non-default colours (Notes' known / unknown links).
- `is_markdown_path` (`.md` `.markdown` `.mdown` `.mkd`, a bare
  `README`). **The external viewer** (`[ui] markdown_viewer`) is a
  terminal program (`mdx`, `glow -p`), so it must run on the user's
  terminal, never as a detached child of the server (no tty: it drew
  nothing while the status said `opened doc.md in mdx` - the 5.7.0
  report). `resolve_viewer(viewer, env) -> Resolved` is pure apart from
  `stat`s: the first word on `PATH` (the child env's `PATH` when it sets
  one) -> `Tty { program (resolved path), args (the other words) }`; an
  empty viewer, or one whose first word is `os_opener()` (`open -a
  Typora`, the GUI form) -> `Opener { program, args, instead_of: None }`;
  a viewer not on `PATH` -> `Opener { instead_of: Some(word) }` when the
  opener is there, else `Missing { message }` (`markdown viewer not
  found on PATH: <prog> (nor <opener>)`). `open_external(viewer, path,
  cwd, env) -> External`: `Tty` -> `External::Terminal { action:
  TabAction::SuspendAndRun { program, args + path, cwd: the file's
  directory (else `cwd`) }, name }` - the host posts the action and keeps
  `name` for `after_resume(false)` (`<name> exited with an error`; a
  clean exit says nothing); `Opener` -> `External::Detached(Launch)`: a
  worker spawns it with null stdio in its own process group and
  `apply_env`, reports `opened <file> in <opener>` / `<viewer> not found:
  opened with <opener>` through `Launch::poll`, then reaps the child;
  `Missing` -> a `Launch` whose report is the error. The Notes host
  writes its temp file before calling it (on the key press: a note is
  small).
- Tests (`markdown/tests.rs`): every construct against expected rows,
  40 vs 120 re-wrap, Rust / JSON fences highlighted, ASCII-or-box-drawing
  output, the PROBE `probe_a_megabyte_document_layout` (`#[ignore]`; 32 ms
  in release, budget 50), the view's cache and follow, `V j
  y`; `a_terminal_viewer_is_a_suspend_and_run_and_a_missing_one_errors`,
  `resolve_viewer_reads_the_child_env_path`,
  `launch_falls_back_to_the_os_opener_when_mdx_is_missing` (fake
  programs first on the child env's `PATH`).

## Markdown formatter helpers

Pure functions on `Buffer` for the four toggle commands:

- `:heading` / `:H` — cycle plain → `# ` → `## ` → `### ` → plain
- `:list` / `:L` — toggle `- ` bullet
- `:check` / `:C` — cycle plain → `- [ ] ` → `- [x] ` → plain
- `:link` / `:K` — insert `[text](url)` at cursor

Hosted on `Buffer` (not Notes) so they work in any markdown
context — commit messages, PR bodies, notes alike.
