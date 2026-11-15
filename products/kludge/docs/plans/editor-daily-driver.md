# Editor daily-driver pass

## Goal

Close the gaps that send a LazyVim / Zed user back to those editors
within an hour: indentation and pairs on insert, comment / surround /
substitute, the missing LSP requests, and vim's navigation memory
(jump list, marks, registers, macros, visual block).

## Design

- **Auto-indent on Enter** (`kludge-buffer`, insert-mode `Enter` before
  edtui sees it): copy the current line's leading whitespace; add one
  indent level after a line ending in `{ ( [ :` (the last for Python /
  YAML) when the next char is not a closer; when the cursor sits
  between `{}` / `()` / `[]`, produce the three-line form with the
  closer on its own line. Indent unit = the buffer's detected unit
  (`indent_width`, tab vs spaces - already detected). `o` / `O` in
  normal mode use the same rule. Off switch `[editor] auto_indent`.
- **Auto-pairs** (insert mode): typing `( [ { " ' \`` inserts the pair
  when the next char is whitespace / closer / EOL; typing the closer
  over its auto-inserted twin steps over it; Backspace between an empty
  pair removes both; `'` is skipped after a word char (apostrophes) and
  in languages where it is an identifier char (Rust lifetimes: skip
  `'` for `.rs`). Off switch `[editor] auto_pairs`. No pairs in
  Markdown prose except backticks.
- **Comment toggle** `gcc` (line, count) and `gc` + motion / visual:
  per-language line comment from a table keyed by syntect's scope
  (`//` `#` `--` `;` `%`, with `<!-- -->` / `/* */` block fallback for
  HTML / CSS). Toggle = if every non-blank line in the range is
  commented, uncomment; else comment at the minimum indent.
- **Surround** (`vim-surround` grammar, added to `vim.rs`): `ys{motion}{char}`,
  `yss{char}`, `cs{old}{new}`, `ds{char}`, visual `S{char}`; pairs
  `( ) [ ] { } < > " ' \`` and `t` for tags (`cst<div>`), opening char
  = padded, closing = tight, as vim-surround does.
