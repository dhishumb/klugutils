# Releasing a product from klugutils

From the freeze (2026-11-20), each product is developed in `products/<t>` and released from here. Its old repo is frozen at its last release.

1. **Work in `products/<t>`,** in that product's own Cargo workspace, and run its gates from there (fmt, clippy `-D warnings`, tests, audit, its cross-platform checks). Scratch tests set XDG_RUNTIME_DIR and PLY_STATE_DIR, and never touch the real stores or the Keychain db-key.
2. **Bump** the version in its `Cargo.toml` and add the CHANGELOG entry, as each product did in its own repo.
3. **Commit by path** (`git add products/<t>/…`, never `commit -a`: several sessions share this checkout). The message starts with the product: `kludge: v8.7.0: …`.
4. **Pin it:** set `tag = "v<X.Y.Z>"` for that tenant in `klug.toml`, in the same commit. klug reads the version it should install from there.
5. **Tag, annotated:** `git tag -a <t>-v<X.Y.Z> -m "<t> v<X.Y.Z>"`. Lightweight tags are skipped by `push --follow-tags`.
6. **Push:** `git pull --rebase origin main`, then `git push origin main <t>-v<X.Y.Z>`.
7. **Install** only when the user says so. Until `klug migrate` exists, that is the product's own `products/<t>/scripts/install.sh --upgrade`, run from this checkout. Delete the build afterwards.

`klug sync` is retired for a product once it's in `klug.toml`'s `moved`; the mirror guard lets commits to `products/<t>` through.
