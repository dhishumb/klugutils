# Grant once (privacy permissions and certificates)

## Goal

The user, 2026-11-24: "i should have to give permission once. i am not
sure why i keep on giving it over and over again", and "i need the
installation to feel a little less painful". A product is given
Accessibility once and keeps it across every rebuild, update and restart.
When macOS does drop a grant, klug says so in one place and walks the
user through one click, instead of a product failing quietly. A restart
no longer surprises: what breaks at login is checked at login.

## What is known (measured on the home Mac, 2026-11-24, macOS 27.0)

- Two products need a privacy grant, both Accessibility: `tatamid` (a
  bare binary in `~/.local/bin`, LaunchAgent `com.vgupta.tatami`) and
  `Pluck.app` (a bundle, agent `com.dhishumb.pluck`). Nothing needs Input
  Monitoring or Screen Recording.
- Both are signed `klugutils-codesign`; their designated requirements are
  `identifier "<id>" and certificate leaf = H"d6a0fe2c…"`. The
  certificate is a trusted root for code signing (`security
  dump-trust-settings`).
- After the restart at 23:11 both were untrusted: Pluck logged
  `accessibility: NOT trusted`, tatamid `Accessibility not granted`.
  Their grants were made under the old per-product certificates
  (`pluck-codesign`, `tatami-codesign`); the move to one certificate
  changed each requirement, so the old rows match nothing. Until the
  restart the daemons had been started from a terminal and were charged
  to the terminal's grant (memory: TCC responsible process), which hid
  this for days.
- Unexplained: the user granted tatamid 1.5.0 at 23:16 (the tap
  installed). tatamid 1.6.2, same identifier, same certificate, started
  by launchd at 23:29, was untrusted. Either the row made by the
  Settings toggle does not hold the designated requirement (it may pin
  the build), or the toggle re-enabled a stale row in a way that only
  matched that build. `TCC.db` cannot be read without Full Disk Access
  and `log show` returned nothing for tccd, so this is not known.
- The Keychain side already asks one password per update (klug 0.4.x).
  It cannot go lower with a self-signed certificate: the partition list
  holds one `cdhash:` per build.
- No personal Mac can be granted Accessibility by a program (that needs
  MDM). The floor is one click per product, once.

## Design

1. **Measure before building (step 0).** With `sudo sqlite3` on the
   system `TCC.db` (read only), print the Accessibility rows for
   `com.vgupta.tatami`, its path, and `com.dhishumb.pluck`: client type,
   `auth_value`, the stored requirement (`csreq`, decoded with `csreq -r-
   -t`). Then one controlled run on tatamid: `tccutil reset Accessibility
   com.vgupta.tatami`, grant fresh, read the row, rebuild with a
   one-byte change, restart through launchd, read trust. Reason: every
   later decision depends on whether a fresh row stores the requirement
   or the build. The result is written into this file before step 2.
2. **If a fresh row holds the requirement** (expected): the repeated
   grants were stale rows from the certificate move. The fix is
   repairing those rows once (design 4) and nothing else changes about
   signing.
3. **If a fresh row pins the build:** self-signed code cannot keep a
   grant across builds on macOS 27, and there are two ways out. The plan
   takes (a) only on the user's yes, else (b):
   - (a) An Apple Developer ID certificate (99 USD a year).
     Requirements anchor on the team, so grants survive every build, and
     Keychain partition lists become `teamid:`, which also removes the
     password per update. `klug.toml` already has one `identity =` line;
     `klug identity` gains `adopt <name>` to switch and re-sign.
   - (b) A grant holder: one small app, `Klug Agent.app`, built once and
     rebuilt almost never, that launchd starts and that starts tatamid
     and Pluck's daemon as its children after checking their signature
     against the klugutils requirement. macOS charges a child's
     Accessibility to the process responsible for it (the mechanism that
     made the terminal's grant apply), so the grant sits on a binary
     that does not change. A spike proves it before anything depends on
     it.
4. **klug owns the grant, not each product.** New `klug privacy`
   (macOS):
   - `klug privacy status [--json]`: for each tenant with
     `privacy = ["accessibility"]` in `klug.toml`, whether its running
     daemon is trusted (asked of the product: `tatami ping`, `pluck
     show`), whether launchd started it, and what it is signed with.
   - `klug privacy fix [t…]`: for each untrusted one: restart it through
     launchd if it is outside launchd; if still untrusted, `tccutil reset
     Accessibility <id>` to drop the stale row, have the product raise
     macOS's own prompt, open Settings on the Accessibility pane, and
     wait (polling the product, up to 3 minutes) until it reports
     trusted. One line per product: `tatami: Accessibility granted`.
   - `klug update`, `install` and `migrate` run `privacy status` after
     the installers and, when something is untrusted, run `fix` in the
     same run. Reason: an install that ends untrusted is not finished,
     and today it prints "the Accessibility grant will persist" without
     checking.
   - The installers stop claiming the grant persists; they print what
     klug measured.
5. **A check at login.** A LaunchAgent, `dev.dhishumb.klug.login`, runs
   `klug doctor --login` 60 s after login: `privacy status`, every
   agent in `klug.toml` started by launchd, no Ply session with more
   than one window on it, no product logging errors since boot. Anything
   wrong raises one notification naming the product and the fix
   (`klug privacy fix`), and is written to `~/.klugutils/logs/login.log`.
   Quiet when all is well. Reason: tonight's three problems (key tap,
   doubled Ply session, lost grants) all appeared at a restart, the one
   moment nothing checks.
