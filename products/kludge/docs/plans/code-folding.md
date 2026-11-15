# Code folding and everyday vim motions

## Goal

1. **Folding:** fold and unfold code blocks in the Editor tab with vim's `z` keys (`za` `zo` `zc` `zR` `zM`). A closed fold shows as one line; the cursor and `j`/`k` step over it; searching, jumping or editing into a fold opens it.
2. **Vim motions:** fill in the everyday vim keys edtui lacks (counts, `f`/`t`, operator + motion, `.` repeat, `*`, indent, …), using no `Ctrl` or `Alt` keys at all, because zellij owns Ctrl and AeroSpace owns Alt.

Both live in the kludge buffer shared by every vim-style text box, so the Git, Notes and PR editors get the motions too. Folding stays Editor-only.

## Design

### Part A — folding

- **Patch edtui in-tree; don't fake folding around it.**
  - Why: edtui 0.11.3 draws every row from `viewport.y` down with no skip (`view.rs` render loop). Its viewport maths (`update_viewport_vertical`, `…_wrap`, `scroll_down`) assumes rows are contiguous, and its own motions move one document row at a time.
  - The alternatives are worse:
    - rendering a throwaway state with folded lines removed would copy the text each frame and break mouse, cursor and highlight coordinates;
    - snapping the cursor after the fact still leaves the viewport maths wrong.
  - So: copy edtui 0.11.3 into `vendor/edtui/` (MIT; keep its LICENSE) and point `[patch.crates-io] edtui = { path = "vendor/edtui" }` at it. Everything stays in this repo, so the "no cross-repo path deps" rule holds.
  - The patch is small and additive:
    1. `EditorState` gets `pub hidden: HiddenRows`, a sorted, disjoint `Vec<Range<usize>>` of document rows not to draw, with `is_hidden(row)` and `next_visible(row, dir)`.
    2. The render loop skips hidden rows, and the gutter and cursor-position code skips them the same way.
    3. `update_viewport_vertical`, `update_viewport_vertical_wrap` / `scroll_down` and `update_num_rows` count *visible* rows.
    4. edtui's vertical motions (`j`/`k`/Down/Up, and anything else that steps by row) step to `next_visible`.
  - Changing nothing else is what makes the next edtui upgrade a small rebase. Put a `KLUDGE-PATCH:` comment on every hunk.

- **Fold state is per view and lives on kludge's `Buffer`, not in edtui.**
  - `Buffer` owns `folds: FoldState { ranges: Vec<FoldRange>, closed: BTreeSet<usize> }`, where `FoldRange { start, end }` is inclusive and the header row `start` stays visible.
  - Every change recomputes `editor.hidden` from the closed folds: for each outermost closed fold, `start+1..=end`.
  - Why: the text is shared between sessions through `SharedDocs`, but which blocks are folded is a per-terminal view choice, like the cursor. That's the "for whom?" rule. edtui only needs to know which rows to hide.

- **Where fold ranges come from, in order:**
  1. **LSP `textDocument/foldingRange`**, when the server advertises it (rust-analyzer, pyright, typescript-language-server and gopls all do).
     - Add `request_folding_ranges()` to `kludge-lsp`, following `request_hover`.
     - Request it on open and debounced after edits (500 ms), and drain it in `Tab::poll`, never in `render`.
     - Skip `kind = imports`/`comment` ranges shorter than 2 lines.
  2. **Indent-based fallback** (vim `foldmethod=indent`). A pure `indent_folds(lines, tab_width) -> Vec<FoldRange>`:
     - a line starts a fold when the next non-blank line is indented deeper;
     - the fold ends at the last line before indentation returns to its level or shallower;
     - blank lines belong to the enclosing block.
     - This covers YAML, Python without an LSP, and most other languages.
  3. **Markdown headings.** For `md`, a heading folds everything until the next heading of the same or a higher level. It's cheap, and Notes and READMEs benefit most.
  - The source is shown in the modeline (`fold:lsp` / `fold:indent` / `fold:md`) so it isn't a mystery.
  - Why: LSP ranges are exact but not always there; the indent and Markdown fallbacks mean `za` always does something.

