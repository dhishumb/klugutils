# Security pass: status

The one place to check (kept by Pluck's session). The standard is
`security-baseline.md`, and the command contracts are in `pluck-move-mac.md`.

| Product | Version | State | Upgrade (in its repo) |
|---|---|---|---|
| Tatami | 1.3.4 | done | `cd ~/source/rust/aerospace && git pull && scripts/install.sh --upgrade` |
| Issei | 2.0.5 | done (safe upgrade with plaintext rollback; Pluck's `doctor --json` never deletes the rollback copy) | `git fetch --tags && git checkout v2.0.5 && ./scripts/install.sh --upgrade` (TUI quit first) |
| Pluck | 3.17.2 (3.17.0 installed here) | done; the user installs at the screen | `cd ~/source/rust/clippro/pluck && git pull && ./scripts/install.sh --upgrade` (Always Allow) |
| Kludge | 7.1.1 | done (7.1.0 installed here, store encrypted) | `git fetch --tags && git checkout v7.1.1 && ./scripts/install.sh --upgrade` (Always Allow) |
| Ply | 3.0.4 tagged (3.0.2 running here, open) | done; the user installs 3.0.4 at the screen | `cd ~/source/rust/plyterm && PLY_SKIP_MACAPP=1 ./scripts/install.sh --upgrade` (Always Allow) |
| Ermine | 2.0.1 | done (not installed; first install makes ermine-codesign and shows the Keychain dialogs) | `gh release download v2.0.1 -R dhishumb/ermine -p '*darwin*' && tar xzf ermine-2.0.1-aarch64-apple-darwin.tar.gz && cd ermine-2.0.1-aarch64-apple-darwin && ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` |

## Every product is out (2026-11-05). Install order, on each Mac

Pluck, then the recovery key, then Tatami, Kludge, Issei, Ply, Ermine;
each later install seals itself to the key at its first start.

## After every product is out

1. Done in Pluck 3.17.1 / 3.17.2: Kludge 7.1.0 queries over stdin; recovery status read
   from Ply (`ply store status --json`, 3.0.0+) and Ermine; the
   rebuild-per-cdhash Keychain rule (install.sh opens the store in the
   foreground once so the one prompt comes at install; the daemon reads
   without interaction and shows "locked: run pluck store unlock"
   instead of hanging; a `pluck store unlock` verb); install.sh meets
   the safe-upgrade rule (backup, prove the key, check, roll back);
   checked live.
2. The user, on each Mac: narrow the old signing keys (`pluck-codesign`,
   `pyre-codesign` (Ply's), `tatami-codesign`; also `ply-` and `sono-`) to
   codesign only in Keychain Access; then `pluck recovery create` (in
   Pluck or a plain terminal, never through Claude); then `pluck
   recovery status`, which shows every product as sealed.
3. Optional: delete local Time Machine snapshots taken before the
   upgrade (`tmutil listlocalsnapshots /`).
4. Later: Pluck's "Move to a new Mac" action.
