# Yoink — User Guide

Yoink has two interfaces:

- A **TUI** (terminal user interface) for everyday browsing and editing.
- A **CLI** for scripts, one-shot lookups, and quick generation.

Both read and write the same encrypted vault (`vault.db`, SQLCipher; its
key is in your login keychain, so day to day there is nothing to type).
Running `yoink` with no subcommand launches the TUI; everything else is a
CLI command.

---

## Contents

1. [First-time setup](#first-time-setup)
2. [Another computer](#another-computer)
3. [Replicas](#replicas)
4. [The TUI](#the-tui)
   - [First-run screen](#first-run-screen)
   - [Unlock screen](#unlock-screen)
   - [List view](#list-view)
   - [Search mode](#search-mode)
   - [Detail popup](#detail-popup)
   - [Edit screen — INSERT and NORMAL modes](#edit-screen--insert-and-normal-modes)
   - [Generator screen](#generator-screen)
   - [Settings screen](#settings-screen)
5. [Mobile (preview)](#mobile-preview)
6. [CLI reference](#cli-reference)
7. [Importing from Google Password Manager / Chrome](#importing-from-google-password-manager--chrome)
8. [Categories](#categories)
9. [Generator formats](#generator-formats)
10. [The files, and how a save works](#the-files-and-how-a-save-works)
11. [Migrating from older yoink builds](#migrating-from-older-yoink-builds)
12. [Troubleshooting](#troubleshooting)
13. [Keymap cheat sheet](#keymap-cheat-sheet)

---

## First-time setup

Two equivalent ways to create your first vault:

**From the CLI:**

```bash
yoink init
```

**From the TUI:** just run `yoink`. If there is no vault yet, you'll be
dropped into the [first-run screen](#first-run-screen) where "Create new
vault" runs the same flow interactively.

Either way, you choose a **transfer password** (asked twice, at least 8
characters). Day to day you never type it: the vault's key is kept in
your login keychain (the Secret Service on Linux). The transfer password
opens the vault on **another computer** (`vault.db` + `vault.key`, see
below) or on a machine with no keychain, so pick one with serious
entropy: it is what protects a copied vault.

After init:

```bash
yoink           # launch TUI (no password)
yoink add       # or use the CLI directly
```

**Coming from Yoink 1.x?** The installer moves your vault for you; see
[Migrating from older yoink builds](#migrating-from-older-yoink-builds).
Your old master password becomes the transfer password.

---

## Another computer

**Yoink does not sync.** Each machine has its own vault. To carry yours to
another computer:

1. Copy **both** `vault.db` and `vault.key` from the data folder
   (`yoink path` names it; `~/.klugutils/data/yoink/`) into one folder on
   the other computer (a USB stick, AirDrop, scp).
2. There, run `yoink adopt <that folder>/vault.db` (or launch `yoink` and
   pick **Use existing vault**). It asks the transfer password once,
   copies the vault into the data folder (`--in-place` leaves it where it
   is), keeps the key in that machine's keychain, and proves it opens the
   vault. A wrong password changes nothing.
3. From then on that machine is like the first: nothing to type.

### Things to know

- **The two copies are separate vaults** from then on: an entry added on
  one machine is not on the other. Adopt again (on a machine with no
  vault yet) to carry a newer copy.
- **Change the transfer password** with `yoink password change` (or
  Settings › Change transfer password). It re-wraps the key in
  `vault.key`; the database is untouched. A copy of `vault.key` made
  before keeps the old password.
- **No keychain here** (an SSH session, a Linux box without a Secret
  Service): yoink asks the transfer password each run and keeps the key in
  memory only; nothing is written in plain text. Scripts can pass
  `--password-stdin`.
- **Lost the keychain item** (a new login keychain, a restored Mac):
  `yoink store unlock` asks the transfer password and puts the key back;
  `yoink store recover` does the same from your recovery key
  (`db-key.age`).

---

## Replicas

To have **one** vault on several computers: one machine is the master
(it keeps the vault and takes every edit); the others are read-only
replicas that pull copies of it over your Tailscale tailnet. Nothing goes
over the open internet or the LAN, and only devices you list are served.

### On the master

1. Make the vault there (`yoink init`) if it has none.
2. List the devices that may pull, by their tailnet machine name (as
   `tailscale status` shows it), in `config.toml` in the data folder
   (`yoink path` names it). Every option is already there as a commented
   line:

   ```toml
   # replica_of = ""

   [serve]
   devices = ["laptop", "work-mac"]
   # port = 22863
   ```

   An empty list (the default) serves nobody. The file is read on every
   request: a device taken off the list is refused at its next pull, with
   no restart.
3. Run `yoink serve`. It listens on this machine's Tailscale address only,
   port 22863, and says:

   ```
   yoink serve: serving /home/you/.klugutils/data/yoink/vault.db read-only on 100.64.0.1:22863 to laptop, work-mac
   ```

   With no Tailscale address (Tailscale not installed, stopped, logged
   out) it says this in one line and exits 0, serving nothing:

   ```
   yoink serve: no Tailscale address here (…); serving nothing
   ```

   On Linux, `scripts/yoink-serve.service` runs it as a systemd user
   service (copy it to `~/.config/systemd/user/`, then `systemctl --user
   enable --now yoink-serve`; the file says more).

`yoink serve` holds no key and opens no keychain: it hands out the
encrypted `vault.db` and `vault.key` as they are. Edits on the master
(the TUI, `yoink add`) are served at the next pull.

### On each replica

```bash
yoink replica join megabox       # or megabox:<port>; asks the transfer password once
```

```
Joined megabox: a read-only replica, 42 entries at /Users/you/.klugutils/data/yoink/vault.db.
The key is in this machine's login keychain (account db-key). Edits happen on megabox; yoink replica pull fetches them (the TUI does at start and every 5 minutes).
```

From then on the TUI, `yoink ls/get/reveal` and Pluck read the copy,
offline too. The TUI pulls at start and every 5 minutes in the
background (2 s per step, never blocking the screen), and its list title
says whose copy it is and when the master last answered:
`entries (42) · replica of megabox · as of 2026-12-19 17:05`.

| Command | What it does |
|---|---|
| `yoink replica pull [--json]` | Fetches the master's current copy, if it changed: `up to date with megabox (as of …)` or `pulled: 43 entries from megabox (as of …)`. On any failure (master off, device not listed, a cut-off download) the copy here is kept, and the line says so with its time. |
| `yoink replica status [--json]` | `replica of megabox: read-only; edits happen on megabox`, the copy's path, and `as of … (when megabox last answered); last change pulled …, 43 entries`. On a master it says whom `yoink serve` serves. |
| `yoink replica leave` | Deletes the copy and its `vault.key` and stops being a replica (the keychain item stays until `yoink init` or another join replaces it). |

**Edits are refused on a replica**, in the CLI and the TUI, before the
vault is opened:

```
yoink: add refused: this machine is a read-only replica of megabox; edits happen on megabox (ssh megabox yoink), and reach this copy at the next pull
```

(exit 2). The same goes for `rm`, `gen --save`, `import` (a `--dry-run`
is fine), `password change`, `migrate`, `adopt`, `rekey` and `init`.

**A device not on the master's list** gets:

```
yoink: megabox does not serve this device: add this machine's tailnet name to [serve] devices in megabox's yoink config.toml (megabox said: laptop refused: it is not in [serve] devices here)
```

### A machine that already has a vault

If the machine has a vault of its own (a trial one), `join` stops and
says what would happen:

```
yoink: this machine has a vault of its own at …/vault.db. Joining megabox replaces it: its vault.db and vault.key are kept aside in …/before-replica-<time>/ (never deleted), and the key in this machine's login keychain (account db-key) is replaced by megabox's; the old vault opens again with its own transfer password (yoink adopt <that folder>/vault.db). Run again with --replace to go ahead; nothing was changed.
```

`yoink replica join megabox --replace` then moves the old files into
`before-replica-<time>/` and joins. Nothing is deleted. A vault with no
`vault.key` beside it (whose key is only in the keychain) is never
replaced, even with `--replace`, since joining would lose its key: move
that vault elsewhere yourself first.

### Losing a device, and `yoink rekey`

Taking a device off `[serve] devices` stops its pulls, but it keeps its
last copy and the key. For a lost or stolen device:

1. Change the passwords that matter, on the master.
2. Run `yoink rekey` on the master (close its TUI first; it is refused
   while another yoink has the vault open). It asks the transfer password,
   gives the database a new key, and re-wraps `vault.key` with the same
   password.
3. Join every remaining replica again: `yoink replica join megabox`.
   Until then their pulls say `the vault on megabox no longer opens with
   this machine's key (it was rekeyed there); join again: …`, and keep
   their copy.

Anyone with a listed device can fetch `vault.key` and guess the transfer
password offline, at their own pace. Make the transfer password long, and
list only devices you control.

---

## The TUI

### First-run screen

If you launch `yoink` and there is no vault yet, you're dropped into a
first-run menu with two options:

```
  Create new vault
    create a new encrypted vault at <default path>

  Use existing vault
    adopt a vault.db from another machine (vault.key beside it; asks its transfer password)
```

Keys: [First run](#first-run).

**Create new vault** asks for a transfer password (twice). On success
you're dropped straight into the (empty) list view. Same outcome as
`yoink init`.

**Use existing vault** asks for the path to a `vault.db` (supports `~/`),
then its transfer password on the [unlock screen](#unlock-screen). The
CLI equivalent is `yoink adopt <path>`.

### Unlock screen

With the key in your keychain there is no unlock screen: `yoink` opens
straight to the list. You see this screen when:

- **the vault is locked** after the idle timeout (`l` locks it by hand):
  press **Enter** and the key is read from the keychain again;
- **the keychain has no key for this vault** (a new keychain, a vault
  copied in by hand): type the **transfer password**; the key goes back
  into the keychain;
- **there is no keychain here** (SSH): type the transfer password; the key
  stays in memory until yoink quits;
- **a Yoink 1.x vault** is still here: type its **master password**, then
  type it again to confirm; the vault is migrated to 2.0 and opens. Two
  different answers change nothing and ask again.

Press **Enter** to unlock; **Esc** quits. A wrong password shows a retry
counter; Argon2id is the cost of each try. Keys: [Unlock](#unlock).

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

The footer shows the list's keys (`F2` turns its page when they do not
fit); `?` lists every key. The list's keys: [List](#list).

### Search mode

Press `/` from the list to enter search mode. The search bar's border
turns magenta to make this obvious. Typing filters the list across
**title, username, URL, and tags**; `Enter` or `Esc` returns to normal
mode with the query kept, so you can keep browsing the filtered list.
The keys: [List: searching](#list-searching).

Inside search mode none of the letter shortcuts above trigger — so `a`
filters for "a" rather than opening the add picker.

### Detail popup

Press `Enter` on an entry to open its detail popup. All secrets are
masked: passwords show as `••••`, card numbers show as
`•••• •••• •••• ••••` (or `••• •••••• •••••` for 15-digit Amex),
CVV shows as `•••`.

The popup's keys: [Entry popup](#entry-popup).

### Edit screen — INSERT and NORMAL modes

Yoink uses a vim-style modal editor. When you open the edit screen
you start in **INSERT** mode (header label is green).

**INSERT mode** — typing fills the focused field, just like a normal
text input. You can type any character in any field while in INSERT —
including `r`, `s`, `g` and `?` (`F1` is the help here). Keys:
[Edit: INSERT](#edit-insert).

**NORMAL mode** — header turns cyan. Letter keys are commands: `s`
saves, `q` discards, `r` and `g` reveal or generate into a secret field.
`Esc` does nothing here (vim's convention). Keys:
[Edit: NORMAL](#edit-normal).

Field set depends on the category:

- **Login** and **Custom**: title, username, password, url, notes, tags
- **Credit Card**: title, cardholder, number, expiry, cvv, notes, tags
- **Note**: title, notes, tags

`tags` is a comma-separated list (e.g. `work, banking, 2fa`).

### Generator screen

Press `g` from the list view to open the secret generator. Updates
live; press `y` to copy the current value. The length runs from 4 to
128. Keys: [Generator](#generator).

Entropy in bits is shown below the value. When the format isn't
`password`, the class toggles are inert and the line dims to remind
you.

### Settings screen

Open from the list with `s` or `S`. Menu:

```
  Change transfer password
  Idle auto-lock timeout       (currently 300s)
  Clipboard clear timeout      (currently 15s)
  Manage categories            (N custom)
  Vault location               (/path/to/vault.db)
```

Keys: [Settings](#settings).

**Change transfer password.** Three-step prompt: current → new →
confirm. The current one must unwrap `vault.key` to the key that opened
the vault. The new password must be at least 8 characters. On confirm the
key is re-wrapped into `vault.key`; the database itself is unchanged.

**Idle auto-lock timeout** and **Clipboard clear timeout** are stored
inside the encrypted vault. Accepted range: 10–86400 seconds. Changes
apply immediately — no restart needed. Whatever a vault carries (one
migrated from 1.x or adopted from another machine may hold a larger
value), both are held to **24 hours at most**: an open vault locks after
a day idle at the latest, and a copy is cleared after a day at the
latest. The menu shows such a value as `currently Ns, held to 86400s`,
and `yoink store status` says `(set to Ns, held to 24 h at most)`. The
idle time keeps counting while the computer sleeps.

**Manage categories.** A sub-list of your custom categories: `a` adds
one (a name that is empty, taken or a built-in's is refused), `d`
deletes one after asking (**refused** while any entry uses it). Keys:
[Settings: categories](#settings-categories).

Custom category names are case-insensitive for collision purposes
("ssh keys" and "SSH Keys" can't both exist), but the original casing
you typed is preserved on display.

**Vault location.** Shows where the vault is. It no longer moves the
file: a vault goes to another computer by copying `vault.db` and
`vault.key` and running `yoink adopt` there (see
[Another computer](#another-computer)).

---

## Mobile (preview)

> **2.0.0:** the mobile preview still reads Yoink 1.x `vault.yoink` files
> only. It does not open 2.0's `vault.db` (SQLCipher, key in the desktop's
> keychain) yet; what follows describes the 1.x file.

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

Commands that read or write the vault take the key from your keychain
and ask for nothing. Exit codes: **0** ok, **1** not found (or another
failure), **2** usage, **3** locked or no key (the line on stderr names
what to run). A call made with `--json`, or with no terminal on stdin (a
program's, Pluck's), never shows a keychain dialog and never asks for a
password: it exits 3 instead. Where there is no keychain at all, a
terminal is asked the transfer password, and `--password-stdin` reads it
from one line of stdin. Passwords are never read from argv or the
environment.

### `yoink init`

Create a new empty vault: a new key in your keychain, `vault.db`, and
`vault.key` (the key wrapped with the transfer password, asked twice on a
terminal, once from stdin). Refuses when a vault (or a 1.x vault) exists.

### `yoink adopt <vault.db> [--in-place]`

Use a vault from another machine: `vault.key` must sit beside the
`vault.db`. Asks its transfer password once, checks the key opens the
vault, copies both into the data folder (or, with `--in-place`, uses the
file where it is via `config.toml`'s `db_path`), and keeps the key in this
machine's keychain. A wrong password changes nothing; a machine that has
a vault already refuses.

```bash
yoink adopt ~/Downloads/yoink/vault.db
```

### `yoink migrate`

Move a Yoink 1.x vault (`vault.yoink`, or the file a 1.x `vault_path`
named) to 2.0: asks the master password twice (the second to confirm;
two different answers are exit 2 and change nothing; with
`--password-stdin` or no terminal, one line of stdin), writes `vault.db` and
`vault.key`, compares every entry field by field, then renames
`vault.yoink` to `vault.yoink.pre-2.0.0`. Any failure leaves
`vault.yoink` the vault. Run again, it does nothing. The installer runs it
for you.

### `yoink store unlock | status [--json] | recover [--json] | seal [--check] [--json]`

- **`unlock`**: let this build read the key, in the foreground (a rebuilt
  yoink gets one keychain dialog: Always Allow). With no key in the
  keychain it asks the transfer password once and puts the key there; a
  1.x vault is migrated first. Pluck's locked row runs this.
- **`status`**: where the vault is and how it is kept; `--json` gives
  `{store, exists, encrypted, cipher, service, account, keystore, key,
  error, entries, key_file, legacy, data_dir, recovery, recipient,
  sealed_to, blob}`, with `key` one of `ok`, `none` (no vault),
  `missing`, `mismatch`, `locked`, `error`. Asks for nothing.
- **`recover`**: put the key back into the keychain from `db-key.age`
  with your recovery secret (`AGE-SECRET-KEY-1…`, asked with echo off, or
  one stdin line).
- **`seal`**: seal the key to your recovery recipient now
  (`~/.klugutils/recovery.pub`); `--check` only reports.

### `yoink password change`

Re-wrap the key under a new transfer password (current, then new twice).
`vault.db` is unchanged; the old password stops opening `vault.key`.

### `yoink path`

Print where the vault is (`vault.db`, or a 1.x `vault.yoink` not yet
migrated) and check it is a yoink vault, without a key.

### `yoink serve`

On the master: serve the vault, read-only, to the devices in `[serve]
devices`, on this machine's Tailscale address. See [Replicas](#replicas).

### `yoink replica join <host[:port]> [--replace] | pull [--json] | status [--json] | leave`

Make this machine a read-only replica of `<host>`, fetch its edits, say
whose copy this is and as of when, or stop being one. See
[Replicas](#replicas).

### `yoink rekey`

On the master: a new database key, `vault.key` re-wrapped with the same
transfer password. Every replica must join again. Refused while another
yoink has the vault open, and on a replica.

### `yoink keys [--json|--tsv] [query]`

Print the TUI's keys, the table its `?` help and footers are made from:
`keys  what` grouped by topic, or `--json` (`{"schema":1,
"product":"yoink","keys":[{keys, what, topic, section}]}`), or `--tsv`
(`keys`, `what`, `topic`, `section` after a header line). Words after it
keep the rows holding every one of them, in any case (`yoink keys copy`);
none kept is exit 1. Reads no vault and no key.

### `yoink ls [--category <cat>] [--json]`

List entries. Output is `<short-id>  <category>  <title>  <username>`,
one per line. `--category` filters to one category. `--json` prints
`[{id, title, username, url, category, tags, updated_at, fields}]`
(`category` is `login`, `card`, `note` or a custom name; `updated_at` RFC
3339; `fields` the names of the non-empty fields the entry has, any of
`password, username, url, notes, card.holder, card.number, card.expiry,
card.cvv`, never their values): no secrets.

```bash
yoink ls
yoink ls --category login
yoink ls --category 'ssh keys'
```

### `yoink get <query> [-c|--copy] [--show] [--json]`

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
listed without their secrets. `--json` prints the matches as `ls --json`
does, and exits 1 (with `[]`) when nothing matches.

### `yoink reveal <id> [--field <f>]`

Print one field of one entry on stdout with no newline: for programs.
`<id>` is the full id or a unique prefix. Fields: `password` (the
default), `username`, `url`, `notes`, `title`, `card.holder`,
`card.number`, `card.expiry`, `card.cvv`. Exit 1 when the entry or the
field is not there, 2 for an unknown field. The value is never in argv
or a log.

```bash
yoink reveal 1c9e4b2a --field password | pbcopy
```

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

### `yoink gen [--format <f>] [--length N] [--no-symbols] [--no-digits] [--no-upper] [--save <title> [--username u] [--url u]]`

Generate a secret to stdout (a newline only when stdout is a terminal).
Default format is `password`, default length is 20. `--save` also stores
it as a new login with that title (and username and URL), and prints
`{"id": "<uuid>"}` on stderr.

```bash
yoink gen
yoink gen --length 30
yoink gen --format hex --length 64        # 64 hex chars = 256 bits
yoink gen --format base64 --length 32
yoink gen --format alnum --length 24
yoink gen --no-symbols                    # for systems that hate punctuation
```

At a terminal the entropy is printed on stderr so it doesn't leak into
shell substitutions.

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

## The files, and how a save works

Everything lives in the data folder (`~/.klugutils/data/yoink/` once that
folder exists, `$KLUG_HOME/data/yoink/` or `$YOINK_DIR` when set, else
`~/.yoink/`); `yoink path` prints where the vault is. The folder is 0700
and every file in it 0600, tightened on every open.

| File | What |
|---|---|
| `vault.db` (+ `-wal`, `-shm` while open) | the vault: SQLCipher 4, raw 32-byte key, WAL |
| `vault.key` | the key wrapped with your transfer password (Argon2id, XChaCha20-Poly1305) |
| `db-key.age`, `db-key.age.recipient` | the key sealed to your recovery key (when `recovery.pub` exists) |
| `config.toml` | unencrypted preferences: `db_path` for an in-place vault |
| `vault.yoink.pre-2.0.0`, `vault.yoink.bak` | 1.x's vault and its last backup, kept by the migration (delete them once you are happy) |

A save writes only the rows it changes, inside a SQLite transaction: a
crash mid-save leaves the vault as it was before the save or after it,
never half-written. There is no `.bak` in 2.0; `vault.db` with
`vault.key` is the copy to keep (it opens anywhere with the transfer
password).

---

## Migrating from older yoink builds

**From 1.x to 2.0.** `scripts/install.sh` (what `klug update` runs) does
it for you: it backs up the data folder, runs `yoink migrate` in the
foreground (your master password, typed twice), lets the new build read the key
(one keychain "Always Allow"), and only removes the old
`~/.cargo/bin/yoink` once the new one has opened the vault. By hand:
`yoink migrate`, or `yoink store unlock`, or launch the TUI.

The migration decrypts `vault.yoink`, writes `vault.db` and `vault.key`
(your master password becomes the transfer password, at the old vault's
Argon2id costs or stronger), reads every entry and setting back and
compares them field by field, and only then renames `vault.yoink` to
`vault.yoink.pre-2.0.0`. Any failure (a wrong password, a mismatch, a
crash) leaves `vault.yoink` the vault; running it again after a success
does nothing. A 1.x `vault_path` elsewhere (a cloud folder) migrates into
the data folder and the setting is dropped; the old file stays where it
was, renamed. If you go back to 1.x, rename `vault.yoink.pre-2.0.0` back.

**Within 1.x.** 1.x's `vault.yoink` itself evolved: MessagePack inside the
AEAD payload, and bincode (with two schema revisions) before it. The
migration reads all of them.

---

## Troubleshooting

**"no vault at …; yoink init makes one."** There is no vault here yet:
`yoink init`, or `yoink adopt <vault.db>` to bring one from another
machine. (Exit 1.)

**"… has no key for the vault …; run in a terminal: yoink store unlock"**
(exit 3). This machine's keychain has no key for the vault (a new login
keychain, a vault copied in by hand). `yoink store unlock` asks the
transfer password once and puts it back; `yoink store recover` does it
from your recovery key.

**"this build of yoink is not yet allowed to read the vault key …"**
(exit 3). A rebuilt yoink is a new binary to the keychain. Run `yoink
store unlock` in a terminal and answer the dialog with **Always Allow**
(the installer does this for you).

**"the vault at … is Yoink 1.x's; run in a terminal: yoink migrate"**
(exit 3). Run it; it asks the master password twice.

**"wrong transfer password."** The password does not open `vault.key`.
Nothing was changed.

**"a vault exists already at …" (on `yoink init` or `adopt`).** Neither
will clobber a vault.

**Clipboard manager keeps history.** macOS/Linux clipboard apps often
record everything copied. Yoink's auto-clear writes empty content
after the timeout, but the manager may have kept the original. If
this matters to you, disable history for your clipboard tool. (The copy
is marked for them to leave out: `org.nspasteboard.ConcealedType` on
macOS since 2.4.1, `x-kde-passwordManagerHint: secret` on Linux.)

**macOS: the copy was never cleared (before 2.4.1).** `yoink get
--copy` exited before its clear could run, so the password stayed on the
pasteboard. Since 2.4.1 macOS hands the copy to `yoink serve-clipboard`
as Linux does: the helper looks at the pasteboard's change count (never
its text) four times a second, exits at once when anything else is
copied, and otherwise clears the copy at the timeout if it is still
Yoink's. At most one runs, and it always exits on its own, at the latest
5 seconds after the timeout.

**Linux: the copy vanished at once (before 2.1.0).** An X11 copy lives
only while the program that made it runs. Since 2.1.0 `yoink get
--copy` and the TUI's `y` hand the copy to `yoink serve-clipboard`, a
helper in its own session that serves it until another program copies
something or the clipboard timeout passes (then it clears it, if it is
still Yoink's) and exits. A second copy's helper replaces the first.
`ps` shows it as `yoink serve-clipboard <secs>`; the password is never
on its command line or in its environment, and the helper zeroes its
copy when it lets go.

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

Press `?` on any screen where you are not typing, or `F1` anywhere, for
the full, current key list. It opens on the keys of the screen you are
on (**Here**), with every topic and its count beside it: `Right` /
`Left` / `Tab` switch topic, typing filters across every topic (each hit
names its topic), `Esc` clears the filter, then closes.

Every footer is one line from the same table, never cut: when a
screen's keys do not fit it ends in `... 1/2` and `F2` shows the next
page; `? keys` (`F1 keys` where `?` is text) is always at its right
end. `yoink keys [--json|--tsv] [query]` prints the same table.

The tables below are that table: a test fails when they differ from
`crates/yoink-desktop/src/keys.rs`
(`YOINK_BLESS_DOCS=1 cargo test -p yoink-desktop userguide_keys_are_current`
rewrites them).

<!-- keys: generated from crates/yoink-desktop/src/keys.rs -->

### Type

| Key | What it does |
| --- | --- |
| `/` | search entries: title, username, url, tags |
| `Backspace` | delete the last character typed |
| `i/a` | type into the entry's fields (INSERT; Esc for NORMAL) |
| `Enter` | settings: open an item; type a password, timeout or name |

### Shared

| Key | What it does |
| --- | --- |
| `?/F1` | this help (type to filter) |
| `F2` | the footer's next page, when it ends in ... 1/2 |
| `j/k, Down/Up` | move down / up |
| `Enter` | open / choose / confirm |
| `Esc` | back / close / cancel |
| `q` | quit (on the list); back elsewhere |

### List

| Key | What it does |
| --- | --- |
| `?` | this help (type to filter) |
| `/` | search entries: title, username, url, tags |
| `Enter` | open the entry (a popup) |
| `y` | copy the password (the clipboard clears itself) |
| `a` | add an entry (pick its category) |
| `e` | edit the entry (in INSERT) |
| `d` | delete the entry (asks first) |
| `g` | the password generator |
| `s/S` | settings |
| `l` | lock the vault |
| `q/Esc` | quit yoink |
| `j/k/Down/Up` | move down / up |
| `Tab` | next entry |

### List: searching

| Key | What it does |
| --- | --- |
| `Up/Down` | move through the results |
| `Enter/Esc` | stop typing (the search stays) |
| `ctrl+u` | clear the search |
| `Backspace` | delete the last character typed |

### Entry popup

| Key | What it does |
| --- | --- |
| `?` | this help (type to filter) |
| `y` | copy the password (the clipboard clears itself) |
| `e` | edit the entry (in INSERT) |
| `Esc/q` | close |

### New entry: category

| Key | What it does |
| --- | --- |
| `?` | this help (type to filter) |
| `j/k/Down/Up` | move down / up |
| `Enter` | a new entry of that category |
| `Esc` | cancel |

### Delete an entry

| Key | What it does |
| --- | --- |
| `?` | this help (type to filter) |
| `y` | delete it |
| `n/Esc` | keep it |

### Edit: INSERT

| Key | What it does |
| --- | --- |
| `Tab/Down` | next field |
| `Up, Shift+Tab` | previous field |
| `Esc` | to NORMAL (save, discard, reveal) |
| `Backspace` | delete the last character typed |

### Edit: NORMAL

| Key | What it does |
| --- | --- |
| `?` | this help (type to filter) |
| `i/a` | type into the entry's fields (INSERT; Esc for NORMAL) |
| `j/k/Down/Up` | next / previous field |
| `Tab, Shift+Tab` | next / previous field |
| `r` | reveal / hide a secret field |
| `g` | generate into a secret field |
| `s` | save, back to the list |
| `q` | discard the changes, back to the list |

### Generator

| Key | What it does |
| --- | --- |
| `?` | this help (type to filter) |
| `Tab` | next format: password, hex, base64, alnum |
| `+, =` | longer |
| `-, _` | shorter |
| `Space/r` | a new one |
| `l/u/d/s` | toggle lower / upper / digits / symbols (password format) |
| `y` | copy it (the clipboard clears itself) |
| `Esc/q` | back to the list |

### Settings

| Key | What it does |
| --- | --- |
| `?` | this help (type to filter) |
| `Up/Down/k/j` | move up / down |
| `Enter` | settings: open an item; type a password, timeout or name |
| `Esc/q` | back to the list |

### Settings: transfer password

| Key | What it does |
| --- | --- |
| `Enter` | next step; the last one changes it |
| `Esc` | cancel |
| `Backspace` | delete the last character typed |

### Settings: timeouts

| Key | What it does |
| --- | --- |
| `Enter` | save (10 to 86400 seconds) |
| `Esc` | cancel |
| `Backspace` | delete the last character typed |

### Settings: categories

| Key | What it does |
| --- | --- |
| `?` | this help (type to filter) |
| `Up/Down/k/j` | move up / down |
| `a` | add a category (type its name) |
| `d` | delete the category (refused while entries use it) |
| `Esc/q` | back to the settings |

### Settings: new category

| Key | What it does |
| --- | --- |
| `Enter` | add it |
| `Esc` | cancel |
| `Backspace` | delete the last character typed |

### Settings: delete a category

| Key | What it does |
| --- | --- |
| `?` | this help (type to filter) |
| `y` | delete it |
| `n/Esc` | keep it |

### First run

| Key | What it does |
| --- | --- |
| `?` | this help (type to filter) |
| `Up/Down/k/j` | move up / down |
| `Enter` | open the item: a new vault, or one from another machine |
| `Esc/q` | quit yoink |

### First run: new vault

| Key | What it does |
| --- | --- |
| `Enter` | next step; the last one creates the vault |
| `Esc` | back to the menu |
| `Backspace` | delete the last character typed |

### First run: adopt a vault

| Key | What it does |
| --- | --- |
| `Enter` | adopt the vault.db at that path (asks its transfer password) |
| `Esc` | back to the menu |
| `Backspace` | delete the last character typed |

### Unlock

| Key | What it does |
| --- | --- |
| `Enter` | unlock (with the password typed, or the keystore's key) |
| `Esc` | quit yoink |
| `Backspace` | delete the last character typed |

### This help

| Key | What it does |
| --- | --- |
| `Right, Left, Tab, Shift+Tab` | next / previous topic (wraps) |
| `Down/Up` | move down / up |
| `PageDown/PageUp` | a page down / up |
| `Backspace` | delete the last character typed |
| `Esc` | clear the filter, then close |

<!-- keys: end -->