- **Recompute ranges only when the text changes.**
  - Indent and Markdown ranges are recomputed from the first changed row. Reuse the dirty signal the `SyntaxCache` already consumes (`decor_dirty`). A full pass is O(lines) and runs at most once per edit, never per render or per cursor move.
  - Expose a `fold_computes()` counter, as `syntax_parses()` does.

- **Closed folds survive edits.**
  - Closed folds are keyed by header row. When an edit changes the line count, shift closed headers below the edit by the delta; then, after recomputing, keep a header only if a range still starts there.
  - Any edit whose rows touch a closed fold opens that fold first. That includes typing on its header, `dd` on it, a paste, and a remote session's change arriving through `sync_shared`.
  - Why: vim deletes a whole fold with `dd`, but the bug that surprises people is an edit landing on text they can't see. Opening first is safe and predictable. Whole-fold operators are a later change.

- **Keys**, all normal mode. They're handled in `kludge-buffer` before edtui, next to the existing `Z` chord (`buffer.rs` ~739); edtui binds nothing on `z`.

  | Key | Does |
  |---|---|
  | `za` | toggle the innermost fold containing the cursor |
  | `zo` / `zc` | open / close it |
  | `zR` / `zM` | open all / close all |
  | `zj` / `zk` | move to the start of the next fold / the end of the previous one |

  - `z` then anything else cancels the chord, and `Esc` cancels too. `has_pending_input()` must report a pending `z` so the Esc-to-close path doesn't fire.
  - Tell the which-key sheet about the `z` level through `Tab::which_key`, as the editor's other chords do.
  - No Alt or Ctrl.

- **Automatic opening.** Opening a fold runs the same `open_containing(row)` wherever the cursor lands inside one:
  - search (`/`, `n`, `N`);
  - `:N`;
  - go-to-definition;
  - `OpenAt` from workspace search;
  - a diagnostic jump;
  - DAP stop lines.

  This happens after the move, in one place, so each jump site doesn't have to remember it.

- **Rendering.**
  - The header row draws its text, then a dim `  ··· N lines` tail, drawn by the glyph post-pass. The ScreenMap already knows row ends.
  - kludge's own gutter shows `▸` on a closed header and `▾` on an open one in the column left of the line numbers. This is on by default, and `[editor] fold_gutter = false` turns it off.
  - `ScreenMap::build` and the decoration passes must skip hidden rows exactly as the patched edtui does. Extend the `screen_map_matches_edtui_*` tests with a fixture that has a closed fold, so a drift fails loudly.

- **Not in this change:**
  - persisting folds in workspaces or the session blob;
  - whole-fold operators;
  - `zf` manual folds;
  - folding in the Git / Notes / PR inline editors. Their `RenderOpts::default()` path must stay pixel-identical, and `host_render_matches_pre_decorations_snapshot` pins it.

### Part B — everyday vim motions

- **What gets added.** This is the set that covers most daily editing. Everything is a bare key or a sequence of bare keys, with no Ctrl and no Alt:

  | Group | Keys |
  |---|---|
  | Counts | a `{n}` prefix on any motion or operator (`5j`, `3w`, `2dd`, `4x`, `3>>`, `10G`). `{n}G` / `{n}gg` go to line n. |
  | Find in line | `f` `t` `F` `T` + char, then `;` / `,` repeat and reverse. Also an operator target (`dt)`, `cf,`). |
  | WORD motions | `W` `B` `E`, `ge` |
  | Screen | `H` `M` `L` (top, middle, bottom of screen); `zz` `zt` `zb` (scroll cursor to centre, top, bottom), sharing the `z` chord with folding |
  | Operators | `d` / `c` / `y` + any motion above (`dw` `de` `db` `d$` `d0` `dG` `dgg` `dj` `dk` `dt)` …); doubled forms `cc`; `C` = `c$`, `s` = `cl`, `S` = `cc`, `Y` = `yy` |
  | Text objects | `i` / `a` with `w` `W` `"` `'` `` ` `` `(` `)` `b` `{` `}` `B` `[` `]` `<` `>`, for `d` / `c` / `y` and in visual mode. Today only `ci…` and visual `i…` exist. |
  | Repeat | `.` repeats the last change, including its count and any inserted text |
  | Search word | `*` / `#` search the word under the cursor forward / backward, and `n` / `N` continue |
  | Indent | `>>` / `<<` (with count); visual `>` / `<`. The width is the buffer's indent unit (`tab_width`, spaces unless the file uses tabs). |
  | Small edits | `r{c}` replace a char; `~` toggle case (with count); `P` paste before; `gJ` join without a space |
  | Redo without Ctrl | `U` = redo, as in Helix. vim's rarely used line-undo `U` is dropped, and `Ctrl+R` stays for anyone whose multiplexer passes it through. |

