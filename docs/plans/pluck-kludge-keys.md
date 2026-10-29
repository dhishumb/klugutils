# Pluck: Kludge keys source, and nested menus

## Goal

A sixth launcher entry (asked for by the user 2026-10-29: "a tab for
kludge kg keybinds? you will have to do a menu/submenu"): browse and
search Kludge's keybindings from the panel, grouped the way Kludge
groups them, with as many levels as the groups have. This needs nested
levels in the launcher, which the launcher plan reserved for later
(decision 11, "folders as nested levels"). Version becomes 3.7.0.

Reading of the request: "kg" is taken to mean Kludge itself (its short
command is `kl`); `kludge kg` is Kludge's code index CLI, which has no
keybindings. The entry shows Kludge's keybindings.

## Facts (measured 2026-10-29)

- Kludge 5.16.2; `~/.kludge/install.json` is
  `{"checkout": "/Users/vgupta/source/rust/kludge", "installed_at": …}`.
- The complete list is `<checkout>/docs/guides/keybindings.md`
  (792 lines, 511 table lines). Kludge's in-app `?` modal shows "the
  same data" but builds it from per-tab code, not from this file, and
  there is no CLI that prints it. `kludge config export keymaps` covers
  only the global, remappable keys.
- Structure: `## Group` headings (Global, Every text viewer, Files tab
  — browse, HTTP tab — sidebar, Editor tab (tab 1), Git tab, Notes tab,
  Chat, Inline terminal, …), some with `### Subgroup` headings (Editor:
  Buffers + ex commands, Folding, Vim motions, Splits + leader chords,
  LSP, …; HTTP: Cookies view, Run view, KV sub-tabs, …). Under each
  heading, zero or more two-column Markdown tables (`Key | Action`,
  sometimes `Group | Keys`) and prose paragraphs.
- Cells contain backticked keys, `\|` escaped pipes, Markdown links
  (`[Vim motions](#vim-motions)`), `**bold**`, and long descriptions.

## Design

### Shape

```
root                    Kludge                        Kludge › Editor tab (tab 1)
▸ Clipboard             ▸ Global               26     ▸ Buffers + ex commands   16
  Notes                   Every text viewer    12       Folding                    8
  Processes               Files tab — browse   …        Vim motions               14
  Tatami                  …                             …
  Containers            Enter open  Left back  Esc
▸ Kludge keys

Kludge › Editor tab (tab 1) › Folding         binding detail (Enter on a row)
▸ za          Toggle the innermost fold…      za
  zo / zc     Open / close it (zc outside…    Toggle the innermost fold at the cursor
  zR / zM     Open all / close all folds      Kludge › Editor tab (tab 1) › Folding
Enter details  Left back  Esc                 Left back  Esc
```

### Decisions

1. **Nested levels are generic, not Kludge-specific.** A source can be
   a tree: `Source::children(path: &[usize]) -> Option<Vec<Row>>`-style
   API (the builder picks the exact shape) where a row is either a
   group (drills one level down) or a leaf. `View::In` gains a `path:
   Vec<usize>` stack. `Enter` or `Right` on a group pushes; `Left` (with
   an empty query) or `Esc` pops one level; popping past the source's
   top goes to the root when the source was opened from the root, else
   hides (same rule as today). Flat sources are trees of depth one and
   behave exactly as now. `Action` gains `Descend(usize)` (the child
   index). The selection and scroll of each level are remembered when
   coming back up. Reason: the user asked for menu/submenu; making it
   generic is what lets later script sources nest without new UI.

2. **Breadcrumb in the hint.** The search hint names the path: `Search
   Kludge › Editor tab (tab 1) › Folding`, truncated from the left
   with `…` when it does not fit. Group rows show a dim count of the
   bindings below them on the right.

3. **Search covers the subtree.** Typing at any level searches every
   binding below that level (key and action text, case-insensitive),
   listing leaves only; each hit's hint ends with its group path in
   dim (`Editor › Folding`), so hits from different groups are told
   apart. Clearing the query returns to the level's own rows with the
   selection restored. Root search lists up to 20 Kludge hits like the
   other sources, prefixed `Kludge keys`.

4. **Kludge source.** `src/sources/kludge.rs`. Find the file through
   `~/.kludge/install.json` → `checkout` → `docs/guides/keybindings.md`;
   if `install.json` is missing or has no checkout, fall back to
   `~/source/rust/kludge/docs/guides/keybindings.md`; config
   `kludge_keys_path` overrides both. The entry is in the root only when
   the file exists. Parse on first open and again whenever the file's
   modification time changed (checked on open), so an updated Kludge
   shows its new keys without a restart. A parse that finds no tables
   leaves the entry with a dim `no keybindings found in <path>` line.

5. **Parsing.** `##` makes a group under the top, `###` a group under
   the latest `##` (deeper headings nest the same way). A table under a
   heading makes leaves in that group, in file order; a heading with
   both tables and subheadings lists its own leaves first, then its
   subgroups. Header and separator rows are skipped. Column one is the
   key text, column two the action; extra columns are joined to the
   action with ` · `. Cells are cleaned: backticks dropped, `\|` becomes
   `|`, `[text](link)` becomes `text`, `**x**`/`*x*` become `x`, runs of
   spaces collapse. Prose, code fences and lists are ignored. The top
   heading (`# Keybinding cheatsheet`) is not a level. Empty groups are
   dropped.

6. **Rows.** Leaf: text is the key, hint is the action (single line,
   ellipsis at the panel width). Group: text is the heading, hint is
   the count. Keys inside Kludge text are already written out
   (`Shift+Tab`, `S-Tab`, `<leader> e`); show them as Kludge writes
   them.

7. **Detail view.** `Enter` on a leaf opens a detail level in the rows
   area: the key in the normal colour, the full action wrapped below it,
   the group path in dim. `Left` or `Esc` returns. `Ctrl+c` in the
   detail or on a leaf copies the key text to the clipboard (normal
   clipboard copy; footer `copied`). Nothing else acts; Kludge is not
   driven from Pluck.

8. **Footer key names spelled out everywhere.** The shared footer tail
   still uses glyphs (`← back  esc`) and Processes shows `↵ TERM`.
   Replace with `Left back  Esc` and `Enter TERM`, and check every
   other footer and hint for glyphs (⏎ ↵ ← → ⌘ ⌃ ⇧ ⌫). The user reads
   glyphs as keys of their own.

9. **Registry order.** Clipboard, Notes, Processes, Tatami, Containers,
   Kludge keys, then Menu. No hotkey by default: `kludge_hotkey`,
   default empty (disabled), like `tatami_hotkey`.

10. **Out of scope.** Editing Kludge's keymaps, running Kludge actions,
    reading Kludge's per-tab code, prose paragraphs.

## Files

- `src/sources/mod.rs`: tree API, `Descend`, registry.
- `src/sources/kludge.rs` (new): discovery, Markdown parsing, rows.
- `src/app.rs`: path stack, per-level selection, breadcrumb hint,
  subtree search, detail view, footer key names.
- `src/config.rs`, `src/settings.rs`: `kludge_keys_path`,
  `kludge_hotkey`.
- Docs: README, USER_GUIDE ("Kludge keys" and nested levels in "The
  launcher"), DEVELOPER (tree sources, decisions), CHANGELOG 3.7.0,
  Cargo.toml 3.7.0.

## Tests that must pass

- `cargo test --release`, all existing tests, plus:
  - `sources::kludge::tests` on a fixture copied from the real file
    (a trimmed copy with Global, Editor tab and its Folding / Vim
    motions subgroups, an HTTP subgroup, a `\|` cell, a link cell, a
    three-column row, prose and a code fence): the tree shape, counts,
    cell cleaning, leaves-before-subgroups, empty groups dropped;
    discovery through `install.json`, the fallback, the config override,
    and absence when nothing exists; reparse on a changed mtime.
  - Navigation tests in `app::tests`: drill two levels and back;
    selection restored per level; `Esc` from the top of a source opened
    from the root goes to the root; subtree search at a middle level
    lists only that subtree's leaves with their path; a flat source
    (Processes) behaves as before.
  - Breadcrumb truncation from the left.
  - No footer or hint string contains ⏎ ↵ ← → ⌘ ⌃ ⇧ ⌫ (a test over the
    hint builders).
- `cargo build --release` with no warnings, clippy and fmt clean.

## Measurement

- The Kludge keys entry lists the same `##` groups as the file, in
  order; Editor tab shows its `###` subgroups; Folding shows 8 keys.
- Typing `fold` inside Editor tab lists the folding keys with their
  path; typing `fold` at the root lists Kludge hits.
- `Enter` on `za` shows the full action; `Ctrl+c` puts `za` on the
  clipboard (`pbpaste`).
- Edit the file's mtime (`touch`), reopen: reparsed (log line).
- First open of the entry (parse included) shows rows within one
  frame of the panel; log the parse time (expect well under 50 ms).
- Clipboard path and all other sources unchanged.
