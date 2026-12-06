# Moving the work Mac to klugutils

> **Done, and ended (2026-12-04).** The work Mac moved; moving old folders
> ended with the klugutils tag `last-migrate`, where this runbook still
> applies. On `main`, `klug migrate` refuses and says to check out that
> tag, run `./klug update` there, then come back to `main`. Kept for the
> record.

Written 2026-11-25 from what the home Mac's move (2026-11-23) and the
week after it actually did. Nothing here has run on the work Mac.

## What protects the data

- `klug migrate` changes nothing until every product has built, the
  certificate exists, there is disk space, and a snapshot is taken.
- Each product's folder is archived first to
  `~/.klugutils/backups/migrate-<date>/<product>.tar` (mode 600; the
  stores inside stay encrypted with the same Keychain keys). The home
  Mac's was 800 MB.
- The move itself is one rename per folder on the same disk: no copy, so
  size does not matter and nothing is half-moved.
- A product that fails its check is moved back, its old binary restored,
  and the run stops. Products already done stay done. Running `./klug
  migrate` again carries on.
- Each product that upgrades its database keeps the old file beside it
  (`state.db.pre-<version>` and the like).
- Nothing deletes the backup. `klug cleanup` only offers to a week
  later, and asks.

Not in the backup: Kludge's embedding model folder and `slm/{out,base,
venv}` (moved untouched, never copied; the model can be fetched again
with `kludge fetch-models`).

Not rehearsed: the Mac rehearsal builds its "old" data with today's
binaries. The work Mac's data was written by older versions, so its
database upgrades run for the first time on real data there. The backup
and the per-product `.pre-<version>` copies are what cover that.

## Before you start

- Pick a time with no meeting for an hour. The home Mac took one sitting.
- Leave Ply open: the daemon hands its shells across (13 survived at
  home). Quit Outlook/Teams/Zoom calls, not the apps.
- You need your Mac login password and to be at the keyboard throughout.

## Steps

1. Get the release:
   `git clone https://github.com/dhishumb/klugutils ~/source/rust/klugutils`
   (or `git pull`), then `git checkout <the klug-* tag I give you>`.
2. `./klug plan migrate`. It changes nothing. It should end with
   "ready" and name the products it found, their versions and the backup
   size. **If it says anything else, stop and bring me the output.** Also
   bring me the versions it lists either way: they tell me which
   database upgrades will run.
3. `./klug grant --setup`. It checks your login keychain password the
   way the real run will, and installs nothing.
4. `./klug migrate`. What you will be asked:
   - your password once, to create the `klugutils-codesign` certificate;
   - your login keychain password once, at the terminal;
   - possibly a Keychain dialog per product ("wants to use your
     confidential information"). **Click Always Allow, never Allow.**
     Allow failed Pluck's install at home.
   - Pluck's two Secrets ask Always Allow once each, the first time you
     use them.
5. At the end klug checks Accessibility. **Tatami and Pluck will both
   have lost it**: the new certificate is a new identity to macOS, and
   this happens once. klug opens Settings and tells you what to click:
   - Pluck: turn it on.
   - Tatami: remove `tatamid` with −, then add `~/.local/bin/tatamid`
     with +. Turning the old entry off and on does not work. (From
     Tatami 1.10.0 it is `Tatami.app`: switch Tatami on, press Enter in
     the terminal, and klug restarts it; no file picker. An old `tatamid`
     entry left in the list is harmless.)
   klug waits and says `Accessibility granted` for each.
6. Check: `./klug status` (every product at its pin, state ok), `./klug
   privacy status` (both trusted, both started by launchd), `./klug
   doctor` (silent), `./klug check` (every product `ok`: one copy, running
   what is installed, no old folder left; an Ermine.app IT put in
   /Applications is named with the `sudo mv` that moves it aside). Then open each tool and look for your own data: a
   Kludge collection, an Issei story, a Pluck pin, a Yoink login, your
   Ply sessions.
7. Restart the Mac once that day, on purpose, while you have time. After
   login run `./klug doctor`. This is the step the home Mac skipped, and
   everything that went wrong there showed up at its first restart.

## If something goes wrong

- A product fails: klug says which and why, and has already put it
  back. Run `./klug migrate` again, or stop there and bring me the
  message. The other tools keep working either way.
- The keyboard feels stuck: `tatami quit`. (Fixed in Tatami 1.6.2, which
  this release includes; the command is the way out regardless.)
- Half-size terminal: two Ply windows are on one session; close one.
  (Fixed in Ply 3.14.2, included.)
- Data looks wrong in a tool: quit that tool, do not run `klug cleanup`,
  and bring me what you see. Its folder as it was is in
  `~/.klugutils/backups/migrate-<date>/<product>.tar`.

## Afterwards

- Updates are `git pull` then `./klug update`: one password, only what
  changed is built.
- A week later `klug status` says cleanup is due. `./klug cleanup
  --dry-run` shows what would go; nothing goes without your yes.
