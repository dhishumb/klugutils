# The database (the DB view and `kludge db`)

Everything kludge keeps - config documents, profiles, HTTP collections
and history, chat transcripts, editor workspaces, notes, the code index
- lives in one encrypted SQLite file, `~/.kludge/kludge.db`
(`$KLUDGE_DB_PATH` moves it; owner-only). The DB view browses it from
inside the Notes tab, and `kludge db` works on it from a shell
(`kludge db list` shows every table). Keys
are in [keys.md](keys.md#notes) under the DB view headings.

## Open the DB view

In the Notes tab press `2` (or `]`); `1` or `[` goes back. The view has
three columns: **Trees** (every table with its row count and size),
**Entries** (the keys, 100 at a time) and **Detail** (the value at the
cursor: JSON pretty-printed, other text as it is, anything else as a
hex preview). It is the Notes tab's second view, not a tab of its own.
`?` opens on the keys of the pane you are in.

## Browse a table

In Trees move with `j` and `k`, and press `Enter` (or `l`) to open a
table's keys in Entries. `Enter` there shows the row's detail; `h` goes
back a column. `M` loads the next 100 keys, `g` and `G` jump to the
first and last row, and `R` re-reads the table list with fresh counts
and sizes.

## Filter the keys

Press `/` and type: it keeps keys holding the text, in any case. On
`notes/items` it is full text over the notes, best match first. `Enter`
jumps to the first match's detail and leaves the prompt open; `Esc`
drops the filter and closes the prompt.

## Search the code index by meaning

Press `v` in Trees or Entries, type what you want, press `Enter`. The
hits list the nearest code chunks; `j` and `k` move, `Enter` opens the
chunk's file in the Editor tab, `M` doubles the number of hits (at
most 200), `Esc` returns to the table's rows.

## Read a value

In the Detail the usual vim viewer keys work: motions, `/` search,
`v` or `V` then `y` to copy, `Y` for the whole value, `za` to fold the
JSON. `h` at column 0 or `Esc` goes back to the entries. The edit keys
(`i a o d c x p u`) do nothing here.

## Reveal a masked value

Secrets show as `********` in the Detail. On such a row press `r` to
reveal it until you leave the Detail; `r` again masks it. The chat
always gets the masked form. Masked are every string of `cloud/creds`,
`cloud/valkey` and `http/oauth_tokens`, a profile's secret vars, request
headers like `Authorization` and `Cookie`, any JSON string under a key
such as `password` or `api_key`, and a profile's cookie values.

## Edit a row

In Entries press `e` (in the Detail press `Enter`): the row's text opens
in a vim buffer, JSON pretty-printed. `:w` checks and saves, `:wq` saves
and goes back, `Esc` or `:q` closes a clean buffer, `:q!` drops the
edits. `F1` is help, since `?` types a `?`. A text that fails the check
shows `not saved: <reason>` and nothing is written.

## Which tables an edit reaches

A save goes through the table's owner, as the rest of kludge would
write it. `config/docs` is checked by the config parsers, keeps history
and reloads every session. `env/profiles` must still be a profile with
the row's name. `cloud/valkey` must be a Valkey connection. Any other
JSON row must still be JSON. If a profile edit did not stick, check it
parsed: the status line says why.

## What cannot be edited here

The status line gives the reason: a value that is not text, the code
index (derived from files: re-run `!index`), notes (edit them in the
Notes view, which keeps the search embedding in step) and stored cloud
credentials. Vector tables list their rows, the id and the payload but
not the embedding.

## Delete a row

In Entries press `d`, then `y` to confirm; any other key leaves the row.
On a vector table this deletes one chunk or note row. Prefer the Notes
view for notes: `d` there moves a note to the trash instead.

## Drop a table

Press `D` on a table. A table with rows wants its name typed exactly,
then `Enter`; an empty one asks for `y`. `Esc` cancels. `config/docs`
(your config) and `env/profiles` (your profiles) are refused here: use
the CLI's `--force` after exporting a bundle. From a shell:
`kludge db drop <table> [--force]` asks for the name the same way.

## Why the file is big, and how to shrink it

SQLite reuses the pages deleted rows leave behind and overwrites a
deleted row's bytes, so a deleted secret does not linger. The file does
not shrink on its own: **compaction** hands the free pages back to the
disk. After deleting a lot, press `C` in the DB view, or run
`kludge db compact <table>`; `kludge db compact` with no table rewrites the whole
file. The status line shows `compacted t: 1.0 MiB -> 24.0 KiB`.

## Look at rows from a shell

```sh
kludge db list                           # every table: rows, bytes, indexes, file size
kludge db rows env/profiles -n 2         # key  bytes  preview, read-only
kludge db rows cloud/valkey --json       # machine-readable, secrets masked
kludge db get http/collections api       # one value, secrets masked
kludge db get cloud/valkey cache --reveal
```

`kludge db rows <table>` and `kludge db get <table> <key>` open the file read-only, never through the server, and
need no terminal. `rows` prints `key  bytes  preview` in key order and a
last line `next: <key>` when more follow: pass it to `--after`. `get`
prints pretty JSON, else the text, else `(binary, N bytes)`. A key that
is not text reads `hex:<hex>`. Secrets are masked unless `--reveal`.
Exit 1 for a missing table or key, 2 for a usage error.

## Clean up from a shell

| Command | Confirms | Does |
| --- | --- | --- |
| `kludge db delete <table> <key> [--prefix]` | `y` | Delete a row; with `--prefix`, every row whose key starts with it |
| `kludge db drop <table> [--force]` | the name (`y` if empty) | Drop a table; `config/docs` and `env/profiles` need `--force` |
| `kludge db compact [table]` | - | Free pages back to the disk; no table rewrites the file |
| `kludge db clear-history [config\|profiles\|http] [--keep N]` | `y` | Keep the newest N (default 5) history rows, then compact |
| `kludge db clear-index` | `y` | Empty the code index tables; `!index` rebuilds it |
| `kludge db vacuum` | `y` | Remove leftovers of dropped tables |

Every destructive command prints its plan first. On a terminal it waits
for `y`; from a script it refuses unless `--yes`. With a server running
the write goes through it so every terminal sees the result; without
one the command opens the store directly.

## Move to another Mac

`kludge db export <file>` writes the store re-encrypted under a
passphrase (12 or more characters, prompted on the terminal); on the
new Mac stop the server and run `kludge db import <file>` (`--replace`
when the store already holds data; the old one is kept as a backup).
The Keychain key never leaves the Mac. `kludge db recover` restores the
key from a sealed `db-key.age` copied with the data folder. A whole
setup without the database: `kludge config bundle export` (see
[config.md](config.md#bundles)).