- **Not in this change:** marks, named registers, macros (`q`), `gu` / `gU`, the `:s` substitute command, jumplists, and half-page scrolling. Half-page scrolling in vim is Ctrl-only; `PgUp` / `PgDn` and `zz` cover it.

- **Collisions checked:**
  - kludge's own normal-mode keys are `K` (hover, same meaning as vim), `:`, `Z` (`ZZ` / `ZQ`), `z` (folding, Part A) and the leader chords. The leader chords only fire after the leader key, which is `Space` by default.
  - None of the new keys shadow these.
  - The builder must re-run `grep -rn "Char('" crates/kludge-tab-editor/src crates/kludge-buffer/src` and confirm there are none. That covers the Files tab, which calls the buffer too.

- **Where it's implemented:**
  - **New edtui primitives go in the vendored edtui copy from Part A**, as new `Action` variants in one new file, `vendor/edtui/src/actions/kludge.rs`, plus their key registrations, marked `KLUDGE-PATCH: motions`. These are the find-char, WORD, `ge`, `H` `M` `L`, the operator + motion combinations, `a…` / extra `i…` objects, `r`, `~`, `P`, `gJ`, `>>` / `<<`, `*` / `#`, and `U`.
    - Why: edtui's `Action` enum has no hook for a custom action. Inside edtui, a new action gets undo snapshots, the yank register, the clipboard and selection handling for free. Keeping them in their own file keeps an edtui upgrade to a rebase of the registrations only.
  - **Counts and `.` live in kludge-buffer**, at the key level, before edtui:
    - A count parser collects digits (a leading `0` stays a motion) and replays the next complete command N times inside one undo group. `{n}G` / `{n}gg` become "go to line n".
    - `.` records the key sequence of the last completed change, from the key that started it through the return to normal mode, including typed text, and replays it; `3.` overrides the count.
    - Both are pure state machines with unit tests. They reuse the chord-pending detection added for Esc-to-close, so a pending count or operator also counts as "pending" there.

- **Folds and motions together:**
  - Counted `j` / `k` step over closed folds, each fold counting as one line.
  - An operator whose range crosses a closed fold opens it first, which is the Part A rule for edits.
  - `*` / `n` landing inside a fold opens it.

- **Docs:**
  - A "Vim motions" table in `crates/kludge-tab-editor/CLAUDE.md`, and help rows (`help_sections`) grouped as in the table above.
  - A note in the root `CLAUDE.md` Global keybindings intro that vim's Ctrl keys (`Ctrl+R`, `Ctrl+D` / `Ctrl+U`) have bare-key equivalents (`U`, `PgDn` / `PgUp`).

## Files

