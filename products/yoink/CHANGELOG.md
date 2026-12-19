# Changelog

## [Unreleased]

## v2.5.0 (2026-12-19)

- **Replicas: one vault on several computers, edited in one place.** One
  machine (the master) runs `yoink serve`; others run `yoink replica join
  <master>` once (the transfer password, once) and from then on hold a
  read-only copy that works offline. `yoink replica pull` fetches the
  master's edits, and the TUI pulls at start and every 5 minutes in the
  background (2 s per step, never blocking), its list title saying
  `replica of <master> · as of <time>`. `yoink replica status` and `store
  status` say the same; `--json` adds `replica_of`, `as_of`, `pulled_at`,
  `entries_pulled`. `yoink replica leave` ends it.
- **`yoink serve`** listens on this machine's Tailscale address only
  (never 0.0.0.0 or the LAN), serves only the devices listed in `[serve]
  devices` (asked of `tailscale whois`; an empty list serves nobody;
  read on every request), and answers three fixed routes. It holds no
  key, opens no keychain and decrypts nothing: it hands out the encrypted
  `vault.db` and `vault.key` as they are. With no Tailscale it says so in
  one line and exits 0. Bounded: 4 connections, timeouts on every read
  and write, one snapshot file (0600) deleted when replaced, after a day
  unused, at SIGTERM and at the next start. `scripts/yoink-serve.service`
  runs it as a systemd user service (not installed by `install.sh`).
- **Every edit is refused on a replica**, in the CLI (exit 2) and the TUI,
  naming the master where edits happen; the copy is opened read-only.
- **Joining over a vault of its own** needs `--replace`, says first what
  will happen, and keeps that vault's files in `before-replica-<time>/`,
  never deleting them.
- **`yoink rekey`** (the master): a new database key, `vault.key`
  re-wrapped with the same transfer password; for a lost device. Every
  replica must join again, and its pull says so.
- **`config.toml` lists every option** as a commented line with its
  default (`db_path`, `replica_of`, `[serve] devices`, `[serve] port`
  22863). `yoink init` writes it when missing, and a save keeps the
  file (it was removed when empty).
- **docs/security.md** states what replicas add: any listed device can
  fetch `vault.key` and guess the transfer password offline.

## v2.4.1 (2026-12-19)

- **Fixed (macOS): `yoink get --copy` never cleared the clipboard.** The
  clear ran on a thread of the command, which exited at once and took the
  thread with it: the password stayed on the pasteboard. macOS now hands
  the copy to `yoink serve-clipboard`, as Linux does: it looks at the
  pasteboard's change count (never its text) four times a second, exits
  untouched once anything else is copied, and otherwise clears the copy
  at the timeout if it is still Yoink's. At most one runs, and it exits on
  its own, at the latest 5 s after the timeout (a watchdog). The copy is
  now marked concealed for clipboard managers on macOS too.
- **Nothing secret is held longer than a day.** The idle auto-lock and
  the clipboard clear are held to 24 h at most whatever the vault holds
  (the settings field already refused more; a migrated or adopted vault
  could carry any value, and a huge one crashed the Linux helper). The
  settings menu and `yoink store status` say when a stored value was held
  down; `store status --json` adds `idle_lock_secs`,
  `clipboard_clear_secs` (in effect) and `…_set_secs` (as stored).
- **The idle lock counts while the computer sleeps.** It counted only
  waking time, so a TUI left open on a closed laptop came back unlocked.
  The clipboard clear counts the same way.
- **A locked vault leaves no secrets in memory.** An entry zeroes its
  password, notes and card fields when let go (the TUI locking, a
  command ending), and the clipboard helper reads the password into
  memory that is zeroed, also each buffer it outgrows on the way (its
  plain `String` growth left copies behind). Tested by scanning every
  freed heap block. A transfer password half typed on the unlock screen
  (where the idle lock does not apply) is forgotten after the idle time.

## v2.4.0 (2026-12-11)

- **The help drills down.** `?` (or `F1` anywhere, also where `?` is
  text) opens on **Here**, the keys of the screen you are on, with every
  topic beside it and its count: Type, Shared, and one per screen (the
  list, the search, the popup, the editor's two modes, the generator,
  each settings view, first run, unlock, the help itself). `Right` /
  `Left` / `Tab` switch topic, typing filters across every topic and
  names each hit's topic, `Esc` clears the filter, then closes. It is the
  layout every klugutils product shares.
- **Footers are never cut.** Each is one line from the key table, for the
  screen you are on (now also first run, unlock, every settings view and
  the help). When its keys do not fit it ends in `... 1/2`; `F2` shows
  the next page. `? keys` (`F1 keys` where `?` is text) is always at its
  right end, also next to a status message.
- **`yoink keys [--json|--tsv] [query]`** prints the same table; it reads
  no vault and no key.
- **Fixed: `Tab` on the list moves to the next entry**, as the guide
  always said; it did nothing.
