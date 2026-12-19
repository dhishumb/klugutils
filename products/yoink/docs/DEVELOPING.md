# Developing on Yoink

A reference for anyone working *inside* the codebase. End-user docs
live in [`../README.md`](../README.md) and [`../USERGUIDE.md`](../USERGUIDE.md).

> **2.0.0 (the desktop's vault).** The desktop no longer writes the 1.x
> blob described below. `yoink-core`'s `store` feature (on for
> yoink-desktop, off for yoink-mobile) adds:
>
> - `store.rs`: the SQLCipher 4 vault (`vault.db`; tables `entries`,
>   `settings`; `PRAGMA user_version` migrations);
> - `key.rs`: the 32-byte key, its keystore (login keychain via
>   `security-framework`, Secret Service via `keyring` 3; debug-only
>   `YOINK_TEST_KEY` / `YOINK_TEST_KEYSTORE` for scratch accounts), the
>   account rule (klug-paths' `key_account`), background reads with a time
>   limit, and `vault.key` (the key wrapped with the transfer password,
>   `crypto::seal` under the magic `YOINKK01`);
> - `recovery.rs`: `db-key.age`, sealed to the shared recovery recipient;
> - `migrate.rs`: 1.x `vault.yoink` → `vault.db` + `vault.key`, checked
>   field by field before the old file is renamed;
> - `fsutil.rs`: 0700 / 0600 and atomic private writes.
>
> yoink-desktop adds `storage.rs` (the `Layout`: data folder, paths,
> account), `session.rs` (how a call gets the key: keystore, or the
> transfer password, never a dialog for a program), `ops.rs` (init, adopt,
> migrate, unlock, password change, status) and the CLI contract in
> `cli.rs`. The 1.x format below is still read by the migration and by
> yoink-mobile. Security: [`security.md`](security.md).

## Contents

1. [Repository layout](#repository-layout)
2. [Architecture at a glance](#architecture-at-a-glance)
3. [Vault format](#vault-format)
4. [Crypto](#crypto)
5. [Storage abstraction](#storage-abstraction)
6. [Schema evolution](#schema-evolution)
7. [Platform abstraction (yoink-mobile)](#platform-abstraction-yoink-mobile)
8. [Mobile JNI ↔ Kotlin bridge pattern](#mobile-jni--kotlin-bridge-pattern)
9. [Build pipelines](#build-pipelines)
10. [Testing](#testing)
11. [Adding a new frontend](#adding-a-new-frontend)
12. [Conventions](#conventions)
13. [File index](#file-index)

---

## Repository layout

Cargo workspace rooted at `pwdmanager/yoink/`.

```
yoink/
├── Cargo.toml                  # workspace manifest + shared deps
├── Cargo.lock
├── README.md                   # end-user pitch
├── USERGUIDE.md                # end-user manual
├── LICENSE                     # MIT
├── docs/
│   └── DEVELOPING.md           # this file
└── crates/
    ├── yoink-core/             # pure library
    │   ├── src/
    │   │   ├── lib.rs
    │   │   ├── crypto.rs       # KDF + AEAD + header
    │   │   ├── error.rs
    │   │   ├── generator.rs    # password / hex / base64 / alnum
    │   │   ├── import.rs       # Google / Chrome CSV → Entry, dedup
    │   │   ├── model.rs        # Entry, Category, Settings, Vault
    │   │   ├── storage.rs      # VaultReader, VaultWriter, MemoryStorage
    │   │   └── vault.rs        # load / save / init + legacy decoders
    │   └── tests/              # (currently none — unit tests live in src)
    ├── yoink-desktop/          # TUI + CLI binary (the `yoink` executable)
    │   ├── src/
    │   │   ├── main.rs         # entry, dispatches to TUI or CLI
    │   │   ├── lib.rs
    │   │   ├── cli.rs          # clap subcommands
    │   │   ├── tui.rs          # ratatui event loop + screens wiring
    │   │   ├── ui/             # screen renderers
    │   │   │   ├── first_run.rs
    │   │   │   ├── unlock.rs
    │   │   │   ├── list.rs
    │   │   │   ├── detail.rs
    │   │   │   ├── generator.rs
    │   │   │   └── settings.rs
    │   │   ├── clipboard.rs    # the serve-clipboard helper that holds and clears a copy
    │   │   ├── clock.rs        # monotonic-or-wall elapsed time (idle lock, clipboard)
    │   │   ├── config.rs       # AppConfig (config.toml in the data folder)
    │   │   ├── replica.rs      # replica join / pull / status / leave, rekey, the TUI's puller
    │   │   ├── serve.rs        # yoink serve: tailnet-only, listed devices, three routes
    │   │   └── storage.rs      # FilesystemStorage impl
    │   └── tests/              # cli.rs, integration.rs, no_copies.rs, replica.rs, linux.rs
    └── yoink-mobile/           # Dioxus UI (desktop preview + Android target)
        ├── src/
        │   ├── main.rs         # Dioxus components, state, copy helpers
        │   ├── platform.rs     # Platform trait + per-target impls
        │   └── style.css       # included via include_str!
        ├── android-bridge/
        │   ├── BiometricBridge.kt       # Kotlin: AndroidKeyStore + BiometricPrompt
        │   ├── DocumentPickerBridge.kt  # Kotlin: SAF + ContentResolver
        │   └── README.md                # Integration steps for the dx-generated project
        ├── Cargo.toml
        └── README.md
```

## Architecture at a glance

```
                ┌────────────────────────────────────────┐
                │  yoink-core (library)                  │
                │  no platform deps                      │
                │                                        │
                │   crypto · model · vault · generator   │
                │                                        │
                │   trait VaultReader { … }              │
                │   trait VaultWriter { … }              │
                └─────────────────┬──────────────────────┘
                                  │
                ┌─────────────────┼─────────────────┐
                │                                   │
                ▼                                   ▼
   ┌──────────────────────┐         ┌────────────────────────────┐
   │  yoink-desktop (bin) │         │  yoink-mobile (bin)        │
   │                      │         │                            │
   │  TUI + CLI           │         │  Dioxus components         │
   │  FilesystemStorage   │         │  Platform trait            │
   │  (impls both traits) │         │     ├── DesktopPlatform    │
   └──────────────────────┘         │     └── AndroidPlatform    │
                                    │           (JNI → Kotlin)   │
                                    └────────────────────────────┘
```

Key invariant: **`yoink-core` knows nothing about filesystems, GUIs,
clipboards, or the network.** Frontends bring those.

## Vault format

The on-disk file is one AEAD payload with a versioned plaintext header
bound as additional authenticated data.

```
+-------+--------+--------+--------+--------+-------+-------+----------+--------+
| magic | ver    | m_cost | t_cost | p_cost | salt  | nonce |  ciphertext      |
|  8 B  | 2 B le | 4 B le | 4 B le | 4 B le | 32 B  | 24 B  |   variable + 16  |
+-------+--------+--------+--------+--------+-------+-------+----------+--------+
\_____________________________ AAD (78 B) ___________________________/
                                                                ChaCha20-Poly1305
                                                                tag included
```

- **magic**: `"YOINKv01"` — eight bytes, identifies the file.
- **version**: current format version, currently `1`. Bumped only if
  we change anything in the *header* — plaintext schema changes are
  handled via serde (see [Schema evolution](#schema-evolution)).
- **KDF params**: Argon2id m / t / p, persisted so older vaults still
  decrypt after we bump defaults.
- **salt**: per-vault, 32 bytes from `OsRng`.
- **nonce**: per-save, 24 bytes from `OsRng` (XChaCha extended nonce).
- **ciphertext**: AEAD output of MessagePack-encoded `Vault`. The full
  78-byte header is passed as AAD so flipping any header byte fails
  the AEAD tag.

Magic + version live in `crypto.rs`. `Header::encode` / `Header::decode`
do the wire format.

## Crypto

- **KDF**: Argon2id v0x13, default `m=64 MiB, t=3, p=1` → 32-byte key.
  Persisted in the header so we can tune defaults without breaking
  older vaults.
- **AEAD**: ChaCha20-Poly1305 (the X variant, 24-byte nonce). Single
  AEAD operation per save — the whole encoded vault is one ciphertext.
- **Nonce**: fresh 24-byte random per save. With 24-byte nonces and
  per-save freshness, nonce reuse is statistically impossible at
  realistic vault-save volumes.
- **Plaintext zeroization**: `crypto::scrub` overwrites plaintext
  buffers after they leave the boundary. Since 2.4.1 an `Entry` zeroes
  its password, notes and card fields when dropped (its `Drop`, so its
  fields cannot be moved out); a copy a `String` made while growing, or
  one made by a library, is not covered.

All in `crates/yoink-core/src/crypto.rs`. Tests in the same file cover
round-trip, byte-flip corruption (header + ciphertext), wrong-password
rejection, and bad magic.

## Storage abstraction

Two thin traits in `yoink-core/src/storage.rs`:

```rust
pub trait VaultReader {
    fn exists(&self) -> bool;
    fn load_bytes(&self) -> Result<Vec<u8>>;
}

pub trait VaultWriter {
    fn save_bytes(&self, bytes: &[u8]) -> Result<()>;
}
```

The vault module's public API takes the traits, not paths:

```rust
pub fn load<R: VaultReader + ?Sized>(r: &R, password: &[u8]) -> Result<Vault>;
pub fn save<W: VaultWriter + ?Sized>(w: &W, v: &Vault, password: &[u8]) -> Result<()>;
pub fn init<S: VaultReader + VaultWriter + ?Sized>(s: &S, password: &[u8]) -> Result<()>;
```

Implementations:

- **`MemoryStorage`** (yoink-core, behind `#[cfg(any(test, …))]`-ish
  pattern but currently always available) — `Mutex<Option<Vec<u8>>>`.
  Used by unit tests.
- **`FilesystemStorage`** (yoink-desktop) — atomic write: tmp → fsync
  → rename, rotates `.bak` first.
- **`PlatformVaultStorage`** (yoink-mobile) — thin wrapper around the
  `Platform::read_vault_bytes()` JNI call. The actual reads happen on
  the platform side.

## Schema evolution

The plaintext inside the AEAD payload is MessagePack with **named
fields** (`rmp_serde::to_vec_named`). Named-field MessagePack honors
`#[serde(default)]` for missing fields, so adding a field to `Settings`
or `Entry` doesn't break older vaults.

For the historical bincode era (when we couldn't add fields safely),
`yoink-core/src/vault.rs` keeps legacy structs and a fallback decode
chain:

```rust
fn try_decode(bytes: &[u8]) -> Result<Vault> {
    if let Ok(v) = rmp_serde::from_slice::<Vault>(bytes) { return Ok(v); }       // current
    if let Ok(v) = bincode::deserialize::<Vault>(bytes)        { return Ok(v); } // current bincode
    if let Ok(v) = bincode::deserialize::<LegacyVaultV2>(...)  { return Ok(v.into()); }
    if let Ok(v) = bincode::deserialize::<LegacyVaultV1>(...)  { return Ok(v.into()); }
    …surface a useful error…
}
```

`save` always writes the current format, so every vault upgrades on
first save after load.

### To add a new field

1. Add the field to `Vault` / `Settings` / `Entry` in `model.rs` with
   `#[serde(default)]`.
2. Done. Existing vaults decode with the default; the next save
   persists the field.

### To rename / repurpose a field

That's a breaking change. Bump the format version in the header, write
a new legacy decoder, and add to the fallback chain.

## Platform abstraction (yoink-mobile)

`yoink-mobile/src/platform.rs` defines a single trait that covers all
the per-OS-different parts of the mobile UI:

```rust
pub trait Platform: Send + Sync + 'static {
    // Biometric-gated key storage
    fn biometric_available(&self) -> bool;
    fn store_master_key(&self, key: &[u8]) -> Result<(), String>;
    fn retrieve_master_key(&self) -> BiometricResult;
    fn clear_master_key(&self) -> Result<(), String>;

    // Native vault picker
    fn pick_vault(&self) -> Option<String>;
    fn read_vault_bytes(&self) -> Result<Vec<u8>, String>;
    fn last_vault_location(&self) -> Option<String>;
    fn clear_vault_location(&self) -> Result<(), String>;
}
```

A process-wide singleton (`OnceLock<Box<dyn Platform>>`) is installed
in `main()` via `platform::install`; everywhere else calls
`platform::current()`.

Impls:

- **`DesktopPlatform`** — in-memory key cache; rfd dialog → PathBuf →
  `std::fs::read`. No biometric.
- **`AndroidPlatform`** — JNI calls into the Kotlin bridge objects.

## Mobile JNI ↔ Kotlin bridge pattern

Where the heavy lifting on Android happens. The pattern is the same
for biometric and document-picker:

1. **Rust side (`platform.rs`, `android` module)** — `with_env`
   helper uses `ndk_context::android_context()` to get the `JavaVM`
   and `Activity`. Attach the current thread, look up the Kotlin class
   by name (`dev/yoink/BiometricBridge`), call a static method, marshal
   the result back to a Rust type.

2. **Kotlin side (`android-bridge/*.kt`)** — `@JvmStatic` methods on
   an `object` (Kotlin singleton). All the platform API work
   (KeyStore, BiometricPrompt, ContentResolver, SharedPreferences) is
   here in idiomatic Kotlin.

3. **Async → blocking adapter** — `BiometricPrompt` and
   `ActivityResultLauncher` are inherently async + Activity-bound.
   The Kotlin side wraps each call in a `CountDownLatch` +
   `AtomicReference<…>`, fires the operation on the UI thread, and
   blocks the calling (JNI) thread until the callback fires. The
   Rust side sees a synchronous call.

4. **Activity registration** — `ActivityResultLauncher` registration
   has to happen during `MainActivity.onCreate` *before* the activity
   reaches the STARTED state. The Kotlin bridges expose a
   `register(activity)` static method that MainActivity must call.

Why a Kotlin helper instead of pure JNI: every Android security API
is heavy on builder patterns and lambdas. Writing them through JNI
multiplies the line count by 3–5× and forces you to manage JVM lambda
classes by hand. A 100-line Kotlin file is much easier to maintain.

## Build pipelines

### Desktop (yoink-desktop)

```bash
cargo build --release -p yoink-desktop
./target/release/yoink              # TUI
./target/release/yoink ls           # CLI
```

Standard Rust workspace build. Binary name `yoink`, set via `[[bin]]`
in `crates/yoink-desktop/Cargo.toml`.

### Mobile preview (yoink-mobile on desktop)

```bash
cargo run -p yoink-mobile --release
```

Default feature `desktop` enables `dioxus/desktop` + `rfd`. Opens a
WebView window via wry. Use this for UI iteration.

### Local release scripts (the cheap path)

`scripts/release.sh` builds everything on your Mac and uploads to a
GitHub Release. Free. Targets: `aarch64-apple-darwin`,
`x86_64-apple-darwin`, `x86_64-pc-windows-gnu`, and optionally the
Android APK via `dx build --platform android` when `--android` is
passed. See `scripts/README.md` for the prerequisites and per-flag
behavior.

This is the recommended path for solo development. The Actions-based
release workflow is kept as a fallback for clean-runner reproducibility.

### CI + automated releases

`.github/workflows/` has two jobs:

- **`ci.yml`** — runs on every PR + push to `main`. `cargo test`,
  `cargo clippy`, `cargo fmt --check` on Linux only (Linux skips
  `yoink-mobile` since WebKitGTK isn't installed on the runner; the
  mobile crate is tested locally on macOS instead). No artifacts.
  Kept Linux-only because macOS Actions runners cost 10× the
  minutes on private repos.

- **`release.yml`** — **tag-driven**, not commit-driven. Triggers on
  `git push --tags` when the tag matches `v*`, plus
  `workflow_dispatch` for manual re-runs.

  ```bash
  git tag v0.1.0
  git push --tags          # ← this is what kicks off the release
  ```

  Cross-compiles `yoink-desktop` for `aarch64-apple-darwin` and
  `x86_64-unknown-linux-gnu` only (Apple Silicon + Linux — a trimmed
  matrix to keep the cost-per-release predictable). Packages each as
  `yoink-<tag>-<target>.tar.gz` with the README/USERGUIDE/LICENSE
  bundled, computes SHA-256 checksums, and publishes a GitHub
  Release at the tag. Last ~20 commits are auto-included as a
  changelog.

The release workflow needs `contents: write` on `GITHUB_TOKEN` — set
on the job, no manual secret config needed.

#### "I merged to main but nothing happened"

That's the intended behavior. `main` only collects changes; releases
happen when you tag. If you want to add Apple-Intel / Windows targets
back to the matrix, edit `release.yml`'s matrix.

#### Distribution while the repo is private

GitHub Release assets on a private repo still require the downloader
to have repo access. To share with non-collaborators:

- **Easiest**: invite them as a collaborator (read access is enough).
- **Anonymous distribution** without making the source public: add a
  second workflow that uploads the same artifacts to a public
  location — a separate public repo's Releases, an R2/S3 bucket, etc.
  The build job stays the same; only the upload step changes.

### Mobile target (yoink-mobile on Android)

Tooling:
- Android Studio (SDK + NDK)
- `cargo install dioxus-cli`
- `rustup target add aarch64-linux-android armv7-linux-androideabi`

```bash
dx build --platform android -p yoink-mobile
```

First run generates `gen/android/` (a Gradle project). Per-project
steps in `crates/yoink-mobile/android-bridge/README.md`:

1. Copy both `.kt` files into the package dir.
2. Add AndroidX deps to `build.gradle.kts`.
3. Add the `USE_BIOMETRIC` manifest permission.
4. Add `DocumentPickerBridge.register(this)` to `MainActivity.onCreate`.

Then `dx serve --platform android` deploys + hot-reloads onto a
connected device (`adb devices`).

## Testing

```bash
cargo test --workspace
```

Linux adds `crates/yoink-desktop/tests/linux.rs` (2.1.0): a copy read by
another X client after `yoink` exits, cleared after the timeout, and
left alone once another program owns the clipboard (needs `DISPLAY`: a
scratch Xvfb, never :0; without one it checks the error line); the key
going to the Secret Service on `init` and `adopt`, and the vault
opening from it (only with `YOINK_TEST_SECRET_SERVICE=1`, inside
`dbus-run-session` with its own gnome-keyring unlocked by a test
password; it says why otherwise); and no Secret Service on the bus. The
three terminal tests in `tests/cli.rs` need expect(1): on a Linux box
without it they say so and do not run (macOS ships it).

The clipboard helper (2.4.1) is tested on every platform without the
real clipboard: `clipboard::tests` drive `serve_on` / `watch` with a
board and a clock in memory (cleared at the timeout and not before; a
newer copy ends the watch untouched; "never" is a day; a machine asleep
clears on waking), and on macOS the AppKit board itself on a private
pasteboard (`pasteboardWithUniqueName`, never the user's); `tests/cli.rs` runs `yoink get --copy` against a
file board (`YOINK_TEST_CLIPBOARD`, debug builds only) and checks the
copy outlives the command, is cleared, and that the helper exits, that
a newer copy ends the older helper, and that `store status` reports a
timeout held to 24 h; `tests/no_copies.rs` has a global allocator scan
every freed heap block for the copied text and for a locked vault's
secrets (one test in that binary, so no other test's blocks are
scanned).

Replicas (`yoink serve`, `yoink replica`, `yoink rekey`) are tested with
no tailnet and no network beyond 127.0.0.1: `serve::tests` (the device
list, whois parsing, a hung `tailscale` killed in time, the snapshot
replaced and deleted after a day on an injected clock), `replica::tests`
in yoink-desktop (a master server thread and a replica in scratch
folders: join, pull, 403, the three routes, a wrong password, `--replace`,
rekey, a hung, cut-off or altered pull), `yoink_core::replica::tests`
(the snapshot format, and a snapshot taken during bursts of writes never
torn), and `tests/replica.rs`, which runs the built `yoink serve` and
`yoink replica` in two scratch HOMEs. Tailscale is stood in for by
`YOINK_TEST_TAILNET=<dir>` (debug builds only: a file `ip` with the
address to bind, a file `whois` with the caller's name; no `ip` is no
tailnet), and `YOINK_TEST_KEYSTORE=tripwire:<file>` is a keystore that
records any touch and fails, to prove `yoink serve` never reads the key.
Servers bind 127.0.0.1 on ports 47400–47599 (unit) and 47600–47699
(`tests/replica.rs`), 10 per test.

Current count on macOS: **151 tests**, 1 ignored (63 in yoink-core, 54 in
yoink-desktop unit, 20 in `tests/cli.rs`, 5 in `tests/integration.rs`,
1 in `tests/no_copies.rs`, 8 in `tests/replica.rs`; `tests/linux.rs`
runs on Linux only; the ignored one is the real-keychain round trip). The installer has a scratch-HOME test
of its own, `scripts/migrate-test.sh` (a test vault with a known test
password; needs `expect`), and `scripts/old-folder-test.sh` checks in
seconds, with no build, that moving `~/.yoink` has ended (klugutils tag
`last-migrate`): `--migrate` refuses with the pointer line, and every
mode refuses while `~/.yoink` is a real folder and
`~/.klugutils/data/yoink` is missing.

### Test placement

- **yoink-core unit tests** — inline in each module (`#[cfg(test)] mod
  tests`). Use `MemoryStorage` from `yoink-core::storage`. Examples:
  vault.rs covers round-trip, wrong password, legacy decoding;
  crypto.rs covers byte-flip, truncation, wrong magic.
- **yoink-desktop unit tests** — `storage.rs` covers atomic write +
  `.bak` rotation against a `tempfile::TempDir`.
- **yoink-desktop integration tests** —
  `crates/yoink-desktop/tests/integration.rs`. Full lifecycle
  (init/add/save/load/rotate), settings persistence, master password
  rotation, generator formats, legacy format upgrade, custom
  categories, vault relocation, builtin-name collision.

### Adding a test

If it doesn't need the filesystem, put it in `yoink-core` (faster,
isolated). If it needs `FilesystemStorage`, put it in `yoink-desktop`.

### What's *not* tested

- TUI rendering — `ratatui` doesn't have a great snapshot story. The
  state machines underneath (search mode, edit modes, screen
  transitions) are well-tested via direct calls though.
- Dioxus rendering — no tests on the UI components themselves; logic
  lives in `yoink-core` and is covered there.
- Real Android/iOS bridges — no emulator in CI yet.

## Adding a new frontend

To add a fourth crate (browser extension, web vault viewer, CLI for
a different shell, whatever):

1. `cargo new --lib crates/yoink-<name>` (or `--bin`).
2. Add to `Cargo.toml` workspace members.
3. Depend on `yoink-core.workspace = true`.
4. Implement `VaultReader` + (optionally) `VaultWriter` for whatever
   storage backs your frontend.
5. Call `yoink_core::vault::load(&storage, password)` to get a `Vault`.
6. Render however you want.

You don't need to touch `yoink-core` or `yoink-desktop`. The shared
crypto, vault format, and generator are reused as a library.

## Conventions

### Error handling

- One error type in `yoink-core/src/error.rs`: `Error` + `Result<T> =
  std::result::Result<T, Error>`.
- Variants are user-facing — they're displayed to humans in CLI
  output and TUI overlays. Add a new variant rather than overloading
  `Error::Msg` if the error has structured meaning (e.g.
  `BadPassword`, `BadFormat`).
- `Error::Msg(String)` is the catch-all for stringly-typed errors.
  Fine to use, but prefer a typed variant if you'd want to match on it.

### Secrets

- The master password is a plain `String` while held in memory and
  cleared (set to `String::new()`) on lock. Best-effort, no
  `ZeroizeOnDrop` — Rust `String` reallocs make true zeroization
  imperfect without a custom type.
- The derived key passes through `SecretBox<[u8; 32]>` (from `secrecy`)
  which does zeroize on drop.
- Plaintext after decryption is overwritten via `crypto::scrub` (uses
  `zeroize::Zeroize`) before being dropped.
- Vault on disk: never appears unencrypted at rest. Atomic save means
  there's no "half-decrypted" tmp file window.

### Code style

- `cargo clippy` clean (style nits accepted, but no errors).
- Comments explain *why*, not what. Don't restate what the code says.
- Public APIs in `yoink-core` get doc comments. Internal helpers
  usually don't.

### Dependencies

- New deps in `yoink-core`: must be no_std-friendly or at least
  `default-features = false`-friendly. We don't want web/file
  dependencies leaking into the library.
- New platform-specific deps (Android JNI, iOS Security): gate behind
  `[target.'cfg(target_os = "…")'.dependencies]` so desktop builds
  don't pull them in.

## File index

Quick map of "where does X live":

| Concern | Crate / file |
| --- | --- |
| Argon2id / ChaCha20-Poly1305 | `yoink-core/src/crypto.rs` |
| Magic bytes + header layout | `yoink-core/src/crypto.rs` |
| Vault, Entry, Category, Settings | `yoink-core/src/model.rs` |
| Schema-evolution decoders | `yoink-core/src/vault.rs` |
| Password / hex / base64 generation | `yoink-core/src/generator.rs` |
| CSV import (Google / Chrome / Edge / Brave) | `yoink-core/src/import.rs` |
| Trait: VaultReader / VaultWriter | `yoink-core/src/storage.rs` |
| In-memory test storage | `yoink-core/src/storage.rs` (MemoryStorage) |
| Filesystem storage (atomic write, .bak) | `yoink-desktop/src/storage.rs` |
| AppConfig + config.toml (data folder: klug-paths, `~/.klugutils/data/yoink` else `~/.yoink`) | `yoink-desktop/src/config.rs` |
| TUI event loop + screen wiring | `yoink-desktop/src/tui.rs` |
| TUI screens | `yoink-desktop/src/ui/*.rs` |
| CLI subcommands | `yoink-desktop/src/cli.rs` |
| `yoink serve`: Tailscale address, whois, device list, the three routes, snapshots | `yoink-desktop/src/serve.rs` |
| `yoink replica join/pull/status/leave`, `rekey`, the TUI's background pull | `yoink-desktop/src/replica.rs` |
| Snapshot format, key-less stable copy, verify-and-swap install | `yoink-core/src/replica.rs` |
| Read-only open, rekey, settling a copied database | `yoink-core/src/store.rs` |
| The edit refusal on a replica | `yoink-desktop/src/storage.rs` (`refuse_if_replica`) |
| systemd user unit for `yoink serve` (not installed) | `scripts/yoink-serve.service` |
| Clipboard auto-clear | `yoink-desktop/src/clipboard.rs` |
| Dioxus UI components | `yoink-mobile/src/main.rs` |
| Platform trait | `yoink-mobile/src/platform.rs` |
| Kotlin: biometric + KeyStore | `yoink-mobile/android-bridge/BiometricBridge.kt` |
| Kotlin: document picker + SAF | `yoink-mobile/android-bridge/DocumentPickerBridge.kt` |
| Android integration steps | `yoink-mobile/android-bridge/README.md` |
