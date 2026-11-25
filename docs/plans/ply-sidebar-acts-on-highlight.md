# Ply 3.15.0: the sidebar acts on the row you highlighted

## Goal

The user, 2026-11-25: "the left bar experience is terrible and misleading.
renaming also opens a center pane. please come up with a better experience
for the left panel. the selection blue is also just too strong." The same
morning they lost a running Claude session: "i think i closed the terminal
when i was trying to close something from the tab list".

The cause is one fact. The sidebar lets you move a highlight over any tab,
but its letters ignore the highlight: `x` sends `CloseWindow { index: None }`
(`app.rs:3619`), which closes the tab you are *in*, and `r` renames the tab
you are in, in a centre editor. The panel must act on what it shows as
selected, say what it is about to act on, and stop shouting.

## Design

1. **Tab actions follow the highlight.** While the sidebar is up, the
   actions `close tab`, `rename tab`, `move tab left` and `move tab right`
   apply to the highlighted row, whichever key the keymap bound them to.
   - Reason: this is the bug. Retargeting the *action*, not a key, makes it
     hold in every preset (the zellij `tab` mode included) and for rebound
     keys.
   - The fast path is unchanged: Command+t opens with the highlight on the
     current tab, so Command+t then `x` typed at speed still closes the
     current tab. Command+x and Command+w outside the sidebar are untouched.
   - For the attached session the protocol already takes `index: Some(i)`
     on `CloseWindow`, `RenameWindow` and `MoveWindow`.
   - **Any session, any tab.** The user: "i should be able to rename any
     session or tab really". Rename and close therefore work on a tab of
     any session, including one that is not running (only saved). The
     existing messages address the attached session only, so the daemon
     gets two new ones, `RenameWindowIn { session, index, name }` and
     `CloseWindowIn { session, index }`, appended to `ClientMsg`, with a
     `PROTOCOL_VERSION` bump. Installing hot-swaps the daemon in place;
     shells keep running.
   - Moving a tab (`H` / `L`) stays within the attached session; on
     another session's tab the foot does not offer it.
   - Closing the last tab of another session is refused with "that is its
     only tab; delete the session instead", so a close never removes a
     session by the back door.
2. **One close key for every row.** `x` and Backspace both mean "close the
   highlighted row". On a tab row that closes the tab; on a session row it
   deletes the session, using the confirm the session-close work already in
   the tree adds (Backspace, then `y`).
   - A session always asks. A tab asks only when one of its panes is busy
     (`PaneSummary.idle == false`): "Close tab 3 klugutils? claude is
     running · y close · any other key cancels". An idle tab closes at once.
   - Only `y` confirms. Enter never does; it is the jump key.
   - Reason: the user lost work to a one-key close. Asking only when
     something is running keeps the everyday close of an empty tab one key.
3. **Rename happens in the row.** `r` on a tab or session row turns that
   row's name into an edit field in place: the old name seeded, a caret,
   Enter commits, Esc cancels. No centre editor opens from the sidebar.
   - Every session row and every tab row can be renamed, whichever
     session it is in and whether or not it is running.
   - Session rows send `RenameSession { old, new }`; tab rows send
     `RenameWindow { index: Some(i), name }` in the attached session and
     `RenameWindowIn` elsewhere.
   - A refusal (a session name already taken, an empty session name) shows
     in the footer and leaves the field open.
   - It reuses `edit_line` (`app.rs:6472`), so the editing keys match the
     old editor's.
   - Pane rename (Command+r, Command+p then `c`) keeps the centre editor: a
     pane has no row in the sidebar. Noted, not changed.
4. **The foot says what will happen, to what.** Today the foot lists the
   whole key group, 17 lines for tabs, none of which name a target. It
   becomes at most three lines for the highlighted row:
   ```
   tab 3 klugutils · claude
   Enter go · r rename · x close · H L move
   / search · n new tab · 1-9 go to tab
   ```
   - Line 1 names the row and, for a tab, what runs in it.
   - Line 2 lists only what works on that row (a tab in another session:
     no "H L move"; a session: "Enter go · r rename · x delete").
   - Line 3 is the keys that do not depend on the row. Group letters not
     listed (sync, `!`, `m`) keep working and stay in the help overlay.
   - While confirming or renaming, the foot is that one prompt.
