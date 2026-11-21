# Which-key sheet

## Goal

When a chord prefix is pending — `<leader>` in the shell, or one of the
editor's `<leader> w` / `D` / `t` groups — a sheet opens over the bottom
of the tab after a short idle delay listing every key that means
something from here. It replaces nothing (kludge has no hint bar) and
does not touch the `?` modal. Spec: `docs/plans/which-key-spec.md`; model: doom's
which-key; reference: plyterm commit `d722af4`.

## Design

- **The clock is ported verbatim** from plyterm's
  `crates/ply-gui/src/whichkey.rs` (`WhichKey { delay, due, visible,
  pinned }` with `arm / clear / pin / tick / due`) into
  `crates/kludge-core/src/whichkey.rs`, tests included. *Reason:* it is
  already a pure state machine with the exact semantics the spec asks
  for; rewriting it would only add drift.
- **The shell owns one clock; tabs only report their level.** New on
  `Tab` (in `kludge-tab-api`): `fn which_key(&self) ->
  Option<WhichKeySheet>`, default `None`. The shell reads it after every
  key event, and the shell's own `leader_pending` is the top level for
  tabs that don't capture input. *Reason:* the editor captures input
  and owns `<leader>` in normal mode, so its pending state is invisible
  to the shell; a report hook is the smallest surface that covers both
  owners, and keeps the clock and the wake-up in one place.
- **Rows come from a canonical per-tab chord tree, not from `?`'s
  tables.** The editor's help strings spell chords inconsistently
  (`<leader> h/j/k/l`, `<leader> o · <leader> D p`, paragraph-length
  descriptions), so parsing them is fragile. Each tab that has chords
  declares `&'static [(&str chord, &str short_desc)]` with
  whitespace-separated tokens (`"D b"`, `"w n"`, `"1-9"`) and a group
  name table (`("D", "debug")`). A pure `which_key_rows(tree, groups,
  path)` in `kludge-tab-api` produces the level's rows: direct children
  become action rows, deeper chords collapse into one `+name` prefix
  row. *Reason:* rows must be exact and testable; `?` is left as is per
  the spec.
