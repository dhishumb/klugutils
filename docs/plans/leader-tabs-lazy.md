# No top bar: leader-letter tab navigation, lazily built tabs

## Goal

The top tab bar goes away. Tabs are reached by `<leader>` + a mnemonic
letter (`e` editor, `g` git, `h` http, `c` cloud, `n` notes, `s`
settings, `f` files), and a tab is constructed only the first time it
is visited, so a session loads only what it uses.

## Design

- **Chords** (shell `GLOBAL_LEADER_TREE` and the editor's tree, via
  the uniform `Leader`): `<leader> e` Editor, `g` Git, `h` HTTP, `c`
  Cloud, `n` Notes, `s` Settings, `f` Files. These letters collide
  with today's `c` (chat cycle), `s` (terminal cycle), `f` (search
  Files) and `n`? - resolve by moving the old ones: chat cycle ->
  `<leader> \`` ... no: keep them discoverable: chat cycle `<leader> ,`,
  terminal cycle `<leader> .`, search Files `<leader> /` stays Text and
  `<leader> ;` is Files search (F3 unchanged), profile picker `p` / `P`
  unchanged, `i` focus chat unchanged, digits unchanged (`<leader> 1..9`
  by configured order). Update `GLOBAL_KEYS`, which-key rows, the `?`
  modal, every guide. The old `\` / `` ` `` bare aliases for chat /
  terminal stay.
- **Lazy tabs.** `App::new_session` registers **constructors**
  (`name -> Box<dyn FnOnce(&Services, &SessionCtx) -> Box<dyn Tab>>`)
  in the configured order and builds only the first tab (the one the
  session starts on, or the restored active tab). `activate` /
  `activate_named` / role routing build a tab on first use; the `roles`
  map is derived from the constructor list (each constructor declares
  its `TabRole` and `claims_*` statically through a small `TabSpec`),
  so `OpenInEditorTab` etc. work before the tab exists. `Tab::poll`,
  `checkpoint`, `config_changed`, `profile_changed`, `shed_caches` run
  over built tabs only; a tab built later gets `config_changed` /
  `profile_changed` once at construction with the current values.
  Session restore builds the restored tab. `kludge server status`
  prints built tabs per session.
- **No tab bar.** The row is given back to the tab body. What it
  carried moves: the tab's name and the profile appear in the
  which-key sheet title and the `?` Here title; a one-line **status
  row at the very bottom** of the window (below chat / terminal when
  shown) keeps `profile:<name>` and the active tab name right-aligned
  and the tab's status message left - the row that today's tabs print
  their status into stays theirs; this is the shell's. `[ui] tab_bar =
  false` default; `true` restores the old bar for anyone who wants it.
- Per-session everything (which tabs are built is per session).

## Files

`crates/kludge-core/src/app.rs` (constructors, `TabSpec`, activate,
render), `crates/kludge-tab-api/src/{leader.rs, lib.rs (TabSpec)}`,
`crates/kludge-tab-editor/src/lib.rs` (leader tree), `crates/kludge-config`
(`tab_bar`), root `CLAUDE.md` (layout diagram, key table), crate guides,
`docs/guides/keybindings.md`, `CHANGELOG.md`.

## Tests that must pass

1. Each letter chord activates its tab from every tab, including from
   the editor with a buffer open and from input-capturing tabs at
   rest; the moved chords (`,` `.` `;`) do what the old ones did.
2. Only the starting tab is built at session start; `<leader> g`
   builds Git; `OpenInEditorTab` from Files builds the editor on
   demand; `config_changed` / `profile_changed` reach a tab built
   later; checkpoint runs over built tabs only; restore builds the
   restored tab.
3. The tab bar is gone (glyph guard screens updated; the body is one
   row taller); the bottom status row shows `profile:<name>` and the
   tab name; `[ui] tab_bar = true` brings the bar back.
4. `?` lists every chord; which-key rows; `cargo test --workspace`;
   slim build.

## Measurement

Session start builds one tab: `kludge server status` thread / memory
after attach at least 30% below v3.31 for a fresh session
(`diet_tests` numbers before / after).

## Builder brief

Implement in your worktree on branch `leader-tabs-lazy`; one commit at
the end with the trailer `Co-Authored-By: Claude Fable 5.1
<noreply@anthropic.com>`. Read `CLAUDE.md` (Global keybindings, the
uniform leader, tab registration), `crates/kludge-core/CLAUDE.md`,
`crates/kludge-tab-api/CLAUDE.md`, this plan. No `cargo fmt --all`, no
`git stash` / `git checkout --` / `git restore` / `git reset`; no live
binary; no Ctrl/Alt; no bare Space; ASCII chrome. Gates: `cargo test
--workspace --no-fail-fast` exits 0, `cargo check --no-default-features
-p kludge-core --tests`. Report: the final chord table (old -> new),
the lazy-build rule, the status row render, the diet numbers, test
counts, deviations, unverified.
