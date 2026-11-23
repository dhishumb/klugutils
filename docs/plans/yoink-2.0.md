# Yoink 2.0.0 and Pluck's Passwords entry

Supersedes `docs/yoink-2.0.md` (2026-11-14). That plan predates the move into
klugutils and the user's answers below.

## Goal

The user's words (2026-11-23): "lets get yoink integrated and make sure its
compliant". Yoink moves onto the storage every other tool uses
(`products/pluck/docs/plans/security-baseline.md` §2, §2b, §2c, §3): a SQLCipher
database whose key is in the Keychain. Pluck gets a "Passwords" entry that
searches it and puts passwords on the clipboard as self-clearing secrets.

The user's answers (2026-11-23):
- **Storage:** "Database, one per machine". This is SQLCipher, exactly like the
  others. Each machine has its own vault, and nothing syncs.
- **Master password:** "preferred way would be to have it usable through pluck
  but if i transfer the databased file i could unlock it on another computer
  with a password. since it is just for my passwords".
- **Pluck's entry:** all four actions: copy password, copy username, open the
  site, generate a password.

## Design

1. **The vault is a SQLCipher 4 database,** `<data dir>/vault.db`, where the
   data dir is `~/.klugutils/data/yoink` (klug-paths).
   - It uses rusqlite with `bundled-sqlcipher`, at the version Issei uses, so
     all the tools run one SQLCipher.
   - It is opened with `PRAGMA key = "x'<64 hex>'"` (a raw key), then
     `cipher_memory_security = ON`, with WAL on.
   - Tables are `entries` (the `Entry` fields; tags and card fields as JSON
     columns) and `settings`.
   - *Why:* the user chose the baseline's storage. A database edited in place
     also stops the whole-file rewrite on every save.
