# Upgrading a Mac to the security-pass versions

A one-time walk-through for a Mac that still runs the older versions (the
work Mac). One script does it in the right order and waits for you between
steps; this page says what to expect.

| Product | Ends at |
|---|---|
| Pluck | 3.17.3 |
| Tatami | 1.3.4 |
| Kludge | 7.2.0 |
| Issei | 2.0.6 |
| Ply | 3.0.4 |
| Ermine | 2.0.1 |

## Before you start

- Sit at the Mac (not SSH): every install asks the Keychain once.
- Have your login password and your password manager open.
- Save open work in Kludge (its server restarts) and quit Issei.
- About 30–45 minutes, mostly building.
- `gh` logged in (`gh auth status`): Ermine's release is private.

## Run it

```
cd ~/source/rust/clippro/pluck && git pull && scripts/upgrade-all.sh
```

To see first what it would do, without installing anything:

```
scripts/upgrade-all.sh --check
```

At each Keychain prompt, enter your login password and **choose Always
Allow where it is offered**. Not every prompt has that button:

- "Change Certificate Trust Settings" only takes your password.
- The "Keychain wants to unlock" prompt only has OK.

If you click Allow alone, the app asks again next time. To fix that, run
`<product> store unlock` (`kludge db unlock` for Kludge) and choose Always
Allow then. Deny, or any failure, leaves that product exactly as it was.

## What each step does and asks

1. **Pluck.** `git pull` and its installer. Prompts: maybe "codesign wants
   to use pluck-codesign", then Pluck's store key. On a Mac with the old
   `~/.pluck/.key` it moves that key into the Keychain.
2. **Recovery key.** The script waits while you make it yourself:
   Pluck › Settings › Security › Create recovery key. It shows
   `AGE-SECRET-KEY-1…` once: Ctrl+e shows it, Ctrl+c copies it. Save it as
   "Recovery key: work Mac" (a different key from home). The script goes
   on once `~/.config/dhishumb/recovery.pub` exists.
3. **Tatami.** No prompt.
4. **Kludge.** Encrypts its store; keeps the old copy until the new build
   passes its check and puts it back if not. May ask `restart now? [y/N]`
   when sessions are attached. One Keychain prompt.
5. **Issei.** Encrypts its store, with the same rollback. First time: your
   password to trust `issei-codesign`, then the Keychain prompt. Stops if
   Issei is running.
6. **Ply.** Moves its state to an encrypted store; shells, tabs and names
   carry over. One prompt, which waits 2 minutes; unanswered, Ply stays on
   the old build untouched. Afterwards the script checks `ply store
   status` says open, and runs `ply store unlock` if not.
7. **Ermine.** Downloads the release, checks its sha256, installs. It
   saves its windows, restarts and puts them back. Sites sign you out
   once. First time: your password for `ermine-codesign`, then up to two
   Keychain prompts.
8. **Seal.** Every product locks its key to the recovery key, and
   `pluck recovery status` shows each one: all should say "sealed to the
   current key".
9. **Signing keys (by hand).** The script opens Keychain Access. For
   `pluck-codesign`, `pyre-codesign` (Ply's) and `tatami-codesign`: login ›
   My Certificates › the arrow by the certificate › double-click its
   private key › Access Control › **Confirm before allowing access** ›
   Save Changes. Don't delete any key or certificate.

## If it stops

It prints the step and why, and nothing after it was touched. Fix what it
says, then carry on from that step:

```
scripts/upgrade-all.sh --from kludge
```

Steps: `pluck key tatami kludge issei ply ermine seal signing`. Steps that
are already done are skipped, so running it again is always safe.

Each product's installer also keeps a backup from before the change
(`~/.pluck/backup/pre-<version>`, `kludge.db.pre-<version>`,
`issei.db.pre-<version>`, `state.db.pre-<version>`, `store.db.pre-<version>`).

## Afterwards (optional)

- If `pluck recovery status` shows a product as not sealed to the current
  key, run that product's seal command: `pluck store seal`, `kludge db
  seal`, `issei store seal`, `ply store seal` or `ermine store seal`.
- `kludge db list` names leftovers from old Kludge versions; delete them
  when you no longer need them.
- Time Machine local snapshots from before today still hold the old
  unencrypted files: `tmutil listlocalsnapshots /`.