5. **Each tab row says what is in it.** Right-aligned and dim on a tab
   row: the process of its focused pane (`claude`, `ssh`, `zsh`); a session
   that is not running says "saved". Reason: an unnamed tab shows as a bare
   number, which is how one tab gets mistaken for another.
6. **A quiet highlight, and "current" looks different from "selected".**
   - Highlight: the row filled with the accent mixed 20% into the panel
     colour (`mix(border_active, palette_bg, …)`), text in the normal
     colour, plus a 2 px accent bar at the row's left edge. No full-accent
     bar.
   - Current tab: accent-coloured bold text with a `●` in the gutter. The
     accent pill goes. Reason: today the highlight and the current tab are
     both solid accent, so on the same row they merge and on different
     rows they compete.
   - Sidebar only. The finder, palette and help keep their bar; changing
     those is a separate decision.
7. **A floating glass panel, not a docked column.** The user, same day:
   "make the left bar a dynamic panel and have the same look and feel
   instead of panel looking like traditional ui". My reading: it should
   look like part of the see-through terminal, and fit what it holds.
   ```
   ╭──────────────────────────────╮
   │ tabs                         │
   │                              │
   │ claude-dev                   │
   │    1 signals          claude │
   │    2 tatami              ssh │
   │ ▎● 3 klugutils        claude │
   │ claude-scratch               │
   │    1                     zsh │
   │ editor                 saved │
   │                              │
   │ tab 3 klugutils · claude     │
   │ Enter go · r rename · x close│
   ╰──────────────────────────────╯
   ```
   - **Floating:** inset one cell from the window's top and left edges,
     rounded corners, a one-pixel hairline in `border_inactive`. The
     full-height column and its solid accent edge line go.
   - **Fits its content:** as tall as its title, rows and foot, and as
     wide as its longest row (24 to 40 columns). It grows and shrinks as
     tabs and sessions come and go; past the window's height the list
     scrolls and the foot stays.
   - **Same glass as the terminal:** filled with the terminal's own
     background colour, and exactly as see-through as the window
     (`bg_opacity`, blur behind). Today it is a second, differently
     coloured layer on top of the window's, so it reads as near-opaque.
     The window's own background is not drawn under the panel, so the two
     layers do not add up.
   - **Live:** process names and the busy state update while it is open.
   - No animation: Ply has none elsewhere, and a panel that appears at
     once is faster to use.
