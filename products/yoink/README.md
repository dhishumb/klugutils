```
; ; ; ; ; ; ; ; ; ; ; ; ; ; ; ;
 ;   ;   ;   ;   ;   ;   ;   ;
  ; ;     ; ;     ; ;     ; ;
   ;       ;       ;       ;
    & & & &         & & & &
     &   &           &   &
      & &             & &
       &               &
        | | | | | | | |
         |   |   |   |
          | |     | |
           |       |
            : : : :
             :   :
              : :
               :
```

# Yoink

A password manager that is yours only, with a terminal UI and a
scriptable CLI. Built in Rust. No cloud, no telemetry: one encrypted
database, and if you want it on several machines, one master and
read-only replicas over your own tailnet.

## Why

- **Yours only.** Your vault stays on your machines. There is no account
  and no cloud. By default nothing leaves the machine; with replicas, one
  machine serves read-only copies to the devices you list, over
  Tailscale only ([Replicas](#replicas)).
- **Encrypted at rest, nothing to type day to day.** Since 2.0.0 the
  vault is a SQLCipher 4 database (`vault.db`) whose 32-byte key lives in
  your login keychain (the Secret Service on Linux), the same storage
  every klugutils tool uses. The CLI, the TUI and Pluck's Passwords entry
  read the key from there.
- **Portable with a password.** The same key, wrapped with your transfer
  password (Argon2id, then ChaCha20-Poly1305), sits beside the database as
  `vault.key`. Copy both to another computer and `yoink adopt` opens them
  there with the password.
- **TUI for browsing, CLI for scripting.** Same vault, two interfaces, and
  JSON for programs (`ls --json`, `reveal`, `gen --save`).
- **Categories, custom categories, tags, search.**

## Threat model

Yoink protects against:

- A stolen disk image or lost laptop: `vault.db` is encrypted, and its key
  is in the login keychain, which never syncs and opens with your login.
- Shoulder-surfers (secrets masked by default, auto-clearing clipboard).
- Casual file-system snooping (the folder is 0700, every file 0600).

Anyone who copies **both** `vault.db` and `vault.key` can try passwords
offline against Argon2id (64 MiB, 3 passes), as they could against 1.x's
`vault.yoink`: **a strong transfer password is what protects a copied
vault.** The keychain protects day-to-day use on this machine. The
recovery copy (`db-key.age`) is useless without the secret half of your
recovery key. With replicas, every device listed in `[serve] devices` can
fetch that pair, so an attacker on one of them gets the same offline guess
at the transfer password; a replica also holds the key itself.

Yoink does **not** protect against:

- Malware running as your user (keyloggers, memory readers, anything the
  keychain lets read the key).
- Root-level attackers.
- An evil-maid attack with persistent physical access.

See [docs/security.md](docs/security.md) for every file, the key, and
every way data leaves yoink.

## Install

```bash
scripts/install.sh            # what `klug install` / `klug update` run
```

It builds, signs (one stable identity, so the keychain grant survives
upgrades), and installs `~/.local/bin/yoink`. Upgrading from 1.x, it
moves your vault to the 2.0 format on the way: it asks your master
password once (the only prompt besides one keychain "Always Allow"),
checks every entry, keeps `vault.yoink.pre-2.0.0`, and removes the old
`~/.cargo/bin/yoink` only once the new one has opened the vault. Any
failure puts 1.x back as it was. See `scripts/install.sh --help`.

You need Rust ≥ 1.88 (edition 2024).

## Workspace

This repo is a Cargo workspace with three crates:

- **`yoink-core`** — the library: model, generator, import, the 1.x vault
  blob, and (feature `store`) the SQLCipher store, the key in the keystore
  and in `vault.key`, the recovery copy and the 1.x migration.
- **`yoink-desktop`** — the TUI + CLI binary that ships as `yoink`.
- **`yoink-mobile`** — Dioxus read-only UI for 1.x `vault.yoink` blobs;
  a desktop preview today (`cargo run -p yoink-mobile`). It does not read
  2.0's `vault.db` yet. See
  [USERGUIDE → Mobile (preview)](USERGUIDE.md#mobile-preview).

## Quickstart

```bash
yoink init               # one-time: make the vault, choose a transfer password
yoink                    # launch TUI (no password: the key is in your keychain)
yoink add                # add an entry from the CLI
yoink ls                 # list everything
yoink get github -c      # find "github" and copy password (15s auto-clear)
yoink gen --length 24    # generate a 24-char password
yoink import ~/Downloads/"Google Passwords.csv" --tag google   # bring in Chrome / Google logins
yoink store status       # where the vault is, and whether this build reads its key
```

## For programs (Pluck)

All JSON on stdout; exit 0 ok, 1 not found, 2 usage, 3 locked or no key
(the line on stderr names `yoink store unlock`, which the person runs in a
terminal). A program's call never shows a keychain dialog.

```bash
yoink ls --json                          # [{id, title, username, url, category, tags, updated_at, fields}], no secrets
yoink get <query> --json                 # the same, filtered
                                         # fields: the names of the non-empty fields (password, username, url, notes, card.*), never values
yoink reveal <id> --field password       # one value, no newline (username, url, notes, title, card.number, …)
yoink gen [--length N] [--no-symbols]    # one password (no newline when stdout is not a terminal)
yoink gen --save <title> [--username u] [--url u]   # also stored as a login; {"id": …} on stderr
yoink store unlock | status --json | recover
```

## Importing from Google Password Manager

Export from [passwords.google.com](https://passwords.google.com) (⚙ →
**Export passwords**) or from Chrome at `chrome://password-manager/settings`
→ **Export passwords**. Edge and Brave write the same CSV. Then:

```bash
yoink import ~/Downloads/"Google Passwords.csv" --dry-run   # preview, vault untouched
yoink import ~/Downloads/"Google Passwords.csv" --tag google --delete
```

Rows that exactly match an entry already in the vault are skipped, so
re-running the import is safe. `--delete` overwrites and removes the
CSV afterwards, because it holds every password in plaintext. See
[USERGUIDE → Importing](USERGUIDE.md#importing-from-google-password-manager--chrome).

## Another computer

Each machine has its own vault; nothing syncs. To carry yours over, copy
`vault.db` and `vault.key` (both, together) to the other computer, then:

```bash
yoink adopt ~/Downloads/vault.db     # asks the transfer password once
yoink                                # from then on, nothing to type
```

`adopt` copies the database into the data folder (`--in-place` uses it
where it is), puts the key into that machine's keychain and proves it
opens the vault. A wrong password changes nothing. `yoink password
change` re-wraps the key under a new transfer password; the database is
unchanged. On a machine with no keychain (an SSH session, a Linux box
without a Secret Service) yoink asks the transfer password each run and
keeps the key in memory only.

## Replicas

One machine keeps the vault (the master); others pull read-only copies of
it over Tailscale. On the master, list the devices in
`~/.klugutils/data/yoink/config.toml` and serve:

```toml
[serve]
devices = ["laptop", "work-mac"]   # tailnet machine names; empty serves nobody
# port = 22863
```

```bash
yoink serve                        # on the master (Linux: a systemd user unit)
yoink replica join megabox         # on each replica: asks the transfer password once
yoink replica pull                 # fetch the master's edits (the TUI does it by itself)
yoink replica status               # whose copy, and as of when
yoink rekey                        # on the master, after losing a device
```

A replica refuses every edit and says where edits happen. Its copy works
offline, with an "as of" time. Joining a machine that has a vault of its
own needs `--replace`, and keeps that vault aside, never deleted. See
[USERGUIDE → Replicas](USERGUIDE.md#replicas) and
[docs/security.md](docs/security.md#replicas-yoink-serve-yoink-replica).

## Linux

Yoink runs on Linux (checked on Arch with X11 and dwm). The vault key is
in the Secret Service (gnome-keyring, unlocked at login), under the same
service and account as the macOS keychain; `yoink adopt` puts it there.
Without a Secret Service, yoink says `no Secret Service (start
gnome-keyring)` and asks the transfer password each run instead.

**Copying** (X11 since 2.1.0, macOS since 2.4.1): `yoink get --copy`
exits at once, so nothing in it can clear the copy later (and an X11
copy lives only as long as the program that made it). So the copy is
handed to a small helper (`yoink serve-clipboard`, started for you, the
password on its stdin) that holds it until you copy something else or
the clipboard timeout (24 h at most) clears it, then exits. It marks the
copy for clipboard managers to leave out of their history.

## Where's the vault?

One folder on every platform: **`~/.klugutils/data/yoink/`** once that
folder exists (`$KLUG_HOME/data/yoink/`, or `$YOINK_DIR`), else
**`~/.yoink/`**. `yoink path` prints where the vault is; `yoink store
status` says what is there.

- `vault.db` — the vault (SQLCipher 4, raw 32-byte key, WAL)
- `vault.key` — the key wrapped with your transfer password
- `db-key.age`, `db-key.age.recipient` — the key sealed to your recovery
  key, when `~/.klugutils/recovery.pub` exists (`yoink store recover`)
- `config.toml` — unencrypted preferences, every option listed as a
  commented line with its default (`db_path` for an in-place vault,
  `replica_of`, `[serve] devices`, `[serve] port`)
- `replica.json` — on a replica: the copy's hash, entry count and when the
  master last answered
- `serve-snapshot` — on the master while `yoink serve` runs: the copy it
  hands out (deleted after a day unused and when it stops)
- `before-replica-<time>/` — a vault of its own this machine had when it
  joined a master, kept aside
- `vault.yoink.pre-2.0.0`, `vault.yoink.bak` — 1.x's vault and its backup,
  kept by the migration

The folder is 0700 and every file 0600, tightened on every open.

## Vault format

- `vault.db`: SQLCipher 4 (4.20.0 on SQLite 3.54.1, bundled, the same as
  Issei and Ermine), opened with `PRAGMA key = "x'<64 hex>'"` and
  `cipher_memory_security = ON`. Tables `entries` (card fields and tags as
  JSON columns) and `settings`.
- `vault.key`: `YOINKK01 | version | Argon2id costs | salt | nonce`, then
  XChaCha20-Poly1305 over the 32 key bytes with that header as AAD;
  Argon2id at 64 MiB, t=3, p=1 or stronger.
- 1.x's `vault.yoink` (Argon2id + XChaCha20-Poly1305 over MessagePack) is
  read only by `yoink migrate`.

## Tests

```bash
cargo test -p yoink-core -p yoink-desktop   # unit, store, migration, and the CLI contract
scripts/migrate-test.sh                      # the installer in scratch HOMEs, from a real 1.2.0
scripts/old-folder-test.sh                   # a never-moved ~/.yoink stops every install mode (no build)
scripts/audit.sh                             # cargo audit (.cargo/audit.toml says what is kept)
```

The tests never touch your keychain: debug builds take their key from
`YOINK_TEST_KEY` / `YOINK_TEST_KEYSTORE` for scratch folders only.

## User guide

See **[USERGUIDE.md](USERGUIDE.md)** for the full keymap, every screen,
every CLI subcommand, and troubleshooting.

## For contributors

See **[docs/DEVELOPING.md](docs/DEVELOPING.md)** for the developer
reference: architecture, vault format spec, crypto details, the
storage / platform trait contracts, the mobile JNI ↔ Kotlin bridge
pattern, build pipelines, testing strategy, and a file index.

## Releasing

Two paths, same outcome (artifacts on a GitHub Release page):

### Local build (free — preferred)

```bash
scripts/release.sh v0.1.0                 # mac + windows binaries
scripts/release.sh v0.1.0 --android       # also build APK
scripts/release.sh v0.1.0 --dry-run       # build, don't tag or upload
```

Builds on your Mac, packages, tags, and uploads to the Release page
via `gh`. Costs nothing. See `scripts/README.md` for the one-time
toolchain setup (`zig`, `cargo-zigbuild`, `gh`; plus Android Studio
if you'll build APKs).

### GitHub Actions (fallback)

The `Release` workflow still exists for cases where you want a clean
runner build. Trigger it the same way:

```bash
git tag v0.1.0
git push --tags
```

> **Remember**: bump the tag when you want to ship. Merges to `main`
> don't build artifacts. If you forget to tag, the new commits sit in
> `main` and no release is produced.

## License

MIT.
