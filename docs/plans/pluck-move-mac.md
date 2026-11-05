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
  - a store this Mac cannot open (no key, or a key that does not open
    it) is moved aside as `kludge.db.before-import-<stamp>` even without
    `--replace` (path in `--json` `backup`), so the closed-store hint's
    `kludge db import <export>` works on a fresh Mac; a readable store
    with data is still refused without `--replace`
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

### Pluck 3.17.0: `pluck store …`, `pluck recovery …`

- Passphrase / recovery secret: never argv/env. TTY: /dev/tty, echo
  off (export asks twice, import once). Not a TTY: one line from stdin,
  one trailing newline (or CRLF) dropped. Under 12 characters (export):
  exit 2, `pluck: the passphrase needs at least 12 characters`.
- `pluck store export <file> [--json]`: one file, 0600, temp + rename:
  `PLUCK-EXPORT1\n`, a JSON header line (`argon2id`, `m_kib` 65536, `t`
  3, `p` 1, salt, nonce), then XChaCha20-Poly1305 of every data file
  (decrypted) and the Secret values; the Keychain data key is never in
  it. Works with the daemon running. An existing `<file>`: exit 1,
  `pluck: store export: <file> already exists`. Prints `exported: <file>
  (<N> items (<P> pinned), <M> notes, <S> secrets, <I> images,
  Artifactory login yes|no)`; `--json` `{"file","items","pinned",
  "notes","secrets","images","login","secret_values_missing"}`.
- `pluck store import <file> [--replace] [--json]`:
  - daemon running: exit 1, `pluck: store import needs the daemon
    stopped; run: pluck daemon stop`
  - wrong passphrase / not an export: exit 1, `pluck: store import:
    wrong passphrase or not a pluck export` (store untouched)
  - data here, no `--replace`: exit 1, `pluck: store import: the store
    already has data; use --replace (the current store is kept as
    <path>)`
  - `--replace`: the current files kept in
    `<data dir>/before-import-<UTC stamp>/` (encrypted, with their Secret
    values in `secret-values.json`, encrypted)
  - prints `imported: <file> (<counts as above>)`; `--json`
    `{"file", <counts>, "backup": <path|null>}`
- Exit codes: 0 ok, 1 failure, 2 usage (and a short passphrase).
- Order on the new Mac: `pluck daemon stop` before `store import` (a
  started daemon makes an empty store, so an import without `--replace`
  only works first); `pluck daemon start` after.

### Ply, Ermine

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

### Pluck 3.17.0

- Seals at daemon start when `recovery.pub` exists and the blob is
  missing or sealed to another recipient; one log line `recovery: key
  sealed to <recipient>`. `pluck store import` reseals too.
- `pluck store seal [--check] [--json]`: text `recovery: sealed to <r>` |
  `recovery: sealed to an old recipient (<old>); current is <new>` |
  `recovery: not sealed yet; current is <r>` | `recovery: not sealed (no
  recovery.pub)`; `--json` the shared shape. `store seal` with no
  recovery.pub: exit 1, `pluck: store seal: no recovery key (put its
  public half in ~/.config/dhishumb/recovery.pub)`.
- `pluck store recover [--json]`: needs the daemon stopped (`pluck:
  store recover needs the daemon stopped; run: pluck daemon stop`, exit
  1). Prints `recovered: the store key is in this Mac's Keychain (account
  <account>)` or `recovered: nothing to do, this Mac's Keychain key
  already opens the store`; `--json` `{"account","changed"}`. Errors
  (exit 1): `pluck: store recover: no sealed key at <path>`, `pluck:
  store recover: that secret does not open db-key.age`, `pluck: store
  recover: the sealed key does not open this store`; exit 2: `pluck:
  store recover: not an age secret key (AGE-SECRET-KEY-1...)`. An item
  whose key already opens the data is never overwritten.
