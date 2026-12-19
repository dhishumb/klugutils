# kludge-tab-explorer — Files tab (yazi-style)

Three-pane file explorer: parent dir · current dir · preview of the
selection (file contents for text, metadata for binary, child
listing for directories).

## Keybindings

The keys are written once, in the `HelpTable` consts at the end of
`src/lib.rs` (`FILES_TABLES`: browse, preview, filter, bookmarks, name
prompt, the two delete confirms, bulk rename, inline edit). Everything
else is derived from them: the `?` modal's Here section (`here_table`
picks the state's table) and categories, the "most used" list, the
chat's key reference and the generated `docs/guides/keys.md#files`. A
key change edits the table and the handler together and re-blesses
keys.md (`KLUDGE_BLESS=1 cargo test -p kludge-core --bin kludge
keys_md_is_current`). The user guide (`docs/guides/files.md`) is task
walkthroughs with no key tables (kludge-core `guide_scan`). Tests:
`pass_tests::help_lists_every_new_key`,
`pass_tests::the_help_is_derived_from_the_tables`.

## The listing: `all`, `entries`, sort, filter

`all: Vec<Arc<Entry>>` is `cwd` read with size and mtime
(`list_dir_full`, a stat per entry - the browsed directory only; the
parent pane and a directory preview use `list_dir` without stats) and
sorted by `sort_all`: directories first, then `SortKey` (`Name`;
`Modified` newest first; `Size` largest first; `Extension`), `S`
(`sort_rev`) reversing the second part. `entries` is what passes the
filter (`apply_filter`: `Entry::lower` contains the lowercased text);
`Arc` so a keystroke clones pointers, not names (PROBE: 10k entries,
worst 0.31 ms / mean 0.19 ms per keystroke in release). `refresh`,
`resort` and `refilter` keep the cursor on the same name when it is
still listed. The listing's bottom border is `listing_footer`
(`[size rev]  f:rs 3/40`). `[files] sort` is applied by
`config_changed` only when the value changed (`sort_config`), so a
reload keeps an `s` the user pressed. A chord's first key (`g`, `b`,
`'`) is `pending: Option<Pending>`; while it, the filter prompt, a
prompt or the bulk buffer is up the tab `captures_input`, so the second
key never reaches the shell's `q` / `i` / `~`.

## Following the disk

