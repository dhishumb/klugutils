# Settings tab (tab 7)

The Settings tab edits kludge's config documents in place: the same
`config`, `keymaps`, `debug`, `rules` and config-overlay documents
(stored as `profile:<name>`, shown as `overlay:<name>`) that live in the
database since v3.8 (see [config.md](config.md)) - and the profiles,
the `KEY=value` sets (see [profiles.md](profiles.md)).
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
| Overlays          | - [[agents]]  2 entries                     |
|   overlay:work    |   - [[agents]] 1                        tbl |
| Profiles          |       name       = "local"              str |
|   local * ...     |                                             |
+-------------------+---------------------------------------------+
 saved config | reloaded | live: leader, decorations, git repos, keymap; ...
```

## The tree

- **Config** — the four documents. A document you never saved shows
  its built-in default, titled `(built-in default)`; saving it makes it
  a row.
- **Overlays** — every config overlay stored so far, as
  `overlay:<name>` (the `[profile] active` selector merges one on top
  of `config`; the store keeps it as `profile:<name>`).
- **Profiles** — every profile in the store (`local`, `dev`, `qa`,
  `prod`, `sandbox` to start, then your own). The one active in this
  terminal is marked `*`. Opening one shows its `[http]` and `[env]`
  vars; see [Profiles](#profiles) below and the full guide,
  [profiles.md](profiles.md).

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
| `Enter` | Edit the value in a one-line form, prefilled (`Enter` applies, `Esc` cancels). Arrays and inline tables open raw mode at their line. On a table: fold / unfold |
| `zc` / `zo` / `za` | Close / open / toggle the current table's fold |
| `a` | Add a property to the current table: a compact form, `key` and `value` (`Tab` between them); the value is parsed as TOML (`true`, `4`, `"x"`, `[1, 2]`); anything else is stored as a string, and the status line says so |
| `A` | Add a table (`a.b` for a nested one), in a one-field form |
| `d` | Delete the row (a value, a table and everything under it, or one `[[x]]` entry); `y` confirms |
| `y` | Yank the value (a string's text; anything else as TOML) |
| `p` | Paste the clipboard into the value (one line; for blocks use raw mode) |
| `Y` | Yank the whole document, exactly as stored |
| `/` | Filter keys and values (case-insensitive); matches show with their tables, even folded ones. `Esc` clears |
| `w` | Save (see below) |
| `R` | Raw mode at the current row |
| `u` | History |
| `?` | The help modal, with these rows |

The forms are small popups, 4-5 rows tall:

```
+- add property under [editor] --------------------+
| key   [tab_width                               ] |
| value [4                                       ] |
|  Enter add   Tab next field   Esc cancel         |
+--------------------------------------------------+
```

Typing inserts, `Left` / `Right` / `Home` / `End` move, `Backspace`
erases, a paste goes into the field, `Tab` / `S-Tab` change field,
`Enter` submits and `Esc` cancels (the document is left as it was). A
refused input (an existing key, a bad name) keeps the form open with
the reason in the status line.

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
| `overlay:<name>` | as `config`, when that overlay is active (`[profile] active`) |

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

## Profiles

A profile opens in the shared profile grid (the HTTP tab's sidebar uses
the same one) as two foldable sections, `[http]` (what `{{KEY}}`
resolves in the HTTP tab) and `[env]` (the environment of what this
terminal spawns), of `KEY  value  [secret]` rows. Secrets show as
`********` until `v` reveals them in this view; `y` copies the real
value either way. Grid edits change a working copy (`[+]`) that `w`
saves, with history (`u`) like a document.

```
+ Settings ---------+ profile: dev [+] | active here -------------+
| Profiles          | - [http]  2 vars                             |
|   local           |   BASE_URL   https://dev.example             |
|   dev *           |   API_TOKEN  ********               [secret] |
|                   | - [env]  1 var                               |
|                   |   RUST_LOG   debug                           |
+-------------------+----------------------------------------------+
```

| Key | Action |
| --- | --- |
| `a` / `Enter` / `d` | Add under the cursor's section (key + value form) / edit (one-field form) / delete (confirm) a var |
| `zc` / `zo` / `za` | Fold the cursor's section |
| `y` / `p` | Yank the real value / paste: one line into the value, `.env` lines add every pair (`added N, replaced M`) |
| `V` | Select a range (`j` / `k`); then `y` yanks `KEY=value` lines, `d` deletes, `S` toggles secret, `v` reveals, `c` copies to another profile |
| `S` / `v` | Toggle secret / reveal-hide the var |
| `c` | Copy the var (or range) to another profile, into the same section (picker) |
| `C` / `n` / `D` | Clone / new / delete a profile (name form; delete confirms) |
| `s` | Make this profile this terminal's (`profile:<name>` in the tab bar) |
| `I` / `E` | Import / export a `.env` file (`path` + `part` form: `http`, `env`, or `all` for export; import shows counts and asks) |
| `R` | Raw `.env` text with `# [http]` / `# [env]` markers in the vim buffer; `:w` parses every line (`not saved: line N: ...` on a bad one); a secret left as `********` keeps its value |
| `u` / `w` | History / save |

## From the command line

`kludge config edit` with a server running opens a new session with
this tab in front; without one it opens `$VISUAL` / `$EDITOR` on a
copy. `kludge config list | export | import` are unchanged — see
[config.md](config.md). Profiles have `kludge profile list | import |
export` — see [profiles.md](profiles.md).
