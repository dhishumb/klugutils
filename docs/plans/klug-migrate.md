# klugutils as the only home: one repo, `klug migrate`, `klug update`, `klug install`

> **Ended 2026-12-04** with the klugutils tag `last-migrate`: every machine
> moved. On `main`, `klug migrate` and each installer's `--migrate` refuse
> and point at that tag; the products never look in an old folder. This
> plan is kept for the record.

## Goal
The user (2026-11-20): "the idea is to use this repo as a single source for a complete install or install of singular products. the goal was also to move to a single signing cert … us working on 7 tabs and me doing 7 installs for simple fixes is tedious".

On the commands: "first time here on this pc i would run klug migrate and it would auto migrate based on how many products i have and install from klugutils with one new cert. in future i would do klug update and it would auto update all. new installs would do klug install and user would choose what installs they want and we go from there. move of model should be part of this as well. lastly old folders should be cleaned up".

On data: "maybe we dont migrate the data. we just do .klugutils/data/kludge or ply as folders and they hold their own databases".

This replaces the rule in docs/PLAN.md that nothing visible changes. What changes on purpose: where code is edited (klugutils only), the signing certificate (one), and where each product keeps its files (`~/.klugutils/`). What still doesn't change: commands and where they live, data formats, Keychain service and account names, LaunchAgent labels, key bindings and behaviour.

## Design

### 1. Development moves into klugutils first
- `products/<t>` becomes the source for every product: the mirror guard is lifted (`moved` lists all seven) and `klug sync` retires.
- One Claude session works in klugutils across all products. Each product keeps its own Cargo workspace (their egui and other versions differ) and its own version in `--version`.
- **Before the move:**
  - each old repo's last release is synced in;
  - uncommitted work is committed in its own repo and synced, never dropped. Yoink's CSV import is committed and released as a Yoink feature (the user: "the csv import should be part of yoink").
- **Afterwards:** the old GitHub repos are archived (only with the user's go-ahead). The local clones stay read-only for 30 days, then are deleted when the user says so.
- **Why first:** it ends the seven sessions and the release-then-sync routine, and every later step becomes one change instead of seven briefs.

### 2. One layout under `~/.klugutils`
```text
~/.klugutils/
  registry.db              klug's registry (as today)
  data/<t>/                each product's own folder: its own database, config and logs
  run/<t>/                 sockets (short paths: macOS caps a socket path at 104 bytes)
  backups/migrate-<date>/  what migrate moved, until `klug backups delete`
  logs/                    klug's run logs (as today)
```
- **Where each product's files come from:**

  | Product | Old path | New path |
  |---|---|---|
  | Ply | `~/.ply` | `data/ply` |
  | Kludge | `~/.kludge` | `data/kludge` |
  | Issei | `~/.config/issei` | `data/issei` |
  | Pluck | `~/.pluck` | `data/pluck` |
  | Ermine | `~/.ermine` | `data/ermine` |
  | Yoink | `~/.yoink` | `data/yoink` |
  | Tatami | `~/.config/tatami` and `~/.local/state/tatami` | `data/tatami` |
  | The shared recovery recipient | `~/.config/dhishumb/recovery.pub` | `~/.klugutils/recovery.pub` |

- **One shared crate, `shared/klug-paths`,** answers "where is product X's data, socket, log" for every product. Every product uses it for its own paths and for the others' (Pluck reads Ply's, Kludge's, Tatami's and Issei's sockets and files today).
  - It returns the new path when `~/.klugutils/data/<t>` exists, else the old path. A machine that hasn't migrated yet (the work Mac until its turn) keeps working.
  - The `*_HOME` / `*_DB_PATH` environment overrides the products have today still win, so the scratch tests don't change.
- **A product whose Keychain account depends on its store's path** must accept the new path as its real one. Issei is one: its account is `db-key` only for `~/.config/issei`; see docs/BACKLOG.md. Every product is checked for this before migrate is built.
- **Databases are not converted or merged.** Each product keeps its own file, format and Keychain item.
- **The model moves with Kludge.** The user: "move of model meant the onyx model at work", "its the embedding model". That is Kludge's bundled ONNX embedder, `~/.kludge/models/bge-small-en-v1.5/` (`model.onnx`, the tokenizer files). It moves inside `data/kludge/models/`. Kludge's config holds the folder as a path (`router.embeddings.bundled.model_dir`), so Kludge's `--migrate` rewrites any path under the old folder to the new one, and checks that the embedder loads afterwards.

### 3. One certificate
- `klug identity create` makes `klugutils-codesign` in the login keychain. It takes the password once per Mac.
- Every installer signs with `SIGN_IDENTITY`. After the move this is one change in klugutils, not seven.
- **Seen once per Mac:**
  - each Keychain item asks "Always Allow" once;
  - Pluck and Tatami need Accessibility granted again.

  klug names each one as it comes.
- **App folder:** `/Applications` when it's writable, else `~/Applications`. At work the user can only install into their own account. klug records which one it used.

### 4. `klug migrate`: once per machine that already has the products
Everything runs from the klugutils checkout (`./klug …`). The move of each product's files belongs to that product: klug runs `products/<t>/scripts/install.sh --migrate` where an install runs `--upgrade` today (the user: "instead of --upgrade it will --migrate"). Each installer already knows its own daemon, key and rollback. `--migrate` adds the steps below, with the folder move and any path rewrite (Kludge's model folder). klug orders the products, takes the snapshot, and stops at the first failure.