- `vendor/edtui/` (new): edtui 0.11.3 source, its LICENSE, and the `KLUDGE-PATCH` hunks in `src/state.rs`, `src/state/view.rs`, `src/view.rs` and the vertical-motion actions.
- Root `Cargo.toml`: `[patch.crates-io]`.
- `crates/kludge-buffer/src/folds.rs` (new): `FoldRange`, `FoldState`, `indent_folds`, `markdown_folds`, edit shifting, `open_containing`, and the hidden-row derivation.
- `crates/kludge-buffer/src/buffer.rs`: the `z` chord, the fold field, auto-open hooks, recompute on the dirty signal, `fold_computes()`, `has_pending_input` covering `z`.
- `crates/kludge-buffer/src/decorations.rs`: ScreenMap, the post-pass fold tail, and the gutter marker hook.
- `crates/kludge-lsp/src/lib.rs` and `server.rs`: `request_folding_ranges`, the response channel, and the capability check.
- `crates/kludge-tab-editor/src/lib.rs`: drain folding responses in `poll`, the gutter marker, which-key `z` level, help rows, and the modeline fold source.
- `crates/kludge-config/src/lib.rs`: `[editor] fold_gutter`, plus `DEFAULT_TOML`.
- `crates/kludge-tab-editor/CLAUDE.md`, `crates/kludge-buffer/CLAUDE.md` (a section on the vendored edtui patch and how to rebase it), root `CLAUDE.md` (the vendored-dependency rule, in the tech stack table).
- Part B:
  - `vendor/edtui/src/actions/kludge.rs` (new) and edtui's key registrations.
  - `crates/kludge-buffer/src/vim.rs` (new): the count parser and the `.` recorder and replayer.
  - `crates/kludge-buffer/src/buffer.rs`: wiring, and pending detection covering counts and operators.
  - `crates/kludge-tab-editor/src/lib.rs`: help rows.

## Tests that must pass

Gates: `cargo test --workspace`, `cargo check --no-default-features -p kludge-core`, and clippy clean on touched lines.

New tests:

1. **`indent_folds`:** Python with a nested `def` inside a `class` gives two ranges, with blank lines inside kept; a file with no indentation gives none; tabs count at `tab_width`.
2. **`markdown_folds`:** `#`/`##`/`##`/`#` gives the right nesting and ends; a fenced code block containing `# not a heading` isn't a heading.
3. **Patched edtui rendering:** with rows 3–7 hidden, the frame shows row 2 then row 8 on consecutive screen rows, and the line numbers match.
4. **Patched edtui viewport:** on a 100-line file with a 50-row fold closed, `G` then `gg` keeps the cursor on screen both with and without wrap.
5. **Patched edtui motion:** `j` on a closed header lands on the first row after the fold; `k` from there lands back on the header.
6. **Keys:** `za` closes then reopens; `zM` then `zR`; `zc` on a line in no fold does nothing and puts a status note; `z` then `x` cancels without deleting a character; `z` then `Esc` doesn't trigger Esc-to-close in a host modal.
7. **Edits:** inserting 3 lines above a closed fold keeps it closed with its header shifted by 3; `dd` on a closed header opens the fold, then deletes one line; a remote `adopt_text` that touches a closed fold opens it.
8. **Auto-open:** `/pattern` whose match is inside a closed fold opens it and the cursor sits on the match. The same holds for `open_path_at` to a row inside a fold.
9. **Recompute cost:** `fold_computes()` doesn't change across 50 cursor moves and re-renders with unchanged text, and goes up by 1 after one edit.
10. **ScreenMap:** the new closed-fold fixture matches the patched edtui cell for cell.
11. **LSP:** a `foldingRange` response is converted to `FoldRange`s. `kind=comment` ranges of one line are dropped; `startLine`/`endLine` convert from 0-based to 1-based. An unsupported server falls back to indent.
12. **Host editors untouched:** `host_render_matches_pre_decorations_snapshot` still passes unchanged.
13. **Isolation:** two views of one shared document have independent closed sets, and folding in one doesn't change the other's render.

Part B:

