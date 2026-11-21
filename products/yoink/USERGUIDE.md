# Yoink — User Guide

Yoink has two interfaces:

- A **TUI** (terminal user interface) for everyday browsing and editing.
- A **CLI** for scripts, one-shot lookups, and quick generation.

Both read and write the same encrypted vault file. Running `yoink`
with no subcommand launches the TUI; everything else is a CLI command.

---

## Contents

1. [First-time setup](#first-time-setup)
2. [Syncing across machines](#syncing-across-machines)
3. [The TUI](#the-tui)
   - [First-run screen](#first-run-screen)
   - [Unlock screen](#unlock-screen)
   - [List view](#list-view)
   - [Search mode](#search-mode)
   - [Detail popup](#detail-popup)
   - [Edit screen — INSERT and NORMAL modes](#edit-screen--insert-and-normal-modes)
   - [Generator screen](#generator-screen)
   - [Settings screen](#settings-screen)
4. [Mobile (preview)](#mobile-preview)
5. [CLI reference](#cli-reference)
6. [Importing from Google Password Manager / Chrome](#importing-from-google-password-manager--chrome)
7. [Categories](#categories)
8. [Generator formats](#generator-formats)
9. [Backups, atomic writes, and the .bak file](#backups-atomic-writes-and-the-bak-file)
10. [Migrating from older yoink builds](#migrating-from-older-yoink-builds)
11. [Troubleshooting](#troubleshooting)
12. [Keymap cheat sheet](#keymap-cheat-sheet)

---

## First-time setup

Two equivalent ways to create your first vault:

**From the CLI:**

```bash
yoink init
```

**From the TUI:** just run `yoink`. If no vault exists at the configured
location, you'll be dropped into the [first-run
screen](#first-run-screen) where "Create new vault" runs the same flow
interactively.

Either way, you'll be asked for a master password twice. Pick something
you can remember and that has serious entropy — this password is the
only thing standing between an attacker with your disk and your data.
Yoink enforces a minimum of 8 characters but won't otherwise judge.

After init:

```bash
yoink           # launch TUI
yoink add       # or use the CLI directly
```

---

## Syncing across machines

**Yoink does not sync.** It has no servers, no accounts, no cloud
integrations, no OAuth. Your vault is one local file. To use it on
multiple machines, you provide your own sync layer — typically by
putting the vault file inside a folder that's already synced by a cloud
drive client.

### The setup (one-time)

1. **Pick a cloud drive** you already use: Google Drive, iCloud Drive,
   OneDrive, Dropbox, or anything else that mounts a folder on disk.
2. **Create the vault on your primary machine** (`yoink init`), then
   either:
   - Move the vault file into your cloud-drive folder and update the
     path via **Settings → Vault location**, or
   - Create it directly at the cloud-drive path (e.g.,
     `~/Dropbox/yoink/vault.yoink`) by setting Vault location before
     adding any entries.
3. **Wait for the cloud client to sync**, so the file ends up on the
   provider's servers.

That's it. The vault is encrypted before it ever touches disk, so the
cloud provider only ever sees opaque ciphertext.

### Onboarding a second machine

1. **Install your cloud client** on the new machine (Drive for Desktop,
   iCloud for Windows, OneDrive, etc.) and sign in. Let it sync the
   folder containing the vault.
2. **Tell yoink where the vault is.** Two ways:
   - **TUI**: launch `yoink`. Because no vault exists at the default
     location yet, the [first-run screen](#first-run-screen) appears.
     Pick "Use existing vault" and enter the path (e.g.
     `~/Dropbox/yoink/vault.yoink`).
   - **CLI**: `yoink adopt ~/Dropbox/yoink/vault.yoink`.
3. **Unlock with the same master password** you set on the first
   machine. Done.

### Things to know

- **No yoink-side authentication.** The cloud provider's desktop client
  handles its own sign-in. Yoink never sees your Google/Apple/Microsoft
  credentials.
- **Concurrent edits can clobber.** If you save on one machine while
  the other hasn't synced down yet, the older copy will win on next
  sync. The risk is small in practice (entries are usually added on
  one machine at a time) but real. If you need stronger guarantees,
  edit on one machine at a time and let it sync before switching.
- **Offline behavior depends on the cloud client.** iCloud and Drive
  cache files locally; you can unlock and read offline. OneDrive's
  Files On-Demand may keep files "online-only" by default — mark the
  yoink folder as "Always keep on this device" if so.
- **Mobile**: cloud sync works the same way for the eventual mobile
  app — the OS file picker lets you select the vault file from any
  installed cloud-drive provider, and yoink reads it through the
  system bookmark. No additional yoink-side configuration.

### Typical paths

| Cloud         | macOS                                                       | Windows                                  |
| ------------- | ----------------------------------------------------------- | ---------------------------------------- |
| iCloud Drive  | `~/Library/Mobile Documents/com~apple~CloudDocs/yoink/`     | `%USERPROFILE%\iCloudDrive\yoink\`       |
| Google Drive  | `~/Library/CloudStorage/GoogleDrive-<email>/My Drive/yoink/` | `G:\My Drive\yoink\` (drive letter varies) |
| OneDrive      | `~/Library/CloudStorage/OneDrive-Personal/yoink/`           | `%USERPROFILE%\OneDrive\yoink\`          |
| Dropbox       | `~/Dropbox/yoink/`                                          | `%USERPROFILE%\Dropbox\yoink\`           |

On Linux: Dropbox and Syncthing have native clients; Google Drive
needs `rclone mount` or `google-drive-ocamlfuse`; iCloud and OneDrive
have no native Linux clients.

---

## The TUI

### First-run screen

If you launch `yoink` and no vault exists at the configured location,
you're dropped into a first-run menu with two options:

```
  Create new vault
    create a new encrypted vault at <default path>

  Use existing vault
    point yoink at an existing vault file (e.g. one synced down from a cloud drive)
```

| Key             | Action                  |
| --------------- | ----------------------- |
| `↑` / `↓` / `j` / `k` | Move selection     |
| `Enter`         | Open the selected item  |
| `Esc` / `q`     | Quit yoink              |

**Create new vault** prompts for a master password (twice). On success
you're dropped straight into the (empty) list view, ready to add
entries. Same outcome as `yoink init`.

**Use existing vault** opens a text input for the path to a vault file
(supports `~/`). Yoink validates the file's magic bytes; if it looks
like a yoink vault, the path is written to `config.toml` and you're
sent to the [unlock screen](#unlock-screen) to enter the master password.
The CLI equivalent is `yoink adopt <path>`.

### Unlock screen

Type your master password. The input is masked. Press **Enter** to
unlock; **Esc** quits.

After a few wrong attempts the retry counter increments so you can
see it. Yoink does not throttle — the Argon2id KDF is the cost.

### List view

Once unlocked you see your entries grouped by category:

```
── Login (3) ─────────────
› github                  vikram
  reddit                  vgupta
  vault.example.com       admin
── Credit Card (1) ───────
  amex personal
── ssh keys (2) ──────────  ← custom category
  prod jumphost           root
  staging                 deploy
```

Group order is fixed: **Login → Credit Card → Note → custom** (custom
categories are sorted alphabetically). Within each group entries are
alphabetical by title. The cursor moves entry-to-entry; headers are
not selectable.

**Normal-mode keys** (see footer for the live cheat sheet):

| Key             | Action                                            |
| --------------- | ------------------------------------------------- |
| `j` / `↓` / `Tab` | Next entry                                      |
| `k` / `↑`       | Previous entry                                    |
| `Enter`         | Open detail popup for the selected entry          |
| `y`             | Yank (copy) the password with auto-clear          |
| `a`             | Add a new entry (category picker opens first)     |
| `e`             | Edit the selected entry                           |
| `d`             | Delete the selected entry (with confirm)          |
| `g`             | Open the secret generator screen                  |
| `s` / `S`       | Open settings                                     |
| `l`             | Lock the vault — back to the unlock screen        |
| `/`             | Enter search mode                                 |
| `q` / `Esc`     | Quit yoink                                        |

### Search mode

Press `/` from the list to enter search mode. The search bar's border
turns magenta to make this obvious. While in search mode:

- Typing filters the list across **title, username, URL, and tags**.
- `↑` / `↓` still navigate filtered results.
- `Backspace` deletes a character.
- `Ctrl+U` clears the query.
- `Enter` or `Esc` returns to normal mode (the query is preserved so
  you can keep browsing the filtered list).

Inside search mode none of the letter shortcuts above trigger — so `a`
filters for "a" rather than opening the add picker.

### Detail popup

Press `Enter` on an entry to open its detail popup. All secrets are
masked: passwords show as `••••`, card numbers show as
`•••• •••• •••• ••••` (or `••• •••••• •••••` for 15-digit Amex),
CVV shows as `•••`.

Inside the popup:

| Key           | Action                                   |
| ------------- | ---------------------------------------- |
| `y`           | Yank password to clipboard (auto-clear)  |
| `e`           | Open the edit screen (INSERT mode)       |
| `Esc` / `q`   | Close popup                              |

### Edit screen — INSERT and NORMAL modes

Yoink uses a vim-style modal editor. When you open the edit screen
you start in **INSERT** mode (header label is green).

**INSERT mode** — typing fills the focused field, just like a normal
text input. Special keys:

| Key                         | Action               |
| --------------------------- | -------------------- |
| `Tab` / `↓`                 | Next field           |
| `↑` / `Shift+Tab`           | Previous field       |
| `Backspace`                 | Delete character     |
| `Esc`                       | Switch to NORMAL     |

You can type any character in any field while in INSERT — including
`r`, `s`, `g`, etc.

**NORMAL mode** — header turns cyan. Letter keys are commands:

| Key             | Action                                                |
| --------------- | ----------------------------------------------------- |
| `i` / `a`       | Switch to INSERT                                      |
| `j` / `↓` / `Tab` | Next field                                          |
| `k` / `↑`       | Previous field                                        |
| `r`             | Reveal/hide the focused secret field                  |
| `g`             | Fill the focused secret field with a generated password |
| `s`             | Save vault and return to the list                     |
| `q`             | Discard changes and return to the list                |
| `Esc`           | No-op (intentional — vim convention)                  |

Field set depends on the category:

- **Login** and **Custom**: title, username, password, url, notes, tags
- **Credit Card**: title, cardholder, number, expiry, cvv, notes, tags
- **Note**: title, notes, tags

`tags` is a comma-separated list (e.g. `work, banking, 2fa`).

### Generator screen

Press `g` from the list view to open the secret generator. Updates
live; press `y` to copy the current value.

| Key             | Action                                |
| --------------- | ------------------------------------- |
| `Tab`           | Cycle output format                   |
| `+` / `-`       | Length up / down (range 4–128)        |
| `Space` / `r`   | Regenerate                            |
| `l` `u` `d` `s` | Toggle lower / UPPER / digit / symbol (password format only) |
| `y`             | Copy the generated value              |
| `Esc` / `q`     | Back to list                          |

Entropy in bits is shown below the value. When the format isn't
`password`, the class toggles are inert and the line dims to remind
you.

### Settings screen

Open from the list with `s` or `S`. Menu:

```
  Change master password
  Idle auto-lock timeout       (currently 300s)
  Clipboard clear timeout      (currently 15s)
  Manage categories            (N custom)
  Vault location               (/path/to/vault.yoink)
```

| Key             | Action                  |
| --------------- | ----------------------- |
| `↑` / `↓` / `j` / `k` | Move selection     |
| `Enter`         | Open the selected item  |
| `Esc` / `q`     | Back to the list        |

**Change master password.** Three-step prompt: current → new → confirm.
The current entry is checked against the in-memory key (you cannot
brute-force from this screen because the key is already loaded). The
new password must be at least 8 chars. On confirm, the whole vault is
re-encrypted under the new password and the `.bak` is rotated as part
of the normal atomic-save flow.

**Idle auto-lock timeout** and **Clipboard clear timeout** are stored
inside the encrypted vault. Accepted range: 10–86400 seconds. Changes
apply immediately — no restart needed.

**Manage categories.** A sub-list of your custom categories.

| Key      | Action                                                   |
| -------- | -------------------------------------------------------- |
| `a`      | Add — text input modal, validated for empty/duplicate/builtin-collision |
| `d`      | Delete (with confirm). **Refused** if any entry still uses this category |
| `↑` / `↓` | Move selection                                          |
| `Esc`    | Back to the settings menu                                |

Custom category names are case-insensitive for collision purposes
("ssh keys" and "SSH Keys" can't both exist), but the original casing
you typed is preserved on display.

**Vault location.** A text input prefilled with the current path.
Supports `~/` expansion. On Enter, yoink:

1. Verifies the destination doesn't already exist.
2. Creates the parent directory if needed.
3. `rename`s the current vault file (and its `.bak`) to the new
   location — same-filesystem only. Cross-filesystem moves return an
   error; do those manually with `mv` and then update the setting.
4. Writes the new location to `config.toml` so the override persists
   across launches.

---

## Mobile (preview)

`yoink-mobile` is a separate workspace crate that ships a Dioxus-based
**read-only** UI on top of the same `yoink-core` library the TUI uses.
The architectural call: edits happen on the desktop (where you have a
real keyboard); the phone is for reading and copying.

### Status

- **Desktop preview** — fully functional. `cargo run -p yoink-mobile`
  opens a 420×720 window via WebView and walks through the four
  screens below. Use this for UX iteration — no Android tooling needed.
- **Android APK** — Rust + Kotlin scaffolding complete: biometric
  unlock via AndroidKeyStore + `BiometricPrompt`, document picker via
  Storage Access Framework, both bridged from Rust through JNI to a
  `dev.yoink.*` Kotlin object. Requires Android Studio + NDK + the
  `dx` CLI to actually build an APK; see
  `crates/yoink-mobile/android-bridge/README.md` for the integration
  steps.
- **iOS** — not supported. Sideloading + Keychain integration was more
  friction than value for this project.

Dioxus components compile unchanged across desktop/Android; only the
`Platform` trait impl differs.

### Running the desktop preview

From the workspace root:

```bash
cargo run -p yoink-mobile --release
```

A window opens. You'll walk through:

1. **Pick vault** — system file dialog. Choose your `vault.yoink`. If
   you sync via a cloud drive, this is the file inside the synced
   folder.
2. **Unlock** — master-password input. Press Enter or click Unlock.
   Decrypts the vault via `yoink_core::vault::load`. The "remember
   during this session" checkbox caches the key in memory so you
   don't re-type the password until you close the window — on a real
   Android build this becomes biometric-gated persistence.
3. **List** — entries grouped by category in the same order as the
   TUI (Login → Card → Note → custom-alphabetical), with per-group
   counts. The search box at the top filters across title, username,
   URL, and tags.
4. **Detail** — full-screen view of one entry. Every populated field
   is rendered with a "copy" button. Passwords and card numbers/CVVs
   are masked by default; "show"/"hide" toggles reveal them. Copying
   the password also kicks off a 15-second clipboard auto-clear and
   pops a toast.

The mobile preview is strictly read-only — there is no add/edit/delete.
Make those changes on the desktop, save, let the cloud drive sync, then
refresh on the phone.

### Building for Android

```bash
brew install --cask android-studio
rustup target add aarch64-linux-android armv7-linux-androideabi
cargo install dioxus-cli
```

Connect a phone with USB debugging enabled (`adb devices` should show
it), then:

```bash
dx build --platform android -p yoink-mobile
```

First run generates `gen/android/`. You then need to:

1. Copy both `.kt` files from `crates/yoink-mobile/android-bridge/`
   into `gen/android/app/src/main/java/dev/yoink/`.
2. Add the AndroidX deps (`androidx.biometric`, `androidx.fragment`,
   `androidx.activity`) to the generated `build.gradle.kts`.
3. Add `<uses-permission android:name="android.permission.USE_BIOMETRIC" />`
   to the manifest.
4. Wire `DocumentPickerBridge.register(this)` into `MainActivity.onCreate`.

Full step-by-step in `crates/yoink-mobile/android-bridge/README.md`.

Then `dx serve --platform android` deploys + hot-reloads onto the
connected device.

### What's not built yet

Scaffolded but not yet exercised on a device:

- Auto-lock + app-switcher privacy blur — clear the key after N minutes
  idle; obscure the UI snapshot Android takes for the recent-apps view.
- Platform clipboard — the desktop preview uses `arboard`; Android
  needs `ClipboardManager` via a small JNI helper.
- Pull-to-refresh — re-read the vault when the file mtime changes
  (e.g. the cloud client just pulled down a newer version).

Tracked in `crates/yoink-mobile/README.md`. None of these block
unlocking and reading the vault — they're polish.

### Why a separate crate

`yoink-mobile` depends on `yoink-core` (vault format, crypto,
generator, model) but **not** on `yoink-desktop` (TUI, CLI, filesystem
storage). The clean separation means:

- Building `yoink` (the desktop binary) doesn't pull in Dioxus or
  WebView dependencies.
- The vault format + crypto are tested in one place and shared.
- Adding a third frontend (browser extension, web vault viewer, etc.)
  is a new crate depending on `yoink-core` — no churn elsewhere.

For implementation details (vault format, traits, bridge pattern,
build pipeline internals), see [`docs/DEVELOPING.md`](docs/DEVELOPING.md).

---

## CLI reference

All CLI commands that read/write the vault prompt for the master
password interactively (via `/dev/tty`, not stdin). They do not work in
non-TTY contexts; use the TUI or wrap them in `expect(1)` if you must.

### `yoink init`

Create a new empty vault at the configured location. Prompts twice for
the master password; refuses to overwrite an existing vault.

### `yoink adopt <path>`

Point yoink at an existing vault file at `<path>` (supports `~/`). Used
when onboarding a new machine that has the vault file synced from a
cloud drive. Yoink validates the file's magic bytes and writes the
override to `config.toml`. Does not prompt for the master password —
the next command that touches the vault (`yoink ls`, the TUI, etc.)
will.

```bash
yoink adopt ~/Dropbox/yoink/vault.yoink
yoink adopt "/Users/vikram/Library/Mobile Documents/com~apple~CloudDocs/yoink/vault.yoink"
```

### `yoink ls [--category <cat>]`

List entries. Output is `<short-id>  <category>  <title>  <username>`,
one per line. `--category` filters to one category.

```bash
yoink ls
yoink ls --category login
yoink ls --category 'ssh keys'
```

### `yoink get <query> [-c|--copy] [--show]`

Search across title, username, url, and tags. With no flags, prints
the matched entry with the password redacted. With `--copy`, copies
the password with auto-clear. With `--show`, prints the password to
stdout (use this in scripts).

```bash
yoink get github            # show entry, redacted password
yoink get github --copy     # copy to clipboard
yoink get github --show     # print password (for piping)
```

If multiple entries match and `--copy` wasn't given, all matches are
listed without their secrets.

### `yoink add [--category <cat>]`

Interactive add. Category defaults to `login`. Prompts for the right
fields depending on category; passwords are read masked. Leaving the
password field blank generates a strong default.

```bash
yoink add
yoink add --category card
yoink add --category 'ssh keys'   # custom category
```

### `yoink rm <id>`

Remove an entry. The id can be the full UUID or any unique prefix.

### `yoink gen [--format <f>] [--length N] [--no-symbols] [--no-digits] [--no-upper]`

Generate a secret to stdout. Default format is `password`, default
length is 20.

```bash
yoink gen
yoink gen --length 30
yoink gen --format hex --length 64        # 64 hex chars = 256 bits
yoink gen --format base64 --length 32
yoink gen --format alnum --length 24
yoink gen --no-symbols                    # for systems that hate punctuation
```

Entropy is printed on stderr so it doesn't leak into shell substitutions.

### `yoink import <file> [--dry-run] [--tag <t>] [--allow-duplicates] [--delete]`

Import logins from a CSV exported by Google Password Manager, Chrome,
Edge or Brave. Every row becomes a **Login** entry. See
[Importing from Google Password Manager / Chrome](#importing-from-google-password-manager--chrome)
for the walkthrough.

| Flag | Effect |
|---|---|
| `--dry-run` | Parse, show what would be added, don't touch the vault. |
| `--tag <t>` | Attach a tag to every imported entry (e.g. `--tag google`). |
| `--allow-duplicates` | Import rows even when the same credential is already in the vault. |
| `--delete` | Overwrite and remove the CSV after a successful import. |

```bash
yoink import ~/Downloads/"Google Passwords.csv" --dry-run
yoink import ~/Downloads/"Google Passwords.csv" --tag google --delete
```

---

## Importing from Google Password Manager / Chrome

Google and the Chromium browsers all export the same CSV layout:

```text
name,url,username,password,note
github.com,https://github.com/login,vikram,hunter2,
```

(Older Chrome builds omit the `note` column. Column order doesn't
matter; yoink matches headers by name.)

### 1. Export

- **Google Password Manager**: open <https://passwords.google.com>,
  click the gear icon → **Export passwords**. Google re-prompts for your
  account password and saves `Google Passwords.csv` to Downloads.
- **Chrome**: `chrome://password-manager/settings` → **Export
  passwords**. Chrome asks for your OS login password first.
- **Edge / Brave**: same path under `edge://` / `brave://`.

### 2. Preview

```bash
yoink import ~/Downloads/"Google Passwords.csv" --dry-run
```

Prints one line per row it would add (`+`) or skip as a duplicate
(`=`), followed by a count. Passwords are never printed.

### 3. Import

```bash
yoink import ~/Downloads/"Google Passwords.csv" --tag google --delete
```

What happens:

- Each row becomes a **Login** entry with title, URL, username,
  password and note copied across. The title falls back to the URL's
  host if Google left it blank.
- A row is a **duplicate** when its username and password match an
  existing entry *and* it points at the same URL (or, when either side
  has no URL, the same title). Duplicates are skipped, so running the
  import twice adds nothing. Pass `--allow-duplicates` to override.
- Rows with neither username nor password (Chrome writes these for
  passkeys) are skipped and counted.
- The vault is saved once, atomically, at the end.
- `--delete` overwrites the CSV with zeros and unlinks it. Without it,
  yoink prints a reminder: **that file is every password you own, in
  plaintext**. Delete it and empty the Trash.

### 4. Afterwards

- In the TUI, `/` then `google` finds everything you tagged.
- Google often stores one row per subdomain (`accounts.google.com`,
  `mail.google.com`, …) with the same credential. Those have different
  URLs so they are *not* treated as duplicates; prune by hand with `d`
  in the list view.
- Consider turning off "Offer to save passwords" in Chrome so the two
  stores don't drift.

---

## Categories

Yoink ships three built-in categories:

- **Login** — title, username, password, url, notes, tags.
- **Credit Card** — title, cardholder, number, expiry, cvv, notes,
  tags. Number and CVV are masked in the detail popup.
- **Note** — title, notes, tags. For passphrases, recovery codes,
  serial numbers, etc.

You can add as many custom categories as you want via
**Settings → Manage categories**. Custom categories use the Login
field set. Picking a category for a new entry shows built-ins followed
by your custom ones.

---

## Generator formats

`yoink gen --format <f>` (and the TUI generator's Tab key) supports:

| Format        | Charset                              | Notes                                   |
| ------------- | ------------------------------------ | --------------------------------------- |
| `password`    | mixed-class human-typeable           | Class toggles apply (lower/upper/digit/symbol). Default. |
| `hex`         | `0-9a-f`                             | 4 bits per char. 64 chars = 256-bit key. |
| `base64`      | URL-safe base64 (`A-Za-z0-9-_`), no padding | ~6 bits per char.                |
| `alnum`       | `A-Za-z0-9`                          | ~5.95 bits per char.                    |

Entropy is reported assuming uniform draws from the relevant pool.
Don't use the password format for keying material — generate `hex`
or `base64` instead.

---

## Backups, atomic writes, and the .bak file

Every save:

1. Re-encrypts the entire vault from scratch (new salt, new nonce).
2. Writes the new ciphertext to `vault.yoink.tmp`.
3. `fsync`s the temp file.
4. Renames the previous `vault.yoink` to `vault.yoink.bak` (rotating
   the prior `.bak`).
5. Renames `vault.yoink.tmp` over `vault.yoink`.

So if the machine loses power mid-save you'll find either the old file
intact, the new one intact, or both — never a corrupt half-written
vault. The `.bak` gives you one generation of rollback.

The unencrypted preference file lives at `config.toml` beside the
default vault (`~/.klugutils/data/yoink/` once that folder exists, else
`~/.yoink/`) and currently holds only the `vault_path` override (when
set). Delete it to revert to the default location. `yoink path` prints
where the vault is, and checks it is a yoink vault without asking for
the password.

---

## Migrating from older yoink builds

Yoink's vault format has evolved. The current format is MessagePack
inside the AEAD payload. Earlier builds used bincode, with two schema
revisions before `Settings` and `custom_categories` were added.

`yoink::vault::load()` tries each format in order:

1. **MessagePack** with named fields (current format).
2. Bincode with current `Vault` struct.
3. Bincode with pre-`custom_categories` `Settings`.
4. Bincode with no `Settings` at all (entries only).

If any of these match, the vault loads. The very next `save()`
rewrites the file in MessagePack, so the legacy fallback path runs at
most once per upgraded vault.

If you've been getting `serialization: io error` on launch from a
pre-MessagePack build, just upgrade to the current binary and try
again — your data is intact.

---

## Troubleshooting

**"no vault at … — run `yoink init` first."** You haven't initialized
a vault yet, or it was moved. Either run `yoink init`, or set the
right path via Settings → Vault location.

**"wrong password or tampered vault."** Either the master password is
wrong or the file on disk has been modified. Check the `.bak` if you
suspect the latter.

**"vault already exists at …" (on `yoink init`).** `init` won't
clobber. Either delete the file manually, or pick a different
location.

**Clipboard manager keeps history.** macOS/Linux clipboard apps often
record everything copied. Yoink's auto-clear writes empty content
after the timeout, but the manager may have kept the original. If
this matters to you, disable history for your clipboard tool.

**Letter shortcuts type into the search bar.** You're in search mode.
Press `Esc` or `Enter` to return to normal mode. The border color of
the search bar tells you which mode you're in: magenta = search,
gray = normal.

**`r` in the edit screen toggles reveal instead of typing.** You're
in NORMAL mode. Press `i` to switch to INSERT mode and `r` will type
normally. The header label and footer help line show the current mode.

**TUI exits when I press Esc twice.** It's not supposed to — `q` is
the only quit key. From the edit screen you'll see INSERT → NORMAL on
the first Esc, and the second Esc is a no-op. If you're seeing
something else, you may be on an older binary; rebuild with
`cargo build --release` and run `./target/release/yoink`.

---

## Keymap cheat sheet

### First-run screen

```
↑ / ↓ / j / k  move selection
Enter          open selected (create new / use existing)
Esc / q        quit yoink
```

### List view (normal mode)

```
j / ↓ / Tab    next entry
k / ↑          previous entry
Enter          open detail popup
y              copy password (auto-clear)
a              add (opens category picker)
e              edit selected entry
d              delete selected entry (confirm)
g              generator screen
s / S          settings
l              lock vault
/              search mode
q / Esc        quit yoink
```

### List view (search mode)

```
type           filter
↑ / ↓          navigate filtered results
Backspace      delete char
Ctrl+U         clear query
Enter / Esc    back to normal mode (keeps query)
```

### Detail popup

```
y              yank password
e              edit (INSERT)
Esc / q        close
```

### Edit screen — INSERT

```
type           fill field
Tab / ↓        next field
↑ / Shift+Tab  prev field
Backspace      delete char
Esc            → NORMAL
```

### Edit screen — NORMAL

```
i / a          → INSERT
j / ↓ / Tab    next field
k / ↑          prev field
r              reveal/hide focused secret
g              generate password into focused secret field
s              save and exit
q              discard and exit
Esc            no-op
```

### Generator screen

```
Tab            cycle format (password / hex / base64 / alnum)
+ / -          length up / down
Space / r      regenerate
l / u / d / s  toggle classes (password format only)
y              copy
Esc / q        back
```

### Settings menu

```
↑ / ↓ / j / k  move selection
Enter          open item
Esc / q        back to list
```

### Manage categories (in Settings)

```
a              add (text input)
d              delete (confirm; refused if in use)
↑ / ↓          move selection
Esc            back
```
