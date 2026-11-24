# Tatami: tiles never overlap (Tatami 1.5.0)

## Goal

The user, 2026-11-24: "tatami sometimes does not tile correctly. it will
overlap". At work the layout is Outlook as master, with Teams over Zoom in
the stack, on a wide monitor. Asked what extra windows should do (a Teams
meeting or pop-out, a Zoom meeting window, an Outlook compose window):
"all of them should follow dwm tiling with a keybind to float". Alt+t
already floats a window, so they stay tiles. Tatami must keep them from
overlapping.

## Design

Causes found (read-only investigation, reactor.rs and layout.rs at
1.4.0), with the fix for each:

1. **Rows overlap instead of shrinking the neighbours** (`layout.rs`
   `tile_spans` 106-165, `place_row` 333-366). Fix: water-fill. Children
   with a known minimum get it. The rest share what is left in their weight
   ratios, each down to its own minimum. Children overlap only if the
   minimums alone exceed the space; spread that evenly and stay on screen,
   as today. "A resize always wins" (CHANGELOG 642-657) is kept: a child
   the user resized keeps its weight-derived size first, and only the
   default-weight children give way.
2. **The master split** (`layout.rs` 207-231). If master minimum plus
   stack minimum exceeds the width, split the shortfall in proportion and
   overlap only then. Today the stack gets what is left, even below its
   minimum.
3. **False minimums from slow apps** (`verify_frames` 3780-3929: the
   `clamped` early stop at 3808-3812 compares against the live
   `m.w.frame`, which a position-only echo has already changed).
   - Record the frame from before the write in the transaction (`FrameTx`)
     and compare against that.
   - Add a last, late check (about 800 ms) before declaring a minimum.
   - A position-only mismatch never marks a window stubborn.
4. **A stubborn window's dropped writes are never retried**
   (`request_frame` 3683-3742 skips the transaction; `expected` is never
   cleared; `expire_stubborn` 3761-3776). Fix:
   - always verify once, even for a stubborn window;
   - clear `expected` on expiry;
   - make `satisfied()`'s stubborn branch (394-404) compare per dimension.
5. **Drift with no event** (`sweep_misplaced` 2803-2847 only checks
   hidden versus shown). The sweep also re-lays out any tile whose frame
   from the window server is off its `expected` slot by more than
   `MATCH_EPS`, but only when no transaction or drag is pending. Keep the
   sweep's existing cadence.
6. **Tiles swap when an app resizes itself** (`settle_drag` 2559-2612,
   2600-2610). Swap only for a real user drag, with the mouse button down
   during the change (`NSEvent.pressedMouseButtons` in the platform crate,
   behind the trait so the fake can model it). An app's own resize is
   simply laid out again.
7. **Launch-time errors give up after about 7.5 s** (3851-3859). After
   giving up, try again on the window's next frame or focus event, and on
   the sweep, so a window that becomes ready later lands in its slot.
8. **Logs:** "refuses its frame" and similar WARNs are trimmed within an
   hour (`logtrim.rs`). Keep WARN lines for 24 h like errors, so the next
   overlap at work leaves evidence.
9. **Docs:** USER_GUIDE "overlap is expected" (442-451), README 157-158,
   ARCHITECTURE 238-244 (which describes water-fill, so it becomes true
   again), 290-300 and 591-595, plus CHANGELOG. Version 1.5.0.

## Files

`crates/tatami-core/src/{layout.rs, reactor.rs, reactor/tests.rs,
fake.rs}`, `crates/tatami-platform/src/{lib.rs or a new input.rs}`,
`crates/tatamid/src/logtrim.rs`, docs, `Cargo.toml`/`Cargo.lock`,
`klug.toml` (pin v1.5.0).

## Tests that must pass

- `layout.rs`: a row of three with one child at a minimum above its share,
  where the others shrink and nothing overlaps. Minimums that cannot all
  fit overlap evenly and stay on screen (the existing test, kept). Master
  plus stack minimums above the width are split in proportion. A resized
  child keeps its size first. Rounding leaves no gap.
- **fake.rs gains a delayed-apply behaviour:** the position applies
  immediately and the size after N ms. A test fails before the fix (a false
  minimum, then overlap) and passes after it (lands, no stubborn mark).
- A stubborn window whose write is dropped is rewritten (the test fails
  before the fix).
- An app shrinks its own window with no frame event, and the sweep puts it
  back.
- An app self-resize over a neighbour without the mouse down does not
  swap. A user drag with the mouse down still swaps.
- A launch-error window that becomes ready later lands in its slot.
- The existing tests that pinned overlap-as-design are updated to the new
  rule (`min_size_window_retries_then_its_slot_grows_to_fit`,
  `a_minimum_above_its_share_overlaps_instead_of_shrinking_the_others`).
  Everything else passes unchanged.
- `cargo test`, `cargo clippy --all-targets -- -D warnings`, and fmt are
  clean.

## Measurement

Fake-platform tests are the measure. Nothing here can be seen on the user's
screens until it is installed. **Noise:** never start a tatamid, and never
talk to the user's tatamid (pid 64969) or its socket.

## Builder brief

Implement Design 1-9 in worktree `~/source/rust/kw-tatami` (branch
`tatami-1.5.0`), product `products/tatami`. Leave it uncommitted.

**Rules:**
- No tatamid or tatami binaries; tests use the fake platform only.
- Don't touch the user's tatamid (pid 64969), its socket or
  `~/.klugutils/data/tatami`.
- Never run a bare `ply`, and never kill a process you didn't start.

**Gates:** `cargo test`, clippy `-D warnings` and fmt.

**Report:**
- the files changed;
- the gates, with counts;
- each tests-that-must-pass item, with its test name;
- anything you changed from the plan, and why.