Same shape as the editor's disk check (`kludge-buffer/src/disk.rs`):
one stat per second, no watcher thread, nothing in `render`.
`Tab::poll` calls `check_disk`, gated by `disk_check_at` (`DISK_CHECK`
1 s; tests reset it to `None`). It stats `cwd`, its parent and the
previewed path and compares each `Stamp` (`(mtime, len)`) with the one
taken *before* the last read (`cwd_stamp` / `parent_stamp` in
`reread_listing` / `reread_parent`, `preview_stamp` in
`update_preview`). A moved `cwd` stamp runs `reread_listing` (what `R`
does minus the preview and `sizes.clear_done`: sort, filter, cursor by
name, parent pane, marks pruned) and re-previews only when the cursor's
path changed; a moved parent stamp re-reads the parent pane; a moved
preview stamp (a file, or a directory preview's directory) runs
`reload_preview`, which keeps the viewer's cursor / top / column
clamped to the new text (markdown: rendered or raw, the same source
line). **A day unused** (`Tab::shed_idle`, the memory rule) drops
`all`, `entries` and `parent_entries` (about 300 bytes per entry: 9 MiB
for a 31,000-entry parent) and keeps the cursor's name in
`listing_shed`; `restore_listing`, first in `poll`, `render` and
`handle_event`, reads both again and puts the cursor back on that name.
Marks, filter and sort stay; it skips while `edit`, `bulk` or a `prompt`
is open. Test: `shed_tests::a_day_idle_shed_drops_the_listings_and_they_come_back`.
Held - stamps left old, so the first check after catches up -
while `edit`, `bulk` or a `prompt` is open; the preview alone waits
while the focused viewer is mid-key or selecting (`preview_held`). A
shed preview is left to the next render. `R` is `refresh` =
`reread_listing` + `sizes.clear_done` + `update_preview`; it also sets
`disk_check_at` to now (everything was just read), so a fresh tab owes
no redraw for a second - kludge-core's `git_results_merge_on_loop_ticks_*`
baseline relies on that while `$TMPDIR` (its parent pane) churns. PROBE (2000
entries, release): unchanged 4.8 us per due poll, a refresh 4.8 ms.
Tests (`pass_tests`): `the_listing_follows_files_added_and_removed`,
`the_preview_follows_its_file`, `an_unchanged_directory_costs_no_re_read`
(`listing_reads` / `preview_reads`, test-only counters),
`the_inline_edit_and_a_prompt_hold_the_listing`,
`capital_r_rereads_by_hand`, `probe_disk_check_2000_entries`
(`#[ignore]`).

## Marks, trash, bulk rename

Every bulk op takes the marks, else the cursor entry
(`collect_for_clipboard`): yank / cut, `dd` / `D`
(`Prompt::DeleteConfirm(Vec<PathBuf>)`, footer `trash  3 items ?
(y/n)`), `X` (`Prompt::PermanentConfirm`: deleted only on `yes` +
Enter), `r`, `z`. `remove_all` trashes (`[files] trash`, `trash_on`)
or deletes and reports the count. `trash.rs`: `Trash { kind, home,
data_home, use_command }` - `TrashKind::MacOs` (`~/.Trash/<name>`,
`name 1.ext` when taken; the `trash` command when on `PATH` and
`use_command`) and `TrashKind::Xdg` (`files/<name>` +
`info/<name>.trashinfo`, `Path=` percent-encoded, `DeletionDate=` in
UTC); both layouts are tested on every OS under a temp HOME
(`set_trash`). `bulk.rs`: `buffer_text` (one name per line) in a
`Buffer::scratch_host_persisted` shown in the preview pane (`bulk:
Option<BulkRename>`); `:wq` -> `plan` refuses a changed line count (no
deletes from rename), an empty or non-plain name, a duplicate, or an
existing path that is not itself being renamed - the buffer stays open
with the reason on its status; else `apply` moves in two phases through
temporary names (swaps work). Here: `FILES_BULK`.

## Bookmarks, sizes, symlinks

`bookmarks.rs`: the KV table `files/bookmarks` (key: the letter, value:
the path), through `with_store(kv)` (kludge-core passes `Services::kv`;
without it they last the session). Reads and writes run on
`kludge-bookmark-*` threads; a process-wide `generation()` moves on
each write and `Bookmarks::poll` (from `Tab::poll`) re-reads when it
did, so another session's `b` lands within a poll. `sizes.rs`: `z`
starts one `kludge-files-size` walker per path (no symlink following)
with a running `AtomicU64`; `poll` redraws while one runs and once when
it ends; `Esc` (`Sizes::cancel`) stops them and drops the partial
totals (`hold` is the test hook that keeps a walk running). Symlinks:
`Entry::link` (`read_link`), `is_dir` follows the link; a row gets `@`
after the name, `render_preview` titles ` -> <target> |`, and `L`
(`follow_link`) goes into the target directory or to the target file.

Tests (`pass_tests`): `marked_dd_trashes_all_and_lists_the_count`,
`capital_x_deletes_for_good_after_typing_yes`,
`bulk_rename_applies_and_refuses_collisions_and_deleted_lines`,
`f_filters_the_listing_live`,
`sort_cycles_reverses_and_starts_from_the_config`,
`bookmarks_persist_across_two_sessions` (two tabs over one in-memory
KV), `dash_home_and_repo_root`,
`z_counts_sizes_on_a_worker_and_esc_cancels`,
`symlinks_show_at_and_target_and_l_follows`, `help_lists_every_new_key`,
`dot_toggles_hidden_with_a_status_and_title_marker`,
`probe_filter_10k_entries`; `trash::tests`, `bulk::tests`; the glyph
guard's `files:filter`, `files:bookmarks`, `files:delete-forever`,
`files:trash-prompt`, `files:bulk-rename`.

## The preview is a vim viewer (`]`)

The root `CLAUDE.md` rule: a text file's preview is a
`kludge_buffer::json_view::ViewerPane` (`Preview::Text(TextPreview {
pane, segs })` - the truncated text, plus each line's syntect colours as
byte ranges, made once per file in `update_preview`; the painter
overlays the cursor cell and the selection on them). It no longer wraps:
long lines scroll sideways with the cursor. `]` focuses it
(`preview_focus`; only a text preview); then every key is the viewer's
(`preview_key`): motions, counts, `v` / `V` + `y`, `yy`, `Y`, `/` `?`
`n` `N`, folds don't apply; yanks go to the editor's `Registers`
(`regs`: unnamed = the system clipboard, `"a` a register; tests
`set_registers(Registers::in_memory())`). `[`, `h` at column 0 and
`Esc` (nothing to drop) go back to the listing; the edit keys are inert.
While focused the tab claims digits and `?` (`claims_digit_key` /
`claims_help_key`), and `captures_input` while a `/` query is typed.
The pane's border lights up and its title reads ` preview  L3/40
read-only `. Here: `FILES_PREVIEW`. Test:
`the_preview_is_a_vim_viewer` (plan test 7); the glyph guard's
`files:preview-visual`.

## Markdown preview

A markdown file (`kludge_buffer::markdown::is_markdown_path`: `.md`,
`.markdown`, a bare `README`) previews **rendered**: `TextPreview::markdown`
keeps the whole file (under the 256 KiB cap - no 500-line cut) in a
`MarkdownView` (`md`), laid out at the first frame to the pane's inner
width (`render_preview` calls `ensure` before the title, so `L1/N`
counts rendered rows) and re-laid out on a resize; the title adds
` rendered` / ` raw`. In the focused preview `r` flips `raw`: the raw
`ViewerPane` (`pane`), whose syntect colours are made on the first `r`
(`toggle_raw`). `front()` / `front_mut()` is whichever is shown, so the
viewer keys, `captures_input` and the title follow it. `O` (browse or
the focused preview) runs `open_external`: a markdown file in `[ui]
markdown_viewer` (`config_changed`; kludge-core seeds it at session
start), anything else in the OS opener, through
`markdown::open_external` with `ctx.child_env()`: a terminal viewer is
posted as `TabAction::SuspendAndRun` (cwd: the file's directory;
`viewer_running` keeps its name, `after_resume(false)` says `<name>
exited with an error`, then the listing is re-read as after `e`); the
opener runs detached on a worker and `poll` puts its report on the
status line. Here: `r` and `O` in
`FILES_PREVIEW`, `O` in `FILES_BROWSE`. Tests
(`md_preview_tests`): `markdown_renders_r_toggles_raw_and_v_j_y_yanks_rendered_rows`,
`capital_o_launches_the_viewer_or_the_os_opener` (a fake viewer: the
`SuspendAndRun` and the resume status; a fake `open` / `xdg-open` first
on the child env's `PATH`, detached; a missing viewer), `probe_a_5k_line_markdown_preview` (PROBE: 8 ms in release);
the glyph guard's `files:md-preview` / `files:md-raw`.

## Inline preview-edit (`I`)

Pressing `I` on a text file drops the preview pane into a modal
editor. This used to be the default Enter behaviour but `Enter` /
`l` / `→` now promote to the kludge Editor tab — most users wanted
that as the primary path. The Editor tab's explorer sidebar
auto-retargets to the opened file's parent directory so navigating
sibling files without leaving the editor works.

While `I`-style inline editing is active the tab "captures input":
global shortcuts (`q`, `i`, `Tab`, `1`..`9`) are all forwarded to
the editor. Leave it with `:q` or `Esc` (`:wq` / `ZZ` to save, `:q!` /
`ZQ` to discard); then the digits work again. `Esc` closes only from
normal mode with nothing pending — from insert/visual it returns to
normal, after `d` / `g` / `Z` it cancels the chord, and it clears a
`:` or `/` prompt first — and only when `:q` would (`Buffer::
has_unsaved_changes`, which counts another session's unsaved work in
the shared document: the inline edit `sync_shared`s before each key and
in `poll`). Dirty, it stays open with `unsaved changes | :wq to save,
:q! to discard`. `F1` / `F3` / `F4` still fire
from inside it. (There are no Alt escapes — AeroSpace owns Alt.)
Its LSP answers drain in `Tab::poll` (`poll_edit_lsp`: `refresh_lsp`
and `poll_lsp_requests`), never in `render` (5.13): `gd` / `gD` / `gy`
in this file move the cursor, into another file post
`TabAction::OpenAt` (the Editor opens it there); a list answer (`gr`,
symbols) and `gf` / `gx` say to use the Editor tab.

Its keys are `FILES_EDIT` (`:w`, `:wq` / `:x` / `ZZ`, `:q`, `:q!` /
`ZQ`, `:open`, `:e <path>`).

`$EDITOR` resolution prefers `$VISUAL`, falls back to `$EDITOR`,
then `vi`. The child runs with cwd set to the file's parent
directory so editors like nvim/helix detect the project root from
there. While the child runs, the TUI suspends (alternate screen +
raw mode released); on return the file listing is re-read.

## Fuzzy grep (`/`)

`/` uses the `TabAction::FzfSelect` machinery: the app suspends the
TUI, runs `<producer> | fzf` with fzf attached to /dev/tty for its UI,
captures fzf's stdout as the selection, then routes it back to the tab
via `Tab::fzf_selected` (`pending_grep`). The Files tab parses
`path:line:col:text`, then `cd`s to the file's parent and selects it.
The old `f` fzf file jump is gone (`f` is the filter; `<leader> f` /
`F3` is the project-wide finder).

External binaries (all assumed on `$PATH`):

- `fzf` — required
- `rg` (preferred) or `grep` — text producer for `/`

If `fzf` itself is missing the suspend just no-ops; the app keeps
running.

## The `?` Here section

`ExplorerTab::here` picks the state's table - browse (`FILES_BROWSE`),
the inline editor (`FILES_EDIT`), the bulk rename buffer
(`FILES_BULK`), a create / rename prompt (`FILES_PROMPT`), the trash
confirm (`FILES_CONFIRM`), the typed permanent delete
(`FILES_PERMANENT`), the filter prompt (`FILES_FILTER`), the bookmark
list (`FILES_BOOKMARKS`), the focused preview (`FILES_PREVIEW`) - and
`Tab::here_table` hands it to the shell; `hint_row` / `help_here` /
`help_sections` / `hints` are the trait's derived defaults (titled
`Here: <state>`). The glyph guard asserts `Here: browse` on its `help`
screen.