14. **Counts:** `5j` moves 5 rows; `3dd` deletes 3 lines, and one `u` restores all 3; `2dw` deletes two words; `10G` lands on line 10; `0` alone is still start of line.
15. **Find in line:** in `foo(bar, baz)`, `f,` lands on the comma, `;` goes to the next match, and `,` goes back. `dt)` leaves `foo()`. `F` and `T` work backwards.
16. **Operator + motion:** `dw` `de` `db` `d$` `d0` `cw` `ce` `c$` `yw` `y$` `dG` `dgg` `dj` `dk` each produce the vim-expected text and register contents. A table-driven test compares each against the expected before/after text.
17. **Text objects:** `diw` `daw` `di(` `da(` `ci"` `ca"` `yi{` `dib` `daB`, visual `a(`, and `iW` / `aW` behave as in vim, including with the cursor on the delimiter itself.
18. **Dot repeat:** `ciwfoo<Esc>`, then `w.`, changes the next word to `foo`; `3.` after `dd` deletes 3; `.` after `>>` indents again.
19. **Search word:** `*` on `alpha` finds the next whole-word `alpha` and skips `alphabet`; `#` goes backward.
20. **Indent:** `>>` adds one indent unit; `3>>` indents 3 lines; visual `<` removes an indent unit; a tab-indented file indents with tabs.
21. **Small edits:** `r x`, `3~`, `P`, `gJ` and `U` (redo after `u`) behave as expected.
22. **No Ctrl or Alt:** a test walks every key registration kludge added, in edtui and in kludge-buffer, and asserts none has a Ctrl or Alt modifier.
23. **Pending:** a pending count (`3`), operator (`d`) or find (`f`) makes `has_pending_input()` true, so `Esc` cancels it and never triggers Esc-to-close.
24. **Folds + motions:** `3j` across a closed fold counts it as one line; `dj` from a fold header opens the fold first.

## Measurement

Use a `--release` build, with no other kludge server running.

- **Render cost:** on a 10k-line Rust file with `zM`, the cached re-render time against the same file with no folds. It must be within 10%, or 0.2 ms, whichever is larger.
- **Recompute:** time for one indent-fold recompute on the 10k-line file. Target under 2 ms.
- **Cursor moves:** `j` held across a file with 200 closed folds shows no frame over 16 ms.
- **Noise control:** the same file, pane size (120×50) and decoration options as the existing highlighting probe in `buffer.rs`, with the LSP disabled for the render measurements so no responses arrive mid-run.
- **Motions:** `100j` and `100.` (after `dd`) on the 10k-line file each complete in under 16 ms, and one undo group reverts `100.` in one step.

## Builder brief

Implement **code folding** in the kludge Editor tab (repo
`/Users/vgupta/source/rust/kludge`). Read `CLAUDE.md` (the Daemon-era
rules), `crates/kludge-buffer/CLAUDE.md` and
`crates/kludge-tab-editor/CLAUDE.md` first, then this plan's Design
section in full: it is the spec. Do not commit.

1. **Vendor and patch edtui.**
   - Copy `~/.cargo/registry/src/index.crates.io-*/edtui-0.11.3/` to `vendor/edtui/`, including its LICENSE.
   - Add `[patch.crates-io] edtui = { path = "vendor/edtui" }` to the root `Cargo.toml`, and confirm with `cargo tree -i edtui` that there's only one edtui.
   - Add `pub hidden: HiddenRows` to `EditorState`: a sorted, disjoint `Vec<Range<usize>>` with `is_hidden` and `next_visible(row, up: bool)`.
   - Make the render loop, gutter numbering, cursor screen position, `update_viewport_vertical`, `update_viewport_vertical_wrap` / `scroll_down` and `update_num_rows` skip or count only visible rows.
   - Make every vertical row-step motion use `next_visible`.
   - Mark each hunk `// KLUDGE-PATCH: folding`. Change nothing else in edtui, and keep the diff against upstream minimal and listed in your report.
2. **`crates/kludge-buffer/src/folds.rs`:**
   - Types: `FoldRange { start, end }` (inclusive, 0-based rows) and `FoldState { ranges, closed: BTreeSet<usize>, source }`.
   - Pure fns: `indent_folds(lines, tab_width)`, `markdown_folds(lines)` (fence-aware), `innermost_containing(row)`, `shift_for_edit(first_row, delta)` and `hidden_rows()` (outermost closed folds only, `start+1..=end`).
