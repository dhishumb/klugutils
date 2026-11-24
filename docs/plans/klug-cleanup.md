# klug cleanup, a week after a migrate (klug 0.5.0)

## Goal

The user, 2026-11-24: "retire old certs and do the cleanup and make it
part of migration maybe", then "right move would be to migrate and maybe
after a week run clean up".

After a migrate, a few things are left behind on purpose, for a rollback:
- the backup;
- the old per-product certificates;
- the `~/.<t>` links;
- the test leftovers in the Keychain.

One command removes them when the user is ready, and klug says when it's
time.

## Design

1. **`klug cleanup [--dry-run]`.** It first shows everything it would
   remove, grouped, with sizes and ages. Then it asks once,
   `Remove these? [y/N]`. With `--dry-run`, it shows the list and stops.
   The groups:
   - **The migrate backups** (`~/.klugutils/backups/migrate-*`). Those
     newer than 7 days are listed, but left out unless `--all` is given,
     with the reason "(3 days old; kept until 2026-11-30)".
   - **The old signing certificates** (macOS): the per-product identities
     `identity show` lists (ply-, kludge-, issei-, tatami-, ermine-, pluck-
     and pyre-codesign). An identity is offered only when every installed
     binary and app of the products is signed by `klugutils-codesign`
     (`identity show` already checks this). Otherwise it is listed as kept,
     with the binary that still uses it.
     - Removing one deletes the certificate and its private key, using the
       existing `identity retire` code (factored out, not duplicated). It
       never touches `klugutils-codesign`.
     - The items' access lists keep the old `certificate leaf = H"…"`
       entries. They are harmless, and are left alone.
   - **Test leftovers in the Keychain** (macOS): generic passwords of the
     products' services whose account is a scratch account (`<base>-<12
     hex>`, the rule `grant.rs` already uses). That is 9 today: 7 Ermine,
     1 Ply, 1 Pluck. Never the real `db-key` or any account not matching
     the rule.
   - **The old-folder links** (`~/.ply` → `~/.klugutils/data/ply`, and the
     like):
     - A link is removed only when no running process of that product was
       started before the migrate. Find them via `ps` start times against
       the migrate run's time in the registry.
     - Otherwise it is kept, naming the process ("plyd 47053 started
       2026-11-10, before the migrate; it may still use ~/.ply").
     - Only symlinks pointing into `<root>/data/` are touched, never a real
       folder.
2. **Keychain deletes go through the password klug already asks**, using
   the 0.4.1 write-check (`Verifier`), so no dialog appears.
   - `security -i` has no `-k` for deletes. If deleting an item or
     identity from the login keychain can show a dialog, say so before
     asking ("macOS may ask once per item: choose Allow").
   - The builder finds out on a scratch keychain. Note that scratch
     keychains behave differently from the unlocked login keychain (the
     0.4.1 lesson), so the plan does not rely on scratch alone for the
     no-dialog claim. The real proof is the user's run.
3. **A reminder.**
   - Once a migrate backup is 7 or more days old, `klug status`,
     `klug update` and `klug migrate` print one line at the end:
     `cleanup: the migrate backup is 8 days old (797.5 MB); \`klug cleanup\`
     removes it and the old certificates`.
   - `klug migrate`'s final "done" message says when cleanup becomes due
     ("run `klug cleanup` after 2026-11-30").
   - No automatic deletes, ever.
4. **`klug backups delete` and `klug identity retire` stay**, for one
   thing at a time.
5. **Linux:** backups and links only. There are no certificates, and the
   Secret Service has no scratch-leftover rule. `--dry-run` works the same.
6. **Docs:** klug README/help, `docs/RELEASING.md` (where cleanup fits),
   `docs/PLAN.md`. klug 0.5.0.

## Files

- `tools/klug/src/{cleanup.rs (new), identity.rs (retire factored),
  backups.rs or wherever backups live, keychain.rs (delete), grant.rs
  (Verifier reuse), main.rs, lib.rs (help), update.rs, migrate.rs, status}`
- `tools/klug/tests/klug.rs`
- `tools/klug/scripts/grant-test.sh` (or a new `cleanup-test.sh`)
- `Cargo.toml` and `Cargo.lock`
- docs

## Tests that must pass

- **Unit:**
  - age and keep rules for backups (6 days kept, 7 offered, `--all`);
  - only scratch-pattern accounts are offered, and `db-key` never is;
  - a certificate still signing an installed binary is kept, and named;
  - a link with an older process of the product is kept, and named;
  - a real folder is never touched;
  - the reminder line appears at 7 days and not at 6;
  - `--dry-run` changes nothing.
- **Scratch keychain** (`<scratch>/Library/Keychains/`): scratch-pattern
  items and a throwaway old identity are removed; the real-pattern item and
  the klugutils-style identity stay. The search list and the default are
  unchanged at the end.
- **The e2e:** `scripts/migrate-e2e.sh` gains a cleanup step at the end of
  its scratch run: `--dry-run` lists, then the real cleanup with `--all`
  removes the backup and links, and verify still passes after.
- `cargo test`, clippy `-D warnings` and fmt for klug.

## Measurement

- Tests on scratch only.
- **The real proof:** the user's `klug cleanup --dry-run` on the home Mac
  (any time), then `klug cleanup` once the backup is 7 days old
  (2026-11-30). The real run should cause no dialogs, or only those the
  tool warned about.

**Noise:**
- Never write to the login keychain, and never try passwords on it.
- Never touch the real backups or links.
- Never kill a process.
- The user's daemons: plyd 47053, Kludge 9259, tatamid 12095, Pluck 15690.

## Builder brief

Implement Design 1–6 in worktree `~/source/rust/kw-klug` (branch
`klug-0.5.0`), in `tools/klug`, plus the cleanup step in
`scripts/migrate-e2e.sh`. Leave it uncommitted. Read `tools/klug/README.md`
and the 0.4.1 section of `docs/plans/klug-one-password.md` first.

**Rules:**
- The Noise list above.
- Scratch keychains only under `<scratch>/Library/Keychains/`. Never add
  one to the search list, and delete each by path.
- No dialogs: every call runs with interaction disabled. If an operation
  can't disable interaction, test it on scratch only, and report it.
- Never run a real `klug update`, `install`, `migrate` or `cleanup`.
- Don't run the full `migrate-e2e.sh`, because I run it. Do run its
  cleanup step on its own, if the script allows that.

**Gates:** `cargo test`, clippy `-D warnings` and fmt in tools/klug, and
the scratch keychain script.

**Report:**
- the files changed;
- each gate, with counts;
- exactly what `klug cleanup --dry-run` would print on the home Mac today
  (built from what `identity show`, `backups list` and the registry say;
  computed, not run against the real keychain);
- whether Keychain deletes can show dialogs, and how you found out.
