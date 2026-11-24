# One password per update (klug 0.4.0)

## Goal

The user, 2026-11-24: "one password per update would be preferred. it is
cumbersome to enter 8 passwords if i have an update". Today every rebuilt
binary that reads a Keychain item shows macOS's "wants to use your
confidential information" dialog, once per item per build. Always Allow
asks the login password, and a plain Allow fails the install (Pluck
3.36.0's first try on 2026-11-24). After this change, a `klug update` asks
the login password once, at the terminal, and no Keychain dialog appears
for the products' own items.

## Design

1. **The mechanism (proven in a spike, 2026-11-24, on a scratch keychain
   under `*/Library/Keychains/`, macOS 27).** The login keychain's items
   each carry:
   - a decrypt ACL that trusts designated requirements (`identifier X and
     certificate leaf = H"…"`);
   - a partition list (`cdhash:<CDHash>`, the 20-byte truncated SHA-256
     CodeDirectory hash that `codesign -dvvv` prints as `CDHash=`).

   A new build signed by `klugutils-codesign` with the same identifier
   already satisfies the ACL. Only the partition list stops it. Adding its
   `cdhash:` with the keychain password lets it read with no dialog. The
   grant covers one build and one item. The password cannot add a trusted
   app, so an item whose ACL has no requirement the build satisfies still
   needs one Always Allow. On the home Mac, every product's `db-key`
   trusts the klugutils leaf (`d6a0fe2c…`). Pluck's two Secrets (service
   `Pluck`) trust only Pluck's old certificate, so they need one Always
   Allow each, once. They are covered after that.
   - Spike code: `scratchpad/kc-spike/{reader,kcacl}.c` in the session
     scratchpad. It is ported, not copied.
2. **The password, once per run.** `klug update`, `klug install` and
   `klug migrate` on macOS ask for it only when the plan holds at least
   one product with Keychain items.
   - The prompt: "Mac login password (once: lets the new builds use their
     Keychain keys): ". It is read with echo off, held in a
     `Zeroizing<String>` for the run, and checked with `SecKeychainUnlock`
     on the login keychain. Three tries.
   - Enter on an empty line skips: the run behaves as today, with dialogs.
   - Not a terminal, or `KLUG_SCRATCH=1`: no prompt, no grants.
3. **The grant service.**
   - klug listens on a Unix socket in a fresh `0700` folder under
     `$TMPDIR`. Each connection's peer uid (`getpeereid`) must be the
     user's.
   - Each installer runs with `KLUG_GRANT="<klug> grant"` and
     `KLUG_GRANT_SOCK=<path>`. `klug grant <path>…` sends the paths and
     prints the parent's answer. It exits 0 even when nothing was
     granted, because a grant is never a reason to fail an install.
4. **What the parent grants**, for each path, all of which must hold:
   - The path is inside the repo's `products/<tenant>/` folder, or is one
     of the installer's staged paths (`~/.local/bin/.<name>.new` style,
     `$APP_DIR/.<App>.app.new`). klug knows which tenant it is installing,
     so a path for another tenant is refused.
   - `SecStaticCodeCheckValidity` passes, and the code satisfies
     `certificate leaf = H"<klugutils-codesign sha1>"`, the identity klug
     passed as `SIGN_IDENTITY`.
   - Its cdhash comes from `kSecCodeInfoUnique`. For a bundle, it is the
     main executable's.
   - For each of that tenant's items whose decrypt ACL holds a
     requirement the code satisfies: add `cdhash:<hex>` to the partition
     list, keeping what is there. Items with no such requirement are
     reported ("needs one Always Allow: …") and left alone.
