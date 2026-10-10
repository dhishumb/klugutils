# The database (the DB view and `kludge db`)

Everything kludge keeps - config documents, profiles, HTTP collections
and history, chat transcripts, editor workspaces, notes, the coder
index - lives in one SQLite file, `~/.kludge/kludge.db`
(`$KLUDGE_DB_PATH` moves it; owner-only, `0600`). KV tables are rows of
one `kv(tbl, key, value)` table, each vector table is a sqlite-vec
`vec0` table (exact cosine search), and two full-text indexes (FTS5)
follow the notes and the HTTP history - the Notes tab's `/`, the HTTP
history's `/` (response bodies included) and this view's `/` on
`notes/items` search them.

## Upgrading from 3.x: the migration and its backup

Before 4.0 the store was a LanceDB directory, `~/.kludge/lance/`. The
first 4.0 start (the server, `--standalone`, or any CLI command that
opens the store) copies it into `kludge.db`:

1. every KV table (every row, bytes unchanged) and every vector table
   (ids, embeddings, payloads) go into `kludge.db.partial`, in one
   transaction; the full-text indexes are built from the same rows;
2. the copy is **verified**: each table's row count, then every row read
   back and compared byte for byte (embeddings bit for bit), and 20
   vector searches per vector table must find the same nearest row in
   both stores;
3. only then does the partial file become `kludge.db`, and
   `~/.kludge/lance/` is renamed **`~/.kludge/lance.bak-<YYYYMMDD-HHMMSS>/`**
   (UTC) - that is your backup. The server log and the chat pane say
   `migrated N tables (R rows), V vectors from Lance; backup at
   ~/.kludge/lance.bak-...`.

If any check fails, nothing changes: the partial file is removed, the
old directory stays where it was, and kludge keeps running on it with
`migration failed: <why>; still on Lance, run kludge migrate-lance`
in the chat pane. The failure stands - later starts stay on the old
store without retrying (so nothing migrates under a running server) -
until `kludge migrate-lance` succeeds: it runs the same migration by
hand, with the server stopped. `--verify-only` copies into memory and
only reports; `--force` replaces a `kludge.db` that already holds data,
keeping it as `kludge.db.bak-<time>`. If something looks wrong after a migration,
`kludge db restore-lance` lists the backups and `kludge db restore-lance
lance.bak-<time>` (its name typed, or `--yes`) moves `kludge.db` aside
(kept as `kludge.db.bak-<time>`) and puts the backup back, so the next
start migrates from it again. Both commands refuse while a server runs
(`kludge server stop` first). Once you are happy, the backup directory
can be deleted by hand. `$KLUDGE_LANCE_PATH` still works for one
release (the database goes next to it, as `kludge.db`), with a
deprecation line.

## Why it grows, and how to shrink it

SQLite reuses the pages deleted rows leave behind, and a deleted row's
bytes are overwritten at delete time (`secure_delete`), so a deleted
secret does not linger in the file. The file does not shrink on its
own, though: **compaction** hands the free pages back to the file
system. `C` / `kludge db compact <table>` does that cheaply (`PRAGMA
incremental_vacuum`); `kludge db compact` with no table rewrites the
whole file (`VACUUM`). In the test suite, 200 rows of 4 KiB then
deleted took the file from about 1 MB back to a few pages.

## The DB view (inside the Notes tab)

