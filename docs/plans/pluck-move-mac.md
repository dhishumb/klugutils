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

### Issei 2.0.0: `issei store …`

- Additive only: `doctor --json` gains `store` `{"path","encrypted",
  "key":{"service":"dev.dhishumb.issei","account","present"},"recovery":
  "sealed"|"stale"|"none","recipient","sealed_to","blob"}`.
- Exit 1 failure, 2 usage, data on stdout. Passphrase as Kludge (one
  stdin line when not a TTY; /dev/tty echo off, asked twice; 12+ chars,
  else exit 2).
- `issei store export <file> [--json]` → `{"file","tables","rows"}`.
- `issei store import <file> [--replace] [--rewrite OLD=NEW]… [--json]` →
  `{"file","tables","rows","replaced":<path|null>,"missing_roots":
  [{"project","root"}]}`. Wrong passphrase: exit 1, `issei: store import:
  that passphrase does not open <file>` (store untouched). Data present
  without `--replace`: exit 1, the line names `--replace`.
- `issei store seal [--check] [--json]`, `issei store recover [--json]`:
  Kludge's shape, lines and error strings with `issei` (`{"account",
  "changed"}`; non-age input exit 2).
- No or wrong Keychain key: Kludge's two lines, e.g. `issei: the store is
  encrypted but this Mac's Keychain has no key for it (account …);
  restore it with: issei store recover, or issei store import <export>`.
- Reseal line `recovery: key sealed to <recipient>` on stderr only.
- On the new Mac, `--rewrite OLD=NEW` moves project roots; Pluck asks for
  the old and new home or source root and lists `missing_roots`.

### Ply, Ermine, Pluck

Pending: their reports.

## Recovery key contracts

Shared shape (every product, so Pluck reads one form): the sealed key at
`<data dir>/db-key.age` (0600) with `<data dir>/db-key.age.recipient`
(0600; X25519 age stanzas do not name their recipient); the recipient
from `$DHISHUMB_RECOVERY_PUB`, else `$HOME/.config/dhishumb/recovery.pub`;
a status `{"recovery": "sealed"|"stale"|"none", "recipient", "sealed_to",
"blob"}`.

### Kludge 7.1.0 (7.0.0 lays the ground)

- 7.0.0, an encrypted store with no Keychain item (exit 1):
  `kludge: the store is encrypted but this Mac's Keychain has no key for
  it (account <account>); restore it with: kludge db recover, or kludge
  db import <export>`; a Keychain key that does not open it (exit 1):
  `kludge: this Mac's Keychain key does not open the store (account
  <account>); restore it with: kludge db recover, or kludge db import
  <export>`. The item is never overwritten in either case.
- Reseals by itself on server start and on each store opener; one line
  `recovery: key sealed to <recipient>`.
- `kludge db seal [--check] [--json]`: text `recovery: sealed to <r>` |
  `recovery: sealed to an old recipient (<old>); current is <new>` |
  `recovery: not sealed (no recovery.pub)`; `--json` the shared shape.
  Exit 0 (also "none" with `--check`); 1 on failure or `db seal` with no
  recovery.pub: `kludge: db seal: no recovery key (put its public half in
  ~/.config/dhishumb/recovery.pub)`. `db list` text shows the same line.
- `kludge db recover [--json]`: needs the server stopped (`kludge: db
  recover needs the server stopped; run: kludge server stop`, exit 1).
  Secret from /dev/tty (echo off) or one stdin line. Prints `recovered:
  the store key is in this Mac's Keychain (account <account>)` or
  `recovered: nothing to do, this Mac's Keychain key already opens the
  store`; `--json` `{"account","changed"}`. Errors (exit 1): `kludge: db
  recover: no sealed key at <path>`, `kludge: db recover: that secret does
  not open db-key.age`, `kludge: db recover: the sealed key does not open
  this store`; exit 2: `kludge: db recover: not an age secret key
  (AGE-SECRET-KEY-1...)`.
