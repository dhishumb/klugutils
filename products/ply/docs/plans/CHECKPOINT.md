# Checkpoint — 2026-10-07 night

## Committed (main, pushed to origin; tag v2.0.0 pushed)

- `2d71437` release: v2.0.0 — version bump, CHANGELOG section,
  `HOTSWAP_SINCE="2.0.0"` in the installer
- `0344b97` daemon: hot-swap plyd in place so shells survive an upgrade —
  protocol 13, `handoff.rs`, `pty_adopt.rs`, SIGUSR1 / `UpgradeDaemon` /
  handshake triggers, GUI reconnect, installer hot-swap branch,
  `tests/hotswap.rs` (8 tests), 233 tests green
- `20af001` docs: design for daemon hot-swap
- `31f2e85` release: installer restarts only what changed
- `acdf15a` palette: rename a tab inline and keep the name's spelling
- `52e38cc` render: a renamed tab shows its name alone
- `315e6ab` mux: size and sequence a pane's output stream (protocol 12)

## Uncommitted

Nothing.

## Open problem

v2.0.0 is tagged but not installed and not live-verified. The running
`ply`/`plyd` (pids 98407 / 98410) are the `315e6ab` build (1.5.1,
pre-hot-swap). Three things the agent session cannot do (permission
classifier: relaunch / external writes), the user does:

1. GitHub release page (tag exists, no assets by convention):

       gh release create v2.0.0 --verify-tag \
         --title "v2.0.0 — daemon hot-swap: upgrades no longer end your shells" \
         --notes-file <(python3 -c 'import re,sys;s=open("CHANGELOG.md").read();print(re.search(r"^## \[2\.0\.0\][^\n]*\n(.*?)(?=^## \[|\Z)",s,re.S|re.M).group(1).strip())')

   (RELEASING.md's awk one-liner for the notes is broken; the above works.)
2. Install — the LAST cold restart, by design (the running daemon
   predates hot-swap, the installer detects that and restarts nothing):

       PLY_SKIP_MACAPP=1 ./scripts/install.sh --upgrade   # builds 2.0.0 itself
       # then, when ready: ⌘q Plyterm, `kill -TERM 98410`, reopen Plyterm
       # or: palette `restart now` (window from 31f2e85+ only; the running
       # window predates it, so use the manual sequence)

3. Measurement (docs/plans/daemon-hotswap.md §Measurement) on the
   *second* install: make a trivial daemon change, install, expect same
   plyd pid, vim edit intact, `$$` unchanged, scrollback intact, window
   back in < 3 s. Also palette `upgrade` with nothing new → "already
   current".

## Next steps

1. User runs 1–3 above. Any failure → builder with the usual
   constraints (no install.sh, no kill of ply/plyd, no live socket).
2. Work computer: fresh clone, `./scripts/install.sh`; nothing running
   there to lose. Future `git pull` + `--upgrade` hot-swaps.
3. Follow-ups noted, not done: `diff <rev>` palette arg mangle (use
   `tail()`); daemon tests that time out leak their plyd (use a drop
   guard — `hotswap.rs` does, older tests don't); `persist_all` holds
   the mux lock while locking sessions (pre-existing lock-order smell,
   used by shutdown and `step_aside`); macOS listen backlog is 128.

## Machine state

- `ply` 98407 + `plyd` 98410 running the 1.5.1 / `315e6ab` build; the
  Claude session runs inside plyterm — a plyd restart kills it.
- Leaked test daemon `target/debug/plyd` pid 73071 (`/tmp/p11d6de`):
  `kill -TERM 73071`. The installer refuses to hot-swap while two
  plyds are up, so clear it before the second install.
- No installer sidecars under `~/.local/bin` yet; the first install
  writes `.ply.sha256`, `.plyd.sha256`, `.ply-ai.sha256`, `.plyd.version`.
- Memory: `feedback_pyre_test_launch.md`, `project_daemon_hotswap.md`.
