# Yoink 2.0.0: on the same stack as the other tools

## Goal

The user's words (2026-11-14):
- "yoink dont worry about andriod right now. just make sure it works on mac and linux and is part of this utils repo we have"
- "and obviously on the same stack"
- Asked how far, they chose the same install and signing, the same storage, and Linux like the others: "i feel yoink on its own will use ratatui. but it will also be part of pluck similar to what we do with kludge and other utils".

Yoink 1.0.0 (released 2026-11-14) is a ratatui TUI plus CLI over one file, `vault.yoink`. That file is sealed with a key derived from the master password (Argon2id, then ChaCha20-Poly1305, with the header as AAD), and it has no installer. 2.0.0 puts it on the stack the other tools share, `products/pluck/docs/plans/security-baseline.md`, so klug installs, signs and checks it like the rest.

## Design
1. **Storage, per baseline §2.** The vault becomes a SQLCipher database (`rusqlite` `bundled-sqlcipher`, the same version as Issei, so one SQLCipher across the tools) in Yoink's data dir.
   - **The key** is 32 random bytes in the Keychain: service `dev.dhishumb.yoink`, account `db-key`, `WhenUnlockedThisDeviceOnly`, never iCloud. It is read through `security-framework` as Issei and Pluck do.
   - **On Linux** the key is in the Secret Service (libsecret, collection `login`), with the same service and account. A headless box with no Secret Service refuses to start rather than store the key in plain text. The details follow the Linux report.
2. **Recovery, per baseline §2b and §2c.**
   - Yoink seals its `db-key` to `~/.config/dhishumb/recovery.pub` as `<data dir>/db-key.age`, like every other tool. It does this on start when `recovery.pub` exists and the blob is missing.
   - `yoink store recover` rebuilds the Keychain item from the recovery secret and proves it opens the vault.
   - `pluck recovery status` lists Yoink.
3. **The master password.** It is the only thing protecting today's vault. In 2.0.0 day-to-day unlock comes from the Keychain, like the others: the login keychain and the recovery key protect the vault, not a typed password.
   - **Why:** the user chose "same storage too".
   - The master password is needed once, to migrate. After that it is retired, and the 2.0.0 README's threat model says so plainly.
   - *Option to confirm with the user before building:* keep an optional master password (`yoink lock`) for those who want it as well.
4. **Migration (the "upgrades never disrupt" rule):**
   - `yoink migrate` asks for the master password once, decrypts `vault.yoink`, and writes the SQLCipher vault.
   - It then re-reads every entry from the new vault and compares them field by field with the old one.
   - Only then is the old file renamed to `vault.yoink.pre-2.0.0`, which is kept and never deleted.
   - Any mismatch aborts, leaving the old vault untouched and in use.
   - The installer runs it on upgrade, after a backup copy.
5. **Install, per the others' `scripts/install.sh`.** The smallest one, Issei's, is the model:
   - build, back up the old binary and the vault, then sign;
   - signing uses `SIGN_IDENTITY` (the shared `klugutils-codesign` from phase 3), else `yoink-codesign`;
   - install to `~/.local/bin/yoink` (it is in `~/.cargo/bin` today, and the installer removes that copy after proving the new one);
   - prove the key opens the vault, and roll back on failure;
   - `--upgrade` for upgrades.
   - **On Linux:** the same without signing.
6. **Gates, as the others:**
   - `cargo fmt --check`;
   - `cargo clippy --all-targets -- -D warnings`: fix the two `collapsible_if`s, at vault.rs:219 and cli.rs:134;
   - `cargo test`;
   - `scripts/audit.sh` (cargo-audit, as the others);
   - a CHANGELOG entry per release.
   - `yoink-mobile` (Android) is left out of the gates for now; it isn't built on this stack.
7. **CLI contract for Pluck,** for a later Pluck release, modelled on Kludge's `--json` verbs:
   - `yoink ls --json` and `yoink get <query> --json`: entries with secrets masked;
   - `yoink reveal <id> --field password`, which prints one value to stdout for Pluck to place as a secret clip that clears itself (the value is never in argv or the log);
   - exit codes: 0 ok, 1 not found, 2 usage, 3 locked or no key.
   - Pluck's side (a "Passwords" entry, generic naming) is designed with the user before it is built.
8. **The TUI stays ratatui.** No egui window; Pluck is the GUI way in.
9. **Version 2.0.0,** because the storage change breaks the vault format.

## Before building
- **The user's work in progress:** 11 uncommitted files (CSV import) touch `storage.rs` and `cli.rs`, exactly where this change goes. The user commits or parks it first, then 2.0.0 builds on top.
- **The Linux report:** what the other tools do for the Secret Service.
- **Where to build:** Yoink is still developed in its own repo (the mirror phase), so the build happens in `~/source/rust/pwdmanager/yoink`, and klugutils takes it through `klug sync`.

## Tests that must pass
- **Gates:** all those in Design 6.
- **Migration:**
  - a fixture `vault.yoink` (made with 1.0.0, known master password) migrates, and every entry matches;
  - a wrong password changes nothing;
  - a write failure partway through leaves the old vault in use;
  - running it again is a no-op.
- **Key:**
  - a missing Keychain item gives a clear error that points to `yoink store recover`;
  - with a scratch `recovery.pub`, `db-key.age` is written, and recovering from it opens the vault.
  - The tests use a scratch Keychain account, never the real `db-key`.
- **Install:** with a scratch HOME (Ply isolated per the usual rule): the first install; an upgrade from 1.0.0 with migration; a forced failure that rolls back.
- **JSON:** golden outputs for `ls`, `get` and `reveal`, plus the exit codes.
- **Linux:** builds and tests pass in a container. The Secret Service paths run against a scratch `gnome-keyring` or `dbus` session.
