# klugutils as the only home: one repo, `klug migrate`, `klug update`, `klug install`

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

## Builder brief
Not yet: step 1 (development moves in) runs first, then this plan is split into builder briefs per step (klug-paths and the products' path code; `SIGN_IDENTITY` and the app folder; each installer's `--migrate`; klug migrate, update, install, identity, backups delete; the scratch-HOME migrate test), each verified on the real binaries before the next.
