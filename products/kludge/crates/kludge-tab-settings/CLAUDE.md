# kludge-tab-settings — Settings tab

Tab 7. The config documents (`config`, `keymaps`, `debug`, `rules`,
and the config overlays stored as `profile:<name>` - shown as
`overlay:<name>`, see `display_doc`) edited in place, over
`kludge-storage`'s `ConfigStore`, and the profiles (`KEY=value` sets
with an `http` and an `env` part) over its `EnvStore` (`env.rs`, in the
shared `kludge_tab_api::profile_grid`). Gated by the `tab-settings` cargo feature on
`kludge-core` (default-on); `TabRole::Other`. Plan:
`docs/plans/config-in-db.md` phase 2. User guide:
`docs/guides/settings.md`.

## Shape

```
+ Settings ---------+ config [+] --------------------------------+
| Config            | - [editor]                              tbl |
|   config          |     tab_width    = 4                    int |
|   keymaps  ...    |     wrap         = false               bool |
| Overlays          | - [[agents]]  2 entries                     |
|   overlay:work    |   - [[agents]] 1                        tbl |
| Profiles          |       name       = "local"              str |
|   local * ...     |                                             |
+-------------------+---------------------------------------------+
 status line: saved config | reloaded | live: ...
```

- **Left: the tree** (`Node`): Config -> the four fixed documents,
  Overlays -> every `profile:<name>` row in the store (drawn
  `overlay:<name>`), then Profiles -> every `EnvStore` profile
  (`Node::Env(String)`; the session's active one drawn `name *`).
- **Right: the open document** as a property grid, raw mode or
  history — or the open profile (`profile: <name>`, see Profiles).
  Display names go through `display_doc` (grid title, history title,
  the discard confirm, `chat_context`); the store keys stay
  `profile:<name>` (no data migration).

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

## What the grid keys do (the keys themselves: the tables, below)

`j/k` (tree or grid), `h` grid -> tree (`l` / `Enter` in the tree
opens; `l` in the grid does nothing), `Enter` edit the value in a one-field form, prefilled (arrays /
inline tables open raw mode at their line; on a table it toggles the
fold), `zc zo za`, `a` add under the current table (a two-field form,
`key` + TOML `value`, titled `add property under [<table>]`), `A` add
table (one-field form), `d` delete (confirm), `y` yank value (a string's text, else TOML) -
on a table row the whole table as TOML (`grid::yank_table`: its
headers, sub-tables, `[[x]]` entries; the header's own leading comment
comes along), `p` paste the clipboard into the value (multi-line is
refused: raw mode) - on a table row (or an empty document) merge a
TOML fragment into it (`grid::merge_fragment`, below; the grid stays
dirty until `w`), `Y` yank the document byte-for-byte, `P` replace the
whole document from the clipboard (validated with the real parser ->
`ConfirmKind::ReplaceDoc` showing `+a -d` -> `save_text` + `show_saving`,
history kept by the store), `R` raw, `u` history, `/` filter (`Esc`
clears), `w` save. `q` is the shell's quit here, like every tab.
Every other state (a form, the filter, confirm, raw, history, a
pending `z`) captures input. The history list and the `c` copy-to
picker type nothing, so they answer `Tab::allows_leader`: the global
`<leader>` chords (search, the picker, `<leader> N`...) work there.

`grid::merge_fragment(doc, table, text)`: parse (`line N: ...` on a
failure, nothing changes); if the fragment is rooted at `table` (its
single-key chain follows the path, `[[x]]` one-entry arrays included)
descend into it, if rooted elsewhere refuse (`the clipboard is rooted at
[a], not [a.b]`), else it is relative. Values overwrite keeping the old
decor, tables merge recursively, a `[[x]]` group is replaced; inserted
tables are rebuilt without document positions (`fresh`) so they print
after their parent. Returns `PasteCounts { keys, replaced }` ->
`pasted: N keys (M replaced) under [t] | w to save`.

## Terminal paste

`Event::Paste` (`handle_event`): the filter line and forms take the
first line; `Raw` / `EnvRaw` hand it to the vim buffer (whole text, one
undo step); on `Mode::Grid` with a profile loaded it goes to
`ProfileGrid::handle_paste` when the grid side is focused or a popup is
up (`KEY=value` lines merge like `p`), then `take_grid_note` (now
`pub(crate)` in `env.rs`). Test: `a_terminal_paste_merges_on_the_grid_and_lands_whole_in_raw_mode`.

## The compact forms

`Mode::Form { kind: FormKind, form: kludge_tab_api::Form }` over the
grid: `AddProp { table }` (key + value), `AddTable`, `Edit { path }`
(the value's TOML, prefilled). `fields + 3` rows (4-5), centred in the
right pane, `overlay::clear`ed. Typing inserts, `Tab`/`S-Tab` between
fields, `Enter` submits (`submit_form`: `grid::parse_value` +
`insert_value` / `insert_table` / `commit_value`), `Esc` cancels and
leaves the document as it was. A refused input (an existing key, a bad
table name, an empty key) keeps the form open with the error in the
status line. `/` is `Mode::Filter { input }` (applied as typed; the
3-row prompt). The old full-height vim-buffer edit popup is gone - raw
mode (`R`) is where multi-line text is edited.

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
`:q!` discards. Every other key - `u` included (the grid's `u` is
history, raw mode's is the buffer's undo) - goes to the buffer; a
terminal paste in normal mode lands after the cursor and `u` takes it
back (`a_paste_in_raw_env_mode_undoes_with_u`,
`a_paste_in_raw_toml_mode_undoes_with_u`). The filter, the forms and
raw insert mode place the real terminal cursor
(`the_terminal_cursor_follows_what_is_typed`).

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

## Profiles (`env.rs`)

`SettingsTab::env: Option<ProfileGrid>` replaces the document on the
right (`loaded` is `None` then). The grid (`kludge_tab_api::
profile_grid`, shared with the HTTP tab's sidebar) owns the model -
`saved`, `work` (dirty = `!work.same_vars(saved)`, `[+]`), reveals keyed
`(Section, key)`, cursor over `[http]` / `[env]` section headers and
var rows, `V` anchor, folds - its keys, its drawing and its popups (the
add / edit / name / import / export forms, the delete / import /
delete-profile confirms). This tab is the host: `env_key` hands a key
to `ProfileGrid::handle_key(key, clip)` first (from the tree, only
`I`/`E`/`C`/`n`/`D`) and then handles what comes back:

- `w` / raw `:w` save through `EnvStore::save_edit` (`io::Job::EnvSave`;
  `Done::EnvSaved::result` is the profiles a new key was copied to,
  `copied_note` on the status line: `saved profile dev | new keys also
  added, empty, to local, qa, prod`). Test:
  `a_key_added_in_the_grid_reaches_every_other_profile_empty`.
- `Ignored` -> the host keys: `h`/`Left` tree (clears the range), `c`
  copy to another profile (`Mode::EnvPick { vars: Vec<(Section,
  EnvVar)>, .. }` -> `io::Job::EnvCopy`, each var into the same part),
  `w` save (`EnvSave`), `R` raw, `u` history, `s` posts
  `TabAction::SetProfile(name)` (the shell's `profile_changed` then
  marks it; `set_active_asked` makes that call report it).
- `Import { path, section }` -> `resolve_path` -> `EnvReadFile { path,
  section }` (read + `parse_sections(text, section)` off-thread: markers
  split it) -> `ProfileGrid::offer_import` (confirm with counts, then
  merged into `work`).
- `Export { path, text, count }` -> `EnvWriteFile` (real values; `http`,
  `env` or `all` with markers - the form's `part` field).
- `NewProfile` / `CloneProfile` (both parts) -> `EnvCreate` (refuses an
  existing name); `DeleteProfile` (confirmed in the grid) -> `EnvRemove`.
- Notes (`take_note`) become the status line.
- Host keys `Y` / `P` (the grid returns `Ignored` for them): `Y` yanks
  `to_sectioned_dotenv(work)` - both parts, real values; the status line
  counts secrets, never shows one. `P` parses the clipboard with
  `parse_sections(text, Env)` (a bad line refuses it), dry-runs
  `replace_from_sections` for the counts, `ConfirmKind::ReplaceEnv`, then
  `ProfileGrid::apply_raw(text, {})` + `EnvSave` at once (history kept).

Relative paths resolve in `SessionCtx::cwd` (`SettingsTab::new` takes
the ctx; `with_clip` has none and refuses them); `~/` is `$HOME`.

Raw mode (`Mode::EnvRaw { buffer, masked }`): `ProfileGrid::raw_text()`
(both parts under `# [http]` / `# [env]` markers, masked as this view
shows them) in the vim buffer (`sh` highlighting); `:w` / `:wq` / `:x`
intercepted like the TOML raw mode; `ProfileGrid::apply_raw` refuses
any bad line (`not saved: line N: ...` in the modeline and status,
nothing sent), else replaces both parts (`replace_from_sections`: a key
left as exactly `********` keeps its stored value; a line before any
marker goes to `env`) and says `added a, changed c, unchanged u,
removed r`; a change is saved at once.

History reuses `Mode::History` with each version rendered as
fully-masked, marked `.env` text (`history_current` is the masked
working copy), so the diff never shows a secret; `Enter` ->
`EnvRestore`.

Following other writers: `poll` -> `env_follow_store` re-opens a
**clean** profile (no popup, `Mode::Grid`) when `env_generation()`
moved; an `EnvOpened` whose vars equal `saved` is ignored (our own save
coming back), a dirty one only warns.

Secrets never reach the screen: grid `********` (until `v`), raw mode
masks, history masked, a hidden secret's edit form starts empty and
masked, a secret-looking key's value is typed as `*`s, status lines and
`chat_context` name keys and counts, never values.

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
- **ASCII only.** Popups (the forms, the filter prompt, confirms, the
  copy picker) clear through `overlay::clear`; the grid, raw mode and
  history are not overlays. The confirm popup (`profile_grid::
  render_confirm`, shared) grows to fit (wrapped) a long message.

## Tests

`grid::tests` (rows / types / order, folds, filter through folds,
decor-preserving `set_value`, insert / remove round-trip to the
original bytes, `line_of`, `locate_error`); `tests.rs` (plan 8: edit
`tab_width` -> `4` int through the one-field form, `a` adds `foo =
"bar"` through the two-field form, `d` removes it, byte compare outside
the changed line; plan 9: raw `tab_width = "x"` -> `line 4:` and the
row unchanged, syntax error line, `:wq`; folding; filter on values;
`[1, 2]` stored as an array; `Y` byte-identical; `y`/`p`; history
restore adds an entry; default docs; the tree shows Overlays /
`overlay:work` / Profiles and opens documents and profiles; reload
elsewhere; ASCII in every state; `y_on_a_table_yanks_it_and_p_merges_a_fragment`,
`big_p_replaces_the_document_after_validation`,
`big_y_and_p_on_a_profile`; `the_add_form_is_compact_and_esc_
changes_nothing`: the form's rect is <= 5 rows (`A` / `Enter`: 4), it
names `[editor]`, typing / `Tab` / `Enter` add the row, `Esc` leaves the
document byte-identical) and the profile tests (plan 12 masking:
`********`, `v`, real `y`, hidden edit; plan 14 blocks: 3-line paste
`added 2, replaced 1`, `V`+`y` two lines, raw `NOEQUALS` -> `line 4`
and nothing saved, masks keep secrets, a raw line under `# [env]`
lands in env; `c` range copy into the same part; `E` (all) then `I`
round trip, a plain file imports into env; `s` -> `SetProfile`; `a` /
`d` range / `S` / `C` (both parts) / `n` / `D`, `a` on the `[env]`
header; following another writer + history restore; every profile
state ASCII and free of the secret). The grid and form themselves are
tested in `kludge-tab-api` (`profile_grid::tests`, `form::tests`).
`kludge-core`: `config_reload_tests::a_settings_tab_save_reaches_every_session`,
the glyph guard's `settings:grid` / `settings:raw` / `settings:history`
/ `settings:replace-confirm` / `settings:profile-yank` /
`settings:profile-replace-confirm` (the guard swaps in an in-memory
clipboard through `SettingsTab::set_clip` - never the real one) /
`settings:profile-grid` / `settings:profile-add-form` /
`settings:profile-raw` (asserting the secret's absence),
`env_tests::settings_s_in_session_a_leaves_b_alone`,
`server::tests::open_tab_brings_the_named_tab_forward`.

Measurement probes (`#[ignore]`, release): `measure_open_on_a_300_line_config`
here, `measure_settings_save_to_reload` in `kludge-core`.

## The `?` Here section and `open_target`

The keys are written once, in the `HelpTable` consts of `src/lib.rs`
(`SETTINGS_TABLES`: the config grid, the tree, the profile grid, a
form, the filter, a confirm, raw text, history, the copy-to-profile
picker); `SettingsTab::here` picks the state's (`here_table`), and the
`?` modal, the chat's key reference and `docs/guides/keys.md#settings`
are derived from them. The profile grid's table is
`kludge_tab_api::profile_grid_keys![...]`: the shared grid's rows, then
`s`, `w`, `R`, `u`, `c`, `Y / P`, `h`. A key change edits the table and
the handler together and re-blesses keys.md. Test:
`tests::the_help_is_derived_from_the_tables`.

From the tree with a config document open, `a` / `A` / `d` / `y` / `p`
/ `g` / `G` / `z` still act on the grid's cursor row (`grid_key`'s
first match doesn't check the focus); the tree's table leaves them out.

`Tab::open_target("profile:<name>")` (`TabAction::OpenTabAt`, the Cloud
tab's `e`): the name lowercased, the profile node opened through
`open_node` (unsaved edits ask first), or straight through `open_env`
when the tree hasn't listed it yet (refused with a status line while
something is dirty); it also stands in for the first-sight `config`
open. `n` names come back lowercase from the grid and carry the empty
cloud keys (`EnvProfile::new_seeded`); `C` adds the ones the copy
lacks. Test: kludge-core `picker_tests::cloud_e_opens_the_profile_in_settings`,
`tests::add_delete_secret_and_profile_ops`.
