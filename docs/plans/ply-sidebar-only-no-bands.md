# Plyterm: one session picker, no empty bands (Ply 3.13.0)

## Goal

The user, 2026-11-24, with a photo from work showing empty bands above and
below the panes:

- "plyterm does not need the leader o";
- "right now we have a left tab that appears. there is also a session
  picker in the middle. only one needs to stay. the left bar is the one
  that should stay. center picker is redundant";
- "the top bottom spacing should not be there. that border only helps in
  identifying panes".

Asked about defaults, they chose "like home": no title bar and no
top/bottom padding.

## Design

1. **The centre session finder goes.** That is the finder overlay
   `FinderKind::Sessions` (`crates/ply-gui/src/app.rs` 544/718/791, drawn
   at `render.rs` 2253).
   - The `sessions` action opens the left sidebar instead
     (`crates/ply-gui/src/sidebar.rs`, sessions ▸ tabs, j/k, `/` to search),
     already focused for searching. So Cmd+o, the palette word `sessions`,
     and zellij's `Ctrl+o w` all bring up the sidebar.
   - The duplicate `"o" = ["sessions", "normal"]` in `[modes.sessions]`
     (`crates/ply-config/keymaps/ply.toml` 170) is removed. The sessions
     mode keeps `m` and `!`.
   - Any other finder kinds, such as tabs or commands, stay as they are.
     Only the sessions finder goes.
   - Remove its now-dead code and tests. Do not leave an unused
     `FinderKind` variant.
2. **No band at the top by default.** `[window] decorations` defaults to
   `false`, the user's home setting. Tatami places the window anyway.
   - A user who sets `decorations = true` keeps today's behaviour,
     including the traffic-lights band, since that is what they asked for.
   - Cmd+b, the "borders" action, still toggles decorations.
3. **No top/bottom padding.** `[window] padding` stays the side padding,
   with a default of 4. A new `padding_y` defaults to 0 and applies to the
   top and bottom. `Chrome::grid_top`, `cells_in` and `bottom_reserve`
   follow it.
   - The bottom keeps only the sub-row remainder, which is less than one
     line.
   - The pane border (1 physical px, outside the cell rect) is drawn
     clipped to the window. Where it would fall outside, at y < 0 with no
     top padding, the top edge is drawn on the pane's first pixel row
     instead, so panes stay identifiable without taking a row.
4. **Diagnostics for "empty space at work".** Panes may also be sized to
   the smallest attached client (`mux.rs` 986-989, 1097-1122). `ply ls`
   (human output) shows "N clients, sized to the smallest (cols×rows)" when
   more than one client is attached, so the cause can be seen. Behaviour is
   unchanged.
5. **Docs:** README (the `[window]` sample, the `⌘s` table), USER_GUIDE
   (the sidebar and tab_bar sections, plus `padding_y`), ARCHITECTURE,
   CHANGELOG. Version 3.13.0. Spell key names out in any new user-facing
   text (Cmd+o).

## Files

- `crates/ply-config/keymaps/{ply,zellij}.toml`
- `crates/ply-config/src/lib.rs` (defaults, `padding_y`, its tests)
- `crates/ply-gui/src/{app.rs, render.rs, sidebar.rs, keymap.rs}`
- `crates/ply-daemon/src/connection.rs` or the `ls` printer
- docs, `Cargo.toml` and `Cargo.lock` (version), `klug.toml` (pin v3.13.0)

## Tests that must pass

- **keymap:**
  - `lookup(Some("sessions"), "o")` is `None`;
  - Cmd+o maps to the action that opens the sidebar;
  - the zellij preset still binds it.
- **There is no session finder:** the `sessions` action opens the
  sidebar, focused (an app-level test, if the existing harness allows).
- **render geometry** (the `tab_bar_tests` module, updated):
  - with defaults, `grid_top == 0` and the bottom remainder is less than
    `line_height`;
  - with `decorations = true` and `titlebar = transparent`, the lights band
    is reserved as before;
  - `padding_y` parses and is clamped like `padding`;
  - a click on the first row is row 0 in every mode.
- **config:** the new defaults are asserted.
- `ply ls` shows the clients line only when more than one client is
  attached (a unit test on the formatter).
- `cargo test` across the workspace, clippy `-D warnings` and fmt are
  clean.

## Measurement

Tests only. Seeing it on screen waits for the install. **Noise:** never
run a bare `ply`. Scratch tests set `XDG_RUNTIME_DIR` and `PLY_STATE_DIR`.
Never touch plyd (pid 47053) or its socket. Check `ps` at the end for
stray plyd.

## Builder brief

Implement Design 1-5 in worktree `~/source/rust/kw-ply` (branch
`ply-3.13.0`), product `products/ply`. Leave it uncommitted. Read
`products/ply/CLAUDE.md` first and follow it.

**Rules:**
- Never run a bare `ply` or `plyd`.
- Any test that spawns a daemon sets `XDG_RUNTIME_DIR` and
  `PLY_STATE_DIR` to scratch folders.
- Never kill ply PIDs. The user's plyd is 47053.

**Gates:** the workspace's `cargo test`, clippy `-D warnings` and fmt, plus
any repo test scripts that CLAUDE.md requires.

**Report:**
- the files changed;
- the gates, with counts;
- each test above, by name;
- a `ps` check showing no stray plyd.
