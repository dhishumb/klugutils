# klug, phase 2: the CLI, the registry, snapshot and verify

## Goal
Build `klug` as docs/PLAN.md describes in Design 1–3 and "The rule". It works with the six existing certificates; the shared certificate is phase 3. This phase covers:
- the tenant registry;
- change detection and planning;
- installs through each tenant's own installer;
- `snapshot` and `verify`, which prove nothing visible changed.

## Design
1. **Code:** `tools/klug/` is its own Cargo workspace (binary `klug`). `./klug` at the repo root is a sh shim: it builds `tools/klug` in release mode when the binary is missing or older than its sources, then execs it with the arguments.
   - **Dependencies,** kept few: `rusqlite` (`bundled`, not sqlcipher: the registry holds no secrets), `serde`, `toml`, and either `clap` or hand parsing.
   - **`tools/klug/scripts/audit.sh`** runs cargo-audit, as the tenants do.
2. **`KLUG_HOME`** (default `~/.klugutils`) holds `registry.db` (mode 600), `logs/<run-id>/<tenant>.log` and `snapshots/<name>.json`. Tests and live checks always point `KLUG_HOME` at a scratch dir.
3. **The manifest** is `klug.toml`.
   - Read every tenant's real `scripts/install.sh` (read only: never edit `products/`) and fix the draft's `install`, `upgrade`, `version` and `binaries` fields so they are right. Ermine's installer takes a release bundle (`ERMINE_BUNDLE`), so find out how a source build gets one (its `scripts/release.sh`) and write it down as `prepare`.
   - **New fields** per tenant:
     - `keychain = [["service","account"], …]`: the Keychain items it owns, read from its code or scripts;
     - `agents`: LaunchAgent labels;
     - `sockets`: socket paths;
     - `config`: config and data paths for the snapshot (files: path, mode, sha256; directories: a listing of names, modes and sizes);
     - `apps`: `.app` bundle paths;
     - `platforms`.
4. **The registry** uses the PLAN's schema, with `user_version` migrations; before any migration it copies the file to `registry.db.pre-<version>`.
5. **Commands:**
   - **`klug status [--json]`:** one row per tenant with selected, installed version (from `version`), pinned tag, whether the mirror changed since install (`git rev-parse HEAD:products/<t>` against `installed_tree`), and the state. `outside` means installed and matching the pin but not recorded by klug, or different from the registry's hash.
   - **`klug select <t…>` / `klug deselect <t…>`:** this machine's tenants. All are selected by default where `platforms` allows.
   - **`klug adopt [t…]`:** records what's installed when its version equals the pin (its tree is the pin's tree). It runs nothing.
   - **`klug plan [t…]`:** what `install` would do, in order, with reasons (not installed, tree changed, requirement), plus requirement warnings. It touches nothing.
   - **`klug install [t…] [--dry-run]`:** runs the plan, using each tenant's installer with `CARGO_TARGET_DIR=<repo>/target/<t>`, `KLUG=1`, and the log tee'd to the log file. It then checks the version and records a step. The first failure stops the run, the target dir is removed afterwards unless `KEEP_BUILD=1`, and `--dry-run` prints the commands and exits.
   - **`klug history`:** the runs and their steps.
   - **`klug snapshot [name]`:** the visible surface, per "The rule", into `snapshots/<name>.json` (default `before-<date>`). Keychain items are recorded with `security find-generic-password -s S -a A`, never `-w`, `-g` or `dump-keychain`; it records only whether each exists. Nothing reads a store's contents.
   - **`klug verify [name]`:** diffs the current surface against a snapshot. The expected differences (binary hashes, code signatures) are listed but don't fail; anything else fails with exit 1, listing each difference.
   - **`klug sync <t> <tag>`:** `git subtree pull --prefix products/<t> <upstream> <tag>` with `KLUG_SYNC=1`, then updates the tag in klug.toml. It refuses if the working tree is dirty.
6. **Nothing klug prints or logs** contains a secret. Install logs are the tenants' own output, which already follows this rule.
7. **Linux:** klug builds and runs there. On Linux, snapshot skips Keychain and `.app` entries and records systemd user units if a tenant declares any; `platforms` excludes tatami.

## Tests that must pass
- **Gates** in `tools/klug`: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `scripts/audit.sh`.
- **The fixture repo:** a temp git repo with a `products/` of fake tenants (fake `install.sh` scripts that write a fake binary into a temp bin dir and print their version), a temp `KLUG_HOME`, and a temp HOME.
- **status:** not installed, installed by klug, outside, changed tree.
- **plan:** only changed tenants; ordering by `requires` and `order`; a requirement that pulls in a selected tenant; a warning when the needed tenant isn't selected.
- **install:**
  - a run that succeeds records steps and versions;
  - a failing installer stops the run and marks `failed`;
  - running again resumes;
  - `--dry-run` runs nothing;
  - the target dir is removed unless `KEEP_BUILD=1`.
- **adopt:** records without running anything; refuses when the version doesn't match the pin.
- **Registry:** created with mode 600; a migration makes the backup copy.
- **snapshot and verify:**
  - with nothing changed, verify passes;
  - a changed config file, a missing binary or a changed version each fail and are named;
  - a changed binary hash is "expected", not a failure.
  - The Keychain check is behind a trait, so tests fake it, and no test calls `security`.
- **sync:** against a local upstream repo, it pulls a new tag and refuses on a dirty tree.

## Live checks (read only, on the home Mac)
- `KLUG_HOME=<scratch> ./klug status` lists the seven tenants with their real installed versions. Today that is ply 3.5.1, kludge 8.3.1, issei 3.1.0, tatami 1.3.6, ermine 3.2.0, pluck 3.30.0, and yoink 0.1.0 (from `~/.cargo/bin`) against a pin of 1.0.0.
- `KLUG_HOME=<scratch> ./klug adopt` then `./klug plan`: the plan is yoink only.
- `KLUG_HOME=<scratch> ./klug snapshot` then `./klug verify` passes. Report the snapshot's size and how many entries each kind has.
- Delete the scratch dir afterwards.

**Never on the real machine:**
- `klug install` without `--dry-run`;
- any tenant installer;
- `security` with `-w`, `-g` or `dump-keychain`;
- writing to `~/.klugutils`.

## Builder brief
Build klug phase 2 in `~/source/rust/klugutils` from this file and `docs/PLAN.md`.

**Constraints:**
- Never edit anything under `products/` (the pre-commit guard refuses it anyway).
- Never run a tenant's installer.
- Never touch the real Keychain values, stores, Ply sessions or `~/.klugutils`.
- If a test isolates HOME and could start Ply, set `XDG_RUNTIME_DIR` and `PLY_STATE_DIR`.
- Spell out key names in user-facing text.
- Run the gates and the read-only live checks, and report the numbers.
- Don't commit; the session commits.
- Report every departure from this file, with its reason, and every klug.toml field you corrected and where you read the right value.
