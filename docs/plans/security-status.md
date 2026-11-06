# Security pass: status

The one place to check (kept by Pluck's session). The standard is
`security-baseline.md`, and the command contracts are in `pluck-move-mac.md`.

| Product | Version | State | Upgrade (in its repo) |
|---|---|---|---|
| Tatami | 1.3.4 | done | `cd ~/source/rust/aerospace && git pull && scripts/install.sh --upgrade` |
| Issei | 2.0.5 | done (safe upgrade with plaintext rollback; Pluck's `doctor --json` never deletes the rollback copy) | `git fetch --tags && git checkout v2.0.5 && ./scripts/install.sh --upgrade` (TUI quit first) |
| Pluck | 3.17.1 (3.17.0 installed here) | done; the user installs 3.17.1 at the screen | `cd ~/source/rust/clippro/pluck && git pull && ./scripts/install.sh --upgrade` (Always Allow) | `git pull && ./scripts/install.sh --upgrade` |
| Kludge | 7.1.0 (installed here, store encrypted, sqlite3 refuses it); 7.1.1 coming (modes of legacy entries) | done but 7.1.1 | `git fetch --tags && git checkout v7.1.0 && ./scripts/install.sh --upgrade` |
| Ply | 3.0.4 tagged (3.0.2 running here, open) | done; the user installs 3.0.4 at the screen | `cd ~/source/rust/plyterm && PLY_SKIP_MACAPP=1 ./scripts/install.sh --upgrade` (Always Allow) |
| Ermine | 1.18.2 | brief handed to its session by the user (`security-brief-ermine.md`) | (when out) |

## After every product is out

1. Pluck 3.17.1: Kludge 7.1.0 queries over stdin; recovery status read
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
