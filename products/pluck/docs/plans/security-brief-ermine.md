# Security pass brief: Ermine

For the Ermine session (repo `~/source/rust/qute`, current code in the
`.claude/worktrees/release` worktree on `origin/main`, 1.18.2). Part of the
cross-product pass Pluck coordinates. The standard is
`~/source/rust/clippro/pluck/docs/plans/security-baseline.md`: read all of
it, including 2b (export/import), 2c (recovery key), the signing-key rule
under section 2 and log retention under section 3. Ship it as Ermine's
next release, through Ermine's own RELEASING.md.

A Pluck builder started this in the release worktree before it was
stopped (it had not installed, released, or touched the Keychain). Its
unfinished work is in `git stash list` as `stash@{0}` "pluck-a3 security
pass WIP": a SQLCipher `store.rs`, a `redact.rs`, log and passwords
changes, and winit features that drop ttf-parser on Linux. Use it,
or drop it (`git stash drop`), as you see fit.

Note: the baseline now has a rule that an upgrade never leaves the
running product worse off (backup, prove the key, check, roll back).
Follow it for the history migration.

## Ermine specifics

1. **Dependencies.** `cargo audit` (`~/.cargo/bin/cargo-audit`) ends with
   0 vulnerabilities; 1.18.2's lockfile had 0 plus a ttf-parser
   unmaintained warning. Say how far CEF 156.3.0 is behind Chromium's
   security releases. Add `scripts/audit.sh` as a release gate.
2. **Stores to SQLCipher 4.** History (`~/.ermine/history.sqlite`, plain
   SQLite and 0644 today) and sessions, and any other Ermine store
   holding saved state or secrets. The key goes in the login keychain:
   service `dev.dhishumb.ermine`, account `db-key`. Any other data dir
   uses `db-key-<12 hex of sha256(dir)>`. Tests never touch the real
   item. With no Keychain the store stays closed; there is never a
   plaintext fallback. Migrate with an integrity check and counts, and
   decrypt with the key read back from the Keychain before deleting the
   plaintext. Never create a fresh key over an encrypted store.
   Note: `security find-identity -p codesigning` lists no
   `ermine-codesign` on this Mac. Check how installs are signed. New
   identities are imported `-T /usr/bin/codesign` only, never `-A`.
3. **CEF profile.** Confirm that cookie values are OSCrypt-encrypted
   with a real Keychain key: no `use-mock-keychain`, no
   `password-store=basic`. Profile dirs 0700, files 0600.
4. **`ermine store export|import|seal|recover`**, matching Kludge's
   contract and the shared shape: the sealed key at `db-key.age` plus
   `db-key.age.recipient`, and the status
   `{"recovery":"sealed"|"stale"|"none","recipient","sealed_to","blob"}`.
   The contract is collected in
   `~/source/rust/clippro/pluck/docs/plans/pluck-move-mac.md`. The CEF
   profile does not move to a new Mac; say so in the docs.
5. **Modes and logs.** Dirs 0700 and files 0600 (`cache/`, `sessions/`
   and the config files are 0755/0644 today), tightened on start. Logs
   never carry URLs with query strings, page or form data, cookies, or
   auth. One-hour retention for `ermine.log` and the CEF log, with
   errors kept 24 hours (Tatami 1.3.4's rules: a
   record keeps its continuation lines; a panic hook writes a stamped
   ERROR line first).
6. **Egress, in `docs/security.md`.** Chromium's background services
   (Safe Browsing, spellcheck downloads, the component updater, metrics,
   crash reporting, DNS prefetch, network prediction, domain
   reliability), the safety-lists source, update checks, spawned
   processes, AppleScript and Accessibility, downloads, the clipboard,
   and Basic auth and Negotiate allowlists. Switch off anything that
   phones home unasked, and list each switch. Run a secret scan of
   `git log -p --all`.

Rules: use scratch data dirs with fake data. Never read or print real
history, cookies or credentials. Contact only local test servers. Never
kill Ply processes.

Report to Pluck (session `pluck-a3`, via SendMessage if you have it,
otherwise to the user):
- `cargo audit` before and after
- what is encrypted and how that was proved
- the Keychain items made and removed
- the CEF switches set
- the file modes
- the egress table
- the store verbs with their output lines and errors
- the version and the upgrade command
