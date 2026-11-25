# Releasing a product from klugutils

From the freeze (2026-11-20), each product is developed in `products/<t>` and released from here. Its old repo is frozen at its last release.

1. **Work in `products/<t>`,** in that product's own Cargo workspace, and run its gates from there (fmt, clippy `-D warnings`, tests, audit, its cross-platform checks). Scratch tests set XDG_RUNTIME_DIR and PLY_STATE_DIR, and never touch the real stores or the Keychain db-key.
2. **Bump** the version in its `Cargo.toml` and add the CHANGELOG entry, as each product did in its own repo.
3. **Commit by path** (`git add products/<t>/…`, never `commit -a`: several sessions share this checkout). The message starts with the product: `kludge: v8.7.0: …`.
4. **Pin it:** set `tag = "v<X.Y.Z>"` for that tenant in `klug.toml`, in the same commit. klug reads the version it should install from there.
5. **Tag, annotated:** `git tag -a <t>-v<X.Y.Z> -m "<t> v<X.Y.Z>"`. Lightweight tags are skipped by `push --follow-tags`.
6. **Push:** `git pull --rebase origin main`, then `git push origin main <t>-v<X.Y.Z>`.
7. **Install** only when the user says so: `./klug update` from this checkout. It asks your login keychain password (usually your Mac login password) once, at the terminal, so the new builds read their Keychain items with no dialog (Enter on the empty line skips it, and each build asks as before). It removes the build afterwards; a failed install keeps it for a retry.

8. **A week after a `klug migrate`,** `klug status` and `klug update` end with a `cleanup:` line. Then `./klug cleanup --dry-run` shows what goes (the migrate backup, the old per-product certificates, the products' scratch-store Keychain items, the old-folder links such as `~/.ply`) and what stays and why; `./klug cleanup` asks once and removes it. Its Keychain deletes run with dialogs off, so a delete macOS would ask about is refused instead: klug then asks your login keychain password once and tries again, and names whatever is still left. Only when the user says so, as with installs.

A product's signing helper calls `"${KLUG_GRANT:-:}" <signed path> || true` right after each successful codesign (a no-op outside klug), and klug.toml names the product's Keychain items (`keychain`, `keychain_services`, `keychain_internet_creators`). A new product with Keychain items does both, or each of its builds asks the Keychain once per item.

**The rehearsals are the gate for a change that touches klug, klug.toml or a product's `--migrate`:** `scripts/migrate-e2e.sh` on the Mac, and the same command on megabox (Linux), where it hands over to `scripts/migrate-e2e-linux.sh`: megabox's versions (Ply 2.1.0, Kludge 5.5.0, Ermine 3.5.0, Yoink 1.2.0) migrated and updated to this checkout in a scratch HOME, on a D-Bus session and gnome-keyring of its own and Xvfb, with Issei and Pluck as fresh installs, plus a run where Ply waits (exit 75). Both must pass before a tag.

`klug sync` is retired for a product once it's in `klug.toml`'s `moved`; the mirror guard lets commits to `products/<t>` through.