- **Level identity is a path string** (`"leader"`, `"leader/D"`) on the
  sheet, compared before/after each key. Transition is a pure function
  `wk_transition(before: Option<&str>, after: Option<&WhichKeySheet>) ->
  WkOp { Clear | Arm | Pin | Keep }`: `None → Clear`; changed and
  `sheet.pin → Pin`; changed → `Arm`; unchanged → `Keep`. *Reason:* same
  wrapper pattern as plyterm's `handle_key`, testable without a pty
  (CLAUDE.md's keychord rule).
- **Speculative leader + sheet:** a lone `Space` on Files/HTTP arms the
  shell level; if the user pauses, the sheet shows `c` / `s` and the
  footer says `Esc  cancel · any other key  replays Space`. When the
  sheet is **visible** and the shell level is pending, `Esc` clears the
  pending leader *without* replaying it and is consumed; when the sheet
  is not visible (fast typing) `Esc` keeps today's replay behaviour.
  *Reason:* the spec wants Esc to close a sheet without reaching the
  program underneath; before the sheet is visible nothing has changed
  for the user, so nothing changes.
- **Pin levels exist in the API but ship no producer.** `WhichKeySheet
  { pin: bool }` is honoured by the transition; the editor's `/` search
  is inside edtui and draws its own prompt, and `:` is already a full
  line. *Reason:* keep the surface honest — wire the mechanism, don't
  invent a level to use it.
- **Explicit pin action:** palette word `keys` (and `Action::WhichKey`
  for `keymaps.toml`) pins the current level's sheet — at the shell top
  level with nothing pending it pins the `<leader>` sheet. Esc closes a
  pinned sheet; `keys` again while pinned closes it.
- **Drawing:** in `App::render`, after the tab body and chat/terminal,
  before help / process / palette. Rect = bottom of the tab-body chunk
  (`chunks[1]`), height `1 + rows`, rows capped at half the body height.
  `Clear` the rect, then a `Paragraph` of styled spans. Header: title
  left in the accent, bold; footer right, dim. Body: cells filled top to
  bottom then left to right; key right-aligned to widest key (clamp
  1..10), desc padded to widest desc (cap 36, `…`), column gap 2, as
  many columns as fit. Key in `Color::Cyan`, `→` `DarkGray`, desc
  default fg, prefix desc `Color::Magenta`. The tab under it is
  rendered at full size first; nothing relayouts. *Reason:* spec 1.5 /
  section 4; the maximized chat/terminal branch draws no sheet (no tab
  body there).
- **Wake-up:** `App::run` polls with `Duration::from_millis(100)`;
  becomes `min(100ms, due - now)` when `which_key.due()` is `Some`.
  After the poll, `if which_key.tick(now) { last_change = now }` so the
  settle-window renderer draws the opened sheet. Every `Arm`/`Pin`/
  `Clear` that changes visibility also bumps `last_change`. *Reason:*
  the conditional-render rule — no extra wakeups when nothing is
  pending, no missed frame when the clock fires.
- **Config:** `[editor] which_key_delay_ms = 300` next to `leader`;
  `0` opens at once; negative → warn + default. Read once into
  `App::new`.
- **Focus loss** is out of scope: crossterm focus events aren't enabled
  and the daemon client doesn't forward them; a TUI leader has no
  release event either way, so the next key resolves it.
- **Docs:** the "There is no hint bar" paragraphs in `CLAUDE.md` and
  `README.md` gain one sentence about the sheet. The stale "Every tab
  that binds a bare key the shell uses as a chord prefix must override
  `Tab::reserves_key`" rule in `CLAUDE.md` (and the "One exception: a
  tab can claim the prefix key via `Tab::reserves_key`" paragraph) are
  corrected: `reserves_key` was removed in v3.0 when the leader became
  speculative — replace with the speculative-leader rule ("the shell
  waits for the second key and replays the leader if no chord follows;
  tabs bind the bare key normally").

## Files

- `crates/kludge-core/src/whichkey.rs` — new; verbatim port + tests.
- `crates/kludge-core/src/app.rs` — `which_key: WhichKey` on `App`;
  `which_key_level()`; key-event wrapper (before/after + `wk_transition`);
  Esc-while-visible rule in the leader block; `render_which_key`;
  wake-up in `run`; palette entry `keys`; module decl.
- `crates/kludge-core/src/keymaps.rs` — `Action::WhichKey` for
  `keymaps.toml` (name `which_key.pin`).
- `crates/kludge-tab-api/src/lib.rs` (or new `whichkey.rs` submodule) —
  `WhichKeyEntry`, `WhichKeySheet`, `Tab::which_key`, `which_key_rows`,
  `sort_key`, `wk_transition`, `which_key_layout` (pure column packing),
  tests.
- `crates/kludge-tab-editor/src/lib.rs` — `LEADER_TREE` / `LEADER_GROUPS`
  statics; `Tab::which_key` impl reading `leader_pending` /
  `leader_w_pending` / `leader_d_pending` / `leader_t_pending`; tests.
- `crates/kludge-config/src/lib.rs` — `EditorConfig::which_key_delay_ms`,
  parse, `DEFAULT_TOML`.
- `CLAUDE.md`, `README.md`, `CHANGELOG.md`,
  `crates/kludge-tab-api/CLAUDE.md`, `crates/kludge-core/CLAUDE.md`.

## Tests that must pass

- `cargo test --workspace` green; `cargo check --no-default-features -p
  kludge-core` green.
- `kludge-core::whichkey` — the four ported tests unchanged.
- `kludge-tab-api` `which_key_rows`:
  - top level of a tree with `"c"`, `"D b"`, `"D c"`, `"w n"`, `"1-9"`
    yields rows `1-9`, `c`, `D → +debug` (prefix), `w → +workspace`
    (prefix), in that order (plain keys alphabetical, lowercase before
    shifted twin, `1-9` folded).
  - path `["D"]` yields `b`, `c` as action rows; no `Esc`/`Enter` rows.
  - a group with no name entry falls back to `+<key>`.
- `kludge-tab-api` `wk_transition`: `(_, None) → Clear`;
  `(None, Some(leader)) → Arm`; `(Some("leader"), Some("leader/D")) →
  Arm`; `(Some("leader/D"), Some("leader/D")) → Keep`; `(_, Some(pin
  sheet, changed)) → Pin`.
- `kludge-tab-api` `which_key_layout`: 30 rows in 80 cols with key_w 3,
  desc_w 20 → 3 columns × 10 rows; 3 rows never exceed 1 column when
  n=3 and width allows 3; rows capped at `height/2`.
- `kludge-core::app` `resolve_leader` tests still pass; new test: Esc
  with `leader_pending && which_key.visible()` yields the new
  `CancelLeader` outcome, and with the sheet hidden yields
  `ReplayLeaderThenKey` as today (extend `resolve_leader` with a
  `sheet_visible: bool` parameter — keep it pure).
- `kludge-tab-editor`: `which_key()` is `None` at rest; `Some(level
  "leader")` with `leader_pending`, containing rows for `c`, `s`, `i`,
  `D → +debug`, `w → +workspace`, `t → +test`, `1-9`, `h/j/k/l`;
  `Some("leader/D")` with `leader_d_pending` containing `b`; the level
  returns to `None` after the chord resolves.
- `kludge-config`: `which_key_delay_ms` defaults to 300, parses `0`,
  rejects `-1` with the default.

## Measurement

- Idle: with nothing pending, `which_key.due()` is `None` and the poll
  timeout stays 100 ms — assert in a unit test on the timeout helper
  (`poll_timeout(base, due, now)`), and confirm with the `~` popup that
  idle CPU is unchanged from `main` (three attached clients, big file
  open, 60 s).
- Behaviour, by hand in `cargo run --standalone` (build first):
  `Space` → pause → sheet with `c`, `s` appears after ~300 ms; `Space c`
  typed fast → chat toggles, no flash; on the Files tab `Space` then `j`
  → mark toggles and cursor moves, sheet never shown; `Space`, wait,
  `Esc` → sheet closes, nothing marked. In the editor: `Space`, wait →
  full leader sheet; `D` → sheet changes to the debug level immediately
  (stays open); `b` → closes, breakpoint toggles.
- Noise to hold constant: chat collapsed, terminal hidden, no LSP
  running (LSP diagnostics bump `last_change` on their own).

## Builder brief

You are implementing the which-key sheet in the kludge workspace at
`/Users/vgupta/source/rust/kludge`. Read `docs/plans/which-key-spec.md` section 1
fully first, then the Design section above; where they differ, this
plan wins. Do not implement pin producers, focus-loss handling, or any
change to the `?` help modal.

1. **Port the clock.** `git -C ~/source/rust/plyterm show
   HEAD:crates/ply-gui/src/whichkey.rs > crates/kludge-core/src/whichkey.rs`.
   Keep the code and the four tests unchanged apart from the module doc
   (replace ⌘ wording with `<leader>`). Declare the module where
   `app.rs`'s siblings are declared.

2. **API in `kludge-tab-api`.** Add:
   ```rust
   pub struct WhichKeyEntry { pub key: String, pub desc: String, pub prefix: bool }
   pub struct WhichKeySheet { pub level: String, pub title: String, pub footer: String, pub entries: Vec<WhichKeyEntry>, pub pin: bool }
   pub fn which_key_rows(tree: &[(&str, &str)], groups: &[(&str, &str)], path: &[&str]) -> Vec<WhichKeyEntry>
   pub enum WkOp { Clear, Arm, Pin, Keep }
   pub fn wk_transition(before: Option<&str>, after: Option<&WhichKeySheet>) -> WkOp
   pub struct WkLayout { pub key_w: usize, pub desc_w: usize, pub ncols: usize, pub nrows: usize }
   pub fn which_key_layout(entries: &[WhichKeyEntry], width: u16, max_rows: usize) -> WkLayout
   ```
   and `fn which_key(&self) -> Option<WhichKeySheet> { None }` on `Tab`.
   `which_key_rows`: split each chord on whitespace; keep chords whose
   leading tokens equal `path`; the next token is the row key; if
   tokens remain, emit one prefix row per distinct key with desc
   `+<group name>` (lookup `groups` by the full prefix path joined with
   spaces, e.g. `"D"`; fall back to `+<key>`); dedupe; sort with a port
   of plyterm's `sort_key` (`crates/ply-gui/src/keymap.rs`) adjusted for
   kludge's spellings: plain = single char or ends with `-9` or
   contains `/` (`h/j/k/l`); named = `Tab`, `Enter`, `Space`, arrows;
   modified = starts with `Ctrl+`, `Alt+`, `S-`. Layout: port
   `which_key_layout` from plyterm's `render.rs` to cell units: `key_w`
   clamp 1..10, `desc_w` clamp to what fits and min(36), col_w = key_w +
   3 + desc_w + 2, `ncols = (width / col_w).clamp(1, n)`, `nrows =
   n.div_ceil(ncols).clamp(1, max_rows)`.

3. **Editor.** In `crates/kludge-tab-editor/src/lib.rs` add
   `const LEADER_TREE: &[(&str, &str)]` covering every chord
   `handle_leader_key` (≈ lines 2695–2831) handles — `c`, `s`, `i`, `e`,
   `z`, `d`, `a`, `n`, `p`, `Tab`, `1-9`, `h/j/k/l`, `w n`, `w p`,
   `t s`, and every `D <key>` — with descriptions ≤ 28 chars taken from
   the help sections (~lines 2550–2660) shortened; and
   `const LEADER_GROUPS: &[(&str, &str)] = &[("w","workspace"),
   ("D","debug"), ("t","test")]`. Implement `Tab::which_key`: path from
   `leader_d_pending → ["D"]`, `leader_w_pending → ["w"]`,
   `leader_t_pending → ["t"]`, else `leader_pending → []`, else `None`.
   `level` = `"leader"` + `"/" + path.join("/")`; title = `Space` (or
   the configured leader char, spelled `Space` for `' '`) followed by
   the path tokens and the group name, e.g. `Space D  debug`; footer
   `Esc  cancel`; `pin: false`. Add the tests listed above.

4. **Shell.** In `app.rs`: field `which_key: WhichKey` built from
   `config.editor.which_key_delay_ms`. `fn which_key_sheet(&self) ->
   Option<WhichKeySheet>`: `None` if help/palette/process is open; if
   `leader_pending` → shell sheet (level `"leader"`, title `Space`,
   footer `Esc  cancel · other key  replays Space`, entries from
   `which_key_rows(GLOBAL_LEADER_TREE, &[], &[])` with `c → cycle chat`,
   `s → cycle terminal`) — else `tabs[active].which_key()`. Wrap the
   key path of `handle_event`: `let before = self.which_key_sheet()
   .map(|s| s.level)`; run the existing body; `let after =
   self.which_key_sheet()`; apply `wk_transition` (`Clear → clear()`,
   `Arm → arm(Instant::now())`, `Pin → pin()`, `Keep → nothing`); if
   visibility changed, mark a redraw (`last_change` lives in `run`, so
   have `handle_event` return a bool or set a `self.redraw` flag that
   `run` folds into `last_change`). Extend `resolve_leader` with
   `sheet_visible: bool` and a `LeaderOutcome::CancelLeader` for `Esc`
   when `pending && sheet_visible`; handle it by clearing
   `leader_pending` and returning without replay. Palette: add `keys`
   → `which_key.pin()` if a sheet exists, else pin the shell sheet by
   setting `leader_pending = true` then `pin()`; while pinned, `keys`
   again or `Esc` → `clear()` (and `leader_pending = false`).
   `Action::WhichKey` in `keymaps.rs` maps to the same.

5. **Wake-up.** In `App::run`: `let timeout = match
   self.which_key.due() { Some(d) => d.saturating_duration_since(now)
   .min(Duration::from_millis(100)), None => Duration::from_millis(100)
   }` (extract as `fn poll_timeout(base: Duration, due:
   Option<Instant>, now: Instant) -> Duration` and unit-test it); after
   `next_event`, `if self.which_key.tick(Instant::now()) { last_change =
   Instant::now(); }`.

6. **Render.** `fn render_which_key(&self, frame, body: Rect)` called in
   `render` after the chat/terminal pane and before `help`, only in the
   non-maximized branch, only when `which_key.visible()` and a sheet
   exists. `max_rows = (body.height / 2).max(1)`; `WkLayout` from the
   API; rect = bottom `1 + nrows` rows of `body`; `frame.render_widget
   (Clear, rect)`; header line = title (Cyan, bold) + padding + footer
   (DarkGray) right-aligned, title truncated with `…` before it meets
   the footer; body lines built column-major: entry index `i` sits at
   column `i / nrows`, row `i % nrows`; each cell = key right-aligned in
   `key_w` (Cyan) + ` → ` (DarkGray) + desc padded to `desc_w` (prefix
   ? Magenta : default) + 2 spaces gap. Put the header/body assembly in
   a pure `fn which_key_lines(sheet, layout, width) -> Vec<Line>` and
   test the column-major placement and the truncation.

7. **Config.** `EditorConfig { which_key_delay_ms: u64 }` default 300;
   parse non-negative integers, warn otherwise; add to `DEFAULT_TOML`
   under `[editor]` with a two-line comment (what it is, `0` = at once).

8. **Docs.** As listed under Design → Docs. In `CLAUDE.md` also fix the
   stale `reserves_key` rule and paragraph. Add a `CHANGELOG.md` entry
   under Unreleased.

Gates: `cargo build`, `cargo test --workspace`, `cargo check
--no-default-features -p kludge-core`, `cargo clippy --workspace` with
no new warnings. Then run `cargo run -- --standalone` once and perform
the Measurement checks by hand; record what you saw.

Report back: the files you touched with line counts, the test names
you added and the `cargo test` summary line, the clippy result, and
the by-hand observations — including anything that did not behave as
the plan says. Do not commit.