- **Fixed: a held Ctrl or Alt no longer types or acts.** `ctrl+u` in a
  field typed a `u`, `ctrl+l` in the generator toggled lower case. A
  Ctrl / Alt key now does something only where the table lists it (the
  search's `ctrl+u`).
- `?` now opens the help on the category picker, the delete confirm, the
  generator, settings and its category list, and the first-run menu.
- The entry popup no longer has a second key bar inside it; the footer
  shows its keys.
- The editor's unused VIEW mode is gone (nothing opened it); its keys are
  out of the help.
- A test holds the key table and the key handlers to each other both
  ways, and the guide's key tables are generated from the same table.

## v2.3.0 (2026-12-06)

- **`?` shows every key.** On the list, an entry's popup and the edit
  screen (in NORMAL), `?` opens a help over the screen in the layout all
  klugutils products share: what you can type (`/` search, an entry's
  fields, the settings' fields), the shared keys (`?`, `j/k`, Enter,
  Esc, `q`), then Yoink's keys by screen. Typing filters it, Backspace
  takes a character back, the arrows scroll, Esc clears the filter and
  then closes. Where `?` is text (the search, a field in INSERT) it is
  still text. No other key changed.
- **The footers come from the same key table as the help**, so neither
  can drift. A few read slightly differently: `? help` leads where it
  works, the generator says `+ longer  - shorter`, the popup `y copy
  password`, the search `ctrl+u clear`.

## v2.2.0 (2026-12-05)

- **The vault's folder is always `~/.klugutils/data/yoink`.** It was used
  only once it existed, with `~/.yoink` as the fallback, which left
  machines half in one folder and half in the other. Yoink no longer looks
  at `~/.yoink` to find the vault (`YOINK_DIR` still wins); when `~/.yoink`
  was never moved it starts on the new, empty folder and says once on
  stderr `yoink: your files are still in <the old folder>; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.`. The recovery recipient is read
  only from `~/.klugutils/recovery.pub`.
- **`install.sh --migrate` has ended.** It refuses at once, changing
  nothing, and says `yoink: moving files from the old folder ended with
  klugutils tag last-migrate. Check out that tag, run ./klug update there,
  then come back to main.` Every other mode refuses the same way, changing
  nothing, while `~/.yoink` is a real folder and `~/.klugutils/data/yoink`
  is missing (`YOINK_DIR` unset): that folder was never moved, and this
  build would not read it. `scripts/old-folder-test.sh` checks the
  refusals in seconds, with no build, and `scripts/migrate-test.sh` checks
  them over a real 1.2.0 vault.

## v2.1.1 (2026-11-25)

- **Linux: yoink never puts up the keyring's unlock dialog by itself.** A
  read of the vault key from a locked login keyring made GNOME Keyring
  raise gcr-prompter (it grabs the whole keyboard and pointer), even for
  a program's call such as Pluck's (`interactive` was ignored on Linux),
  and after a refused write `init` and `adopt` read the keyring again
  with no time limit. Every Secret Service call now first reads whether
  the default collection is locked, which never prompts, and asks
  nothing while it is locked, missing or not answering: a program gets
  one line naming `yoink store unlock`, and at a terminal the transfer
  password stands in (said in one line). Each call is bounded, and after
  one that failed or did not answer yoink asks nothing more. Only `yoink
  store unlock`, typed in a terminal, asks.

## v2.1.0 (2026-11-24)

Linux (X11) gets a copy that lasts. macOS is unchanged.

- **A copy outlives the command on X11.** An X11 selection lives only
  while its owner runs, so `yoink get --copy` (and the TUI's `y`) lost
  the copy as yoink exited. The copy now goes to a helper, `yoink
  serve-clipboard <secs>` (hidden; this binary in a session of its own,
  the password on its stdin, never argv), which says it holds the
  selection before yoink returns, serves it until another program
  copies something, or until the clipboard timeout, when it clears it if
  it is still Yoink's, and exits. A new copy's helper replaces the old.
  The copy is marked for clipboard managers to leave out of history.
- **The Secret Service, checked:** `yoink init` and `yoink adopt` keep
  the vault key in it (keyring 3's attributes `service` =
  `dev.dhishumb.yoink`, `username` = the account) and the vault opens
  from it with nothing typed, proved in a scratch gnome-keyring
  (`tests/linux.rs`). Without one the line now says `no Secret Service
  (start gnome-keyring)`; a locked one says it is locked.
- `install.sh` on Linux says in one line that nothing is signed, and
  that it reads the key from the Secret Service.
- Tests: the three expect(1) terminal tests say why they do not run on a
  Linux box without expect (macOS ships it).

*Upgrading:* nothing to run (`./scripts/install.sh --upgrade`, or `klug
update`).

## v2.0.1 (2026-11-23)

- **The master password is asked twice.** `yoink migrate`, the
  migrate-first step of `yoink store unlock` (and so the installer and
  `klug update`), and the TUI's 1.x unlock screen ask the Yoink 1.x
  master password, then "Confirm the master password: ". Two different
  answers stop with exit 2 and "the two passwords differ; nothing was
  changed", before anything is decrypted or written. With
  `--password-stdin` or no terminal it is still one line of stdin, so
  scripts feed it once.
- **`ls --json` and `get --json` gain `fields`:** the names of the
  non-empty fields an entry has, never their values, any of `password,
  username, url, notes, card.holder, card.number, card.expiry, card.cvv`
  in that order, each a name `reveal --field` takes. Pluck's Passwords
  shows only the rows an entry has. Additive: older readers ignore it.

## v2.0.0 (2026-11-23)

The vault moves onto the storage every klugutils tool uses (security
baseline §2, §2b, §2c, §3), and Pluck can read it.

- **The vault is a SQLCipher 4 database,** `vault.db` in the data folder,
  opened with a raw 32-byte key (the same rusqlite 0.42 / SQLCipher 4.20.0
  as Issei and Ermine), edited in place: a change writes its rows, never
  the whole file.
- **The key is in your login keychain** (service `dev.dhishumb.yoink`,
  account `db-key`; the Secret Service on Linux), so the CLI, the TUI and
  Pluck need nothing typed. A program's call (`--json`, or no terminal on
  stdin) never shows a keychain dialog: a refused or missing key is exit 3
  with the line that names `yoink store unlock`. Scratch folders get
  hashed accounts (klug-paths), so nothing run against one can touch the
  real key.
- **The transfer password replaces the master password.** `vault.key`
  holds the key wrapped with it (Argon2id at 64 MiB / 3 passes or
  stronger, then XChaCha20-Poly1305 with the header as AAD). Copy
  `vault.db` and `vault.key` to another computer and `yoink adopt
  <vault.db>` asks the password once, keeps the key in that machine's
  keychain and proves it opens the vault. `yoink password change`
  re-wraps the key. With no keychain (SSH, Linux without a Secret
  Service) yoink asks the password each run and keeps the key in memory.
- **Upgrading from 1.x never disrupts.** `yoink migrate` (and the
  installer, and `yoink store unlock`, and the TUI) asks the master
  password once, writes vault.db and vault.key, reads every entry back
  and compares it field by field, and only then renames `vault.yoink` to
  `vault.yoink.pre-2.0.0` (`.bak` is kept too). Any failure leaves
  `vault.yoink` the vault; a second run does nothing. The old master
  password becomes the transfer password. A 1.x `vault_path` outside the
  data folder migrates into it; the old file stays where it was, renamed.
- **Recovery:** with `~/.klugutils/recovery.pub` present, the key is
  sealed to it as `db-key.age` on every open where it is missing or stale;
  `yoink store recover` rebuilds the keychain item from the recovery
  secret. `yoink store status --json` reports `{store, exists, encrypted,
  account, key, entries, recovery, …}` and `yoink store seal` seals by hand.
- **For Pluck's Passwords entry:** `yoink ls --json` and `yoink get <q>
  --json` (`[{id, title, username, url, category, tags, updated_at}]`, no
  secrets), `yoink reveal <id> --field password|username|url|notes|title|card.*`
  (one value, no newline, never in argv or a log), `yoink gen` (no
  newline for a program) and `yoink gen --save <title> [--username]
  [--url]` (`{"id": …}` on stderr). Exit codes: 0 ok, 1 not found, 2
  usage, 3 locked or no key. `--password-stdin` lets a script hand over
  the transfer password where there is no keychain.
- **Files:** the data folder is 0700 and every file in it 0600, tightened
  on every open (1.x left 0755 / 0644).
- **`scripts/install.sh`** builds, signs (`SIGN_IDENTITY`, else
  klugutils-codesign, else yoink-codesign; ad-hoc for scratch) and installs
  `~/.local/bin/yoink`; backs up the data folder; migrates a 1.x vault in
  the foreground; runs `yoink store unlock` (the one keychain prompt);
  swaps; tightens the modes; checks `store status`; and only then removes
  1.x's `~/.cargo/bin/yoink`. A failure at any step rolls back to 1.x as
  it was. `--migrate` (the folder move) is kept. `scripts/migrate-test.sh`
  runs all of it in scratch HOMEs from a real 1.2.0.
- **The TUI** opens without a password when the keychain has the key;
  the unlock screen asks the transfer password otherwise, migrates a 1.x
  vault with its master password, and adopts a vault.db from the first-run
  menu. Settings › Vault location no longer moves the file (it says how
  to carry the vault to another machine instead).
- **`scripts/audit.sh`** (cargo audit, `--deny warnings`) is a gate now;
  `.cargo/audit.toml` lists what is kept and why. Rust 1.100's clippy
  lints in the 1.x code are fixed.
- yoink-mobile still reads 1.x `vault.yoink` blobs only.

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
