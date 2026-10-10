# Editor pass 2 (vs LazyVim / Zed, after v3.25)

## Goal

Close the next ring of gaps a LazyVim / Zed user hits after the v3.25
daily-driver pass: git in the editor, snippets and inlay hints from the
language server, diagnostics you can read, a buffer switcher, a file
tree that can create and rename, the remaining vim staples, incremental
LSP sync with a large-file guard, colour schemes and `.editorconfig`.

## Design

- **Git in the editor** (`kludge-tab-editor/src/gutter_git.rs`): on
  open and on save (and when the file's git index changes - a
  `git diff --no-color -U0 -- <file>` on a worker, debounced 300 ms
  after an edit), signs in the gutter: `+` added, `~` changed, `_`
  deleted-below, ASCII; `]c` / `[c` next / previous hunk; `<leader> g
  s` stage hunk, `<leader> g r` reset hunk (confirm), `<leader> g p`
  preview hunk in a popup (the Git tab's diff renderer is in a tab
  crate - render the unified text in the read-only viewer), `<leader> g
  b` blame line (status line: `author  date  summary  sha`, toggled
  virtual text at line end with `<leader> g B`). Uses `git` like the
  Git tab's `cmd.rs` does (shell out, never libgit2).
- **Snippets**: completion items with `insertTextFormat = 2` are
  parsed (`$1`, `${1:placeholder}`, `$0`, `${1|a,b|}` choices, nested
  placeholders, `\$` escapes); on accept the first stop is selected
  (visual), `Tab` / `S-Tab` jump stops while a snippet session is
  active, typing replaces the selected placeholder, `$0` ends it,
  `Esc` ends it. Mirrors (same index twice) update together.
- **Inlay hints**: `textDocument/inlayHint` for the visible range,
  refreshed after edits settle (500 ms) and on scroll, drawn as dim
  virtual text (`: Type`, `name:`), toggled with `<leader> r h`; config
  `[editor] inlay_hints = true`. Servers without the capability: no
  request.
- **Diagnostics you can read**: virtual text at line end (first
  diagnostic of the line, dim, truncated to the pane) toggled with
  `<leader> r v` (`[editor] diagnostic_text = "eol" | "off"`); a float
  (`<leader> r e`, also `gl`) that shows every diagnostic on the line
  in full in a read-only viewer popup (yank works); the existing list
  and `]d` / `[d` stay.
- **Buffer picker / MRU**: `<leader> ,` opens a fuzzy picker over open
  buffers (name, path, dirty, last used first); `<leader> r m` the
  recent files of this project (last 50, persisted in the workspace
  blob), both reusing `lsp_ui.rs`'s picker.
- **File tree edits** (the `<leader> e` sidebar): `a` new file (a
  trailing `/` makes a directory), `r` rename, `d` delete (confirm;
  trash when `trash` is on PATH, else delete), `y` copy path, with the
  buffer list following a rename / delete of an open file.
- **Vim staples**: `gv`, `gi`, `g;` / `g,` (changelist, 100 entries),
  `:g/pat/cmd` and `:v` with `d`, `s`, `norm` as commands, `:norm[al]
  {keys}` over a range, `:sort[!] [u] [n]`, increment / decrement on
  `<leader> =` / `<leader> -` with counts (hex, binary, negative,
  word-boundary rules as vim), `%` on quotes (jump to the matching
  quote of a string under the cursor), `scrolloff` (`[editor] scrolloff
  = 4`), `:set cuc`, trim trailing whitespace on save (`[editor]
  trim_trailing = false`; `:set tt`), `breakindent` for soft wrap.
- **LSP sync**: `TextDocumentSyncKind::Incremental` when the server
  advertises it - send the changed range from edtui's edit (track the
  minimal changed line span per keystroke), full text otherwise; a
  **large-file guard**: files over `[editor] large_file_kb = 2048` open
  with syntax highlighting, LSP, inlay hints, git gutter and bracket
  colouring off and the modeline saying `large file (N MB): plain
  mode`; `:set lsp` re-enables per buffer.
- **Colour scheme**: `[editor] theme = "dracula" | "github-dark" |
  "github-light" | "solarized-dark" | "solarized-light" | "gruvbox-dark"
  | "<path to a .tmTheme>"` applied to syntect; the UI chrome keeps the
  terminal palette. `:colorscheme <name>` switches for the session.
  Ships only themes syntect already bundles plus the `.tmTheme` path -
  no new dependency.
- **EditorConfig**: a small in-crate parser for `.editorconfig`
  (`root`, section globs, `indent_style`, `indent_size`, `tab_width`,
  `end_of_line`, `insert_final_newline`, `trim_trailing_whitespace`,
  `charset` ignored), walking up from the file; it overrides the
  auto-detected indent and the save rules per buffer. `[editor]
  editorconfig = true`.