1. **Detect.** It finds which products are installed (binaries, `--version`, data folders) and selects exactly those.
2. **Preflight. Nothing changes if any of these fail:**
   - klugutils is at a tested `klug-*` tag;
   - every selected product builds first, before anything is touched;
   - there is free disk space for the backup;
   - the certificate is created or found;
   - `klug snapshot`.
3. **Backup:** each data folder is archived to `backups/migrate-<date>/<t>.tar` (mode 600). The stores inside are already encrypted. Kludge's model folder is moved, not backed up: it is big and can be fetched again (`kludge fetch-models`).
4. **Per product,** in order (Issei, Kludge, Ermine, Yoink, Tatami, Ply, Pluck: simplest first, Pluck last because it talks to all the others):
   1. stop it (Ply: plyd's hot-swap, never a kill; your shells stay);
   2. `rename` the data folder into `data/<t>`. It's the same filesystem, so this is one atomic step with no copy;
   3. install the klugutils build, signed with the new certificate;
   4. start it;
   5. check it: `--version`, the store opens with its key, the socket answers, Pluck's panel loads.
   - **On failure,** move the folder back, restore the previous binary (`.prev`), stop the run and say what failed. Products already migrated stay migrated and working, and running `klug migrate` again carries on.
5. **`klug verify`** against the snapshot. Expected differences: the moved paths, the signatures and the rebuilt binaries.
6. **Cleanup,** only after verify passes:
   - remove the old folders: empty leftovers, stale `.prev` binaries, the old LaunchAgent files if any were renamed, the hoarder leftovers;
   - the backups stay until you run `klug backups delete`. It lists them with their size and date, and asks. Nothing removes them on its own (the user: "we can create delete option");
   - `klug identity retire` removes the old certificates once both Macs are migrated.

### 5. `klug update` and `klug install`
- **`klug update`,** run in the klugutils checkout:
  - it pulls nothing. Where the code is edited (the home Mac), it builds what's there. At work, `git pull` first, and `klug update` says so when the checkout is behind origin;
  - builds only the products whose tree changed (as `install` does today) and installs them with each installer's backup, key proof, check and rollback;
  - removes the build folders.
  - It is one command for "a simple fix".
- **`klug install`** on a new machine:
  - asks which products to install, defaulting to the ones for that platform;
  - creates the certificate;
  - installs into the new layout from the start. There's nothing to migrate.
  - `klug install <t>` adds one product later.

## Files
- **klugutils:**
  - `klug.toml`: `moved` lists all seven, plus new `data`, `run` and `models` entries per tenant;
  - `tools/klug/src/`: `migrate.rs`, `update.rs`, `identity.rs`, `backups.rs`, with changes to `install.rs`, `plan.rs` and `snapshot.rs`;
  - `scripts/hooks/pre-commit`: the guard lifted;
  - `docs/PLAN.md`.
- **New:** `shared/klug-paths/` (a small Rust crate), used by every product.
- **Each product's path code:**

  | Product | Files |
  |---|---|
  | Ply | `crates/ply-daemon/src/sock.rs`, its config dir |
  | Kludge | `crates/kludge-core/src/paths.rs` |
  | Issei | its config dir |
  | Pluck | `src/paths.rs` and the sources that read other products' sockets |
  | Tatami | `crates/tatami-protocol/src/sock.rs`, its config and state dirs |
  | Ermine | its data dir |
  | Yoink | `crates/yoink-desktop/src/storage.rs` |

- **Each product's `scripts/install.sh`:** `SIGN_IDENTITY`, the app folder, and `--migrate` (move its folder, rewrite paths that point into it, check, roll back).

## Tests that must pass
- **Per product:** its own gates (fmt, clippy `-D warnings`, tests, audit), with no warnings on Rust 1.100.
- **`klug-paths`:**
  - the new path when `data/<t>` exists, the old one when it doesn't;
  - the environment overrides win;
  - socket paths stay under 104 bytes for a 40-character home.
- **Migrate end to end, on the real binaries, in a scratch HOME:**
  - a scratch HOME laid out like today's (each product's folder made by its current release, debug builds on the test keys, never the Keychain or real stores);
  - `klug migrate`, then every product opens its store from `data/<t>`;
  - Pluck reaches Ply, Kludge, Issei and Tatami through the new sockets;
  - the old folders are gone and the backups exist.
