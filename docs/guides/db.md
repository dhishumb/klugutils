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

Before 4.0 the store was a LanceDB directory, `~/.kludge/lance/`; before
v2 it was a sled directory, `~/.kludge/db/`. Releases 4.0 through
**v6.0.1** converted them: the first start copied `lance/` into
`kludge.db`, verified every row and 20 vector searches per vector table,
and renamed the old directory **`~/.kludge/lance.bak-<YYYYMMDD-HHMMSS>/`**
(UTC) - that is your backup; `kludge migrate-sled` copied a sled store
by hand.

This build reads neither old store. A home that still holds one - a live
`~/.kludge/lance/`, or a sled `~/.kludge/db/` - and no `kludge.db` is
refused instead of starting on an empty database: the server,
`--standalone`, the client before it starts a server, and every CLI
command that opens the store stop with one line and exit 1:

```
a 3.x store is at ~/.kludge/lance and this build no longer reads it: install
v6.0.1 once (git checkout v6.0.1 && ./scripts/install.sh --upgrade && kludge
server start) to convert it, then upgrade - or move it away to start with an
empty store
```

(for sled the same line names `kludge migrate-sled` as the step). So
from 3.x (or older): install v6.0.1, let it convert, then check out this
release and upgrade as usual. A `lance.bak-<time>/` left by an earlier
migration is only a backup - nothing reads it, and it can be deleted by
hand once you are happy. Once `kludge.db` exists, an old directory
beside it is ignored.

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
disk - `items (2, 2.7K)`), **Entries** (the keys, 100 at a time) and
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
| `M` | Next 100 keys (vector mode: double top-K) |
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

The Detail masks a secret wherever it sits, by the same rule `kludge db
rows` / `get` use (below): every string of `cloud/creds`, `cloud/valkey`
and `http/oauth_tokens`; any `key` / `value` pair whose key looks like a
secret or that is flagged secret - a profile's vars (`API_TOKEN`,
`DB_PASSWORD`), a request's headers and params (`X-Api-Key`, `api_key`,
and always `Authorization`, `Proxy-Authorization`, `Cookie`,
`Set-Cookie`); an empty
value hides nothing; in any JSON row a string under a key that looks
like a secret (`password`, `api_key`, `client_secret`...); and the
value of every cookie a profile keeps (its name and domain show). `r` reveals such a row until you leave the Detail;
the chat always gets the masked form. (`e` on a profile row opens the
real values, as it does for `cloud/valkey`.)

The writes run off the render path; the list follows when they finish.
`config/docs` (your config documents) and `env/profiles` (your
profiles) are never dropped from the tab - use the CLI's `--force`
after exporting a bundle.

## From a shell: `kludge db`

| Command | Confirms | Does |
| --- | --- | --- |
| `kludge db list` | - | Every table: rows, the bytes its rows hold; the total; the full-text indexes; the file's size; leftovers of dropped tables, if any |
| `kludge db rows <table> [--prefix <key>] [-n 200] [--after <key>] [--json]` | - | Rows in key order, at most `-n`: `key  bytes  preview` (the value on one line, cut at 120 characters with `...`, secrets masked); a last line `next: <key>` when more follow - pass it to `--after` for the next page. Read-only |
| `kludge db get <table> <key> [--reveal] [--json]` | - | One row's value: pretty JSON, else the text, else `(binary, N bytes)`; secrets masked unless `--reveal`. Read-only |
| `kludge db delete <table> <key> [--prefix]` | `y` | Delete a row (a KV table's key, a vector table's id); with `--prefix`, every row whose key starts with `<key>` |
| `kludge db drop <table> [--force]` | the name typed (`y` when empty) | Drop a table and its rows. `config/docs` / `env/profiles` are refused without `--force` |
| `kludge db compact [table]` | - | Free pages back to the file system (with no table: `VACUUM`, the whole file rewritten); prints before -> after |
| `kludge db clear-history [config\|profiles\|http] [--keep N]` | `y` | Keep the newest N (default 5) history rows per config document / per profile / of the HTTP request log, then compact what it trimmed. All three without an argument |
| `kludge db clear-index` | `y` | Empty the coder index tables (`coder/index/*`) and compact them; `!index` rebuilds |
| `kludge db vacuum` | `y` | Remove leftovers of tables that are gone (a vector index or payload rows no table owns) |

`rows` and `get` are for scripts (the Pluck app shells out to them):
they open the file read-only, never through the server, need no
terminal, and follow the quick-access contract - `--json`, exit 1 with
one stderr line for a table or key that is not there (or a full-text
index: `fts_notes is a full-text index, not a table`), exit 2 for a
usage error. A key that is not text (the HTTP history's time keys)
reads `hex:<hex>`, and is typed back the same way. A vector table's key
is the row id and its value the payload (never the embedding). With
`--json`, `get` prints `{table, key, value, masked, bytes}` (`value` the
text `get` would print). Example output:

```
$ kludge db rows env/profiles -n 2
dev    661  {"cookies":[],"env":[{"key":"AWS_REGION","secret":false,"value":""},{"key":"CLOUD_LOGIN_URL","secret":false,"value":"...
local  491  {"cookies":[],"env":[{"key":"AWS_REGION","secret":false,"value":""},{"key":"CLOUD_LOGIN_URL","secret":false,"value":"...
next: local
$ kludge db rows cloud/valkey --json
{
  "next": null,
  "rows": [
    {
      "bytes": 124,
      "key": "cache",
      "masked": true,
      "preview": "{\"auth\":\"********\",\"host\":\"********\",\"name\":\"********\",\"password\":\"********\",\"port\":6379,\"timeout_ms\":5000,\"tls\":fals..."
    }
  ],
  "table": "cloud/valkey"
}
$ kludge db get http/collections api
db get: secret values masked (--reveal shows them)
{
  "auth": {
    "kind": "basic",
    "password": "********",
    "user": "me"
  },
  "name": "api"
}
```

The masking is the DB view's rule (above); `masked` says whether
anything was replaced. kludge keeps no encrypted values (the Vault
token lives in memory only), so there is no encrypted form to report.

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
