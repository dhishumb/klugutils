# Settings tab (tab 7)

The Settings tab edits kludge's config documents in place: the same
`config`, `keymaps`, `debug`, `rules` and `profile:<name>` documents
that live in the database since v3.8 (see [config.md](config.md)).
Open it with `7` (or `<leader> 7`, or `Tab 7: Settings` in the `F4`
palette), or from a shell with `kludge config edit` while a server is
running.

It is an addon: compile gate `tab-settings` on `kludge-core`
(default-on). A slim build (`--no-default-features`) has no Settings
tab; `kludge config edit` then falls back to `$VISUAL` / `$EDITOR`.

```
+ Settings ---------+ config [+] --------------------------------+
| Config            | - [editor]                              tbl |
|   config          |     tab_width    = 4                    int |
|   keymaps         |     wrap         = false               bool |
|   debug           | - [ui]                                  tbl |
|   rules           |     overlay_background = "none"         str |
|   profiles/       | - [[agents]]  2 entries                     |
|     work          |   - [[agents]] 1                        tbl |
| Environments      |       name       = "local"              str |
|   local ...       |                                             |
+-------------------+---------------------------------------------+
 saved config | reloaded | live: leader, decorations, git repos, keymap; ...
```

## The tree

- **Config** — the four documents, then `profiles/` with every profile
  overlay stored so far. A document you never saved shows its built-in
  default, titled `(built-in default)`; saving it makes it a row.
- **Environments** — every environment profile in the store (`local`,
  `dev`, `qa`, `prod`, `sandbox` to start, then your own). The one
  active in this terminal is marked `*`. Opening one shows its vars;
  see [Environment profiles](#environment-profiles) below and the full
  guide, [env.md](env.md).

`h` / `l` move between the tree and the grid; in the tree `j` / `k`
move and `l` / `Enter` open. Opening another document with unsaved
edits asks first.

## The property grid

One row per table (`[editor]`, nested `[editor.sub]`, each `[[agents]]`
entry under its `[[agents]]` group) and per `key = value`, with the
value's type: `str int float bool arr tbl date`. Edits change only the
value's text — comments, blank lines and ordering in the document are
kept byte for byte.

| Key | Action |
| --- | --- |
| `j` / `k` | Move (`g` / `G` ends, `PgUp` / `PgDn`) |
| `Enter` | Edit the value inline (a one-line vim buffer; `Enter` applies, `Esc` cancels). Arrays and inline tables open raw mode at their line. On a table: fold / unfold |
| `zc` / `zo` / `za` | Close / open / toggle the current table's fold |
| `a` | Add a property to the current table: a key, then a value parsed as TOML (`true`, `4`, `"x"`, `[1, 2]`); anything else is stored as a string, and the status line says so |
| `A` | Add a table (`a.b` for a nested one) |
| `d` | Delete the row (a value, a table and everything under it, or one `[[x]]` entry); `y` confirms |
| `y` | Yank the value (a string's text; anything else as TOML) |
| `p` | Paste the clipboard into the value (one line; for blocks use raw mode) |
| `Y` | Yank the whole document, exactly as stored |
| `/` | Filter keys and values (case-insensitive); matches show with their tables, even folded ones. `Esc` clears |
| `w` | Save (see below) |
| `R` | Raw mode at the current row |
| `u` | History |
| `?` | The help modal, with these rows |

The clipboard is the server's (kludge runs the tabs in its server
process), the same as the Editor and Git tabs' yank.

## Raw mode (`R`)

The document as TOML text in the vim buffer the Editor uses (no
folding). `:w` validates with the document's real parser — the same
check `kludge config import` makes — and saves; on an error nothing is
saved and the modeline says where:

```
not saved: line 4: invalid type: string "x", expected usize
```

`:wq` saves and returns to the grid; `:q`, `q` or `Esc` return when
the buffer is clean (a dirty one says `unsaved changes`), `:q!`
discards.

## Saving

`w` in the grid (or `:w` in raw mode) validates, saves the row (the
previous text goes to the document's history — the last 20 are kept)
and reloads the shared config, so every attached terminal follows at
once. The status line then says what applied live:

| Document | Live after a save |
| --- | --- |
| `config` | leader, `[editor]` decorations, `[git] repos`, keymap; the rest on next open |
| `keymaps` | the keymap |
| `debug` | launch configurations |
| `rules` | the next chat turn |
| `profile:<name>` | as `config`, when that profile is active |

Another terminal's Settings tab picks the saved text up by itself when
it has no unsaved edits; with edits, it warns that its own `w` would
overwrite.

## History (`u`)

Earlier versions, newest first: when (UTC and how long ago), `+a -d`
(the lines restoring it would add and remove) and the diff underneath.
`Enter` restores the selected version — a save like any other, so the
text it replaces becomes a history entry too and nothing is lost. `Esc`
or `q` goes back. Restoring is refused while the grid has unsaved
edits.

## Environment profiles

A profile opens as a grid of `KEY  value  [secret]` rows. Secrets show
as `********` until `v` reveals them in this view; `y` copies the real
value either way. Grid edits change a working copy (`[+]`) that `w`
saves, with history (`u`) like a document.

```
+ Settings ---------+ env: dev [+] | active in this session ------+
| Environments      |  BASE_URL   https://dev.example              |
|   local           |  API_TOKEN  ********                [secret] |
|   dev *           |  DB_URL     postgres://db.dev/app            |
+-------------------+----------------------------------------------+
```

| Key | Action |
| --- | --- |
| `a` / `Enter` / `d` | Add / edit / delete (confirm) a var |
| `y` / `p` | Yank the real value / paste: one line into the value, `.env` lines add every pair (`added N, replaced M`) |
| `V` | Select a range (`j` / `k`); then `y` yanks `KEY=value` lines, `d` deletes, `S` toggles secret, `v` reveals, `c` copies to another profile |
| `S` / `v` | Toggle secret / reveal-hide the var |
| `c` | Copy the var to another profile (picker) |
| `C` / `n` / `D` | Clone / new / delete a profile |
| `s` | Make this profile this terminal's (`env:<name>` in the tab bar) |
| `I` / `E` | Import / export a `.env` file (path prompt; import shows counts and asks) |
| `R` | Raw `.env` text in the vim buffer; `:w` parses every line (`not saved: line N: ...` on a bad one); a secret left as `********` keeps its value |
| `u` / `w` | History / save |

## From the command line

`kludge config edit` with a server running opens a new session with
this tab in front; without one it opens `$VISUAL` / `$EDITOR` on a
copy. `kludge config list | export | import` are unchanged — see
[config.md](config.md). Profiles have `kludge env list | import |
export` — see [env.md](env.md).