- **Failure on the 4th product (injected):**
  - the first three stay migrated and working;
  - the 4th is back in its old folder on its old binary;
  - a second `klug migrate` finishes the rest.
- **Ply:** a shell running in the scratch plyd survives the migrate hot-swap.
- **`klug update`:** with one product's tree changed, only that product is built and installed.
- **`klug install`:** in an empty scratch HOME, it installs a chosen two into the new layout.
- **Not yet migrated:** with no `~/.klugutils/data`, every product still reads its old folder.

## Measurement
- **On the home Mac,** after `klug migrate`:
  - `klug verify` shows only the expected differences;
  - each product works as before: Ply's tabs and shells, Kludge's collections and flows, Issei's stories, Pluck's history and secrets, Ermine's tabs and bookmarks, Yoink's vault, Tatami's layout;
  - no old folders are left;
  - one Keychain prompt per item, and Accessibility asked once for Pluck and Tatami.
- **Then a one-line fix** in one product goes out with `klug update` alone.
- **The work Mac** follows only after that, from a `klug-*` tag, installing into the user's own account.
- **Hold constant:**
  - the user's plyd and Kludge server are never killed;
  - nothing runs against the real stores in tests;
  - one machine at a time.

## Settled (2026-11-20)
- **Commands run from the klugutils checkout.** `klug update` doesn't pull.
- **Each installer gets `--migrate`;** klug calls it in place of `--upgrade` for the first run.
- **The model** is Kludge's ONNX embedder. It moves with Kludge's folder, and its path in Kludge's config is rewritten.
- **Backups** stay until `klug backups delete`.

## Settled while planning the build (2026-11-20)
These replace the matching points above where they differ.
- **Sockets stay inside each product's folder** (`data/<t>/run/…`), where they already are today (`~/.ply/run/sock`, `~/.kludge/run/server.sock`, `~/.tatami/run/sock`). They move with the folder, so there's no separate `run/<t>`. `/Users/<40 chars>/.klugutils/data/kludge/run/server.sock` stays under 104 bytes.
- **Tatami's three folders become one:** `data/tatami/config/` (config.toml, keymaps), `data/tatami/state/` (was `~/.local/state/tatami`: state.json, profiles, desks, log), `data/tatami/run/sock` (was `~/.tatami/run/sock`).
- **Five products file their Keychain key by folder** (Ply, Kludge, Issei, Pluck, Ermine; see docs/BACKLOG.md). The rule becomes: the account is `db-key` when the folder is the user's real default, **either** the old one **or** `<passwd home>/.klugutils/data/<t>`, and neither the product's own override variable nor `KLUG_HOME` is set. Any other folder gets the hashed account, as today. The real home always comes from the password database, never `$HOME`. `klug-paths` holds this rule once; each product calls it.
- **The root** is `$KLUG_HOME` when set (klug already reads it), else `$HOME/.klugutils`.
- **The recovery recipient** is copied, not moved, to `~/.klugutils/recovery.pub` before the first product migrates. The old file is removed only at cleanup, once every product is migrated, because products not yet migrated still read it.
- **Live references to the old folders are rewritten or bridged:**
  - LaunchAgent plists that name old paths: Pluck's `com.dhishumb.pluck` (`~/.pluck/launchd.log`) and Tatami's `com.vgupta.tatami` (`~/.local/state/tatami/log/tatamid.log`). Each installer rewrites its own plist.
  - Kludge's embedding-model folder in its config (`router.embeddings.bundled.model_dir`, stored in kludge.db): the new Kludge binary rewrites any path under the old folder.
  - **Ply's live shells** source `~/.ply/shell/` and may hold `~/.ply` paths in their environment. Ply's `--migrate` leaves a symlink `~/.ply → ~/.klugutils/data/ply` so they keep working. `klug migrate`'s cleanup removes it only when plyd reports no shell older than the migrate. Otherwise `klug update` retries later and says why it's waiting. A real `~/.ply` folder is never re-created.