8. **Full screen that keeps the transparency.** `[window] fullscreen =
   "overlay"` makes Control+Command+f cover the whole screen, menu bar
   included, while staying in the current Space, so the desktop still
   shows through (winit's `set_simple_fullscreen` on macOS). `"native"`,
   the default, is today's behaviour: a Space of its own, which has only
   black behind it.
   - Costs of overlay: no slide animation, no separate Space to swipe to.
   - The user's config gets `fullscreen = "overlay"` at install. Linux
     ignores the key.
9. **Version and docs.** This lands with the session-close work as Ply
   3.15.0, one release and one install. USER_GUIDE (Tabs, Sessions),
   README key table, the help overlay's hand-written chips, CHANGELOG.
   This plan replaces the keys in section 1 of
   `ply-sidebar-actions-and-done-notices.md` (Cmd+Backspace twice, Cmd+r,
   Cmd+n); its pane rows, preview and finished-task notices are not part
   of this.

## Files

- `products/ply/crates/ply-gui/src/sidebar.rs`: row data (process, busy,
  running), the confirm and rename states, new `Outcome` variants, the
  three-line foot.
- `products/ply/crates/ply-gui/src/app.rs`: retarget the four tab actions
  while the sidebar is up; send the indexed messages; route keys to the
  rename field; build rows from `PaneSummary`; help chips.
- `products/ply/crates/ply-gui/src/render.rs`: `compose_sidebar` (process
  column, `●`, in-row edit field and caret, foot), the tinted highlight
  rect and edge bar, drop the pill.
  Also the panel's geometry (`Chrome::sidebar`, `SidebarGeom`), its
  rounded fill and hairline, and leaving the window background out from
  under it.
- `products/ply/crates/ply-config/src/lib.rs`: `[window] fullscreen`.
- `products/ply/docs/USER_GUIDE.md`, `README.md`, `CHANGELOG.md`.
- `products/ply/crates/ply-protocol/src/lib.rs`: the two appended
  messages, `PROTOCOL_VERSION`.
- `products/ply/crates/ply-daemon/src/{connection.rs, mux.rs}` and a new
  `crates/ply-daemon/tests/window_in.rs`.
- Not touched: keymap TOML files, `klug.toml`.

## Tests that must pass

- `sidebar.rs`:
  - highlight on tab 2 while tab 0 is current, close on an idle tab yields
    a close outcome for index 1, not the current tab;
  - the same on a busy tab raises the confirm naming the tab and process;
    `y` yields the close; Enter, Esc and another letter cancel;
  - close and rename on a tab of another session yield outcomes naming
    that session and index; move on it yields nothing and the foot does
    not list it;
  - close on a session row raises the session confirm (existing tests from
    the session-close work still pass unchanged);
  - rename on a tab row: seeded with the name, typed text edits it, Enter
    yields a rename outcome with that index and text, Esc yields nothing;
  - rename on a session row yields `old` and `new`;
  - while renaming or confirming, j, k, `/` and group letters are text or
    cancel, never actions;
  - Backspace in search still edits the query (existing tests unchanged);
  - the foot for a current-session tab, an other-session tab, a session,
    and each prompt.
- `app.rs`: with the sidebar up and the highlight off the current tab,
  `Action::CloseTab`, `RenameTab`, `MoveTabLeft/Right` produce messages
  with `index: Some(highlighted)`; with the sidebar down they produce
  `index: None` as today. Checked for the `ply` and `zellij` presets.
- `render.rs`: `compose_sidebar` puts the process right-aligned and
  truncates the name first on a narrow panel; the current tab has `●` and
  no pill; the highlight colour equals the 20% mix and differs from
  `border_active`; the edit field's caret sits at the cursor.
- Daemon (`tests/window_in.rs`, a real scratch `plyd`): from a connection
  attached to session A, `RenameWindowIn` renames tab 2 of running session
  B and of a saved, not-running session C, and `ListSessions` shows the new
  names; `CloseWindowIn` closes tab 2 of B and its shell is gone;
  `CloseWindowIn` on B's only tab is refused and B is intact; a bad
  session or index is refused and changes nothing; a client attached to B
  receives the new layout.
- Panel geometry: with 3 rows it is shorter than the window and inset
  from the top and left; adding rows grows it; with more rows than fit it
  stops at the window's height less the insets and the foot is still
  shown; its width follows the longest row within 24 to 40 columns.
- Panel glass: the fill colour is the theme's `bg`, its alpha is
  `bg_opacity`, and no window-background rect is emitted under the
  panel's rect.
- Config: `fullscreen` parses `"native"` and `"overlay"`, defaults to
  `"native"`, and an unknown value is refused with the two choices named.
  The toggle picks the simple or the native call from it (a pure function
  under test; the window call itself cannot be tested here).
- Each new behaviour test is seen to fail with its fix removed.
- Gates: `cargo fmt --all --check`, `cargo clippy --workspace
  --all-targets` silent, `cargo test --workspace --no-fail-fast`.

## Measurement

- The accident replayed in a scratch window (`PLY_NO_FOCUS=1`,
  `PLY_CONFIG` and state in a scratch dir, session `plytest`): three tabs,
  a `sleep 600` in tab 1, stand in tab 3, open the sidebar, highlight tab
  2, press `x`. Before: tab 3 closes. After: tab 2 closes and tab 3 is
  still there; highlight tab 1 and `x` asks first.
- One `screencapture -l` of that window with the highlight on a
  non-current tab, before and after, for the colour and the foot.
- Hold constant: same config and theme (Catppuccin Mocha, opacity 0.85),
  same window size, the user's real `plyd` (pid 737) and sessions never
  touched.
- Glass: the same capture taken over a plain bright backdrop; a pixel in
  an empty part of the panel and one in an empty part of the terminal
  differ by no more than the hairline's contribution.
- Not measurable here: whether the tint and the glass read well on the
  user's two monitors, and overlay full screen itself (it takes the whole
  screen and the keyboard). The user judges those after install.

## Builder brief

Work in `~/source/rust/klugutils/products/ply`. Read `CLAUDE.md` there
first and follow it. The working tree already holds uncommitted
session-close work (Backspace on a session row, a `y` confirm, version
3.15.0); build on it, do not revert it, and keep its tests passing.

