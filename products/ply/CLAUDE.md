# plyterm — working notes for coding agents

plyterm is a GPU terminal (`ply`, winit + wgpu) with a tmux-style
multiplexer daemon (`plyd`) and an AI sidecar (`ply-ai`). Read
`docs/ARCHITECTURE.md` for the shape; this file is the rules that are
easy to get wrong and expensive when you do. Every one of them was
learned from a real bug.

## The loop

```sh
cargo fmt --all --check && cargo clippy --workspace --all-targets   # must be silent
cargo test --workspace --no-fail-fast                               # ~150 tests, all green
./scripts/install.sh --upgrade                                        # builds, installs, relaunches
scripts/test-app.sh                                                   # macOS: Plyterm.app and the installer in scratch HOMEs
```

`install.sh` runs `cargo build --release` itself; `SKIP_BUILD=1` only
reuses `target/release` from a build you already did (say, for tests).

- The installer never ends a shell. It hashes each unsigned build
  against `~/.local/bin/.<bin>.sha256` (the installed copies are
  re-signed, so their bytes never match). plyd unchanged: it relaunches
  only the window, shells keep running. plyd changed and the running
  daemon is new enough (`.plyd.version`): it hot-swaps the daemon in
  place with SIGUSR1 — same pid, shells survive — then relaunches the
  window. plyd changed and the daemon predates hot-swap (or is already
  stale, `.plyd.stale-pids`): it restarts nothing and says to type
  `restart now` in the palette when ready. `PLY_NO_RELAUNCH=1` skips all
  of it. Swapping by hand: `kill -USR1 <exact pid>` — never
  `pkill -USR1 -x plyd`; test daemons match too, and SIGUSR1 *kills* a
  pre-hot-swap plyd. Bouncing cold by hand: SIGTERM `ply` then `plyd`
  (the clean-shutdown save runs on SIGTERM, not SIGKILL), then
  `open -a Plyterm` — never `nohup .../MacOS/ply &` (Dock loses the
  icon). Layouts and scrollback survive a cold restart; running shells
  do not — plyd owns the PTYs.
- macOS (3.20.0): ply, plyd and ply-ai live in `Plyterm.app`
  (`scripts/macapp.sh` builds and signs it) and `~/.local/bin/*` are
  links into it. plyd is the process macOS charges every pane's
  permission requests to, so: plyd and ply-ai keep their signing
  identifiers (`plyd`, `ply-ai`: the state key's Keychain item trusts
  `identifier plyd`), every code object in the app carries the one
  designated requirement macapp.sh writes, and the window starts plyd
  responsible for itself (`spawn_plyd.rs`). Never install by copying
  binaries into `~/.local/bin` over the links; `PLY_NO_APP=1` is the bare
  layout. The installer stages the app as `.Plyterm.app.new` and renames
  it into place (`.Plyterm.app.prev` kept), so a running plyd swaps to
  whatever its own path names.
- Looking at a change in a live window: never type into or launch
  windows that take the user's focus; their panes hold live sessions.
  `PLY_NO_FOCUS=1 PLY_CONFIG=<scratch>/config.toml ply attach plytest`
  opens a window that keeps the keyboard where it is (no Dock icon
  either); `screencapture -l <window id>` captures it wherever the
  window manager put it. Prefer a renderer unit test when one can prove
  the point. Kill it and `ply delete plytest` after.
- A throwaway client that talks to a running plyd must send the exact
  workspace version in `Hello`. A mismatch makes the daemon persist and
  **exit** by design — you will kill the user's shells by looking.
- `~/.ply/state.redb` can't be opened while plyd holds it; copy it first.
- Don't fix clippy with `#[allow]`; restructure (`SpawnOpts` is the
  precedent for too-many-arguments).

## Daemon (`crates/ply-daemon`)

- **Lock order.** Never hold the `Mux` lock while awaiting a `Session`
  lock. `close_window` takes a session and then the mux; a handler that
  takes the mux and then a session deadlocks the whole daemon against
  it. Work in phases — validate under one lock, release, then the next —
  and never hold two session locks at once. `move_pane_to` is the model.
- **Hot-swap.** Never `execv` without the `--version` preflight (`plyd …`
  plus a `handoff 1` line — a pre-hot-swap plyd ignores `--adopt`, sees
  the inherited socket alive, bails, and every shell dies with it) and a
  written manifest. Never clear `FD_CLOEXEC` on anything but PTY masters,
  the listening socket and the state-key pipe (`--key-fd`, only to a
  build whose `--version` says `keyfd 1`, read and closed first thing). Manifest fields are `Framed`: append at the
  end of a struct, never insert. A new long-lived signal handler goes in
  `lifecycle_sigset`, or the exec loses it and the default action kills
  the daemon.
- Validate before you create. A refused operation must leave nothing
  behind (no spawned session, no persisted layout).
- A pane's PTY lives in `Session::panes`; window trees only point at it.
  Removing a window must sweep *all* of its panes (`all_panes()`), floats
  included, or they become running processes no layout can show.