6. **A restart rehearsal before a release.** `scripts/rehearse-login.sh`
   boots every agent out and back in through launchd in login order,
   relaunches each app that was open the way LaunchServices does (`open
   -n -b`, twice for Ply), then runs `klug doctor --login`. It refuses to
   run with unsaved Ply shells unless `--yes`. docs/RELEASING.md requires
   it for any change to a daemon, an agent or an installer.
7. **tatamid's stale row.** An earlier session found that `tccutil`
   cannot reset a bare binary's row; the user has to remove it with −
   and add it again. Step 0 checks this again on macOS 27 (`tccutil reset
   Accessibility com.vgupta.tatami`, then read the row). If it still
   cannot, `privacy fix` for tatami opens Settings and says exactly
   that ("remove tatamid with −, then add ~/.local/bin/tatamid"), and
   the next Tatami release ships the daemon inside `Tatami.app` (bundle
   id `com.vgupta.tatami`, `~/.local/bin/tatamid` kept as a link, as
   Pluck does) so a reset works from then on. That costs one more grant,
   so it is done together with whatever else changes the grant (design
   3), never on its own.
   **Built 2026-12-02** (branch `tatami-app-bundle`), after the work
   Mac lost an hour to it that day (the list showed tatamid switched on,
   the daemon said NOT granted, the 3-minute wait was silent; it took
   remove, re-add and a restart). The installer builds `Tatami.app`
   (bundle id `com.vgupta.tatami`, LSUIElement, the CLI beside the daemon
   in Contents/MacOS) in klug's app folder, links `~/.local/bin/tatamid`
   and `tatami` into it, and on the first install of the app points the
   agent at `Contents/MacOS/tatamid` and reloads it (one cold restart,
   one grant). klug's fix registers the app with LaunchServices when
   tccutil can't find it, counts down, restarts the daemon on Enter and
   at the end of the wait, and says once that an old `tatamid` entry is
   harmless. Not yet proven on a real Mac: that tccutil resets the app's
   row, and that TCC charges the launchd-started executable to the app.
10. **Ply and the responsible process (2026-12-06, branch
    `tatami-app-bundle`, unreleased).** The user: "i have it allowed. i
    have done it multiple times… the window is just annoying now because
    it shows the permissions is there". Measured on the home Mac:
    `/Applications/Plyterm.app` was a bash script (`Format=app bundle with
    generic`, identifier `com.dhishumb.plyterm`) exec'ing
    `~/.local/bin/ply` (identifier `ply`); `plyd` (identifier `plyd`, pid
    737) had run since the 2026-11-24 23:11 restart with ppid 1, hot
    swapped in place ever since; the state key's Keychain item trusts
    `identifier plyd and certificate leaf = H"d6a0fe…"`. Every pane's
    program is plyd's child, and macOS charges a request to the process
    responsible for it, which a child inherits and an `exec` keeps: so
    pane programs asked as whatever started plyd weeks before, and a grant
    made for Plyterm was stored with the script app's requirement
    (`identifier "com.dhishumb.plyterm" and …`), which neither `ply` nor
    `plyd` satisfies (checked with `codesign --verify -R`). Fix (Ply
    3.20.0): Plyterm.app holds ply, plyd and ply-ai; plyd and ply-ai keep
    their identifiers (the Keychain item keeps trusting plyd, no prompt);
    every code object carries one explicit designated requirement,
    `certificate leaf = H"<leaf>" and (identifier "com.dhishumb.plyterm"
    or identifier plyd or identifier "ply-ai")`, so a grant stored with
    the app's requirement or with plyd's matches every later build; and the
    window starts plyd with `responsibility_spawnattrs_setdisclaim`, so
    plyd is responsible for itself. Inference, not measured (it needs the
    user and real prompts): that TCC attributes a self-responsible plyd in
    `Contents/MacOS` to Plyterm.app (its main bundle) rather than to its
    own path; either way the stored requirement matches. Not observable
    here: `responsibility_get_pid_responsible_for_pid` returns the pid
    itself for every process, pane shells included, so the disclaim's
    effect could not be read back. A running plyd keeps its responsible
    process until it restarts; `klug privacy` says which plyd is which.
    Tatami 1.10.0 (design 7) is the same move for tatamid, whose
    responsible process is launchd's job itself.

