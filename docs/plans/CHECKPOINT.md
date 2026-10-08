# Checkpoint — 2026-10-07 evening

## Committed (main, pushed to origin)

- `20af001` docs: design for daemon hot-swap — `docs/plans/daemon-hotswap.md`
- `31f2e85` release: installer restarts only what changed — hash sidecars
  `~/.local/bin/.<bin>.sha256`, `.plyd.stale-pids`, palette `restart` /
  `restart now`, new `crates/ply-gui/src/restart.rs`
- `acdf15a` palette: rename a tab inline and keep the name's spelling —
  `⌘t r` opens the inline editor; names keep case/hyphens/spaces
- `52e38cc` render: a renamed tab shows its name alone
- `315e6ab` mux: size and sequence a pane's output stream — protocol 12,
  `PaneResized` in-stream, per-pane `seq`, lag resync drops duplicates

All gated: fmt/clippy silent, 209 tests green at `31f2e85`.

## Uncommitted

Nothing. Working tree clean.

## Open problem

The last three commits are built (`target/release` is fresh from
`31f2e85`) but NOT installed. The running `ply`/`plyd` (pids 98407 /
98410, since 08:11) are the `315e6ab` build, which already has the
stream fix. Installing from an agent session was declined by the
permission classifier (it can relaunch the app), so the user runs it:

    PLY_SKIP_MACAPP=1 SKIP_BUILD=1 ./scripts/install.sh --upgrade

First run has no hash sidecars → installs, relaunches nothing, prints
the `restart now` notice. The running daemon is already the current
daemon build, so ⌘q + reopen Plyterm is enough; shells survive.

Not yet verified live: `⌘t r` inline editor (named + unnamed tab,
empty-name error stays open), `restart now`, and the installer's
window-only relaunch path (will exercise on the *second* install).

## Next steps

1. User installs (above) and reopens the window; check the three
   unverified items. Any bug → builder, same constraints as before (no
   install.sh, no kill of ply/plyd, no live socket).
2. `/execute-plan docs/plans/daemon-hotswap.md` — the hot-swap. Design
   is complete with a builder brief; protocol goes 12 → 13.
3. Small follow-ups noticed, not done: `diff <rev>` in the palette has
   the same lowercase/hyphen mangle (use the new `tail()` helper); a
   daemon integration test that times out leaks its `plyd` (pane_exit
   did this today) — kill in a drop guard, not after the asserts.

## Machine state

- `ply` 98407 + `plyd` 98410 running (`315e6ab` build); the Claude
  session runs inside plyterm (TERM_PROGRAM=ghostty, PLY=1) — a plyd
  restart kills it.
- Leaked test daemon: `target/debug/plyd` pid 73071, state
  `/tmp/p11d6de` — safe to `kill -TERM`; the installer counts it as
  "plyterm running" until it is gone.
- No sidecars under `~/.local/bin` yet; the first install writes them.
- Memory updated: `feedback_pyre_test_launch.md` (never restart plyd
  yourself), `project_daemon_hotswap.md` (points at the design).