- Persistence has two tiers: `persist` (layout, cheap, on every change
  and every 5 s) and `persist_with_replay` (adds every pane's screen; the
  30 s tick and clean shutdown only). Don't put the expensive one on a
  hot path.
- `Term::dump_state` reproduces a live terminal for an attaching client.
  `Term::dump_scrollback` is for a pane whose program is *gone* (restore
  from disk): no alt screen, no modes. Don't swap them.

## Protocol (`crates/ply-protocol`)

- postcard encodes enum variants by index and is not self-describing.
  **Append** new `ClientMsg` / `ServerMsg` variants at the end, never
  insert. Any change to those enums or to `LayoutSnapshot` bumps
  `PROTOCOL_VERSION` in the same commit.
- Reading old blobs: `take_from_bytes` and insist the remainder is empty
  (`decode_layout`), and give any new on-disk blob a magic prefix
  (`REPLAY_MAGIC`) — a foreign blob can decode "cleanly" into a new shape.
- The version handshake restarts a mismatched daemon; that's the upgrade
  path, not an error to paper over.

## Keymaps (`crates/ply-config/keymaps/*.toml`, `ply-gui/src/keymap.rs`)

- The default scheme: one-press ⌘ chords for the every-minute set, and
  four **group** chords — `⌘p` panes, `⌘t` tabs, `⌘s` sessions, `⌘g`
  go — followed by one letter. Nothing is three keys. Keep it that way.
- Modes are an open, string-keyed set and **merge per key across
  presets**. `zellij.toml` extends `ply` and owns `pane` / `tab` /
  `session`; ply's groups are `panes` / `tabs` / `sessions` / `go` for
  that reason. A new mode needs a name nobody else uses.
- With ⌘ held, macOS reports the *unshifted* key: ⌘? arrives as
  `cmd+/`, ⌘: as `cmd+;`. Bind both spellings for shifted punctuation.
- `[modes."*"]` binds into every mode; that is where Esc/Enter → normal
  live. Don't copy them per mode.
- After any binding change: the help overlay and the AI's keymap
  reference are **generated** from the resolved keymap, but the recipe
  chips in `app.rs` (`help_overlay_sections`), `README.md`,
  `docs/USER_GUIDE.md`, `docs/UPGRADING.md` and `scripts/install.sh` are
  hand-written and go stale. Grep for `⌘` and check every claim resolves.
- Test every preset the change can touch (`Keymap::preset("zellij")` too).
- **Help is laid out, not appended to.** The hint and the help are
  organised by what belongs together, most reached-for first; a new key
  is placed into the run it belongs to in the keymap file (the file's
  order is the hint's order; `[modes.go]` says its runs in comments),
  and the whole level is read again afterwards: print it at 80 and 120
  columns (`ply hint --preset ply --width 80 cmd+g`) and check every
  page still reads as groups. Never add a key at the end of a group
  (peek shipped on page 3 of `⌘g`, behind Tab, and looked missing).
  Fold a pair into one entry (`pair_word`) when both are one idea. A
  test pins the level's pages, and the printed rows go in the change's
  report so the owner sees the help before the feature ships. The keys
  inside a new mode get the same care: its own footer names them and
  `ply keys <mode>` lists them.

## Tests

- Daemon integration tests spawn a real `plyd`: set `XDG_RUNTIME_DIR`
  and `PLY_STATE_DIR` to a per-test dir with a **unique short tag**
  (`/tmp/p{pid}xx`), because macOS Unix socket paths must be under 104
  bytes and tests in one binary run concurrently. `child.kill()` and
  remove the dir when done.
- To prove a shell ran a command, print a marker the typed line can't
  contain: `printf 'PLY%s\n' MARKER` — the echo has the pieces, only the
  output has `PLYMARKER`.
- A test for a fix must fail without the fix. Sabotage the fix once and
  watch it go red before you trust the green.
- Wait on conditions (`wait_layout`, an `until` loop), not on sleeps.
- Every bug the user reports gets an end-to-end scenario
  (`crates/ply-daemon/tests/scenarios/`: the real `plyd` and `ply`, a
  stand-in window) that fails before the fix, in the same change.
  `docs/TESTING.md` says how; a scenario never opens a window
  (`--no-window`) and fails on any process plyd leaves behind.

## Commits and docs

- One focused commit per change, after the loop above passes and the
  app has been bounced; push to `origin/main` without being asked.
- Subject: `scope: lowercase summary` (`mux:`, `daemon:`, `finder:`,
  `keys:`, `render:`, `docs:`, `release:`). The body says *why* and what
  was wrong before; it should read well in a year.
- Every user-visible change gets a `CHANGELOG.md` `[Unreleased]` entry in
  the same commit, in the existing voice: what was wrong, what changed,
  why. Releases follow `docs/RELEASING.md` exactly.
- Comments explain why, at the density of the surrounding code. Match the
  file you're in.
