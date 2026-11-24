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
  after a failure.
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
- `./klug status`, `plan`, `history`, `snapshot`, `verify`.