- **Auto comments** (`<leader> t c`): the agent documents the function
  / type under the cursor (or the visual selection): prompt = the
  selected code + the file's language + the 20 lines around it, asking
  for doc comments in the language's convention (`///` Rust, docstrings
  Python, JSDoc, Go comments) and nothing else changed; the reply is
  shown as a diff preview in a popup (the `!apply` step-preview
  renderer), `y` applies it as one undo step, `n` discards. `<leader>
  t C` does the whole file (every undocumented public item), same
  preview. Uses the shared agent registry like the search modal's Ask
  (never the chat lock); no agent configured -> status line says so.
- **Send selection**: visual `<leader> t a` attaches the selection to the
  chat input as a queued attachment (the Ask modal's `F2` path),
  `<leader> t t` writes it to the inline terminal (bracketed paste).
- Rules: no Ctrl/Alt, no bare Space, ASCII (signs and virtual text
  included), every new key in `LEADER_TREE` / which-key / `?` / Here,
  render pure (git diff, hints, blame on workers, merged in `poll`),
  per-session state, `kludge-buffer` keeps the pure parts (snippet
  parser, changelist, `:g` / `:sort` / `:norm`, increment, editorconfig
  parser) with tests beside them.

## Files

`crates/kludge-buffer/src/{snippet.rs, changelist.rs, exg.rs (:g :v :norm
:sort), number.rs (increment), editorconfig.rs, vim.rs, buffer.rs,
syntax.rs (themes)}`, `crates/kludge-lsp/src/{server.rs (incremental,
inlay hints, document highlight optional), lib.rs}`,
`crates/kludge-tab-editor/src/{lib.rs, gutter_git.rs, lsp_ui.rs,
preview.rs?, explorer sidebar}`, `crates/kludge-config`, crate guides,
`docs/guides/editor.md`, `docs/guides/keybindings.md`, `CHANGELOG.md`.

## Tests that must pass

1. Git signs from a fixture repo (added / changed / deleted hunks),
   `]c` / `[c`, stage and reset hunk change the index / worktree as
   expected, blame line text, no git -> no signs and no error.
2. Snippet parser fixtures (placeholders, choices, nesting, escapes,
   mirrors); accept -> Tab -> type -> Tab -> `$0` sequence in the
   buffer.
3. Inlay hints from a fake server render as virtual text and never
   shift the real columns (cursor placement test); toggle; a server
   without the capability sends nothing.
4. Diagnostic eol text and the float; buffer picker and MRU
   persistence; file tree create / rename / delete with an open buffer
   following.
5. Each vim staple with a fixture (`gv`, `gi`, `g;`, `:g` / `:v` with
   `d` / `s` / `norm`, `:norm`, `:sort` variants, increment on each
   number kind, `%` on quotes, scrolloff, trim on save, breakindent).
6. Incremental sync sends ranges (fake server records them) and full
   text when unsupported; the large-file guard opens a 3 MB file plain
   under 100 ms and `:set lsp` re-enables.
7. Themes switch syntect colours (a span's style differs between two
   themes); `.editorconfig` overrides indent and save rules; send
   selection reaches the chat queue / the pty.
8. Glyph guards; `no_ctrl_or_alt_in_added_keys`; the `?` modal lists
   every new key; `cargo test --workspace`; slim build.

## Measurement

Typing p99 on the 5k-line probe unchanged within noise with hints and
signs on; the git diff job never runs on the session thread (assert
through the thread name in the test); a 3 MB file opens plain under
100 ms.

## Builder brief

Implement in your worktree on branch `editor-pass-2`; one commit at the
end with the trailer `Co-Authored-By: Claude Fable 5.1
<noreply@anthropic.com>`. Read `CLAUDE.md`,
`crates/kludge-tab-editor/CLAUDE.md`, `crates/kludge-buffer/CLAUDE.md`,
`crates/kludge-lsp/CLAUDE.md`, `docs/plans/editor-daily-driver.md`
(what v3.25 did), this plan. No `cargo fmt --all`, no `git stash` /
`git checkout --` / `git restore` / `git reset` in the kludge tree
(fixture repos are yours); no live binary; no Ctrl/Alt; no bare Space;
ASCII; every `vendor/edtui` hunk tagged `KLUDGE-PATCH:`; no new
dependency (flag it if unavoidable). Gates: `cargo test --workspace
--no-fail-fast` exits 0, `cargo check --no-default-features -p
kludge-core --tests`. Report: each design item done / partial / dropped
with reason, the new key table, test counts, the measurements,
deviations, unverified.
