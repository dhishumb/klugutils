# Security pass: status

The one place to check (kept by Pluck's session). The standard is
`security-baseline.md`, and the command contracts are in `pluck-move-mac.md`.

| Product | Version | State |
|---|---|---|
| Tatami | 1.3.4 | installed here |
| Issei | 2.0.6 | installed here (reads Kludge through its CLI: 1 repo) |
| Pluck | 3.17.3 | installed here |
| Kludge | 7.2.0 (includes 7.1.1) | installed here (store encrypted) |
| Ply | 3.0.4 | installed here (state open) |
| Ermine | 2.0.1 | installed here |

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

Home Mac: everything installed 2026-11-05 23:05; the recovery key is next (the user makes it). Work Mac: same order, Kludge 7.2.0.

Home Mac: recovery key created by the user 2026-11-05 23:07 (public half age1grsvc8x…2fnq3); all six products sealed to it (pluck recovery status). Left: Issei 2.0.6, narrowing the old signing keys, the work Mac.

Work Mac: done 2026-11-06. The user upgraded each product by hand (not upgrade-all.sh), made the work recovery key, narrowed the signing keys, and sealed Pluck and Ply by hand; every product reports "sealed to the current key". Gaps found: Settings › Create recovery key does not seal Pluck itself (only the daemon's next start does), and docs/upgrade-all.md says to choose Always Allow on every prompt, though the trust-settings and keychain-unlock prompts have no such button. Both are open; the user has not asked for a fix.
