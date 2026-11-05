# Security pass: status

The one place to check (kept by Pluck's session). The standard is
`security-baseline.md`, and the command contracts are in `pluck-move-mac.md`.

| Product | Version | State | Upgrade (in its repo) |
|---|---|---|---|
| Tatami | 1.3.4 | done | `cd ~/source/rust/aerospace && git pull && scripts/install.sh --upgrade` |
| Issei | 2.0.1 | done | `git fetch --tags && git checkout v2.0.1 && ./scripts/install.sh --upgrade` |
| Pluck | 3.17.0 | done (installed here) | `git pull && ./scripts/install.sh --upgrade` |
| Kludge | 6.15.1 out (deps); 7.0.0 in its final gate (tag, not installed); 7.1.0 next | in progress; signing identity made and real-Keychain proof passed | (when out) |
| Ply | 2.9.0 out (deps, modes, egress); encryption release | in progress | `PLY_SKIP_MACAPP=1 ./scripts/install.sh --upgrade` |
| Ermine | 1.18.2 | brief handed to its session by the user (`security-brief-ermine.md`) | (when out) |

## After every product is out

1. Pluck 3.17.1: Kludge 7.1.0 queries over stdin, and recovery status
   read from Ply and Ermine; checked live.
2. The user, on each Mac: narrow the old signing keys (`pluck-codesign`,
   `ply-codesign`, `tatami-codesign`; also `pyre-` and `sono-`) to
   codesign only in Keychain Access; then `pluck recovery create` (in
   Pluck or a plain terminal, never through Claude); then `pluck
   recovery status`, which shows every product as sealed.
3. Optional: delete local Time Machine snapshots taken before the
   upgrade (`tmutil listlocalsnapshots /`).
4. Later: Pluck's "Move to a new Mac" action.