3. **`Buffer`:**
   - Own a `FoldState`. After any text change, recompute ranges; hook this where `decor_dirty` is consumed so it's once per change, and add a `fold_computes()` counter. Then shift and keep the closed headers, and write `editor.hidden`.
   - Handle `z` chords in normal mode before edtui, next to the `Z` chord: `za`, `zo`, `zc`, `zR`, `zM`, `zj`, `zk`.
   - Report a pending `z` from `has_pending_input()` and from which-key.
   - Before any edit key or `adopt_text` touches rows inside a closed fold, open that fold. After any cursor jump (search, `n`/`N`, `:N`, go-to-def, `open_path_at`, diagnostics, DAP stop), call `open_containing(cursor.row)` from one place.
   - Leave the `RenderOpts::default()` host path pixel-identical.
4. **LSP:**
   - Add `request_folding_ranges()` to `kludge-lsp`, following `request_hover`. Check the server's `foldingRangeProvider` capability first.
   - Deliver the response on the existing response channel; the editor drains it in `Tab::poll`, never in `render`.
   - Request on open, then debounced 500 ms after edits.
   - Prefer LSP ranges when they're present; otherwise use indent, or markdown for `md`.
   - Show the source in the modeline: `fold:lsp` / `fold:indent` / `fold:md`.
5. **Rendering:**
   - A dim `  ··· N lines` tail after a closed header, drawn in the glyph post-pass.
   - `▸` / `▾` markers in the editor's own gutter, behind `[editor] fold_gutter = true` (add it to kludge-config, `DEFAULT_TOML` and its CLAUDE.md).
   - `ScreenMap::build` skips hidden rows exactly as patched edtui does. Add a closed-fold fixture to the `screen_map_matches_edtui_*` tests.
6. **Help and which-key:**
   - Add `z` rows to the editor's `help_sections`, and a `z` level (`a` toggle, `o` open, `c` close, `R` open all, `M` close all, `j`/`k` next/prev fold) to which-key.
   - No Alt or Ctrl, and no F5 or F8–F11 (those are the debugger's).
7. **Docs:**
   - `crates/kludge-tab-editor/CLAUDE.md`: a folding section.
   - `crates/kludge-buffer/CLAUDE.md`: folds, and "the vendored edtui patch: what it changes, and how to rebase it onto a new edtui".
   - Root `CLAUDE.md`: a tech-stack row noting edtui is vendored under `vendor/edtui` with kludge patches.

8. **Vim motions (Part B).** Implement exactly the table in Design § Part B.
   - New primitives go in `vendor/edtui/src/actions/kludge.rs` as new `Action` variants, with their key registrations marked `KLUDGE-PATCH: motions`. They must go through edtui's undo capture and yank register the way its existing actions do.
   - Counts and `.` go in a new `crates/kludge-buffer/src/vim.rs` as pure state machines (count parser; last-change recorder and replayer) wired in before edtui. A counted command or a `.` replay is one undo group.
   - `has_pending_input()` must cover a pending count, operator, find-char and `z`.
   - No key may use Ctrl or Alt; test 22 enforces this. `U` is redo.
   - Before adding keys, run `grep -rn "Char('" crates/kludge-tab-editor/src crates/kludge-buffer/src` and confirm nothing the new keys would shadow. Report the result.
   - Help rows follow the plan's table groups.

**Tests:** all 24 in "Tests that must pass", next to the code. The edtui
patch tests go in `vendor/edtui` next to what they cover, or in
kludge-buffer rendering through the real `EditorView`.

**Gates:**
- `cargo test --workspace` (vendored edtui's own tests included).
- `cargo check --no-default-features -p kludge-core`.
- Clippy clean on touched lines.
- Don't run `cargo build --release` or a live binary unless the Measurement numbers need it. The user builds with their own scripts. Use `#[ignore]`d release-mode probe tests for the measurements, as the highlighting work did.

**Report back:**
- files changed;
- the edtui patch as a hunk list with a one-line reason each;
- which LSP servers you confirmed advertise `foldingRange`, from the capability docs or a test fixture;
- per-test pass/fail keyed to 1–24;
- the Measurement numbers;
- anything unverified or deviated from.