The DB browser is the Notes tab's second view: the Notes tab (`5` in
the default order) shows `1 Notes | 2 DB` across its top; `2` switches
to it and `1` back, `]` / `[` cycle the two (the Cloud tab's pattern).
While a filter or search prompt is typing they are plain characters,
and `3`..`9` always jump kludge tabs. `?` opens on **Here:
<pane>**, the keys of the pane you are in. It is not a tab of its own any more; a build
with `tab-db` brings `tab-notes` with it.

Three columns: **Trees** (every table, with its row count and size on
disk - `items (2, 2.7K)`), **Entries** (the keys, 200 at a time) and
**Detail** (the value at the cursor, decoded). The bottom row always
says which keys work from where you are:

```
 j/k move  Enter open  e edit  d delete  D drop  C compact  / filter  ? help
```

(the Entries pane; Trees drops `e edit` / `d delete` and adds `v
search`, a prompt names `F1 help` because `?` is a character there).
The Detail column shows JSON pretty-printed, other text as it is, and
anything else as a hex preview.

| Key | Action |
| --- | --- |
| `j` / `k`, `Down` / `Up` | Move the cursor in the column |
| `h` / `l`, `Left` / `Right`, `Tab` | Change column |
| `Enter` | Trees: open the table's entries; Entries: the entry's detail; vector results: open the chunk in the Editor |
| `g` / `G` | Top / bottom |
| `R` | Re-discover tables (rows, sizes) |
| `M` | Next 200 keys (vector mode: double top-K) |
| `/` | Filter the keys (substring); on `notes/items`, full text over the notes (titles, bodies, tags), best match first |
| `v` | Vector search over the coder index |
| `e` (Entries / Detail) | Edit the selected row's text (below) |
| `d` (Entries) | Delete the selected row: `delete `k` from `t`? y/n` |
| `D` | Drop the focused table: a table with rows wants its name typed; an empty one is a `y`/`n` |
| `C` | Compact (free pages back to the file system): `compacted `t`: 1.0 MiB -> 24.0 KiB (241 free page(s) released)` |
| `?` | Help (every DB key); `F1` while a prompt is typing |
| `1` / `2`, `]` / `[` | Notes / the DB view; cycle them |

### Editing a row: `e`

`e` opens the row's value in the same vim editor the Settings raw mode
uses, over the three columns, titled `edit <table> / <key>`. JSON opens
pretty-printed (2 spaces, key order kept); other text as it is
(`config/docs` with TOML highlighting). `:w` saves, `:wq` / `:x` save
and close, `Esc` (normal mode) or `:q` close a clean buffer, `:q!`
throws the edits away; `F1` is help (`?` types a `?`).

A save is checked first and goes through the table's owner, the way
the rest of kludge would write it:

| Table | Checked | Written by |
| --- | --- | --- |
| `config/docs` | the config parsers (as the Settings tab) | the config store: history kept, every session reloads |
| `env/profiles` | it must be a profile, its `name` the row's | the profile store: history kept, every session's profiles follow |
| `cloud/valkey` | it must be a Valkey connection, its `name` the row's | the Cloud tab's connection store; every session's Valkey view follows |
| anything else | a JSON row must still be JSON (stored compact) | the table directly |

A text that doesn't pass shows `not saved: <reason>` in the editor's
bottom line and stays open; nothing is written. A save says `saved
<table>/<key> (N bytes)` and the detail shows the new value.

Not edited here, with the reason on the status line: values that are
not text (`not text (N bytes)`), the coder index (`derived from files:
re-run !index`), notes (`edit in the Notes view (1)` - the Notes view
keeps the search embedding in step) and stored cloud credentials.
Vector tables (`notes/items`, `coder/index/chunks`) list their rows
(the id, and the payload in the Detail; the embedding is not shown);
`d` deletes one.

`cloud/valkey` values are masked in the Detail column, but `e` shows
the real row, password included - the editor is the place to change it.

The writes run off the render path; the list follows when they finish.
`config/docs` (your config documents) and `env/profiles` (your
profiles) are never dropped from the tab - use the CLI's `--force`
after exporting a bundle.

## From a shell: `kludge db`

| Command | Confirms | Does |
| --- | --- | --- |
| `kludge db list` | - | Every table: rows, the bytes its rows hold; the total; the full-text indexes; the file's size; leftovers of dropped tables, if any |
| `kludge db delete <table> <key> [--prefix]` | `y` | Delete a row (a KV table's key, a vector table's id); with `--prefix`, every row whose key starts with `<key>` |
| `kludge db drop <table> [--force]` | the name typed (`y` when empty) | Drop a table and its rows. `config/docs` / `env/profiles` are refused without `--force` |
| `kludge db compact [table]` | - | Free pages back to the file system (with no table: `VACUUM`, the whole file rewritten); prints before -> after |
| `kludge db clear-history [config\|profiles\|http] [--keep N]` | `y` | Keep the newest N (default 5) history rows per config document / per profile / of the HTTP request log, then compact what it trimmed. All three without an argument |
| `kludge db clear-index` | `y` | Empty the coder index tables (`coder/index/*`) and compact them; `!index` rebuilds |
| `kludge db vacuum` | `y` | Remove leftovers of tables that are gone (a vector index or payload rows no table owns) |
| `kludge db restore-lance [<backup>]` | the backup's name typed | List the 3.x backups; with one, put it back for the next start to migrate (above) |

Every destructive command prints what it will do first (example output):

```
$ kludge db clear-history config
db: will delete history rows beyond the newest 5: 15 from `config/history`
go ahead? [y/N] y
`config/history`: deleted 15 row(s)
compacted `config/history`: 96.0 KiB -> 84.0 KiB (3 free page(s) released)
```

On a terminal it waits for `y` (or the table's name, for a `drop` with
rows); from a script (stdin not a terminal) it refuses unless `--yes`
is given, and `--yes` answers every prompt. `--force` is still needed
for the protected tables.

With a server running, the writes go through it (`ClientMsg::DbOp`) so
its open handles and every attached terminal see the result; the
server applies the same protections. Without one, the command opens
the store directly.

Related: `kludge config bundle export` saves your whole setup to one
file before you drop anything ([config.md](config.md#bundles)).
