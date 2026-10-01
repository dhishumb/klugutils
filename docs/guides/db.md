# The database (the DB view and `kludge db`)

Everything kludge keeps - config documents, profiles, HTTP collections
and history, chat transcripts, editor workspaces, notes, the coder
index - lives in one embedded LanceDB directory, `~/.kludge/lance/`
(`$KLUDGE_LANCE_PATH` moves it). Each table is a `<name>.lance`
directory there (`/` in a name is spelled `__sep__` on disk).

## Why it grows, and how to shrink it

LanceDB never rewrites a file. Every write - a config save, a profile
edit, one HTTP request logged - adds a new **version** of the table,
and a delete only adds a version that stops pointing at the rows. The
old versions keep their files, so deleting rows alone frees nothing.

**Compaction** is what gives the space back: it merges the table's
small files (materialising the deletes), then prunes every version
but the latest (LanceDB's `optimize` with `Compact`, then `Prune` with
`older_than = 0`). Files that no version references and that are less
than 7 days old are left alone, in case a write is in flight. In the
test suite, 40 puts of 4 KiB rows then deleting all of them measured
277 594 bytes on disk before compaction and 1 332 after (42 old
versions removed); deleting half of them took a table from 278 537 to
86 593 bytes (20 small fragments merged into 1). A pruned version can
no longer be checked out - kludge never does that; its own history
(`u` in the Settings tab) lives in separate rows and is unaffected.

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
 j/k move  Enter open  d delete  D drop  C compact  / filter  ? help
```

(the Entries pane; Trees drops `d delete` and adds `v search`, a
prompt names `F1 help` because `?` is a character there).

| Key | Action |
| --- | --- |
| `j` / `k`, `Down` / `Up` | Move the cursor in the column |
| `h` / `l`, `Left` / `Right`, `Tab` | Change column |
| `Enter` | Trees: open the table's entries; Entries: the entry's detail; vector results: open the chunk in the Editor |
| `g` / `G` | Top / bottom |
| `R` | Re-discover tables (rows, sizes) |
| `M` | Next 200 keys (vector mode: double top-K) |
| `/` | Filter the keys |
| `v` | Vector search over the coder index |
| `d` (Entries) | Delete the selected row: `delete `k` from `t`? y/n` |
| `D` | Drop the focused table: a table with rows wants its name typed; an empty one is a `y`/`n` |
| `C` | Compact the focused table: `compacted `t`: 277.1K -> 1.3K (42 old versions removed)` |
| `?` | Help (every DB key); `F1` while a prompt is typing |
| `1` / `2`, `]` / `[` | Notes / the DB view; cycle them |

The writes run off the render path; the list follows when they finish.
`config/docs` (your config documents) and `env/profiles` (your
profiles) are never dropped from the tab - use the CLI's `--force`
after exporting a bundle.

## From a shell: `kludge db`

| Command | Confirms | Does |
| --- | --- | --- |
| `kludge db list` | - | Every table: rows, size on disk; the total; table directories with no readable version, if any |
| `kludge db delete <table> <key> [--prefix]` | `y` | Delete a row (a KV table's key, a vector table's id); with `--prefix`, every row whose key starts with `<key>` |
| `kludge db drop <table> [--force]` | the name typed (`y` when empty) | Drop a table: its rows, versions and directory. `config/docs` / `env/profiles` are refused without `--force` |
| `kludge db compact [table]` | - | Compact one table, or every table; prints before -> after |
| `kludge db clear-history [config\|profiles\|http] [--keep N]` | `y` | Keep the newest N (default 5) history rows per config document / per profile / of the HTTP request log, then compact what it trimmed. All three without an argument |
| `kludge db clear-index` | `y` | Empty the coder index tables (`coder/index/*`) and compact them; `!index` rebuilds |
| `kludge db vacuum` | `y` | Remove `*.lance` directories that have no version manifest (a half-created or half-dropped table) |

Every destructive command prints what it will do first (example output):

```
$ kludge db clear-history config
db: will delete history rows beyond the newest 5: 15 from `config/history`
go ahead? [y/N] y
`config/history`: deleted 15 row(s)
compacted `config/history`: 96.2 KiB -> 9.8 KiB (37 old version(s) removed)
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
