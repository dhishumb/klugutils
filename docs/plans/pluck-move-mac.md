# Move to a new Mac (after the security pass)

One Pluck action that exports every installed product's store into one
folder with one passphrase, and imports them on the new Mac. Built once
every product has shipped its verbs (security baseline section 2b). The
passphrase is typed once into Pluck (masked, asked twice), held in memory
only, and piped to each product on stdin; never argv, env, log or file.

## Contracts collected

### Kludge 7.0.0: `kludge db export` / `kludge db import`

- Passphrase: never argv/env. TTY: /dev/tty, echo off (export asks
  twice, import once). Not a TTY: one line from stdin, one trailing
  newline dropped, no confirmation (Pluck pipes it once). Under 12
  characters: exit 2, `kludge: the passphrase needs at least 12
  characters`.
- `kludge db export <file> [--json]`: SQLCipher passphrase mode, 0600,
  temp + rename, verified by reopening. Works with the server running.
  An existing `<file>` is refused (exit 1). Prints `exported: <file> (<N>
  tables, <M> rows)`; `--json` `{"file","tables","rows"}`.
- `kludge db import <file> [--replace] [--json]`:
  - server running: exit 1, `kludge: db import needs the server
    stopped; run: kludge server stop`
  - wrong passphrase / not an export: exit 1, `kludge: db import: wrong
    passphrase or not a kludge export` (store untouched)
  - data here, no `--replace`: exit 1, `kludge: db import: the store
    already has data; use --replace (the current store is kept as
    <path>)`
  - `--replace`: the current db kept as
    `kludge.db.before-import-<UTC stamp>` (encrypted, 0600)
  - prints `imported: <file> (<N> tables, <M> rows)`; `--json`
    `{"file","tables","rows","backup":<path|null>}`
- Exit codes: 0 ok, 1 failure, 2 usage.
- Order on the new Mac: `kludge server stop` before `db import` (a
  started kludge makes a fresh, empty store, so import without
  `--replace` only works first). Pluck asks before stopping the user's
  server and says so; it never stops it unasked.

### Issei, Ply, Ermine, Pluck

Pending: their reports.