- **Signing:** each installer takes `SIGN_IDENTITY`. Its default is `klugutils-codesign` when that identity exists, else the product's old one, so a Mac that hasn't migrated (the work Mac) installs as before. The products' own knobs (`KLUDGE_CODESIGN_CERT` and the like) still win.
- **App folder:** each installer that installs a `.app` (Ply, Ermine, Pluck) takes `APP_DIR`, defaulting to `/Applications` when it's writable, else `~/Applications`. Ermine's `ERMINE_APP_DIR` already does this.
- **Scratch safety:** an install into a scratch HOME must never load or replace the user's real LaunchAgents, never touch `/Applications`, never create a certificate in the login keychain, and never use the real `db-key` accounts. Each installer gets one switch for this: `KLUG_SCRATCH=1` means no launchctl and ad-hoc signing (`-`), with the app folder, bin dir and HOME taken from the environment. The scratch-HOME test sets it.
- **Versions:** each product gets a minor bump for "reads the new folder, and `--migrate`" (Ply 3.12.0, Kludge 8.8.0, Issei 3.3.0, Tatami 1.4.0, Ermine 3.5.0, Yoink 1.2.0, Pluck 3.34.0). They're tagged only after the scratch-HOME migrate passes.

## Builder brief
Built in waves, each verified before the next. Builders work in their own git worktree of klugutils, never in `~/source/rust/klugutils` (shared). They leave their changes uncommitted; the session reviews and commits. The standing rules for every wave:
- never run a bare `ply`, never kill a ply PID (the user's plyd), never talk to the user's Kludge server; scratch runs set HOME, XDG_RUNTIME_DIR, PLY_STATE_DIR, KLUG_HOME and KLUG_SCRATCH=1 to temp dirs;
- never read or write a Keychain item whose account is exactly `db-key`; scratch Keychain items (`db-key-<hash>`) made by a test are deleted at its end;
- never install anything into the real HOME, `/Applications` or launchd;
- each product's gates pass in its own workspace (fmt, clippy `-D warnings`, tests, its audit), with no build warnings on Rust 1.100;
- delete `target/` and other build folders in the worktree when done.

### Wave 1: `shared/klug-paths`
A small Rust library at `shared/klug-paths` with no dependencies beyond `libc` and `sha2`, usable by every product as `klug-paths = { path = "../../shared/klug-paths" }` (or the right relative path from a nested crate).
- `enum Product { Ply, Kludge, Issei, Pluck, Ermine, Yoink, Tatami }`, with `name()`.
- `root() -> Option<PathBuf>`: `$KLUG_HOME`, else `$HOME/.klugutils`.
- `new_dir(p)`: `root()/data/<name>`. `legacy_dir(p)`: today's folder (`~/.ply`, `~/.kludge`, `~/.config/issei`, honouring `$XDG_CONFIG_HOME` as Issei does today, `~/.pluck`, `~/.ermine`, `~/.yoink`; for Tatami, the three old folders through separate functions).
- `data_dir(p)`: `new_dir(p)` when it exists, else `legacy_dir(p)`. The products keep their own env overrides in front of it.
- `is_real_dir(p, dir, override_set: bool) -> bool`: the Keychain rule above. The real home comes from `getpwuid_r`. It is true only when `override_set` is false, `KLUG_HOME` is unset, and `canonicalize(dir)` equals the canonical legacy default or `<passwd home>/.klugutils/data/<name>`.
- `key_account(p, base, dir, override_set) -> String`: `base` when real, else `base-<12 hex of sha256(canonical dir)>`. The hash must give exactly what the products compute today (check against each product's existing tests).
- `recovery_pub()`: `root()/recovery.pub` when it exists, else `~/.config/dhishumb/recovery.pub`.
- Tests for each function, using an injected home (no reliance on the user's real home), plus the 104-byte socket check with a 40-character home.
- A README of a few lines.

### Wave 2: each product reads through `klug-paths`, and its installer gets `--migrate`
One builder per product, in parallel. Pluck also changes how it finds the other products' sockets and files. Per product:
1. **Paths:** its own data folder, and any other product's paths it reads, go through `klug-paths`. Existing env overrides still win.
2. **Keychain:** where the product computes its account, it calls `klug_paths::key_account` (Ply, Kludge, Issei, Pluck, Ermine; for Ermine both the `db-key` and the `cookies` accounts). Tests cover:
   - the real account for both the old and the new folder (injected home);
   - a hashed account for a scratch folder;
   - the hash is unchanged for an existing scratch folder.
   Issei also fixes `real_root()`, which ignores `$XDG_CONFIG_HOME`.
3. **Installer** (`scripts/install.sh`; Yoink gets one, as small as possible, building `crates/yoink-desktop`):
   - `SIGN_IDENTITY`, `APP_DIR` and `KLUG_SCRATCH` as settled above;
   - **`--migrate`:** build first, then:
     1. stop the product (Ply: plyd's hot-swap, never a kill);
     2. `rename` the old folder(s) into `data/<t>`;
     3. rewrite its own references (its LaunchAgent plist; Kludge's model folder; Ply's compatibility symlink);
     4. install, the same way `--upgrade` does;
     5. start it;
     6. check that the store opens with its key and the socket answers.
   - **On any failure:** stop it, rename back, restore the previous binary or app, start the old one, and exit non-zero with the reason.
   - **Idempotent:** run again after success, it does nothing to the data; with only the new folder present, it behaves like `--upgrade`.
4. **Tests:** a scratch-HOME test of `--migrate` for that product (KLUG_SCRATCH=1, a debug build on its test key):
   - old folder made by the current behaviour, then `--migrate`, then the data is readable from `data/<t>`;
   - a failure injected after the rename (an env hook such as `KLUG_MIGRATE_FAIL_AFTER=rename`) leaves the old folder and binary in place.
5. **Release prep:** bump the version and add the CHANGELOG entry. Don't tag.

### Wave 3: klug's commands
In `tools/klug`:
- **`klug migrate [products…]`:**
  - detect what's installed;
  - preflight (all selected products build; disk space; certificate; `klug snapshot`);
  - copy recovery.pub;
  - back up each folder to `backups/migrate-<date>/<t>.tar` (mode 600; Kludge's `models/` excluded);
  - run each installer's `--migrate` in the order Issei, Kludge, Ermine, Yoink, Tatami, Ply, Pluck, with `SIGN_IDENTITY=klugutils-codesign`, stopping at the first failure;
  - `klug verify`;
  - cleanup (empty old folders, `.prev` leftovers, the old recovery.pub once all are migrated, Ply's symlink when safe);
  - record the run.

  Running it again carries on from where it stopped.
- **`klug update`:** builds and installs only the products whose `products/<t>` changed since their installed version, with `--upgrade`, then removes the build folders. It never pulls; it says when the checkout is behind origin.
- **`klug install [products…]`:** with no names on an empty machine, it asks which products (defaulting to the platform's) and installs into the new layout.
- **`klug identity create | show | retire`:** `klugutils-codesign`. It reuses the products' `codesign-lib.sh` logic, and `retire` removes the old per-product certificates only after asking.
- **`klug backups [list | delete]`:** delete lists each backup with its size and date, and asks.
- Unit tests with the existing fake probe, plus `klug plan migrate`, a read-only dry run that prints what would happen.

### Wave 4: the scratch-HOME migrate, end to end
A script `scripts/migrate-e2e.sh`:
1. builds every product's new code as debug builds on test keys. **Not the old releases:** they don't know `KLUG_SCRATCH`, so in a scratch HOME they reach the real launchd (Pluck ≤3.33.3 registers `com.dhishumb.pluck` at daemon start; Tatami ≤1.3.7's installer pkills tatamid). The new builds use the old folders while `data/<t>` is absent, which gives the same starting layout. Each product's wave 2 test already covered a store made by its old release where that was safe (Issei 3.2.1);
2. sets up a scratch HOME the way the home Mac is laid out today, with real data in each store;
3. runs `klug migrate` with KLUG_SCRATCH=1;
4. checks every item under Tests that must pass: every store opens from `data/<t>`, Pluck reaches Ply, Kludge, Issei and Tatami, the old folders are gone, the backups exist, and a scratch plyd shell survives;
5. then repeats with a failure injected at the 4th product, and checks the first three stay migrated, the 4th is back on its old folder and binary, and a second run finishes.

It cleans up every scratch process, Keychain item and folder, and checks `ps` at the end.
