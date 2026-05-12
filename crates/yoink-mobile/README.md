# yoink-mobile

Read-only Dioxus UI on top of `yoink-core`. Renders the vault that lives
in a cloud-synced folder on the user's device.

## Status

**Skeleton.** The desktop preview builds and runs end-to-end:

```bash
cargo run -p yoink-mobile --release
```

It opens a window, lets you pick a `vault.yoink` file via the OS file
dialog, unlocks with your master password, and shows the entries.

Mobile builds (iOS / Android) are wired through Dioxus features but
not yet exercised in this commit — the document-picker bridge and
biometric/keychain plumbing are TODOs (see [Roadmap](#roadmap)).

## Why a desktop preview?

Dioxus components compile unchanged across desktop / iOS / Android.
Iterating on the UI is dramatically faster on desktop — no Xcode, no
emulator, no signing. Once the UX feels right, we add the mobile
bridges and ship.

## Building mobile (later)

```bash
cargo install dioxus-cli
dx build --platform ios     # macOS + Xcode required
dx build --platform android # Android SDK + NDK required
```

Both require Apple/Google's respective toolchains. See the
[Dioxus mobile docs](https://dioxuslabs.com/learn/0.6/guides/mobile/)
for the full setup.

## Roadmap

- [x] Pick vault file via desktop file dialog (rfd)
- [x] Unlock with master password (uses `yoink_core::vault::load`)
- [x] Show entry list
- [ ] Detail popup with tap-to-copy + auto-clear
- [ ] Group list by category (matches the TUI's view)
- [ ] iOS document picker bridge (UIDocumentPickerViewController)
- [ ] Android document picker bridge (Storage Access Framework)
- [ ] Biometric unlock — store master key in Keychain (iOS) /
      Keystore (Android), gated behind Face ID / fingerprint
- [ ] Auto-lock on background; blur UI in app-switcher
- [ ] Pull-to-refresh on foreground (detect synced file mtime change)

## Architecture

All vault logic comes from `yoink-core`. This crate is purely the
view layer + platform glue:

- `Platform` trait (forthcoming) — abstract over the parts that
  differ per OS: opening files, storing secrets behind biometric.
- Desktop impl uses `rfd` for the file picker and a plain in-memory
  cache (no biometric on desktop).
- iOS and Android impls (forthcoming) will use the system document
  picker and Keychain/Keystore respectively.