Problem: in the sessions sidebar (`crates/ply-gui/src/sidebar.rs`, drawn
by `compose_sidebar` in `render.rs`, driven from `sidebar_key` and
`sync_sidebar` in `app.rs`) a highlight moves over tabs, but `close tab`
sends `ClientMsg::CloseWindow { index: None }` (`app.rs` ~3619) and
`rename tab` opens `Mode::Rename` for the active tab, so both hit the tab
the user is in rather than the highlighted one. A user closed their
running session this way.

Build, in this order:

1. While `self.sidebar` is up and its highlighted row is a tab of the
   attached session, `Action::CloseTab`, `RenameTab` and the two move-tab
   actions use `index: Some(row.tab)`. Sidebar down: behaviour unchanged.
   For a tab row of another session (running or only saved), close and
   rename go through two new messages appended at the end of `ClientMsg`,
   `RenameWindowIn { session, index, name }` and `CloseWindowIn { session,
   index }`, with `PROTOCOL_VERSION` bumped; move is not offered there.
   Daemon side: follow the lock-order rule in `CLAUDE.md` (never hold the
   `Mux` lock while awaiting a `Session` lock), validate before changing
   anything, sweep all of a closed window's panes, persist, and send the
   new layout to clients attached to that session. A saved session's
   layout is edited on disk without starting its shells. Closing a
   session's only tab is refused ("that is its only tab; delete the
   session instead").
2. `x` (through the `close tab` action) and Backspace both close the
   highlighted row: tab → close tab; session → the existing delete
   confirm. This replaces the session-close work's "Backspace on a tab row
   deletes nothing" message and its test. A tab with any `PaneSummary.idle == false` asks first: "Close
   tab <n> <name>? <process> is running · y close · any other key
   cancels". Only `y` confirms; Enter must not.
3. Rename in the row: `rename tab` on a tab row, and `r` on a session row,
   put an edit field in that row (seeded, caret, `edit_line` for keys).
   Enter sends `RenameWindow { index: Some(i), name }`, `RenameWindowIn`
   for another session's tab, or `RenameSession { old, new }`; Esc cancels; a daemon refusal shows in the
   foot with the field still open. Do not open `Mode::Rename` from the
   sidebar. Pane rename is unchanged.
4. Foot: at most three lines as in Design 4, built from the highlighted
   row; one prompt line while confirming or renaming. Spell keys out in
   new text ("Backspace", "Enter", "Command+t"), no glyphs.
5. Rows carry the focused pane's process (dim, right-aligned; the name
   truncates first) and "saved" for a session that is not running.
6. Look: highlight rect is `mix(border_active, palette_bg, t)` at about
   20% accent with normal text colour and a 2 px (scaled) accent bar at
   the left edge; the current tab is accent bold text with `●` in the
   gutter; remove the pill. Sidebar only.
7. Panel shape (Design 7): floating, inset one cell from the top and
   left, rounded corners (there is no rounded-rect primitive; `push_pill`
   at `render.rs` ~5759 shows how corners are built from rects), a
   hairline in `border_inactive`, height and width from its content,
   list scrolls when it would pass the window's height. Fill is
   `theme.bg` at `theme.bg_opacity`, and the window's own background must
   not be drawn under the panel's rect, so the panel is as see-through as
   the terminal beside it. Grid text under it stays cut out as today.
8. Full screen (Design 8): `[window] fullscreen = "native" | "overlay"`
   in `ply-config`; `Action::ToggleFullscreen` (`app.rs` ~3521) uses
   `winit::platform::macos::WindowExtMacOS::set_simple_fullscreen` for
   overlay on macOS and today's `Fullscreen::Borderless(None)` otherwise.
   After either toggle re-sync the renderer size and send `ResizeWindow`,
   as the decorations toggle just above it does.
9. Docs and the hand-written help chips in `app.rs`
   (`help_overlay_sections`); CHANGELOG under the existing 3.15.0 entry.

Rules: no change to the keymap TOML; the protocol and daemon change only
as item 1 says. Never
signal or kill a process named `ply` or the running `plyd` (pid 737), and
never run `ply delete`, `ply close-pane` or `ply run` against the user's
sessions. Scratch daemons and windows use a scratch `XDG_RUNTIME_DIR`,
`PLY_STATE_DIR` and `PLY_CONFIG`, with `PLY_NO_FOCUS=1`; clean them up. Do
not install, commit, tag or push. Shell: use `/bin/ls`, export
`_ZO_DOCTOR=0`.

Report: what was built, the gate numbers, the before/after of the replay
in Measurement with the two screenshots' paths, files changed, and what
could not be checked.
