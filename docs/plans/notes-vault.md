# Notes: folder import, vault folder sync, Obsidian-style links and related

## Goal

Bring the user's notes in from a folder of markdown (his OneNote
export), keep them as files on disk too (a vault folder synced both
ways), and make the Notes tab work like Obsidian over kludge's data:
links between notes and into code, backlinks, a related panel from the
embeddings, a graph, trash, templates, daily notes.

## Design

- **Import**: `kludge notes import <dir> [--category-from-path]
  [--dry-run]` and `I` in the Notes list (path form): every `.md`
  (and `.markdown` / `.txt`) becomes a note - title from the first `#`
  heading or the file name, category from the relative folder path
  (`a/b/c`), tags from front matter if present, images referenced
  relatively attached (the existing attachment store), `[[links]]`
  kept, created / updated from the file's mtime; a re-import updates
  notes whose source path matches (stored as `source_path`) and never
  duplicates. The report lists added / updated / skipped with reasons.
- **Vault folder**: `[notes] vault = "~/notes"` (empty = off). When
  set, every note is also a file `<vault>/<category path>/<slug>.md`
  with front matter (`id`, `title`, `tags`, `category`, `updated`), and
  the sync is two-way: a save in kludge writes the file; an external
  change (the file watcher the HTTP tab's linked folders use, `notify`)
  updates the note (newer mtime wins; a true conflict - both changed
  since the last sync - keeps both, the file's version saved as
  `<title> (disk)` and flagged). Renames / category moves move the
  file; a deleted file trashes the note; a note deleted in kludge moves
  the file to `<vault>/.trash/`.
- **Trash**: `d` moves a note to trash (`notes/trash` table or a
  `trashed_at` field), `T` lists the trash with restore / purge;
  `[notes] trash_days = 30` purges on start.
- **Links**: `[[Title]]` (existing) plus `[[Title#Heading]]`,
  `[[Title|alias]]`, and **code links** `[[path/to/file.rs]]`,
  `[[file.rs#fn_name]]` (resolved through the coder index's symbols,
  else by file path from the workspace root) - `f` on a link follows:
  a note opens in the list, a code link opens the Editor at the line
  (`OpenAt`). `f` follows the link under the cursor (not the first);
  `gf` the same; autocomplete `[[` in the editor from note titles
  and indexed file paths.
- **Backlinks** (existing footer) become a pane section with the
  linking note and the line; **Related**: a section listing the top 8
  notes and the top 8 code chunks by embedding similarity to this note
  (the shared `Index`, debounced, only when the embedder is resident,
  else `embedder idle - press e`), `Enter` opens.
- **Graph**: `G` opens a text graph of the current note's neighbourhood
  (depth 2): the note in the centre, links out and in as an indented
  tree with counts (a terminal can't draw a force graph; this is the
  useful part of one); `Enter` jumps; `/` filters.
- **Templates and daily note**: `[notes] templates = "<category>"`
  marks a category whose notes are templates; `n` offers them (`Enter`
  = blank); `{{date}}`, `{{time}}`, `{{title}}` expand. `<leader> d`
  in Notes opens today's note (`Daily/YYYY-MM-DD`, created from the
  `daily` template when it exists).
- Keep: ASCII, no Ctrl/Alt, no bare Space, per-session cursors, the
  vault sync on a worker, the viewer rule, nothing in `render`.

## Files

`crates/kludge-tab-notes/src/{lib.rs, import.rs, vault.rs, links.rs,
related.rs, graph.rs, trash.rs, templates.rs}`,
`crates/kludge-core/src/notes_cmd.rs` (new) + `main.rs`,
`crates/kludge-storage` (notes table fields), `crates/kludge-config`
(`[notes]`), crate guides, `docs/guides/notes.md`, `CHANGELOG.md`.

## Tests that must pass

1. Import of a fixture folder (nested dirs, front matter, images,
   links, a `.txt`): titles / categories / tags / attachments / links
   as specified; re-import updates not duplicates; `--dry-run` writes
   nothing; the report.
2. Vault: save -> file with front matter; external edit -> note
   updated; conflict -> `(disk)` copy flagged; rename moves the file;
   delete each way; the watcher runs on a worker.
3. Trash list / restore / purge by age.
4. Links: each form resolves (note, heading, alias, file, symbol via a
   fake index); `f` on the link under the cursor; autocomplete.
5. Backlinks section with lines; Related from a fake embedder; the
   graph tree for a 3-note fixture; templates expand; daily note.
6. Glyph guards; `cargo test --workspace`; slim build.

## Measurement

Import of 1,000 notes under 10 s (embedding on the worker, not counted);
the vault watcher adds no thread until a vault is set; a Related
refresh under 50 ms with the embedder resident.

## Builder brief

Implement in your worktree on branch `notes-vault`; one commit at the
end with the trailer `Co-Authored-By: Claude Fable 5.1
<noreply@anthropic.com>`. Read `CLAUDE.md`,
`crates/kludge-tab-notes/CLAUDE.md`, `docs/guides/notes.md`,
`crates/kludge-agents/CLAUDE.md` (the Index), the HTTP tab's linked
folder watcher, this plan. No `cargo fmt --all`, no `git stash` / `git
checkout --` / `git restore` / `git reset`; no live binary; no network;
no Ctrl/Alt; no bare Space; ASCII; `CARGO_PROFILE_DEV_DEBUG=0`. Other
builders work concurrently in every other tab crate, kludge-core's
sessions / update check, kludge-buffer and kludge-lsp - stay in
kludge-tab-notes, the new `notes_cmd.rs`, the `[notes]` config struct
and the notes storage fields. Gates: `cargo test --workspace
--no-fail-fast` exits 0, `cargo check --no-default-features -p
kludge-core --tests`. Report: the import report format, the vault sync
rules as implemented, the key table, test counts, measurements,
deviations, unverified.
