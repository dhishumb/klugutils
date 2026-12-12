# Settings tab

The Settings tab edits kludge's config documents in place - `config`,
`keymaps`, `debug`, `rules` and the overlays - and the profiles (see
[profiles.md](profiles.md)). Bring it forward with `<leader> <leader>
s`, the `F4` palette, or from a shell with `kludge config edit` (a
server must be running; without one it opens `$VISUAL` / `$EDITOR` on
a copy). Every key is in [keys.md](keys.md#settings); `?` opens on the
keys of the state you are in.

## The tree on the left

The tree lists **Config** (`config`, `keymaps`, `debug`, `rules`),
**Overlays** (shown as `overlay:<name>`) and **Profiles**; the profile
this terminal uses is marked `*`. A document you never saved shows its
built-in default and is titled `(built-in default)`; saving makes it a
row. A saved one is never rewritten when a release adds keys, so its
title points at `kludge config export --defaults`, which prints every
key with its default. `j` and `k` move, `l`, `Enter` or `Right` opens the selection in
the grid, and opening another one with unsaved edits asks first.

## Change a setting in the grid

Open `config` and move with `j` and `k` (`g` and `G` for the ends,
`PgUp` and `PgDn` a page). Each row is a table or a `key = value` with
its type. Press `Enter` on a value: a one-line form opens, prefilled;
`Enter` applies, `Esc` cancels. Press `w` to save. Comments, blank lines
and order in the document are kept. An array or inline table opens raw
mode at its line instead.

## Add or delete a setting

`a` adds a property under the current table: a form with `key` and
`value`, `Tab` between them, `Enter` to add. The value is parsed as
TOML (`true`, `4`, `"x"`, `[1, 2]`); anything else is stored as a
string and the status line says so. `A` adds a table (`a.b` nests). `d`
deletes the row, with its sub-tables or one `[[x]]` entry, after a `y`.
`w` saves.

## Fold tables

On a table, `Enter` folds or unfolds it; `zc`, `zo` and `za` close,
open and toggle the table's fold. From the grid `h` goes back to the
tree.

## Find a setting

Press `/` and type: the grid keeps the keys and values holding the text,
in any case, with their tables shown even when folded. `Enter` keeps the
filter and returns to the grid; `Esc` clears it (in the grid a second
`Esc` clears a kept one). Only a config document filters, not a
profile.

## Save, and what applies at once

`w` validates, saves (the old text goes to history, 20 versions kept)
and reloads every attached terminal. The status line lists what applied
live:

| Document | Live after a save |
| --- | --- |
| `config` | leader, `[editor]` decorations, `[git] repos`, keymap; the rest on next open |
| `keymaps` | the keymap |
| `debug` | launch configurations |
| `rules` | the next chat turn |
| `overlay:<name>` | as `config`, when that overlay is active |

Another terminal's Settings tab picks the saved text up when it has no
unsaved edits; with edits it warns that its own `w` would overwrite.

## Edit a document as raw TOML

Press `R` in the grid: the document as TOML in a vim buffer, cursor at
the current row. `:w` validates with the document's real parser and
saves (the same check `kludge config import` makes); on an error nothing is saved and the line says where, for
example `not saved: line 4: invalid type: string "x", expected usize`.
`:wq`, `:x` or `ZZ` save and return to the grid. `q`, `:q` or `Esc`
return when nothing changed; `:q!` discards.

## Undo a change: history and restore

Press `u` for the saved versions, newest first, with the lines
restoring would add and remove and the diff underneath. `j` and `k`
choose, `Enter` restores: itself a save, so the text it replaces
becomes a history entry and nothing is lost. `Esc` or `q` goes back.
Restore is refused while the grid has unsaved edits.

## Copy a table to another machine

On a table row `y` yanks the table and its sub-tables as TOML. On the
other machine `p` on a table row merges that fragment in: keys
overwrite, new ones are added, and `w` saves it. `Y` yanks the whole
document and `P` replaces the whole document from the clipboard: it is
validated first, a confirm shows the line counts, and `y` saves it
with history kept. Anything but `y` cancels.

## Use an overlay

An overlay is a partial config merged on top of `config`. Save one as
`profile:<name>` with `kludge config import profile:work work.toml`; it
shows in the tree as `overlay:work` and edits like any document. Make
it active with `[profile] active = "work"` in `config`, or the
`KLUDGE_PROFILE` environment variable. After a save it applies like
`config`. These are overlays, not profiles: see
[config.md](config.md).

## Profiles in the Settings tab

Open a profile in the tree to edit its `[http]` and `[env]` vars in the
profile grid. From the tree, with a profile open, `s` makes it this
terminal's profile (`profile:<name>` on the status row), `n` creates
one, `C` clones the open one, `D` deletes it, `I` imports a `.env`
file and `E` exports. `w` saves. The Cloud tab's `e` on a "not
configured" screen lands here. See [profiles.md](profiles.md).

## Settings from the command line

```sh
kludge config edit                       # the tab, or $VISUAL / $EDITOR with no server
kludge config list                       # documents, last saved, size
kludge config export [doc]               # one document's text
kludge config export --defaults [doc]    # its built-in text: every key, its default
kludge config import <doc> <file|->      # validated, then saved
kludge config bundle export setup.toml   # everything, one file
```

`kludge config bundle import setup.toml` brings a whole setup to a new
machine (see [config.md](config.md#bundles)).
