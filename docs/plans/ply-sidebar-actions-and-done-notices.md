# Ply 3.15.0: the sidebar gets the old picker's actions, and finished tasks tell you

## Goal

The user, 2026-11-24:
- "there were some simple quality of life updates in the center session picker that are now missing in the sidebar. like closing a session. showing multiple panes in a tab with some preview";
- "i would also like some sort of notification that would indicate or tell me when a running task in a session, tab, pane is done".

3.13.0 removed the centre session finder (`docs/plans/ply-sidebar-only-no-bands.md`), and the sidebar kept only search, move and jump.

## Design

1. **The sidebar's actions** (`crates/ply-gui/src/sidebar.rs`). These come back from the old finder, whose footer was "Enter go · Tab panes · ⌘n new · ⌘r rename · ⌘⌫ delete". Its code is in the diff of commit 0ca79505 (ply 3.13.0): `rebuild_session_rows`, `SessionRowKind`, `preview`.
   - **Panes in a tab:** a tab row with more than one pane shows its panes as child rows (`└ pane 2: <label or title>`).
     - Right or Tab expands a tab, and Left or Tab collapses it. The tab holding the focused pane starts expanded.
     - Enter on a pane row jumps to that exact pane.
   - **Preview:** with a pane row, or a tab row, selected, a preview of that pane shows beside the sidebar: the last screenful of its text, read-only, and live while it is selected.
     - For a tab, the preview shows its focused pane, plus a small layout sketch of the tab's split, with the pane boxes labelled.
     - It closes with the sidebar. `[sidebar] preview = true` by default.
     - It reuses the old finder's preview code where it fits.
   - **Close:** Cmd+Backspace on a session, tab or pane row asks once in the footer ("Cmd+Backspace again closes session "work" (3 tabs, 5 panes)"), and a second Cmd+Backspace within 3 s closes it.
     - Closing uses the existing close paths (`ply close-pane` semantics: SIGHUP, then SIGKILL after 5 s).
     - It refuses the session the window is attached to unless it's the only thing left, and says why.
   - **New and rename:** Cmd+n makes a new session (it asks for the name in the footer), and Cmd+r renames the selected session, tab or pane, as before.
   - **On Linux,** Super is "cmd", as in the keymap. The footer shows each key spelled out (Cmd+Backspace, Cmd+n, Cmd+r, Tab).
   - The keys live in the keymap (`[modes.sidebar]` or wherever the sidebar's keys are), so they can be rebound.
2. **Finished-task notices.** The signal is the OSC 133 prompt marks Ply's shell integration already emits (`ply-daemon/src/mux.rs:410`): `D;<exit>` ends a command, and `C` starts one. The daemon tracks each pane's command start, end and exit code, and the command line where the integration gives it, and sends a `CommandDone {pane, exit, secs, cmd}` event to clients. It is a protocol bump, and old clients ignore it.
   - **In the app:**
     - When a command finishes in a pane you aren't looking at (another tab or session, or the window not focused), its pane, tab and session rows in the sidebar, and its tab in the tab bar, get a mark: green ✓ for exit 0, red ✗ for anything else.
     - A BEL from a hidden pane gives a • mark.
     - Viewing the pane clears its marks; the tab and session marks clear when none of their panes have one.
     - A session collapsed in the sidebar shows a count ("2 ✓ 1 ✗").
   - **On the desktop:** when the command ran for at least `[notify] min_seconds` (default 10) and you aren't looking at that pane, Ply sends a system notification: "✓ cargo test (3m 12s) — work · tab 2 · pane 1", or ✗ with the exit code. Clicking it focuses Plyterm on that pane where the platform allows it.
     - **macOS:** UserNotifications from Plyterm.app, falling back to `osascript display notification` when not allowed.
     - **Linux:** `notify-send` (megabox runs dunst), using actions to focus the pane if the notification daemon supports them.
     - It is one notification per command, and grouped when many finish at once.
   - **Programs' own notices:** OSC 9 (`ESC ] 9 ; text BEL`) and OSC 777 (`notify;title;body`) from a program (Claude Code and others use these) take the same path, marks and desktop, with no time threshold.
   - **Config:**
     ```
     [notify]
     enabled = true
     min_seconds = 10
     desktop = true
     sound = false
     when = "hidden"   # also "unfocused" or "always"
     ```
     The palette gets `notify on`/`notify off`.
   - **Edge cases:**
     - A shell without the integration gets no command marks, only BEL, OSC 9 and OSC 777.
     - Full-screen programs (vim, less) don't emit 133 in between, so nothing fires until they exit.
     - A command that finishes while you're looking at it gives nothing.
3. **Windows follow the daemon.** This builds on 3.14.1 (`klug update` swaps plyd in place and windows re-exec), so the user gets 3.15.0 by a plain update.
4. **Docs and version:** USER_GUIDE (sidebar keys, notices, `[notify]`), README key table, CHANGELOG 3.15.0, `Cargo.toml`, and klug.toml `tag = "v3.15.0"`. Spell keys out.

## Files

- `crates/ply-gui/src/{sidebar.rs, app.rs, render.rs, macos.rs, keymap.rs}`, plus a new `notify.rs` (the desktop notifications per platform)
- `crates/ply-config/{src/lib.rs, keymaps/ply.toml, keymaps/zellij.toml}`
- `crates/ply-daemon/src/{mux.rs, connection.rs}` and `crates/ply-protocol` (the event and the protocol bump)
- docs
- `Cargo.toml` and `Cargo.lock`
- `klug.toml`

## Tests that must pass

- **Sidebar:**
  - a tab with 3 panes expands and collapses, and Enter on pane 2 focuses pane 2;
  - the preview text equals the pane's last screen;
  - Cmd+Backspace once only asks, twice closes, and after 3 s it asks again;
  - the attached session is refused with a reason;
  - Cmd+n and Cmd+r work;
  - a rebound key works.
- **Daemon:**
  - OSC 133 C then D;1 in a pane gives `CommandDone{exit:1}` with secs;
  - BEL, OSC 9 and OSC 777 are parsed;
  - an old client (the previous protocol) still attaches, with no event.
- **Marks:**
  - a hidden pane's command marks its pane, tab and session;
  - viewing clears them;
  - a visible pane gives no mark.
- **Desktop:**
  - the threshold (9 s none, 10 s one) and `when` modes, on a fake notifier;
  - on megabox, a real `notify-send` reaches a scratch notification daemon on Xvfb (dunst with a scratch config, or a D-Bus monitor on a private session bus);
  - on the Mac, the osascript fallback's command line, never sent to the user's real notification centre in tests.
- The workspace `cargo test`, clippy `-D warnings` and fmt on both machines, `test-migrate.sh`, and `test-linux-x11.sh`.

## Measurement

Tests, then the user's own use after `klug update` on each machine. The noise rules are as in `docs/plans/linux-wave-1.md`:
- never touch plyd 47053 (Mac) or 3774 (megabox), their windows, or display :0;
- never send a real desktop notification to the user's session from tests;
- scratch XDG_RUNTIME_DIR, PLY_STATE_DIR and HOME.

## Builder brief

Implement Design 1–4 in worktree `~/source/rust/kw-ply` (branch `ply-3.15.0`, from main after Ply 3.14.1 merges), product `products/ply`. Leave it uncommitted. Read `products/ply/CLAUDE.md` first.

**Rules:**
- the Measurement noise rules;
- never run a bare `ply`;
- never kill a process you didn't start;
- check `ps` at the end on both machines.

**Gates:** as in Tests.

**Report:**
- the files changed;
- the gates with counts;
- the final keys;
- exactly what a notification looks like on each platform;
- anything unverified.