8. **Not done, and why.** Keychain items are not opened to
   `/usr/bin/security` (`-T`, `-A`): any process could then read every
   store key.
9. **What runs without the user (2026-11-25, the user asleep: "execute
   plan. dont wait for me").** Designs 4, 5 and 6 are built and tested
   against fakes first; nothing that needs sudo, a click or a password
   runs, no grant is reset, and no agent is installed on the real Mac.
   Step 0 and the by-hand measurement wait for the user.

## Files

- `docs/plans/grant-once.md` (step 0's result)
- `tools/klug/src/privacy.rs` (new), `doctor.rs` (new), `main.rs`,
  `lib.rs`, `manifest.rs`, `probe.rs`, `update.rs`, `install.rs`,
  `migrate.rs`; `tools/klug/tests/privacy.rs`, `doctor.rs` (new)
- `klug.toml`: `privacy = ["accessibility"]` on tatami and pluck
- `products/tatami/scripts/install.sh`,
  `products/pluck/scripts/install.sh`: the "will persist" lines
- `products/pluck/src/`: a trust field in `pluck show` if it has none
- `scripts/rehearse-login.sh` (new), `docs/RELEASING.md`
- design 3a: `tools/klug/src/identity.rs`; design 3b: `tools/klug-agent/`
  (new) and both products' agent plists

## Tests that must pass

- `privacy status` against a fake probe: trusted, untrusted, outside
  launchd, not running, product not installed; `--json` is stable.
- `privacy fix` against a fake probe: restarts through launchd first and
  stops there when that was enough; resets only the tenant's own
  identifier; gives up after the wait with a line saying what to click;
  never runs under `KLUG_SCRATCH=1`.
- `update` with an untrusted tenant runs `fix`; with all trusted prints
  one line and asks nothing.
- `doctor --login` against a fake: quiet when well; one notification per
  problem; a Ply session with two windows is reported.
- On the home Mac, by hand, written into this file: after step 0 and one
  `klug privacy fix`, three consecutive `klug update` runs that rebuild
  tatamid and Pluck, then a restart, with both trusted throughout and no
  click.
- `scripts/rehearse-login.sh` passes on the home Mac.
- klug's gates: `cargo fmt --check`, `cargo clippy --all-targets`,
  `cargo test` in `tools/klug`.

## Measurement

Success is a count: clicks in Privacy & Security across three rebuilds
and one restart. Target: one per product at the fix, then zero. Read
from `klug privacy status --json` before and after each step, not from
memory. Hold constant: the same certificate throughout, daemons started
only through launchd (never from the test shell, which would borrow the
terminal's grant), macOS 27.0, and no other window manager running.
Record the `TCC.db` rows before and after, so a failure names its cause.

## Builder brief

Work in `~/source/rust/klugutils`. Read this file, `tools/klug/src/
grant.rs` and `probe.rs` (the pattern: everything through the probe so
tests fake the system), `docs/plans/klug-one-password.md`, and the two
installers' signing steps.

Step 0 needs the user at the keyboard (one sudo password, one click in
Settings): ask for it, run it, and write the rows and the outcome under
"What is known". Stop there if a fresh row pins the build, and report:
design 3 needs the user's choice between (a) and (b).

Otherwise build designs 4, 5 and 6 in that order, each with its tests,
one commit each, by explicit paths (never `git commit -a`; two untracked
`.jpg` files in the repo root stay untouched). Rules that are easy to
break: never start a daemon that needs a grant from your own shell, only
through `launchctl kickstart`; never kill a `ply` process; `tccutil
reset` only ever with a tenant's own identifier, never bare (`tccutil
reset Accessibility` alone wipes every app's grant); nothing runs under
`KLUG_SCRATCH=1`; no real Keychain item is touched by a test. Bump klug's
version, add its CHANGELOG entry in the existing style, update
docs/RELEASING.md. Finish with the by-hand measurement above on the home
Mac with the user, and write the counts into this file.
