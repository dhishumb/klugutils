# klug-paths

Where each klugutils product keeps its files, and which Keychain account its
store key is filed under. One copy of the rules in
[docs/plans/klug-migrate.md](../../docs/plans/klug-migrate.md), used by every
product for its own paths and for the others' (Pluck reads Ply's, Kludge's,
Tatami's and Issei's).

- `data_dir(p)`: `~/.klugutils/data/<t>` (or `$KLUG_HOME/data/<t>`) once it
  exists, else the product's old folder, found as the product finds it today.
- `run_dir(p)` / `socket_path(p)`: `$XDG_RUNTIME_DIR` first (as each product
  reads it), else `data/<t>/run` once migrated, else the old run folder.
- Tatami: `tatami_config_dir`, `tatami_state_dir`, `tatami_run_dir`, and the
  three `tatami_legacy_*_dir`.
- `key_account(p, "db-key", dir, override_set)`: `db-key` for the user's real
  folder (old or new, under the password database's home, no override, no
  `KLUG_HOME`), else `db-key-<12 hex of sha256(canonical dir)>`, the hash the
  products compute today.
- `recovery_pub()`: `~/.klugutils/recovery.pub`, else
  `~/.config/dhishumb/recovery.pub`.

Each product keeps its own override variables (`PLY_STATE_DIR`,
`KLUDGE_DB_PATH`, `ISSEI_HOME`, `PLUCK_HOME`, `ERMINE_DIR`, `TATAMI_*`,
`DHISHUMB_RECOVERY_PUB`) in front of these. Every function has an `_in` twin
taking an `Env` (`MapEnv` in tests), so nothing reads the real home in a test.

Use it from a product as
`klug-paths = { path = "../../shared/klug-paths" }` (adjust for a nested
crate). It depends only on `libc` and `sha2`. Gates, from this folder:
`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
`cargo test`.