- A closed store says (log, `pluck doctor`): `the store is encrypted but
  this Mac's Keychain has no key for it (account <account>); restore it
  with: pluck store recover, or pluck store import <export>` and `this
  Mac's Keychain key does not open the store (account <account>);
  restore it with: pluck store recover, or pluck store import <export>`.
- `pluck recovery create | rotate | status [--json]`; Settings ›
  Security has the same three. `status` lists Pluck (its own blob), Kludge
  (7.1.0+: `kludge db seal --check --json`, else `needs Kludge 7.1.0`),
  Issei (2.0.0+: `issei doctor --json`'s `store.recovery`, else `needs
  Issei 2.0.0`), Ply and Ermine (`pending their release`), each that is
  installed.

## Pluck follow-ups waiting on releases

- **Kludge 7.1.0: queries on stdin.** `kludge notes search`, `kg search`,
  `kg symbol`, `kg show` and `kl http history` take `-` in place of the
  query and read it from stdin (read whole, one trailing newline dropped,
  trimmed; `-` stands alone; empty exits 2 `the query is empty`; a
  terminal on stdin exits 2 `kludge: - reads the query from stdin, which
  is a terminal`). Other flags and outputs unchanged. Pluck switches to
  `-` + stdin for kludge >= 7.1.0 (argv below), proved live once 7.1.0 is
  installed. Closes the "typed search text in argv" line of
  docs/security.md.
- **Kludge 7.1.0: the cdhash prompt.** `kludge db unlock [--json]`
  (foreground, Keychain UI allowed, migrates a plaintext store, proves the
  key): `unlocked: this build reads the store key (account <account>)`;
  `--json` `{"account","changed"}`. Headless openers (stdin and stderr not
  terminals: Pluck's calls) read with UI disabled, about 5 s; on failure
  exit 1 with `kludge: this build cannot read the store key without a
  prompt (account <account>); run in a terminal: kludge db unlock` (no key
  ever minted). Pluck's hint: "Open a terminal and run `kludge db
  unlock`". The server gets the key from its starter as `--key-fd N`, so
  restarts never prompt; install.sh --upgrade runs `kludge db unlock` in
  the foreground before `kludge server restart`.
- **Issei 2.0.2: the cdhash prompt.** Any call with `--json` reads the
  Keychain with interaction off. Exit 1, one stderr line, for Pluck's
  STORE_CLOSED list:
  `issei: this build of issei is not yet allowed to read the store key from
  the Keychain (account <account>); run once in a terminal: issei store
  unlock` (errSecAuthFailed, errSecUserCanceled) and `issei: the login
  keychain is locked, so the store key cannot be read (account <account>);
  unlock it and run issei again` (errSecInteractionNotAllowed). Other
  OSStatus: `issei: the store's key could not be read from the Keychain
  (dev.dhishumb.issei / <account>): …`. `issei store unlock` is the
  human's step; Pluck never runs it. install.sh ends with a foreground
  `issei doctor --apply`, so the one prompt comes at install.
- **Issei 2.0.3: safe upgrade.** `issei store check [--json]` (exit 1 when
  something stands in the way; `--json` is non-interactive, so Pluck may
  call it): `{"path","exists","encrypted","schema","schema_wanted",
  "tables","rows","key_account","key_readable","key_error","holders":
  [{"pid","what"}],"dry_run","would_encrypt","would_migrate_schema",
  "backup","ok","reason"}`. New STORE_CLOSED prefix (a "retry later"
  hint): `issei: the store is in use by`. Backups `issei.db.pre-<version>`
  (newest two). The installer stages `issei.new`, proves the key with
  `store check`, swaps by rename, and puts `issei.prev` back on failure.
- **Issei 2.0.4/2.0.5: rollback copy.** `issei.db.rollback-1x` kept until
  the post-check; `store check --json` `rollback`, `doctor --json`
  `store.rollback` / `store.rollback_deleted`. Only `doctor --apply` or a
  doctor typed at a terminal deletes it; Pluck never passes `--apply`.
