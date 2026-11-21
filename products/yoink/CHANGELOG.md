# Changelog

## v1.2.0 (2026-11-20)

- **The vault's folder moves to `~/.klugutils/data/yoink`.** Every
  klugutils tool now keeps its files in one folder under
  `~/.klugutils/data/` (`$KLUG_HOME/data/` when set). Yoink reads the
  vault and `config.toml` there once that folder exists, and from
  `~/.yoink` until then, so a machine that hasn't moved keeps working.
  A `vault_path` in `config.toml` still wins.
- **`scripts/install.sh`**, what `klug install` and `klug update` now
  run: the same `cargo install --locked --force` into `~/.cargo/bin`.
  `--migrate` (what `klug migrate` runs, once) renames `~/.yoink` to
  `~/.klugutils/data/yoink`, points a `vault_path` that named the old
  folder at the new one, installs, and checks the vault is a yoink
  vault at the new path without unlocking it. Any failure renames the
  folder back, restores `config.toml` and the previous binary, and
  exits non-zero. `scripts/migrate-test.sh` runs it in a scratch HOME
  against a test vault, with failures injected.
- **`yoink path`** prints where the vault is and checks it is a yoink
  vault, asking for no password.
- `yoink adopt` and `yoink path` share one header check.

## v1.1.0 (2026-11-20)

- **Import from Google Password Manager, Chrome, Edge or Brave:**
  `yoink import <csv> [--tag t] [--dry-run] [--delete]`. Rows that exactly
  match an entry already in the vault are skipped, so running it again is
  safe; `--dry-run` previews without touching the vault; `--delete`
  overwrites and removes the CSV afterwards (it holds every password in
  plaintext). README and USERGUIDE cover the export steps.
- **Safer save:** the new vault is written and synced to a temp file
  before the old one is rotated to `.bak`, and the folder entry is synced
  after the rename, so a failed write never leaves the vault missing.

## v1.0.2 (2026-11-20)

- **No notice after a build.** Cargo 1.100 ended every build with a
  future-incompatibility notice for `block`, which comes from the mobile
  app's desktop preview (dioxus 0.6). `.cargo/config.toml` turns it off
  until the dioxus upgrade. No behaviour change.

## v1.0.1 (2026-11-20)

- **No Cargo warnings on Rust 1.100.** Cargo 1.100 warns about manifest
  entries nothing uses: the unused `anyhow` and `tui-input` dependencies of
  `yoink-desktop` and the workspace `description` (each crate has its own)
  are gone. No behaviour change.

## v1.0.0 (2026-11-14)

The first release under the version scheme the other tools use, made from
the last commit before Yoink joins klugutils.

- **Android:** `yoink-mobile` gates `arboard` to the targets that have it,
  and the Android build script patches itself.
- **README:** a banner. `dist/` is ignored.

## v0.1.0 (2026-05-14)

The first release:
- **Interfaces:** a terminal UI and a scriptable CLI over one encrypted vault.
- **Encryption:** Argon2id derives the key from the master password, and
  ChaCha20-Poly1305 seals the vault, with the header bound as AAD.
- **Organising entries:** categories, custom categories, tags and search.
- **Safe saving:** atomic writes and a rotating backup.
- **Builds** for macOS (Apple Silicon and Intel) and Windows, plus an
  Android APK.
