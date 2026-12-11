# The which-key sheet

A portable description of plyterm's key-discovery popup, written so
another project (kludge, first) can build the same thing. Section 1 is
the behaviour, independent of toolkit. Section 2 is the shape of the
implementation. Section 3 points at plyterm's code. Section 4 maps it
onto kludge. Read all of section 1 before writing anything: most of
the value is in the rules, not the drawing.

The model is doom-emacs's which-key popup. If a decision here is not
covered, do what doom does.

**Since plyterm 3.24.0 the sheet is one row** (`crates/ply-gui/src/hint.rs`).
The clock (1.3) and the levels (1.2) are unchanged; the content and
layout (1.4, 1.5) are replaced: a level is topics of `key word` entries
(Kludge's `(key, short, full)` shape, `help::HereKey`); the row shows
the whole level when it fits, else an index page (the prefixes, `p
+panes`, and the topic names) and then pages of topics, the row ending
`… Tab more (1/4)  ? all keys`. `Tab` / `⇧Tab` page where the level
leaves them free, `?` opens the full help on the level's own group.
`hint::pages(level, width)` is the fitter: it never wraps and never
cuts an entry. Read sections 1.4 and 1.5 below as the history.

## 1. Behaviour

### 1.1 What it is

When a **prefix is pending** — the user has pressed the first key of a
multi-key chord and the program is waiting for the next — a sheet
opens over the bottom of the screen listing every key that means
something from here, with what it does. Each further key walks one
level deeper and the sheet follows; the chord completing, or Esc,
closes it.

It replaces any always-on bar of chords. A bar costs a row all day,
reflows whatever is under it when toggled, and at the top level tries
to list everything on one line and clips most of it. A which-key sheet
costs nothing until a prefix is pending, and then shows only what is
reachable from that prefix.

It does **not** replace the fuzzy help modal (`⌘?` in plyterm, `?` in
kludge). They answer different questions. Help answers "I know what I
want, not where it is." The sheet answers "I know the noun, not the
letter." Keep both.

### 1.2 Levels

A level is one node of the chord tree.

- **Top level**: the prefix key itself is down and nothing has
  followed it. In plyterm this is ⌘ held alone (⌘ is the prefix of
  every chord). In a leader-key design it is the state after
  `<leader>` was pressed.
- **Group level**: after a key that opens a group (`⌘p` → panes,
  `<leader> g` → git). Shows that group's keys.
- **Sticky level**: a mode whose keys repeat until Esc / Enter
  (plyterm's resize and move). The sheet stays up the whole time,
  because the keys repeating is exactly what it should say.
- **Built-in modes** with their own key lists that are not in the
  keymap (copy mode, incremental search, a destructive-action
  confirm). They get the same sheet, with their own rows.

### 1.3 The clock

- A pending prefix **arms** an idle clock. When it runs out the sheet
  opens. Default 300 ms; a config knob (`which_key_delay_ms`), and 0
  means at once.
- **Every key restarts the clock** while the sheet is closed. So
  `⌘t n` typed at speed never sees the sheet, and a pause at any level
  brings up *that* level's sheet, not the previous one.
- Once **open, the sheet stays open** while the user walks deeper.
  Arming an open sheet is a no-op; only its content changes.
- The prefix **resolving closes it**: a chord that does something, Esc,
  Enter, or (top level only) the prefix key released with nothing
  pressed. Also close on window focus loss — the release event never
  arrives after ⌘-tab.
- Some levels **pin** instead of arming, meaning they open at once and
  ignore the clock: any level whose title row carries something the
  user must see immediately (the search query, a confirm warning).
- An explicit action (`⌘.` / palette word `keys`) **pins** the current
  level's sheet and holds it until a key resolves it; Esc closes a
  pinned top-level sheet without reaching the program underneath.
  Pressing the action again while pinned closes it.
- **Copy-mode exception**: modes where the user navigates content show
  the sheet once on entry and drop it on the first key, or it would
  sit over the rows the cursor is heading for.

### 1.4 Content

- One row per **distinct action**, in plyterm's case collapsed the way
  the help modal already collapses: aliases for the same action fold
  into one row showing the first chord; `tab 1` … `tab 9` fold into
  `1-9 → tab 1-9`.
- A key that opens another level is a **prefix row**, spelled doom's
  way: `p → +panes`, `r → +resize`. Drawn in its own colour.
- Keys are shown **relative to the level**. At the top level with ⌘
  held, `⌘d` shows as `D`, because ⌘ is already under the finger.
  Inside a group the keys are single letters anyway. A chord that
  still carries a modifier at that level (`Ctrl+P` in plyterm's zellij
  preset) keeps it.
- Rows are **alphabetised** (`which-key-key-order-alpha`): plain keys
  first, by letter, lowercase before its shifted twin (`p` before `P`);
  then named keys (`Space`, `←`); then modified chords.
- The chrome keys that leave a level (Esc / Enter → normal) are **not
  rows**. The header says how to leave.

### 1.5 Layout

- A **full-width sheet over the bottom** of the content. It overlays;
  it never reserves rows. In a terminal multiplexer the PTY must not
  resize because a prefix paused; in a TUI the tab under it must not
  relayout.
- **Header row**: the level's title on the left (`⌘`, `⌘P  panes`,
  `⌘P R  resize`, `search: foo  (2/9)`, or the confirm warning), the
  way out on the right, dim (`Esc  back`, `release ⌘  close`,
  `Esc  cancel`). Title truncates with `…` before it collides with the
  footer.
- **Body**: `key → desc` cells in columns, filled **top to bottom then
  left to right** (doom's order, so the alphabet reads down a column).
  Keys right-aligned to the widest key in the level; descriptions
  padded to the widest description (capped, `…` if longer); a fixed
  gap between columns; as many columns as fit the width. Rows = ceil(n
  / columns), capped at half the screen height.
- **Colours**: key in the accent, arrow dim, description in the
  normal foreground, prefix descriptions in a second accent (plyterm
  uses bright magenta). Title in the accent, bold.
- Whatever is under the sheet must not bleed through: clip the
  content's text and cursor to the sheet's top edge, or clear the
  region before drawing.

### 1.6 What moves when the bar goes

Anything the old bar was the home for needs a new one. In plyterm that
was: the active mode's name (already on the title strip), transient
daemon notices (now on the title strip for six seconds), the search
query and match count (now the sheet's title row), the confirm
warning (same). Audit before deleting.

## 2. Shape of the implementation

Three pieces, deliberately separate:

1. **The clock** — a tiny pure state machine, unit-tested with a fake
   `now`:

   ```
   WhichKey { delay, due: Option<Instant>, visible, pinned }
   arm(now)   visible ? no-op : (delay == 0 ? visible = true : due = now + delay)
   clear()    due = None; visible = false; pinned = false
   pin()      due = None; visible = true;  pinned = true
   tick(now)  due <= now ? (due = None; visible = true; return opened)
   due()      when the event loop must wake next
   ```

   Tests worth having: opens at the delay and not before; a fast chord
   (arm then clear) never opens; arming again while pending restarts,
   arming while open keeps it open with no clock; zero delay opens at
   once; pin holds and arm does not unpin; clear unpins.

2. **The level and its rows** — a function of the keymap plus the
   current mode, computed at draw time, never stored:
   `which_key(level) -> Vec<{ key, desc, prefix }>` sorted per 1.4, and
   `mode_path(level) -> Vec<chord>` for the breadcrumb (shallowest
   chord that reaches the level; search the top level, then one level
   of groups). Tests: ⌘ stripped at the top level, prefixes flagged and
   spelled `+name`, sort order, chrome keys absent, breadcrumb for a
   nested level, every preset the project ships.

3. **Wiring** — where the level changes are noticed. The robust
   pattern is to wrap the key handler: compute `level_before`, run the
   real handler, compute `level_after`, then

   ```
   after == Top | Other           → clear
   after in pin-levels            → if changed: pin
   after is a group/sticky level  → if changed: arm(now)
   after == Copy                  → if changed: arm(now) else clear
   ```

   plus: the prefix key going down alone arms; going up alone (no key
   in between) clears; focus loss clears; the event loop asks
   `due()` for its next wake-up and calls `tick(now)` on wake.

Then the draw: layout from the rows and the screen size, header +
body text, clip the content under it.

## 3. plyterm's implementation (reference)

Commit `d722af4` (`keys: which-key sheet replaces the hint bar`) is
the whole change; read its diff before reading the files.

- `crates/ply-gui/src/whichkey.rs` — the clock and its tests. Copy
  this as is.
- `crates/ply-gui/src/keymap.rs` — `which_key`, `mode_path`,
  `sort_key`, `WhichKeyEntry`, and the shared `entries` walk behind
  both the sheet and the help modal; tests
  `which_key_top_level_drops_cmd_and_marks_prefixes` and
  `which_key_mode_level_keeps_prefix_and_path`.
- `crates/ply-gui/src/app.rs` — `WkLevel`, `handle_key` (the wrapper)
  and `which_key_level`; the `ModifiersChanged` arm for ⌘ held alone;
  `Focused(false)`; the wake-up in `about_to_wait`; the overlay build
  in the frame (search for `which_key_overlay`); `builtin_mode_keys`
  for copy / search / confirm; `Action::WhichKey`.
- `crates/ply-gui/src/render.rs` — `WhichKeyOverlay`, `WhichKeyItem`,
  `which_key_layout` (the column packing), the `Which-key sheet` draw
  block, and `clip_bottom` threaded through pane rows, stack bars and
  the cursor.
- `crates/ply-config/src/lib.rs` — `which_key_delay_ms` under `[keys]`.
- Docs touched: README, `docs/USER_GUIDE.md`, `docs/UPGRADING.md`,
  `docs/ARCHITECTURE.md`, `CHANGELOG.md`, the help modal's recipe chips.

## 4. Applying this to kludge

kludge is a Ratatui TUI with `<leader>` (space) as the global chord
prefix, per-tab key tables, a `?` fuzzy help modal, and a rule that
there is no hint bar. All of that stays. The mapping:

- **Top level = `<leader>` pending.** A TUI cannot see a modifier
  held alone, so there is no ⌘-hold equivalent; the leader press *is*
  the arm. Pressing `<leader>` arms the clock; the next key either
  resolves (clear) or opens a group (arm again). The tab that owns
  the leader (`resolve_leader` in `kludge-core/src/app.rs`, the
  editor's `leader_pending`) is where `level_before` / `level_after`
  are read. Where a tab reserves the bare key (Files' `Space`), that
  tab's alias prefix (`\`, `` ` ``) is the one that arms.
- **Rows come from the same tables that feed `?`.** `Tab::hints()`
  and the global table already know key → action; add a
  `which_key(level)` view over them with the prefix flag and the
  sort from 1.4. Global rows and the active tab's rows appear on the
  same sheet, tab rows first.
- **Pin-levels**: anything with a live query in its title (the
  editor's `/` search, an ex `:` prompt if it is not already a full
  line) and any destructive confirm.
- **Drawing**: on the bottom of the frame, `Clear` the rect then a
  `Paragraph` with `Line`s of styled `Span`s, height = 1 + rows, above
  the chat / status rows and never inside them. Draw last so it is on
  top. Nothing under it relayouts: the tab is rendered at full size
  and the sheet is painted over it.
- **The clock** needs a wake-up: kludge's event loop already polls
  with a timeout; take `min(timeout, due - now)` and call `tick(now)`
  each iteration. Port `whichkey.rs` unchanged and its tests with it.
- **Config**: `which_key_delay_ms` next to `leader` in `[editor]`, or
  wherever the leader is configured, same default and same zero
  meaning.
- **Tests**: per kludge's own rule, do not black-box this through a
  pty. Unit-test the clock, the row builder, and the level
  transitions as pure functions; one pty smoke check at most.
- **Docs**: the "There is no hint bar" paragraph in `CLAUDE.md` and
  README stays true and gains one sentence about the sheet; `?` is
  unchanged.

What to leave out: the ⌘-hold top level (no held modifier in a TUI)
and plyterm's PTY-resize concern (kludge has no PTY under the sheet,
only the tab's own layout — which must still not shift).
