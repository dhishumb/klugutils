# Ply 3.15.0: the sidebar gets the old picker's actions, and finished tasks tell you

## Goal

The user, 2026-11-24:
- "there were some simple quality of life updates in the center session picker that are now missing in the sidebar. like closing a session. showing multiple panes in a tab with some preview";
- "i would also like some sort of notification that would indicate or tell me when a running task in a session, tab, pane is done".

3.13.0 removed the centre session finder (`docs/plans/ply-sidebar-only-no-bands.md`), and the sidebar kept only search, move and jump.

## Status (2026-12-06)

**Part 2 (finished-task notices) shipped in Ply 3.19.0, the core of it:**
- plyd notices for every pane of every session: `OSC 133 C`→`D` (exit, time, command line), the bell, `OSC 9`, `OSC 777;notify`, `OSC 99` (`ply-daemon/src/notices.rs`). Protocol 28: `ClientMsg::WindowFocus`, `ServerMsg::Marks` (every mark, to every window), `ServerMsg::Notice` (to one window). The hot-swap manifest carries each pane's running command and mark.
- Marks ✓ ✗ • on the tab bar's tabs, the sidebar's tab rows and session rows (a count, "✗ 2✓": sessions don't collapse in the sidebar, so the count is always on the session row), and the corner badge (every mark in every session, any tab bar). Never on a pane a focused window shows; cleared when one does.
- Desktop: macOS `osascript display notification` only (no UserNotifications route; nothing new to sign); Linux `notify-send` when present. `[notify] enabled / min_seconds / desktop / sound`, palette `notify on|off`.

**Not built:** `[notify] when` (it behaves as `"hidden"`, counting an unfocused window as hidden); clicking a notification to focus the pane; grouping a burst into one notification (a rate limit of six a minute instead); "went quiet" for full-screen panes and its config; quiet hours; the OSC 9 emitters in Kludge and Issei; the Ply answer-queries work for Claude Code's "auto" channel (Ply panes already say `TERM_PROGRAM=ghostty`, which Claude Code maps to `OSC 777`). Part 1 is untouched by this.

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
   - **Full-screen programs,** which the user runs "most of the time" (Claude Code, the Kludge and Issei TUIs, vim). These emit no OSC 133 while they run, so three more sources feed the same marks and desktop path:
     - **What the program says.**
       - Besides OSC 9 and OSC 777: OSC 99 (kitty's notification protocol), plus BEL.
       - Claude Code sends one of these when it finishes or needs input; its notification channel setting picks which.
       - Ply answers terminal queries so that Claude Code's "auto" picks a channel Ply handles. The builder checks what Claude Code needs and documents the setting.
       - These have no time threshold.
     - **Our own TUIs.** Kludge and Issei send OSC 9 when one of their long tasks ends (an agent or chat run, a build, a sync, an index; whichever each has, at least 10 s), with a short text ("kludge: agent run done (2m 4s)").
       - This is a small change in each product: Kludge 8.11.0 and Issei 3.5.0, built by the same builder or a second one in its own worktree.
       - They send it only when stdout is a terminal, and the config can turn it off.
     - **"Went quiet."**
       - **The rule:** a pane on the alternate screen (full screen) that had output for at least `min_seconds` and then none for `[notify] quiet_seconds` (default 5) gets a "went quiet" notice, a • mark plus the desktop notice when hidden.
       - **Once per burst.** It doesn't fire again until the pane has been busy again for `min_seconds`, so a cursor blink or clock doesn't count: output under 64 bytes per second is ignored.
       - **Defaults:** on for full-screen panes, off for the normal screen (OSC 133 covers that).
       - **Per pane:** `notify quiet on|off` in the palette, for the focused pane.
       - **Config:** `[notify] quiet = "fullscreen"` (also `"all"` or `"off"`).
   - **Edge cases:**
     - A shell without the integration gets no command marks, only BEL, OSC 9, 99 and 777 and "went quiet".
     - A command that finishes while you're looking at it gives nothing.
3. **Windows follow the daemon.** This builds on 3.14.1 (`klug update` swaps plyd in place and windows re-exec), so the user gets 3.15.0 by a plain update.
4. **Docs and version:** USER_GUIDE (sidebar keys, notices, `[notify]`), README key table, CHANGELOG 3.15.0, `Cargo.toml`, and klug.toml `tag = "v3.15.0"`. Spell keys out.

## Files

- `crates/ply-gui/src/{sidebar.rs, app.rs, render.rs, macos.rs, keymap.rs}`, plus a new `notify.rs` (the desktop notifications per platform)
- `crates/ply-config/{src/lib.rs, keymaps/ply.toml, keymaps/zellij.toml}`
- `crates/ply-daemon/src/{mux.rs, connection.rs}` and `crates/ply-protocol` (the event and the protocol bump)
- docs
- `Cargo.toml` and `Cargo.lock`
- Kludge and Issei: wherever their long tasks end, plus a small shared OSC 9 helper
- `klug.toml` (ply v3.15.0, kludge v8.11.0, issei v3.5.0)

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
  - BEL, OSC 9, OSC 99 and OSC 777 are parsed;
  - **went quiet:**
    - an alternate-screen pane busy 12 s and then silent 5 s fires once;
    - a 1-byte-per-second clock never fires;
    - a second burst fires again;
    - a normal-screen pane doesn't fire by default;
  - an old client (the previous protocol) still attaches, with no event.
- **Marks:**
  - a hidden pane's command marks its pane, tab and session;
  - viewing clears them;
  - a visible pane gives no mark.
- **Desktop:**
  - the threshold (9 s none, 10 s one) and `when` modes, on a fake notifier;
  - on megabox, a real `notify-send` reaches a scratch notification daemon on Xvfb (dunst with a scratch config, or a D-Bus monitor on a private session bus);
  - on the Mac, the osascript fallback's command line, never sent to the user's real notification centre in tests.
- **Kludge and Issei:** a long task ending writes OSC 9 to a terminal and nothing to a pipe, and the config turns it off. Each product's own gates pass.
- **Claude Code:** inside a scratch Ply pane, its notification reaches Ply's marks. If Claude Code can't be run there, a recorded escape sequence of each channel stands in.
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