- **Text objects**: add `ip` / `ap` (paragraph), `it` / `at` (XML / HTML
  tag), `ia` / `aa` (function argument, comma-split within the
  enclosing `()`), `i<` / `a<`, and `` i` ``; all usable with `d c y v`
  and the new `gc` / surround.
- **Substitute**: `:s/pat/rep/[g][c][i]`, `:%s`, `:'<,'>s`, `:N,Ms`;
  `regex` crate (in tree); `&` / `\1` captures; `c` asks `y/n/a/q/l`
  per match in the modeline. `:g/pat/d` is out of scope.
- **Project-wide replace** in the search modal's Text mode: `R` opens a
  replacement line; the result list becomes a preview (old -> new per
  hit, `Space` to exclude a hit); `Enter` applies through the
  `SharedDocs` store (open buffers update, unopened files written),
  with a summary `N files, M replacements` and a single undo per buffer.
- **LSP** (`kludge-lsp` + editor): `textDocument/rename` (`<leader> r n`:
  prompt prefilled with the symbol; applies a `WorkspaceEdit` across
  files through `SharedDocs`, unopened files written), `references`
  (`<leader> r r` / `gr`: a picker list -> `Enter` jumps), `formatting`
  (`<leader> r f`; `[editor] format_on_save = true|false|["rs","py"]`),
  `documentSymbol` (`<leader> r s`: outline picker with fuzzy filter),
  `workspaceSymbol` (`<leader> r S`), diagnostics list
  (`<leader> r d`: all buffers' diagnostics, `Enter` jumps) plus `]d` /
  `[d` next / previous in the buffer. Each request is a worker call
  merged in `poll` (no blocking in render). Servers without a capability
  get a one-line status, not an error.
- **Jump list**: per buffer-set, 100 entries; pushed by `G`, `gg`, `/`
  `n` `N`, `*` `#`, `%`, `]d`, go-to-def, references jump, `:N`;
  `<leader> o` / `<leader> i` walk it (no Ctrl). `''` / ``` `` ```
  return to the previous position.
- **Marks**: `m{a-z}` buffer-local, `m{A-Z}` global (file + position,
  persisted in the auto-workspace), `'x` line / `` `x `` exact.
- **Registers**: `"{a-z}` named (`"A` appends), `"0` last yank, `"_`
  blackhole, `"+` / `"*` clipboard (the default stays the clipboard so
  today's behaviour is unchanged); `:reg` lists them.
- **Macros**: `q{a-z}` records keystrokes into the register, `q` stops,
  `@{a}` replays with count, `@@` repeats; recording shows `recording @a`
  in the modeline.
- **Visual block**: `<leader> v` enters block mode (no Ctrl-v); `I` / `A`
  insert on every line of the block, `d` / `c` / `y` act on the
  rectangle, `$` extends to each line's end. Implemented in
  `kludge-buffer` over edtui's selection (a `KLUDGE-PATCH` if edtui's
  selection type cannot represent a rectangle - tag every hunk).
- Rules held: no Ctrl / Alt keys (`no_ctrl_or_alt_in_added_keys`), ASCII
  chrome, keys reported through `Tab::which_key` + Here tables, every
  new leader chord in `LEADER_TREE` and the `?` modal.

## Files

`crates/kludge-buffer/src/{buffer,vim,indent,pairs,comment,surround,
textobj,substitute,registers,marks,jumps,macros,block}.rs` (new files
as listed), `vendor/edtui` (`KLUDGE-PATCH` hunks only where the
selection / cursor model needs it), `crates/kludge-lsp/src/{server,
lib}.rs`, `crates/kludge-tab-editor/src/lib.rs` (+ new `lsp_ui.rs` for
the pickers), `crates/kludge-core/src/search/{grep,render}.rs`
(replace), `crates/kludge-config` (`auto_indent`, `auto_pairs`,
`format_on_save`), crate `CLAUDE.md`s, `docs/guides/editor.md`,
`docs/guides/keybindings.md`, `CHANGELOG.md`.

## Tests that must pass

1. Indent: Enter after `fn f() {` gives one indent; between `{}` gives
   three lines; after a Python `:`; tab-indented file keeps tabs;
   `o` / `O` follow; off switch honoured.
2. Pairs: each pair inserts / steps over / backspaces; `'` after a word
   char does not pair; Rust `'a` does not pair; Markdown only backticks.
3. `gcc` / `gc3j` / visual `gc` on Rust, Python, TOML, Lua, HTML;
   toggle semantics on mixed ranges; indentation preserved.
4. Surround: `ysiw)`, `ysiw(`, `cs"'`, `ds(`, `cst<p>`, visual `S"`,
   with undo as one step each.
5. Text objects: `dip`, `cit` on nested tags, `daa` on the middle
   argument, `` yi` ``.
6. `:s` forms incl. `c` prompting and captures; `:%s` on a 10k-line
   buffer under 50 ms.
7. Project replace: preview excludes a hit, applies to an open dirty
   buffer and an unopened file, undo per buffer.
8. LSP: fake server answers rename (two files, one unopened) /
   references / formatting / symbols; diagnostics list jumps; `]d`
   wraps; a server without the capability yields the status line.
   `format_on_save` list filter.
9. Jump list push / walk; marks local and global (global survives a
   workspace reload); registers named / append / `"0` / blackhole /
   `:reg` output; macro record / replay with count; visual block `I`,
   `A`, `d`, `$`.
10. Glyph guards; `no_ctrl_or_alt_in_added_keys`; `?` modal lists every
    new key; `cargo test --workspace`; slim build.

## Measurement

Keystroke-to-render on a 5k-line Rust file unchanged within noise (the
existing p99 probe in kludge-buffer); no new per-render work (pairs /
indent run only on insert). `cargo test` wall time within +10%.

## Builder brief

Implement the Design in full, in your worktree, on branch
`editor-daily-driver`; commit once at the end (trailer `Co-Authored-By:
Claude Fable 5.1 <noreply@anthropic.com>`), no other commits. Read
`CLAUDE.md`, `crates/kludge-buffer/CLAUDE.md`,
`crates/kludge-tab-editor/CLAUDE.md`, `crates/kludge-lsp/CLAUDE.md`,
this plan. Do not run `cargo fmt --all`, `git stash`, `git checkout
--`, `git restore`, `git reset`. No live binary. No network in tests.
Every hunk in `vendor/edtui` is tagged `KLUDGE-PATCH:` and listed in
`crates/kludge-buffer/CLAUDE.md`. Report: each design item done /
partial / dropped with reason, the new key table, test counts, the
perf probe numbers, deviations, unverified.
