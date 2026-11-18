# Pluck 3.31.3: no command runs on the drawing thread while you browse

## Goal
The user (2026-11-17): "plucks interface is feeling a little choppy. i dont think we have overloaded it. but can you take a gander please."

## What was found (2026-11-17, home Mac, Pluck 3.31.0)
- **`ps` and Tatami run on the drawing thread.** `frame_ui` calls `refresh_processes` and `refresh_tatami` when they are due. Both run their commands synchronously, on the UI thread:
  - `/bin/ps` takes about 30 ms;
  - `tatami list-windows --all --json` plus `list-monitors --json` takes 0 to 70 ms (70 ms on a cold call).
- **They are due every 2 seconds** (`PROCESS_REFRESH`):
  - at the root while anything is typed (the root search includes processes and windows);
  - all the time while Processes or Windows is open.
  
  So typing at the root freezes the panel for 2 to 6 frames every 2 seconds. That is the choppiness.
- **Drawing is cheap.** A probe build that logged every frame of 8 ms or more logged none while the clipboard view was shown. Typing couldn't be driven, because the screen locked.
- **`rows()` is rebuilt at least twice per frame,** and the root search builds every source's full rows before cutting each to `ROOT_HITS`. It isn't measured as slow, so it is left alone unless step 3 finds it.

## Design
1. **`ps` and Tatami's listing run on a worker thread.**
   - When a refresh is due, one thread runs the command. The frame never waits: the old list stays on screen until the new one arrives through a channel, and then a repaint is requested.
   - Only one refresh of each runs at a time; a due tick while one is running does nothing.
   - The selection rule is unchanged: the highlight stays on the same pid or window when it is still listed. It is applied when the result arrives, not when the refresh is asked for.
   - Opening Processes or Windows shows the last list at once, if there is one, and refreshes it. The first time, the list shows when `ps` returns, with the source's usual empty or loading row meanwhile.
   - Signals and Tatami actions that already run on threads are unchanged.
   - **Why:** a 30 to 70 ms command on the drawing thread every 2 seconds is a visible stutter. On a thread, the list lags by one command and the panel never does.
2. **A slow-frame line in `~/.pluck/pluck.log`.**
   - Any frame of 50 ms or more logs `slow frame 63 ms: rows 41 ms, draw 12 ms …`, with the phases that took 1 ms or more and the row count.
   - It is logged at most once a second.
   - **Why:** the next "choppy" report can then be read from the log rather than guessed at.
3. **An audit of the drawing thread.** List every external command, file read and Keychain call reachable from `frame_ui` on the UI thread while you browse: typing, moving, opening a level, and the preview. Exclude actions that hide the panel or that are explicitly user-triggered and expected to wait.
   - Move any that run during normal browsing to a thread, as in step 1, if the move is small.
   - Report the rest, with where each one is, so a later change can take them.

## Files
- `src/app.rs`: `frame_ui`, `refresh_processes`, `refresh_tatami`, `processes_due`, `tatami_due`, a probe for slow frames;
- `src/sources/processes.rs` and `src/sources/tatami.rs`: a `refresh` split into the command (thread-safe, no `&mut self`) and applying its result;
- the tests next to them;
- `Cargo.toml` (3.31.3) and `CHANGELOG.md`. The user guide changes only if something visible changes.

## Tests that must pass
- **Gates:**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`, with XDG_RUNTIME_DIR and PLY_STATE_DIR pointed at scratch
  - `./scripts/audit.sh`
  - `cargo check --target x86_64-pc-windows-gnu`
  - `cargo check --target x86_64-unknown-linux-gnu`
- **The refresh:**
  - A due refresh starts one worker and the frame returns without waiting. Test this with a fake `ps` or Tatami that blocks until released: the frame completes while the fake is still blocked.
  - A second due tick while one is running starts nothing.
  - When the result arrives, the list updates and the highlight stays on the same pid or window.
  - A failure keeps today's behaviour: the list is emptied, and the reason is logged once and shown as today.
  - Typing at the root still lists processes and windows among the hits.
- **The slow-frame log:**
  - A frame of 50 ms or more logs one line.
  - Two slow frames within a second log one line.
  - A frame under 50 ms logs nothing.

## Measurement
- Done when the tests pass.
- **After install,** the user types at the root and holds Down in Processes. Any `slow frame` lines in `~/.pluck/pluck.log` then show what is left.
- **Hold constant:** only the real daemon is running during that check.

## Builder brief
Build Pluck 3.31.3 in `~/source/rust/clippro/pluck` from this plan.

**Read first:**
- `src/app.rs`: `frame_ui`, `refresh_processes`, `refresh_tatami`, `processes_due`, `tatami_due`, `PROCESS_REFRESH`, and how other sources hand thread results back to the frame (look for `mpsc`, `spawn` and `request_repaint`);
- `src/sources/processes.rs` and `src/sources/tatami.rs`.

Follow the existing pattern for thread results. Match the existing style; header docs quote the user.

**Constraints:**
- Tests use fakes. Never signal real processes or move real windows.
- Bump the version to 3.31.3 and add a CHANGELOG entry.
- Run all gates.
- Don't commit.
- Leave the untracked `1000017168.jpg` alone.
- Report:
  - every departure from this plan;
  - the audit's list from step 3: what was moved, and what is left, with each file and line.
