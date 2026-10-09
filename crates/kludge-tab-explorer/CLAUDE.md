# kludge-tab-explorer — Files tab (yazi-style)

Three-pane file explorer: parent dir · current dir · preview of the
selection (file contents for text, metadata for binary, child
listing for directories).

## Keybindings

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `j` / `↓`      | Cursor down                             |
| `k` / `↑`      | Cursor up                               |
| `h` / `←`      | Up to parent directory                  |
| `l` / `→` / `⏎`| Enter directory, or open file in the **kludge Editor tab** |
| `g` / `Home`   | Top of listing                          |
| `G` / `End`    | Bottom of listing                       |
| `.`            | Toggle hidden files                     |
| `R`            | Re-read directory                       |
| `E`            | Alias for `Enter` — open in kludge Editor tab |
| `I`            | Open *inline* preview-edit (yazi-style three-pane edit, in this tab) |
| `e`            | Open highlighted file in `$EDITOR` (your nvim / vim / etc.) |
| `o`            | Open in OS default app (PDF, MS docs, …)|
| `O`            | A markdown file: open it in `[ui] markdown_viewer` (default `mdx`; missing or empty: the OS opener) |
| `Y`            | Copy highlighted path to system clipboard|
| `f`            | Fuzzy-find files under cwd via `fzf`    |
| `/`            | Fuzzy-grep text under cwd via `fzf`     |
| `m`            | Toggle the mark on the entry (and step down) - was `Space`, which is only the leader now |
| `M`            | Mark every entry here; again unmarks them |
| `u`            | Clear every mark                        |
| `y`            | Yank (copy) the marked entries, or the highlighted one |
| `x`            | Cut highlighted entry                   |
| `p`            | Paste yanked / cut entry into cwd       |
| `a`            | Add file (or dir if name ends with `/`) |
| `r`            | Rename highlighted entry                |
| `dd`           | Delete highlighted entry (with confirm) |
| `]`            | Focus the preview (a text file): a read-only vim viewer |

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
read-only `. Here: `FILES_PREVIEW_HERE`. Test:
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
`markdown::launch_external` with `ctx.child_env()` on a worker; `poll`
puts its report on the status line. Here: `r` and `O` in
`FILES_PREVIEW_HERE`, `O` in `FILES_BROWSE_HERE`. Tests
(`md_preview_tests`): `markdown_renders_r_toggles_raw_and_v_j_y_yanks_rendered_rows`,
`capital_o_launches_the_viewer_or_the_os_opener` (a fake viewer and a
fake `open` / `xdg-open` first on the child env's `PATH`; a missing
viewer), `probe_a_5k_line_markdown_preview` (PROBE: 8 ms in release);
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

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| vim motions    | `h j k l w b 0 $ gg G`, counts, operators, text objects, `.` — the shared `kludge-buffer` grammar (no folding here) |
| `i` / `a` / `o`| Enter insert mode                       |
| `Esc`          | Insert/visual → normal; in normal mode, close if clean (as `:q`), else warn |
| `:w`           | Write file                              |
| `:q`           | Quit editor (refuses if dirty)          |
| `:q!`          | Quit, discard changes                   |
| `:wq` / `:x`   | Write + quit                            |
| `:open`        | Save (if dirty), then hand off to `$EDITOR` and quit |
| `ZZ`           | Write + quit                            |
| `ZQ`           | Quit, discard changes                   |

`$EDITOR` resolution prefers `$VISUAL`, falls back to `$EDITOR`,
then `vi`. The child runs with cwd set to the file's parent
directory so editors like nvim/helix detect the project root from
there. While the child runs, the TUI suspends (alternate screen +
raw mode released); on return the file listing is re-read.

## Fuzzy search (`f` and `/`)

Both keys use the same `TabAction::FzfSelect` machinery: the app
suspends the TUI, runs `<producer> | fzf` with fzf attached to
/dev/tty for its UI, captures fzf's stdout as the selection, then
routes it back to the tab via `Tab::fzf_selected`. The Files tab
parses the selection (path for `f`, `path:line:col:text` for `/`),
then `cd`s to the file's parent and selects it — the preview pane
on the right updates automatically.

External binaries (all assumed on `$PATH`):

- `fzf` — required for both keys
- `fd` (preferred) or `find` — file-name producer for `f`
- `rg` (preferred) or `grep` — text producer for `/`

If `fzf` itself is missing the suspend just no-ops; the app keeps
running.

## The `?` Here section

`ExplorerTab::here` per state - browse (`FILES_BROWSE_HERE`), the inline
editor (`FILES_EDIT_HERE`), a create / rename prompt
(`FILES_PROMPT_HERE`), the delete confirm (`FILES_CONFIRM_HERE`) - feeds
`hint_row` and `help_here` (titled `Here: <state>`; the tab
is named Explorer in the bar). The glyph guard asserts `Here:
browse` on its `help` screen.
