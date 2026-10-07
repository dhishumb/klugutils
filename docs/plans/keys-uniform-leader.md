# Uniform leader chords + no bare-Space bindings + HTTP tree collapsed

## Goal

Day-to-day the keys feel messy: in the HTTP tab `Space` toggles things
and `f` fetches a token while the shell means them as the leader and
search; `<leader> p` in Git pulls instead of opening the profile picker.
Make the leader chords mean the same thing in every tab, keep bare
`Space` for the leader alone, and start the HTTP collection tree
collapsed.

## Design

- **One leader handler for all tabs.** `kludge_tab_api::leader::Leader`
  (pure state machine + which-key rows) owns the global chord table:
  `f` search Files, `/` search Text, `c` chat cycle, `s` terminal cycle,
  `i` focus chat, `p` / `P` profile picker, `?` help, `1`..`9` tab N,
  `w` (editor only: previous pane - moved from `p`). The shell uses it
  for tabs that don't capture input (today's behaviour); **every
  input-capturing tab** (HTTP, Cloud, Notes, Settings, DB, Git review,
  Editor) calls `Leader::feed(key) -> LeaderOutcome { Consumed |
  Global(TabAction) | Replay(leader, key) | Pass }` **before** its own
  key handling whenever no text field / vim insert mode / form is
  focused. `Global` posts the `TabAction` (`OpenSearch(mode)`,
  `CycleChat`, `OpenProfilePicker`, `FocusChat`, `OpenHelp`,
  `ActivateTab(n)`); `Replay` hands the tab a leader keystroke then the
  key (today's speculative rule); `Tab::which_key` is answered by the
  same object so the sheet is uniform. The editor's existing
  `LEADER_TREE` keeps its own chords (splits, DAP, LSP `r` group...) and
  delegates the global ones to `Leader`, so nothing it has changes
  except `p` -> `w`.
- **No tab binds bare `Space`.** Rule in root `CLAUDE.md` (Global
  keybindings) enforced by a test that greps `Char(' ')` bindings in
  `crates/*/src` outside the leader machinery and the vim buffer (where
  Space is a motion). Moves: HTTP `Space` toggles / cycles (preset row,
  grant, header enable, body kind, the six bare-Space bindings) ->
  `t` (toggle / cycle) with `Enter` where it means "choose"; Files
  `Space` mark -> `m` (`M` marks all? only if free); Form toggle /
  choice `Space` -> `t` **and** `Left` / `Right` (keep `y` / `n`);
  Cloud / Settings / Notes any bare Space -> `t`. Here tables, `?`
  modal, which-key, guides updated. `Space` then always arms the
  leader; the which-key sheet shows the global chords in every tab.
- **`f` in HTTP Auth** (fetch token) stays as a plain key - with the
  leader handled first, `<leader> f` is search and bare `f` is fetch,
  which is the vim-like split the user expects. Same for Git `p` (pull)
  vs `<leader> p` (picker).
- **Profile picker on `<leader> p` and `<leader> P`**, everywhere
  (including the editor).
- **HTTP tree starts collapsed**: every collection and folder closed
  when the tab is created; `[http] tree_start = "collapsed" | "open" |
  "remember"` (default collapsed; `remember` persists per collection in
  `http/ui`); `zR` / `zM` open / close all (vim fold vocabulary the tree
  already half uses - check).
- Daemon rules: `Leader` state is per session (lives on the tab / view);
  nothing shared.

## Files

`crates/kludge-tab-api/src/{leader.rs (new), lib.rs, form.rs, whichkey.rs}`,
`crates/kludge-core/src/app.rs` (shell uses `Leader`; `GLOBAL_KEYS`),
`crates/kludge-tab-{http,cloud,notes,settings,db,git,editor,explorer}/src/lib.rs`
(+ http `tree.rs`), `crates/kludge-config` (`tree_start`), root `CLAUDE.md`,
crate guides, `docs/guides/keybindings.md`, `CHANGELOG.md`.

## Tests that must pass

1. `Leader` state machine: each chord yields its `Global`; a non-chord
   key yields `Replay`; `Esc` cancels; digits map to tabs; `p` and `P`
   both -> picker; which-key rows list every chord.
2. In the HTTP tab with the tree focused (no text field): `<leader> f`
   opens search, `<leader> P` the picker, `<leader> 2` activates tab 2,
   `<leader> c` cycles chat; with the URL bar focused the same keys type
   text. Same for Cloud, Notes, Settings, DB, Git review.
3. Editor: `<leader> w` previous pane, `<leader> p` picker, every other
   `LEADER_TREE` chord unchanged (existing tests).
4. `no_bare_space_bindings` guard passes; each moved key works on `t` /
   `m` and the old Space arms the leader instead (which-key sheet opens
   after the delay).
5. HTTP tree collapsed on open; `zR` / `zM`; `remember` round-trips.
6. Glyph guards; `?` modal lists every moved key; `cargo test --workspace`;
   slim build.

## Measurement

Keystroke latency unchanged (one match on a small table per key).

## Builder brief

Implement the Design in full in your worktree on branch
`keys-uniform-leader`; one commit at the end with the trailer
`Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>`. Read
`CLAUDE.md` (Global keybindings + the chord-prefix rule), every tab's
`CLAUDE.md` key table, `crates/kludge-tab-api/CLAUDE.md`, this plan.
First produce the audit: `grep -rn "Char(' ')" crates/*/src` and every
`<leader>`-shadowing key per tab, as a table in your report, then make
the changes. No `cargo fmt --all`, no `git stash` / `git checkout --` /
`git restore` / `git reset`; no live binary; no Ctrl/Alt; ASCII chrome.
Gates before commit: `cargo test --workspace --no-fail-fast` exits 0,
`cargo check --no-default-features -p kludge-core --tests`. Report: the
audit table, the moved-key table (old -> new, per tab), test counts,
deviations, unverified.