5. **The items** are klug.toml's existing `keychain = [[service,
   account]]` (generic passwords), plus two new optional keys:
   - `keychain_services = ["Pluck"]`: every generic-password account of
     that service (Pluck's Secrets);
   - `keychain_internet_creators = ["ErMn"]`: Ermine's saved logins.

   Finding items reads attributes only, with no prompt. Scratch accounts
   (`<base>-<12 hex>`) are never granted.
6. **The write:** `security -i`, with the command written to its stdin
   (`set-generic-password-partition-list -s … -a … -S <full list> -k <pw>
   <login keychain>`, and `set-internet-password-partition-list` for
   internet passwords). The password never appears in argv. This is
   Apple's public tool. The native `SecKeychainItemSetAccessWithPassword`
   is private API, so it is not used. The current list is read natively
   (`SecKeychainItemCopyAccess` → `SecAccessCopyMatchingACLList(…
   PartitionID)` → `SecACLCopyContents`, a hex XML plist
   `{Partitions = (…)}`) and needs no password. Lists are not pruned
   (macOS doesn't either); that's a backlog item.
7. **The codesign key.** In the same run, if the private key of
   `klugutils-codesign` has no `codesign:` partition, set it to
   `apple-tool:,apple:,codesign:` (`security -i`
   `set-key-partition-list -S … -s -k <pw>`), and say so once. The same
   step goes into `klug identity create`, which asks the password once
   for both the trust and this.
8. **The installers' hook.** Each product's signing helper calls
   `"${KLUG_GRANT:-:}" <signed path>` right after a successful codesign,
   for every binary it signs, so no installer has to know which binary
   reads which item: klug matches identifiers against ACLs. That is every
   `codesign-lib.sh` copy, or wherever each install.sh signs:
   - Ply: `plyd`, `ply`, `ply-ai`;
   - Kludge;
   - Issei;
   - Yoink;
   - Pluck: `bundle-app.sh`;
   - Tatami: harmless, since it has no items.

   **Ermine is not changed here.** Ermine's own session does Ermine's
   work. klug works without the hook (Ermine shows its dialogs as
   today), and the user passes Ermine's session a one-line brief.
9. **A failed install keeps its build.** klug removes `build_dirs` only
   after a successful install, so "kept for a retry" is true. The next
   successful install removes it.
10. **Linux:** nothing. The Secret Service has no per-binary ACL.
11. **Docs:** `docs/PLAN.md` (the "upgrades never ask" line becomes
    true for klug runs); `docs/RELEASING.md`; each product's
    docs/security.md line about a dialog per build (now "per build when
    installed by hand; klug grants it with your password once per
    update"); klug's README/help.

## Files

- `tools/klug/src/{grant.rs (new), keychain.rs (new: FFI, item
  enumeration, ACL/partition read, requirement check), install.rs,
  update.rs, migrate.rs, identity.rs, manifest.rs, main.rs, lib.rs}`,
  `tools/klug/Cargo.toml` (`zeroize`, `rpassword` or the libc termios klug
  already has), `tools/klug/scripts/identity-create.sh`,
  `tools/klug/scripts/grant-test.sh` (new).
- `klug.toml`: `keychain_services` for Pluck,
  `keychain_internet_creators` for Ermine.
- Installers' signing helpers: `products/{ply,kludge,issei,yoink,pluck,
  tatami}/scripts/*`. Not Ermine.
- Docs as in Design 11.

## Tests that must pass

- **Unit:**
  - the partition plist decodes and encodes and round-trips, keeping
    order and existing entries;
  - the path allowlist refuses another tenant's path and paths outside
    the repo or staging;
  - scratch accounts are skipped;
  - the `security -i` command text never contains the password in
    anything klug logs;
  - an empty-line skip means no grants.
- **`tools/klug/scripts/grant-test.sh` (scratch, no dialogs, as the
  spike):**
  1. A keychain at `<scratch>/Library/Keychains/t.keychain-db` and a
     throwaway self-signed identity in it.
  2. A reader v1 creates a generic and an internet item; v2 is denied
     (-25293).
  3. `klug grant` (via the socket, with a test-only `--keychain <path>`
     and `--identity <sha1>` on the parent) grants v2, and v2 reads.
  4. v3 is still denied.
  5. A build signed by another identity is refused by the check.
  6. A path outside the allowlist is refused.
  7. A wrong password changes nothing.
  8. The key-partition step leaves `codesign:` on the scratch key.
  9. All reads have interaction disabled.

  The search list and the default keychain are unchanged at the end,
  and the scratch keychain is deleted by path.
- **`scripts/migrate-e2e.sh`** still passes (KLUG_SCRATCH: no prompt, no
  grants).
- Products' gates where their scripts changed (`cargo test` untouched,
  but each install test script that exists runs green).
- `cargo test`, clippy `-D warnings` and fmt for klug.

## Measurement

The real proof is the next `klug update` on the home Mac: one password
prompt at the terminal and zero Keychain dialogs for the products' items.
The exceptions are Pluck's two Secrets once (Design 1) and Ermine until
its hook lands. Before that, grant-test.sh proves it on a scratch keychain.

**Noise:** a dialog during the real run can come from an item not yet
trusting the klugutils leaf. klug prints which items it granted and which
need Always Allow, so a dialog can be traced.

**Never:** touch the login keychain in tests; read any secret value; run a
real install; disturb the user's daemons.

## Builder brief

Implement Design 1–11 except Ermine's installer. Work in worktree
`~/source/rust/kw-klug` (branch `klug-0.4.0`). Leave everything
uncommitted. Bump klug to 0.4.0.

**Start from the spike's C code:**
`/private/tmp/claude-501/-Users-vgupta-source-rust-clippro-pluck/e053dcfe-328c-4a72-8f15-1a0adaea29be/scratchpad/kc-spike/{kcacl,reader}.c`.
Read it for the exact calls. In Rust, use plain `extern "C"` declarations
against Security.framework and CoreFoundation (or the `security-framework`
/ `core-foundation` crates if that is simpler and their versions are
already in other tenants' lockfiles).

**Rules:**
- **The login keychain:** no tests or ad-hoc runs may write to it, and
  nothing may read any item's secret data. Reading attributes and ACLs is
  allowed.
- **No dialogs:** never run anything that could show a Keychain dialog.
  Every read is done with interaction disabled.
- **Scratch keychains** must live under `<scratch>/Library/Keychains/`
  (other paths get no partition IDs, so they prove nothing). Never add one
  to the search list or make it default. Delete each by path when done.
- **The real identity:** never use `klugutils-codesign`'s private key in
  tests. Use a throwaway identity in the scratch keychain.
- **Never** run a real `klug update`, `install` or `migrate`, never run a
  bare `ply`, and never kill a process you did not start.

**Gates:**
- `cargo test`, `cargo clippy --all-targets -- -D warnings` and
  `cargo fmt --check` in `tools/klug`;
- `tools/klug/scripts/grant-test.sh`;
- `scripts/migrate-e2e.sh`, which takes ~15 min and checks that the
  user's live daemon PIDs are unchanged;
- each changed installer's own test script, if it has one.

**Report:**
- the files changed;
- each gate's result, with counts;
- exactly what a real `klug update` will print and ask;
- anything you could not do.