2. **The key** is 32 random bytes in the login keychain.
   - Service `dev.dhishumb.yoink`, account from
     `klug_paths::key_account(Product::Yoink, "db-key", dir, YOINK_DIR set)`.
     That account is `db-key` only for the real folder; scratch folders get
     hashed accounts, so a test can never touch the real key.
   - It is read through `security-framework` as Issei does.
   - Background reads (Pluck's) run with interaction off, within a short time
     limit. A refused read exits 3 with the line that names
     `yoink store unlock`, and never shows a dialog nobody answers.
   - **Linux:** the Secret Service via `keyring` 3 (`sync-secret-service`),
     with the same service and account, as plyd does.
   - *Why:* this is baseline §2.
3. **The transfer password replaces the master password** (the user's answer).
   - `<data dir>/vault.key` is the db-key wrapped with a key derived from the
     user's password: Argon2id, at today's `KdfParams` or stronger, then
     ChaCha20-Poly1305 with the header as AAD. It is mode 0600.
   - Day to day nothing is typed: the CLI, the TUI and Pluck read the db-key
     from the Keychain.
   - **On another computer:** `yoink adopt <vault.db>` copies the database into
     the data dir (or uses it in place with `--in-place`). It asks for the
     password once, unwraps the key, stores it in that machine's Keychain, and
     proves it opens the vault. From then on, that machine is like the first.
   - `yoink password change` re-wraps the key; the database is unchanged.
   - **No Keychain on the machine** (an SSH session, a Linux box without a
     Secret Service): the CLI and TUI ask for the password each time and keep
     the key in memory only. This is not a plaintext fallback: the key never
     touches disk unwrapped. Pluck's entry then says "locked".
   - **Threat model (README):** anyone who copies `vault.db` and `vault.key`
     can try passwords offline against Argon2id, as with 1.x's `vault.yoink`.
     A strong password is what protects a copied vault. The Keychain protects
     day-to-day use on this machine.
   - *Why:* the user wants Pluck to work without typing, and wants to carry the
     file to another computer and open it there with a password.
4. **Recovery (baseline §2b and §2c):**
   - On start, when `~/.klugutils/recovery.pub` exists and the blob is
     missing, Yoink seals the db-key to it as `<data dir>/db-key.age`.
   - `yoink store recover` rebuilds the Keychain item from the recovery secret
     and proves it opens the vault.
   - `yoink store status --json` reports `{store, exists, encrypted, account,
     key, entries, recovery}` in the shape Issei uses.
   - `pluck recovery status` lists Yoink.
5. **Migration from 1.x (upgrades never disrupt):**
   1. `yoink migrate` asks for the master password once and decrypts
      `vault.yoink`.
   2. It makes a db-key and writes `vault.db`. The same password wraps the key
      into `vault.key`, so the old master password becomes the transfer
      password.
   3. It re-reads every entry and compares them field by field.
   4. Only then does it rename the old file to `vault.yoink.pre-2.0.0`. That
      copy is kept, and so is `vault.yoink.bak`.
   - Any mismatch aborts, leaving the old file untouched.
   - Running it again does nothing.
   - The installer runs it on `--upgrade`, after its own backup, in the
     foreground (the password and the one Keychain prompt).
   - A 1.x `vault_path` outside the data dir migrates into the data dir and
     the config is rewritten. The old file stays where it was, renamed, and the
     installer says so.
6. **Files (baseline §3):** the data dir is 0700, and every file in it is
   0600. The installer tightens what 1.x left: today's data dir is 0755 and
   its files are 0644.
7. **Install** (`products/yoink/scripts/install.sh`, extended from 1.2.0):
   - build, stage, sign (`SIGN_IDENTITY`, `klugutils-codesign`);
   - `<staged> store unlock` in the foreground (the one prompt);
   - migrate, then install to `~/.local/bin/yoink`;
   - remove the `~/.cargo/bin/yoink` copy once the new one is proven;
   - check `store status`, and roll back on failure.
   - It keeps `--migrate` (the klugutils folder move) and `KLUG_SCRATCH`.
   - klug.toml: binary `~/.local/bin/yoink`; `keychain = [["dev.dhishumb.yoink",
     "db-key"]]`; `leftovers` adds `~/.cargo/bin/yoink`.
8. **CLI contract for Pluck** (all JSON on stdout; exit 0 ok, 1 not found,
   2 usage, 3 locked or no key):
   - `yoink ls --json` gives `[{id, title, username, url, category, tags,
     updated_at}]`, with no secrets.
   - `yoink get <query> --json` is the same filtered by the query.
   - `yoink reveal <id> --field password|username|card.number|...` prints one
     value with no newline. The value is never in argv or a log.
   - `yoink gen [--length N] [--no-symbols]` prints one password.
     `--save <title> [--username u] [--url u]` also stores it as a new login
     and prints `{id}` on stderr.
   - `yoink store unlock | status --json | recover`.
9. **Pluck's "Passwords" entry** (Pluck 3.35.0), a root entry right after
   Notes. The root becomes 8 rows, which `panel_rows = 8` fits. It is shown
   when `yoink` is found (PATH, then `~/.local/bin`).
   - **The list:** `yoink ls --json`, searched by title, username, URL and
     tags. Each row shows the title and username, and never a password.
   - **Enter:** `yoink reveal <id> --field password`, read from a pipe into
     `paste::paste_secret`. It never lands in history, and the clipboard clears
     after Pluck's existing secret timeout.
   - **Copy username:** a second action on the row, a normal clip.
   - **Open site:** opens the URL in the Browser entry (Ermine, as the Browser
     entry does), then copies the password as above.
   - **Generate:** a row at the top, "New password…", which asks
     length and symbols, runs `yoink gen`, and copies the result as a secret.
     "Save as login…" asks a title, username and URL and runs
     `yoink gen --save`.
   - **Locked (exit 3):** a single row saying the vault is locked, whose Enter
     runs `yoink store unlock` in a terminal session (Ply), as other entries do
     for their unlock verbs.
   - Root search reaches logins by title, like other entries.
9b. **Shortcuts for every entry** (Pluck 3.35.0; the user, 2026-11-23: "can
   each entry get a shortcut? ... it gets tedious sometimes to search"; they
   chose "Both"):
   - **Jump keys:** with the menu open, press `Space` on an empty search
     (i.e. `Ctrl+Shift+Space`, `Space` while still holding `Ctrl+Shift`).
     That enters jump mode: every row shows its letter, and one more key opens
     that entry, at any depth. `Esc` leaves jump mode. The letters are one
     flat table: b Browser, g Google search, w Confluence, k Passwords,
     h HTTP, d DynamoDB, s S3, r Valkey, q Databases, a Ask, c Search code,
     e Open editor, n Notes, x Containers, p Projects, o Processes, m Windows,
     f Artifacts. An entry whose tool isn't found has no letter.
   - The letters can be changed in Settings › Hotkeys (`jump_keys` in
     config.json) and are shown on the rows in jump mode.
   - *Why `Space`:* most `Ctrl+letter` keys are taken in the panel, and a
     leading space in the search is useless.
   - **Global shortcuts, set by default:** `Ctrl+Shift+b` Browser,
     `Ctrl+Shift+k` Passwords, `Ctrl+Shift+h` HTTP. Processes and Notes keep
     the user's `Ctrl+Shift+p` and `Ctrl+Shift+n`.
   - Existing configs have `browser_hotkey` and `http_hotkey` as `""`, so a
     one-time upgrade step (a `seen_*` flag, as 3.22.0 did) fills in these
     defaults only where the value is still empty.
   - A new `passwords_hotkey` field is added.
   - Before choosing the defaults, check that they clash with nothing in
     Ermine's, Ply's or Tatami's key maps. If one does, pick the nearest free
     letter and report it.
10. **TUI stays ratatui;** it reads through the same storage layer.
11. **Versions:** Yoink 2.0.0 (the vault format changes) and Pluck 3.35.0.

## Files

- `products/yoink/crates/yoink-core/`: `storage.rs` (SQLCipher), new `key.rs`
  (Keychain, Secret Service, password wrap, recovery), `model.rs`, new
  `migrate.rs`, `Cargo.toml` (rusqlite `bundled-sqlcipher`, security-framework,
  keyring, age, klug-paths).
- `products/yoink/crates/yoink-desktop/`: `cli.rs` (JSON verbs, `reveal`,
  `gen --save`, `store`, `adopt`, `password change`, `migrate`), TUI unlock
  screens.
- `products/yoink/scripts/install.sh`, `scripts/migrate-test.sh`, new
  `tests/`, `README.md`, `USERGUIDE.md`, `CHANGELOG.md`, `docs/security.md`
  (new, in Issei's shape).
- `products/pluck/src/sources/passwords.rs` (new), the entry table and root
  search, `src/recovery.rs` (lists Yoink), `docs/`, `CHANGELOG.md`.
- `klug.toml` (yoink: binary, keychain, leftovers, tag; pluck: tag).

## Tests that must pass

- **Gates for both products:** `cargo fmt --check`;
  `cargo clippy --all-targets -- -D warnings`; `cargo test`;
  `scripts/audit.sh`. For Yoink, `yoink-mobile` stays out of the gates.
- **Yoink migration:**
  - a fixture `vault.yoink` made with 1.2.0 (known password, a login, a card,
    a note, tags) migrates, and every field matches;
  - a wrong password changes nothing;
  - a failure injected after writing `vault.db` leaves `vault.yoink` in use;
  - running it again does nothing.
- **Key:**
  - a missing Keychain item exits 3, naming `store unlock` and `store recover`;
  - `db-key.age` is written when `recovery.pub` exists, and recovery from it
    opens the vault;
  - `adopt` with the right password puts the key in place and opens the vault,
    while a wrong password changes nothing;
  - `password change` re-wraps the key, after which the old password fails and
    the new one opens the vault;
  - with no Keychain, a password-per-run session works and writes no key file.
  - Scratch folders only: hashed accounts, `YOINK_TEST_KEY` in debug builds,
    never `db-key`.
- **Files:** the data dir is 0700 and every file is 0600 after install and
  after migrate.
- **JSON:** golden outputs for `ls`, `get`, `reveal` and `gen`, plus the four
  exit codes. `reveal`'s value never appears in a log file or in `ps` argv
  (checked during the test).
- **Install** (scratch HOME, `KLUG_SCRATCH=1`, Ply isolated):
  - a first install;
  - an upgrade from 1.2.0 with migration;
  - a failure injected at each step, followed by a rollback to 1.2.0 with the
    old vault opening;
  - `--migrate` still works from the old `~/.yoink`.
- **Pluck:**
  - jump mode: `Space` on an empty search shows the letters, each letter opens
    its entry (including DynamoDB, two levels down), `Space` in a non-empty
    search is a plain space, `Esc` leaves, and a changed letter in
    `jump_keys` works;
  - the upgrade step fills only empty `browser_hotkey`, `http_hotkey` and
    `passwords_hotkey`, once;
  - the entry appears only when `yoink` is found;
  - the list from a fixture `yoink` script;
  - Enter puts the value through `paste_secret` (history unchanged, and the
    clear timer set);
  - copy username, open site and generate;
  - the locked row on exit 3;
  - root search finds a login by title;
  - the root has 8 rows;
  - `pluck recovery status` lists Yoink.
- **End to end:** `scripts/migrate-e2e.sh` still passes, with Yoink's
  old-layout setup moved to 2.0.0. A new scratch run has a 1.2.0 vault, then
  upgrades to 2.0.0 through `klug update`; Pluck's Passwords entry then lists
  and copies from it, driven over Pluck's socket.
- **Linux (megabox, scratch only):** Yoink builds, and its tests pass. The
  Secret Service path runs against a scratch `gnome-keyring` in a private D-Bus
  session. The no-keyring path asks for the password.

## Measurement

- Success means:
  - the user's real vault (1 KB, `~/.klugutils/data/yoink/vault.yoink`)
    migrates on `klug update` with one password entry and one Keychain prompt;
  - Pluck's Passwords entry lists it and copies a password that clears itself;
  - `vault.yoink.pre-2.0.0` stays.
- **Hold constant:** the user's live daemons (plyd 47053, the Kludge server,
  Pluck's daemon, tatamid) keep their PIDs through every scratch run. No
  Keychain item other than hashed scratch accounts is made. No real store is
  opened by a test.

## Builder brief

Two builders, in parallel, each in its own worktree of
`~/source/rust/klugutils` (`kw-yoink` on branch `yoink-2`, `kw-pluck` on
branch `pluck-passwords`). Leave all changes uncommitted, and report the gates,
the tests run, and anything not verified.

Standing rules:
- **Never open a real store,** and never read or write the Keychain account
  `db-key`. Scratch runs use HOME under /tmp, `KLUG_SCRATCH=1`, the
  `<PRODUCT>_TEST_KEY` env in debug builds, plus `XDG_RUNTIME_DIR` and
  `PLY_STATE_DIR` set to scratch.
- **Never run a bare `ply`,** never kill a process you didn't start, and check
  `ps` at the end for strays.
- **Never install** onto the real system, run launchctl, or touch /Applications.
- **Delete `target/` and `dist/`** when done.
- **CARGO_BUILD_JOBS=4.**

**Yoink builder:** Design 1–8, 10 and 11 (Yoink 2.0.0), Files and Tests for
Yoink. Models to copy:
- Issei's `src/db/key.rs`, `src/db/recovery.rs`, `scripts/install.sh` and
  `docs/security.md`;
- klug-paths' `key_account`;
- plyd's `keyring` use for Linux.

The CLI contract in Design 8 is fixed: Pluck is being built against it at the
same time, so change it only by reporting why. Also update klug.toml's
`[tenant.yoink]` (Design 7) and Yoink's setup in `scripts/migrate-e2e.sh`.

**Pluck builder:** Design 9, 9b and the Pluck tests, against the Design 8 contract.
Use a fixture `yoink` shell script in tests (no real Yoink needed). Follow the
entry table from `docs/plans/pluck-menu-browser.md` §2, `paste::paste_secret`
for secrets, and how the Browser entry opens a URL. Add Yoink to
`recovery.rs`'s product list. Bump to 3.35.0 with a CHANGELOG entry.
