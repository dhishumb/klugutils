# kludge-tab-settings — Settings tab

Tab 7. The config documents (`config`, `keymaps`, `debug`, `rules`,
`profile:<name>`) edited in place, over `kludge-storage`'s
`ConfigStore`, and the environment profiles over its `EnvStore`
(`env.rs`, plan phase 3). Gated by the `tab-settings` cargo feature on
`kludge-core` (default-on); `TabRole::Other`. Plan:
`docs/plans/config-in-db.md` phase 2. User guide:
`docs/guides/settings.md`.

## Shape

```
+ Settings ---------+ config [+] --------------------------------+
| Config            | - [editor]                              tbl |
|   config          |     tab_width    = 4                    int |
|   keymaps  ...    |     wrap         = false               bool |
|   profiles/       | - [[agents]]  2 entries                     |
|     work          |   - [[agents]] 1                        tbl |
| Environments      |       name       = "local"              str |
|   local ...       |                                             |
+-------------------+---------------------------------------------+
 status line: saved config | reloaded | live: ...
```

- **Left: the tree** (`Node`): Config -> the four fixed documents,
  `profiles/` -> every `profile:<name>` row in the store, then
  Environments -> every `EnvStore` profile (`Node::Env(String)`; the
  session's active one drawn `name *`).
- **Right: the open document** as a property grid, raw mode or
  history — or the open profile (`env: <name>`, see Environments).

## The grid (`grid.rs`, pure)

The model is a `toml_edit::DocumentMut` (toml_edit 0.22, already in the
tree via `toml` 0.8), so comments, blank lines and ordering survive any
edit: untouched items keep their original text. `grid::rows` walks it
into `Row { path, depth, kind, label, value, ty }`:

- a table's own `key = value` rows first, then its sub-tables sorted by
  document position, each followed by its children;
- `RowKind::Table` for `[a.b]` (dotted and implicit tables included —
  nested tables fold under their parent), `RowKind::Tables` for a
  `[[x]]` group with one `Table` row per entry (`[[x]] 2`);
- `ty` is `str int float bool arr tbl date` (tables `tbl`, groups `arr`).

A row is addressed by a `Path` (`Seg::Key` / `Seg::Index`) from the
root. Paths survive a re-parse of the same text, so folds (a
`HashSet<Path>`) and the cursor stay put across a reload.
`grid::visible` applies folds, or — with a filter — shows every match
(case-insensitive, keys and values) plus its enclosing tables, through
folds.

Edits: `set_value` replaces the value but keeps the old value's decor
(spacing and trailing comment), so exactly one line's text changes;
`insert_value` refuses an existing key; `insert_table` takes a dotted
name from the root (missing parents implicit); `remove` handles values,
tables, a group or one entry (an emptied group goes). `parse_value`
parses TOML (`4`, `true`, `"x"`, `[1, 2]`, dates) and otherwise keeps
the text as a string, with a note for the status line.

`line_of(text, path)` re-parses as an `ImDocument` for spans (raw mode
opens at the row's line). `locate_error(text, msg)` turns a validator
message into `line N: <message>`: from `at line N` for syntax errors, or
from the key path in ``in `editor.tab_width` `` for the type errors
`Config::from_toml_str` reports without a span (it goes through
`toml::Value`).

## Keys (grid, tab doesn't capture input)

`j/k` (tree or grid), `h/l` tree / grid (`l` / `Enter` in the tree
opens), `Enter` inline edit (arrays / inline tables open raw mode at
their line; on a table it toggles the fold), `zc zo za`, `a` add under
the current table (key prompt, then a TOML value), `A` add table, `d`
delete (confirm), `y` yank value (a string's text, else TOML), `p`
paste the clipboard into the value (multi-line is refused: raw mode),
`Y` yank the document byte-for-byte, `R` raw, `u` history, `/` filter
(`Esc` clears), `w` save. `q` is the shell's quit here, like every tab.
Every other state (inline edit, prompts, confirm, raw, history, a
pending `z`) captures input.

## Inline edit

`Buffer::scratch_host_persisted` holding the value's TOML, one line.
`Enter` applies (in any mode, unless the `:` prompt is open), `:wq`
applies, `Esc` in a clean normal buffer / `:q` / `:q!` cancel (the
Esc-to-close rule).

## Raw mode

The document text in the shared vim `Buffer` (host-persisted, folding
off, `toml` highlighting), in the right pane — not an overlay. The tab
intercepts `:w` / `:write` / `:wq` / `:x` on the ex prompt's `Enter`
(the host-persisted buffer's own `:w` only marks it clean): the text is
validated with the document's **real** parser (`DocSchema::validate` =
`config_hub::validate`: `Config::from_toml_str`, `KeyMap` via TOML
syntax, `DebugConfig::parse`, `Rules::parse_user`); on failure the
buffer stays open and dirty with `not saved: line N: <error>` in its
modeline and the tab's status, and nothing is sent to the store.
`q` / `Esc` / `:q` go back when clean (dirty warns `ESC_DIRTY_MSG`),
`:q!` discards.

## Save, reload, history

`w` (and raw `:w`) validate, then `io::Job::Save` -> `ConfigStore::save`
(history kept by the store) on a `kludge-settings-io` thread. The
`Saved` result (merged in `poll`) posts `TabAction::ConfigChanged`; the
shell's `perform_action` calls `reload_config_now`, and the following
`Tab::config_changed` completes the status line: `saved <doc> |
reloaded | <live_note(doc)>`. Other sessions' Settings tabs get
`config_changed` too and re-open the document when their grid is clean
(dirty: the status says their `w` would overwrite).

`u` lists `ConfigStore::history` newest first: UTC time, age, `+a -d`
line counts of what restoring would change (current -> version) and a
unified-diff preview. `Enter` validates the version and restores it
(`ConfigStore::restore` — itself a save, so it makes a history entry),
then reloads like a save. Refused while the grid has unsaved edits.

## Environments (`env.rs`)

`SettingsTab::env: Option<EnvDoc>` replaces the document on the right
(`loaded` is `None` then). `EnvDoc { saved, work, revealed, cursor,
scroll, anchor }`: grid edits change `work` (dirty = `work.vars !=
saved.vars`, `[+]`), `w` saves it (`io::Job::EnvSave`); raw `:w` saves
at once; `c` / `C` / `n` / `D` write other rows directly (`EnvCopy`,
`EnvCreate` (refuses an existing name), `EnvRemove`). Rows are `KEY
value [secret]`.

Keys (grid focus): `j/k g/G PgUp/PgDn`, `h` tree, `a` add (key prompt
checked with `is_valid_key`, then value; a secret-looking key's value
is typed as `*`s), `Enter` edit (a hidden secret opens an **empty**
insert-mode buffer; empty result = keep), `d` delete (confirm), `y`
yank (the real value; on a range, `to_dotenv` lines), `p` paste (one
line -> the value; more -> `parse_dotenv` + `merge_pairs`, `added N,
replaced M`; any bad line refuses the paste), `V` toggle the range
anchor (`Esc` clears; `captures_input` while a range is up), `S`
toggle secret (range: all on if any off), `v` reveal / hide (range
likewise; per view, never stored), `c` copy to another profile
(`Mode::EnvPick`). Profile keys (grid or tree focus): `s` posts
`TabAction::SetEnv(name)` (the shell's `env_changed` then marks it),
`I` path -> `EnvReadFile` (read + parse off-thread) -> confirm with
counts -> merged into `work`, `E` path (prefilled `<name>.env`) ->
`EnvWriteFile` (real values), `C` clone, `n` new, `D` delete (confirm),
`R` raw, `u` history, `w` save. Relative paths resolve in
`SessionCtx::cwd` (`SettingsTab::new` takes the ctx; `with_clip` has
none and refuses them); `~/` is `$HOME`.

Raw mode (`Mode::EnvRaw { buffer, masked }`): `masked_dotenv(revealed)`
in the vim buffer (`sh` highlighting); `:w` / `:wq` / `:x` intercepted
like the TOML raw mode; `parse_dotenv` errors -> `not saved: line N:
...` in the modeline and status, nothing sent; else
`replace_from_pairs(pairs, masked)` (a key left as exactly `********`
keeps its stored value) and `added a, changed c, unchanged u, removed
r` in the status.

History reuses `Mode::History` with each version rendered as
fully-masked `.env` text (`history_current` is the masked working copy),
so the diff never shows a secret; `Enter` -> `EnvRestore`.

Following other writers: `poll` -> `env_follow_store` re-opens a
**clean** profile in `Mode::Grid` when `env_generation()` moved; an
`EnvOpened` whose vars equal `saved` is ignored (our own save coming
back), a dirty one only warns.

Secrets never reach the screen: grid `********` (until `v`), raw mode
masks, history masked, hidden-edit buffer starts empty, secret prompt
input as `*`s, status lines and `chat_context` name keys and counts,
never values.

## Rules held

- **No store I/O on the session thread or in `render`.** `render` only
  *asks* (the first render sets `want_open`); `poll` spawns the job and
  merges results. A job thread is short-lived and named.
- **Per session.** The tab, its cursor, folds, filter and raw buffer
  are this session's. The shared thing is the store row; the raw buffer
  is host-persisted (per view), not a `SharedDocs` document — the store
  is the document.
- **No tab-crate deps.** The keymap / rules parsers live in
  `kludge-core`, so the shell passes `DocSchema { validate,
  default_text }` (plain fns) at construction.
- **Clipboard** is `arboard` in the server process (as the editor and
  Git tabs); tests inject a `Clip`.
- **ASCII only.** Popups (inline edit, prompts, confirm, the copy
  picker) clear through `overlay::clear`; the grid, raw mode and
  history are not overlays. The confirm popup grows to fit (wrapped) a
  long message.

## Tests

`grid::tests` (rows / types / order, folds, filter through folds,
decor-preserving `set_value`, insert / remove round-trip to the
original bytes, `line_of`, `locate_error`); `tests.rs` (plan 8: edit
`tab_width` -> `4` int, `a` adds `foo = "bar"`, `d` removes it, byte
compare outside the changed line; plan 9: raw `tab_width = "x"` ->
`line 4:` and the row unchanged, syntax error line, `:wq`; folding;
filter on values; `[1, 2]` stored as an array; `Y` byte-identical;
`y`/`p`; history restore adds an entry; default docs; the tree opens
documents and profiles; reload elsewhere; ASCII in every state) and the
env tests (plan 12 masking: `********`, `v`, real `y`, hidden edit;
plan 14 blocks: 3-line paste `added 2, replaced 1`, `V`+`y` two lines,
raw `NOEQUALS` -> `line 3` and nothing saved, masks keep secrets; `c`
range copy; `E` then `I` round trip; `s` -> `SetEnv`; `a` / `d` range /
`S` / `C` / `n` / `D`; following another writer + history restore;
every env state ASCII and free of the secret).
`kludge-core`: `config_reload_tests::a_settings_tab_save_reaches_every_session`,
the glyph guard's `settings:grid` / `settings:raw` / `settings:history`
/ `settings:env-grid` / `settings:env-raw` (asserting the secret's
absence), `env_tests::settings_s_in_session_a_leaves_b_alone`,
`server::tests::open_tab_brings_the_named_tab_forward`.

Measurement probes (`#[ignore]`, release): `measure_open_on_a_300_line_config`
here, `measure_settings_save_to_reload` in `kludge-core`.
