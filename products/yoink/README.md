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

A local-only password manager with a terminal UI and a scriptable CLI.
Built in Rust. No cloud, no telemetry, one encrypted file on disk.

## Why

- **Local-only.** Your vault never leaves your machine. There is no sync,
  no account, no server.
- **Strong encryption at rest.** Argon2id derives the key from your
  master password; ChaCha20-Poly1305 authenticates every byte. Header
  is bound as AAD so it cannot be tampered with.
- **TUI for browsing, CLI for scripting.** Same vault, two interfaces.
- **Categories, custom categories, tags, search.** Built for everyday
  use, not just a credential dump.
- **Atomic writes + rotating backup.** A crash mid-save can never
  corrupt the vault.

## Threat model

Yoink protects against:

- A stolen disk image / lost laptop (encrypted at rest).
- Shoulder-surfers (secrets masked by default, auto-clearing clipboard).
- Casual file-system snooping.

Yoink does **not** protect against:

- Malware running as your user (keyloggers, memory readers).
- Root-level attackers.
- An evil-maid attack with persistent physical access.

## Install

You need Rust ≥ 1.75 (uses edition 2024).

```bash
cd pwdmanager/yoink
cargo build --release -p yoink-desktop
# the binary is at ./target/release/yoink
```

Optionally put it on your PATH:

```bash
cp target/release/yoink ~/.local/bin/yoink
```

Or install it into `~/.cargo/bin` the way klugutils does:
`scripts/install.sh` (`cargo install --locked --force`).

## Workspace

This repo is a Cargo workspace with three crates:

- **`yoink-core`** — pure library: vault format, crypto, model,
  generator. No platform deps. Frontends provide their own storage
  implementation via the `VaultReader` / `VaultWriter` traits.
- **`yoink-desktop`** — the TUI + CLI binary that ships as `yoink`.
- **`yoink-mobile`** — Dioxus read-only UI; runs as a desktop preview
  today (`cargo run -p yoink-mobile`), targets iOS/Android once the
  platform bridges land. See
  [USERGUIDE → Mobile (preview)](USERGUIDE.md#mobile-preview).

## Quickstart

```bash
yoink init               # one-time: create vault, set master password
yoink                    # launch TUI
yoink add                # add an entry from the CLI
yoink ls                 # list everything
yoink get github -c      # find "github" and copy password (15s auto-clear)
yoink gen --length 24    # generate a 24-char password
yoink import ~/Downloads/"Google Passwords.csv" --tag google   # bring in Chrome / Google logins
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

## Onboarding a new machine

Put your `vault.yoink` inside a folder that's already synced by your
cloud drive client of choice (Drive, iCloud, OneDrive, Dropbox, ...).
On the new machine:

```bash
yoink adopt ~/Dropbox/yoink/vault.yoink
yoink                    # unlock with your master password
```

…or just launch `yoink` and pick **Use existing vault** from the
first-run menu. See [USERGUIDE.md](USERGUIDE.md#syncing-across-machines)
for the details. Yoink never talks to cloud APIs — sync is your cloud
client's job; yoink just reads the file.

## Where's the vault?

By default, both the vault and the unencrypted config live in one
folder on every platform: **`~/.klugutils/data/yoink/`** once that
folder exists (`$KLUG_HOME/data/yoink/` when set), else **`~/.yoink/`**.
`scripts/install.sh --migrate` (what `klug migrate` runs) moves
`~/.yoink` there once. `yoink path` prints where the vault is.

- `vault.yoink` — the encrypted vault
- `vault.yoink.bak` — rotating backup of the previous version
- `config.toml` — unencrypted preferences (holds the
  `vault_path` override if you change the location via **Settings →
  Vault location** inside the TUI)

## Vault format

- Argon2id KDF (Argon2 v0x13, m=64 MiB, t=3, p=1) → 32-byte key.
- ChaCha20-Poly1305 AEAD with a random 24-byte nonce per save.
- Header (`magic | version | KDF params | salt | nonce`) is bound as AAD.
- Plaintext is MessagePack-with-named-fields, so adding a new field
  to the schema doesn't break older vaults.
- Older bincode-encoded vaults are decoded on load and rewritten in
  MessagePack on the next save.

## Tests

```bash
cargo test
```

The suite covers crypto round-trips (including byte-flip corruption),
vault I/O, atomic write + rotation, generator formats, settings
persistence, master-password rotation, vault relocation, custom
categories, legacy-format migration, and Google/Chrome CSV import. 44
tests at last count.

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
