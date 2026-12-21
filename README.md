# klugutils

Ply, Kludge, Issei, Pluck, Tatami, Ermine, Yoink and Earwig in one repo,
with one installer (`klug`) that builds and installs only what changed,
keeps track of what each machine has in a small SQLite registry, and signs
everything with one certificate.

Earwig (since 2026-12-19; on Linux too since its Linux port) is installed
only where you name it: `./klug setup earwig`. Its packet capture is the
one step in the suite that needs an administrator: setup and update set it
up once, at a terminal, with `sudo` (on a Mac read access to `/dev/bpf*`;
on Linux a capture helper with `cap_net_raw` only), and never ask again
once it is on; `--no-admin` leaves it out. The password for it is asked at
the start of the run, before anything is built, with the run's other
passwords (below; the same prompt when the run asks your login password
anyway), so the rest of the run is unattended; Earwig is then installed
first and its step runs right after it. Skipping it (Ctrl-C) skips only
this step. With temporary admin rights (a work Mac), a run started without
them installs the rest and asks nothing; once you have them, `./klug admin
earwig` does the step in a few seconds (no build, no pull). `./klug admin earwig` shows the
script and runs it on your yes (`--undo` takes it away); `klug status` and
`klug doctor` say whether it is on.

Every product is developed here (since 2026-11-20). The plans are
[docs/PLAN.md](docs/PLAN.md) and
[docs/plans/klug-migrate.md](docs/plans/klug-migrate.md); the manifest is
[klug.toml](klug.toml). Each product keeps its files in
`~/.klugutils/data/<t>`, and never looks in its old folder (`~/.ply`,
`~/.kludge`, ...). Moving an old folder there ended with the klugutils tag
`last-migrate`: a machine that still has one checks out that tag, runs
`./klug update` there, then comes back to `main`.

Run from this checkout (`./klug help` lists everything). On any machine:

- **The first time:** `./klug setup <products>`, e.g. on megabox
  `./klug setup kludge ermine yoink issei pluck`. It selects them, then does
  what `update` does. On Linux it makes or unlocks the login keyring first
  when a product needs it (it asks your login password).
- **Every time after:** `./klug update`. On `main` with nothing uncommitted
  under products/ or tools/, it pulls (`git pull --ff-only`; offline it
  carries on with what is here, diverged it stops), and when klug's own
  source came in the new klug carries on. Then the precheck, before any
  password is asked or anything is built: a product whose build needs a
  newer Rust than the one its installer would use (its `Cargo.toml`'s
  `rust-version`) or a system package (klug.toml's `needs`, e.g. Earwig's
  libpcap and libcap on Linux) is left out with the command that fixes it
  (`rustup update stable`, `sudo pacman -S --needed libpcap libcap`, ...),
  repeated in the ending; the others go on. Then for every selected product:
  installs one chosen here but missing, upgrades one whose code or pin
  changed; one whose files are still in its old folder is left alone with a
  `needs you:` line saying how to move them, and the others go on; then `status`, and
  `verify` against a snapshot taken first; then `check` (below), putting
  right what it safely can. It stops at the first failure (run it again to
  carry on), and says "nothing to do" when nothing changed. A product whose
  old and new folders are both there is updated as usual (it uses the new
  one) and never holds up the others. `--no-pull` skips the pull,
  `--no-repair` leaves the check at reporting. Every password it needs is
  asked at the start, before anything is built, each only when needed: on
  macOS your login keychain password, so the new builds read their Keychain
  items with no dialog (Enter on the empty line skips it); on Linux the
  login keyring's; and Earwig's administrator password when Earwig's packet
  capture is not set up yet. When both are needed it is one prompt: the
  login password, once the keychain or keyring took it, is offered to sudo
  once, and only if sudo's password differs does sudo ask its own.
- `./klug check [products] [--json]`: is this machine what klug installed?
  For each selected product: one copy of its commands and (macOS) its app,
  what runs is the installed build, no old folder beside
  `~/.klugutils/data/<t>`, the installed version is the pin. One line per
  product; each finding says what is wrong and gives one `fix:` command.
  Read-only, exit 1 when it finds something. At the end of `setup` and
  `update` it repairs: a leftover old folder or a stray copy klug put there
  moves to `~/.klugutils/aside/<t>-<date>-<time>/` (never deleted) once
  nothing runs on it; a running build older than the installed one is
  restarted the product's own way after one question for all of them
  (Enter is yes when each reopens where it was, no when one ends sessions,
  as Kludge's server does; Ply keeps its own question; Tatami on Linux is
  only switched in place). An installer never asks that question itself
  under klug: Kludge's leaves a server with sessions running for it. What
  it can't do is in the ending with its command.
- A release is `main`, or a `klug-*` tag, with nothing uncommitted under
  products/, tools/ or klug.toml; `setup` and `update` install
  nothing else without `--allow-unreleased`. Work in progress lives on
  branches.
- `./klug keyring [--check]` (Linux): the login keyring the products keep
  their store keys in, read without prompting; makes or unlocks it when it
  is missing or locked.
- `./klug migrate` (and every installer's `--migrate`): ended. It says
  "moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main."
  and changes nothing.
- `./klug install [products]`: a new machine (it asks which), or one more product.
- `./klug identity create | show | retire`: the one signing certificate.
- `./klug grant --list`: each product's Keychain items and whether klug can
  grant them to new builds (reads attributes only).
- `./klug grant --setup`: checks your login keychain password the way
  `klug update` does and lets codesign use the klugutils-codesign key without
  asking. Installs nothing; a quick way to know the next update will grant.
- `./klug backups [list | delete]`: what the old migrate backed up; delete asks.
- `./klug cleanup [--dry-run] [--all]`: a week after a migrate, removes what it
  kept for a rollback: the backup (once 7 days old; `--all` for a newer one),
  the old per-product certificates (once every binary is signed by
  klugutils-codesign), the products' scratch-store Keychain items (never
  `db-key`) and the old-folder links like `~/.ply` (once no process from
  before the move runs). It lists everything, then asks once. `status` and
  `update` say when it is due.
- `./klug status`, `plan`, `history`, `snapshot`, `verify`.

On Linux there is no certificate: each installer gets the session's
`XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS` and `DISPLAY` (run klug from a
terminal in your X session), and the store keys go to the Secret Service. klug
never runs the installer of a product that keeps its key there (Kludge, Issei,
Ermine, Pluck; Yoink once it has a vault) while the login keyring is missing
or locked: `install` stops and names `klug keyring`, `setup` and
`update` run it. An installer that exits 75 changed nothing and
asks to wait (Ply, while a plyd that can't switch to the new build holds
shells): klug says so, goes on with the others, and tries it again next run.
