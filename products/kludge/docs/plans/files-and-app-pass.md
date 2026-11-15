# Files tab pass (vs yazi) + app: session switcher, update check

## Goal

The Files tab's remaining daily gaps, plus two app-level pieces: switch
between the server's sessions from inside kludge, and know when a newer
tag exists.

## Design

### Files (`kludge-tab-explorer`)
- **Marks apply to every bulk op**: `dd` / `D` on marked entries deletes
  them all (one confirm listing the count), `r` with marks opens **bulk
  rename**: the marked names in a scratch vim buffer, one per line;
  `:wq` applies the renames (a changed line renames, a deleted line is
  refused with a message - no deletes from rename), collisions refused
  before anything moves.
- **Trash instead of delete**: `dd` / `D` move to the OS trash (macOS
  `~/.Trash` via `trash` on PATH or a `mv` into it with a unique name;
  Linux XDG trash spec `~/.local/share/Trash/{files,info}`); `X` is the
  permanent delete with a typed confirm. `[files] trash = true`.
- **In-directory filter**: `f` filters the current listing live (the
  old `f` fzf jump is removed - the user does not want it; `<leader> f`
  / `F3` is the project-wide finder); `Esc` clears.
- **Sort**: `s` cycles name / modified / size / extension, `S` reverses;
  shown in the pane title; `[files] sort = "name"` default; dirs first
  always.
- **Bookmarks**: `m{a-z}` marks a directory, `'{a-z}` jumps, `'` lists
  them; persisted in `files/bookmarks` (shared across sessions - they
  are the user's, not a session's); `~` jumps home, `-` to the previous
  directory, `g.` to the repo root.
- **Directory sizes**: `z` computes the size of the entry under the
  cursor (or marked entries) on a worker with a running total, shown in
  the row; cancellable with `Esc`.
- **Symlinks**: an `@` suffix and `-> target` in the preview header;
  `L` follows into the target's directory.
- Keep: ASCII, no Ctrl/Alt, no bare Space, Here tables, `?`, the viewer
  rule for previews.

### App
- **Session switcher** (`<leader> <leader> <leader>` opens it; also the
  palette "Switch session..." and keymap `session.switch`): a list of
  the server's sessions - id, tab in front, cwd, attached / detached,
  age - from `ClientMsg::ListSessions`; `Enter` moves THIS client to that
  session (`ClientMsg::Switch(id)`: the server re-attaches the client's
  reader / writer to the chosen session exactly as `--attach` does and
  the old session keeps running detached), `n` starts a new session in
  the current cwd, `d` ends a detached session (confirm), `Esc` closes.
  Standalone: the list shows one session and `n` / switch say they
  need the daemon.
- **Update check**: once per day per server (`kludge-core` on a
  worker, never blocking anything): `git ls-remote --tags <origin of
  the install checkout>` (the path `install.sh` recorded in
  `~/.kludge/install.json`, or `[ui] update_remote`), compare the
  newest `vX.Y.Z` with the running version, and if newer show a
  one-line status `v3.40.0 available: git fetch --tags && git checkout
  v3.40.0 && ./scripts/install.sh --upgrade` on the status row until
  dismissed (`[ui] update_check = true`; `kludge --check-update` prints
  the same). No network -> nothing shown, nothing logged beyond the
  server log.

## Files

`crates/kludge-tab-explorer/src/{lib.rs, bulk.rs, trash.rs,
bookmarks.rs}`, `crates/kludge-core/src/{app.rs, palette.rs,
session_switch.rs, update_check.rs, server/{mod,session}.rs,
client.rs}`, `crates/kludge-ipc/src/proto.rs` (ListSessions / Switch),
`crates/kludge-config`, `scripts/install.sh` (write `install.json`),
guides, `CHANGELOG.md`.

## Tests that must pass

1. Marked `dd` trashes all and lists the count; bulk rename applies,
   refuses collisions and deleted lines; `X` permanent with the typed
   confirm; the trash layout on each OS path (temp HOME).
2. `f` filter, sort cycles + config default, bookmarks persist across
   two sessions, `~` / `-` / `g.`, `z` sizes on a worker with cancel,
   symlink suffix / target / `L`.
3. Switcher: two sessions over an isolated daemon; `Switch` moves the
   client (the old session stays registered, detached) - driven through
   the server tests' harness, not a pty; `n`, `d` on a detached one.
4. Update check: a fake remote (a local bare repo with tags) yields the
   status line; same version yields nothing; no remote yields nothing;
   once per day (clock injected).
5. Glyph guards; no Ctrl/Alt; no bare Space; `cargo test --workspace`;
   slim build.

## Measurement

A 10k-entry directory filters under 2 ms per keystroke; the switcher
opens under 5 ms with 20 sessions.

## Builder brief

Implement in your worktree on branch `files-and-app`; one commit at the
end with the trailer `Co-Authored-By: Claude Fable 5.1
<noreply@anthropic.com>`. Read `CLAUDE.md`,
`crates/kludge-tab-explorer/CLAUDE.md`, `crates/kludge-core/CLAUDE.md`
(client / server, sessions), `crates/kludge-ipc/CLAUDE.md`, this plan.
No `cargo fmt --all`, no `git stash` / `git checkout --` / `git
restore` / `git reset`; no live binary; no network in tests (local
bare repos); no Ctrl/Alt; no bare Space; ASCII; `CARGO_PROFILE_DEV_DEBUG=0`.
Other builders work concurrently in kludge-tab-http, kludge-tab-git,
kludge-tab-cloud, kludge-tab-notes, kludge-tab-editor, kludge-buffer and
kludge-lsp - stay out of those. Gates: `cargo test --workspace
--no-fail-fast` exits 0, `cargo check --no-default-features -p
kludge-core --tests`. Report: the key table, the switcher render, the
update-check rule, test counts, deviations, unverified.
