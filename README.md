# klugutils

Ply, Kludge, Issei, Pluck, Tatami, Ermine and Yoink in one repo, with one
installer (`klug`) that builds and installs only what changed, keeps track
of what each machine has in a small SQLite registry, and signs everything
with one certificate.

Every product is developed here (since 2026-11-20). The plans are
[docs/PLAN.md](docs/PLAN.md) and
[docs/plans/klug-migrate.md](docs/plans/klug-migrate.md); the manifest is
[klug.toml](klug.toml). Each product keeps its files in
`~/.klugutils/data/<t>` once migrated, else in its old folder.

Run from this checkout (`./klug help` lists everything):

- `./klug plan migrate`: what `klug migrate` would do on this machine; changes nothing.
- `./klug migrate`: once per machine. Builds, backs up, snapshots, then moves
  each product's folder into `~/.klugutils/data/<t>` through its own
  installer's `--migrate`, verifies, and cleans up. Run it again to carry on
  after a failure. The backup, the old certificates and `~/.ply`'s link stay
  for a rollback until `klug cleanup`.
- `./klug update`: upgrades only the products whose code changed. It never
  pulls; it says when the checkout is behind. On macOS it asks your login
  keychain password (usually your Mac login password) once, at the terminal,
  so the new builds read their Keychain items with no dialog (Enter on the
  empty line skips it).
- `./klug install [products]`: a new machine (it asks which), or one more product.
- `./klug identity create | show | retire`: the one signing certificate.
- `./klug grant --list`: each product's Keychain items and whether klug can
  grant them to new builds (reads attributes only).
- `./klug grant --setup`: checks your login keychain password the way
  `klug update` does and lets codesign use the klugutils-codesign key without
  asking. Installs nothing; a quick way to know the next update will grant.
- `./klug backups [list | delete]`: what migrate backed up; delete asks.
- `./klug cleanup [--dry-run] [--all]`: a week after a migrate, removes what it
  kept for a rollback: the backup (once 7 days old; `--all` for a newer one),
  the old per-product certificates (once every binary is signed by
  klugutils-codesign), the products' scratch-store Keychain items (never
  `db-key`) and the old-folder links like `~/.ply` (once no process from
  before the move runs). It lists everything, then asks once. `status`,
  `update` and `migrate` say when it is due.
- `./klug status`, `plan`, `history`, `snapshot`, `verify`.

On Linux there is no certificate and no password: each installer gets the
session's `XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS` and `DISPLAY` (run klug
from a terminal in your X session, so a locked keyring can ask), and the store
keys go to the Secret Service. An installer that exits 75 changed nothing and
asks to wait (Ply, while a plyd that can't switch to the new build holds
shells): klug says so, goes on with the others, and tries it again next run.
