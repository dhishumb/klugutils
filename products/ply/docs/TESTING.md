# Testing Ply

Three layers, cheapest first:

1. **Unit tests** next to the code (`#[cfg(test)] mod tests`): the
   parsers, the layout tree, the notice rule (`notices::decide`), the
   renderer against a test surface.
2. **Daemon integration tests** (`crates/ply-daemon/tests/*.rs`): a real
   `plyd` in a short `/tmp/p<pid><tag>` folder, driven over its socket
   by test code speaking the protocol (`RunIn`, `Attach`, `ListSessions`).
   They pin one daemon behaviour each: a refused run creates nothing, a
   hot-swap keeps the shells, a window that dies while attaching is not
   counted.
3. **Scenarios** (`crates/ply-daemon/tests/scenarios/`): the real
   debug-built `plyd` *and* `ply`, end to end, the way a launcher (Pluck)
   and a window use them: `ply run`, `ply ls --json`, `ply close-pane`,
   `ply focus-pane`, `ply send`, `ply daemon stop` on the command line,
   and a stand-in window over the socket for what a window would see.
   They catch what only the whole path shows: a flag the CLI parses one
   way and plyd reads another, the size a program in a pane actually
   gets (`stty size` inside it), processes left behind when plyd stops.

## The rule

**Every bug a user reports gets a scenario that fails before the fix
and passes after it, in the same change.** If no scenario can show it
(it needs a real window on screen, the Keychain, a GPU), say so in the
change and add the closest daemon test or unit test.

Show the "fails before" by sabotaging the fix (or by running the new
scenario against the build before it: `PLY_SCENARIO_PLYD` /
`PLY_SCENARIO_PLY`, below), and quote the failure in the report and the
commit body. Put the code back and check `git diff` shows only the fix.

## Running the scenarios

```sh
cargo test -p ply-daemon --test scenarios            # all, ~4 s warm
cargo test -p ply-daemon --test scenarios notices    # the ones matching a word
```

They are part of `cargo test --workspace`. Cargo builds `plyd` for the
test (`CARGO_BIN_EXE_plyd`); `ply` is ply-gui's binary, which Cargo does
not hand another package's tests, so the suite runs `cargo build -p
ply-gui --bin ply` once into the same target folder first (a no-op when
the workspace build already made it, and never a stale `ply`).

| Variable | Does |
| --- | --- |
| `PLY_SCENARIO_PLYD=<path>` | Drive another `plyd` - an older debug build, to show a scenario fails before its fix |
| `PLY_SCENARIO_PLY=<path>` | The same for `ply` (no build is run) |
| `PLY_SCENARIO_JOBS=<n>` | How many scenarios run at once (default 4; each has its own plyd) |
| `PLY_SCENARIO_KEEP=1` | Keep every scratch folder (a failed scenario's is always kept, and its path printed; `plyd.log` is in it) |

An older build to compare against, without touching your checkout:

```sh
mkdir -p /tmp/old && git archive <rev> products/ply shared | tar -x -C /tmp/old
CARGO_TARGET_DIR=/tmp/old/target cargo build -p ply-daemon -p ply-gui \
  --manifest-path /tmp/old/products/ply/Cargo.toml
PLY_SCENARIO_PLYD=/tmp/old/target/debug/plyd PLY_SCENARIO_PLY=/tmp/old/target/debug/ply \
  cargo test -p ply-daemon --test scenarios <name>
```

The stand-in window says `Hello` with this workspace's version; an older
plyd of another version persists and exits on it (in its scratch folder
only), so compare against builds of the same version, or sabotage the
fix in place instead.

Only debug builds: a scenario refuses a `plyd` without the test key
store (`PLY_TEST_KEYSTORE`, compiled out of a release build, which uses
the Keychain) and a `ply` without overflow checks.

## What a scenario is isolated from

Each scenario has a scratch folder under the temp dir (`psc-<pid>-<n>`,
from `shared/klug-scenario`): `HOME`, `KLUG_HOME`, `XDG_*` (so the
socket is `<dir>/run/ply/sock`), `PLY_STATE_DIR`, `PLY_TEST_KEYSTORE`
and `PLY_CONFIG` all point inside it, and every process gets only those
variables plus `PATH=<dir>/bin:/usr/bin:/bin`, `TERM`, `LANG`,
`SHELL=/bin/sh`, `TMPDIR`, `PLY_NO_FOCUS=1`, `PLY_NO_RELAUNCH=1`
(`env_clear`). The config makes the panes' shell `<dir>/bin/sh` (a link
to `/bin/sh`), not a login shell, with no history. It never sees your
config, state, key, daemon or socket.

- **No window, no desktop.** `ply run` and `ply focus-pane` open a
  window when none is on the session; the harness refuses either
  without `--no-window`, and refuses `ply attach` and a bare `ply`
  outright. Notices are messages to a window, and the only window is the
  stand-in, which keeps them; plyd has no desktop code (the harness
  checks its binary names no `osascript`). `pkill`, `pgrep`, `osascript`,
  `notify-send`, `terminal-notifier`, `open`, `screencapture` and
  `security` on the scratch `PATH` are stand-ins that record a call, and
  any call fails the scenario.
- **No stray processes.** `ply` and `plyd` are hard-linked into
  `<dir>/bin/`, so the daemon, a `ply __keep` wrapper and a plyd that
  `ply` starts itself (it looks beside its own path) all name the
  folder. `finish` runs `ply daemon stop --force`, waits for plyd to
  exit, then fails the scenario on anything plyd was seen running that
  outlived it, and on anything still naming the folder (killed either
  way). Processes are matched by the folder's path with a trailing `/`,
  or by having been plyd's descendants: never by name, so your own
  `ply` and `plyd` are never touched.

## The harness

`shared/klug-scenario` (dev-only, a dev-dependency of ply-daemon, never
in a binary): `Scratch` (the folder, its environment, `run` with a time
cap, leftovers), `procs`, `poll_until` / `wait_for`, `Term` (a program
in a pty read through a terminal emulator).

Ply's layer, in `tests/scenarios/`:

- **`common.rs`**: `Ply::started(name)` (a scratch plyd answering) /
  `Ply::new(name)` (none yet); `ply(args)` (an `Out`: code, stdout,
  stderr), `ok`, `refused` (exit 1 and `Error: ...`), `json`, `ls`,
  `run(session, flags, cmd)` (the new pane's id); scripts on the scratch
  `PATH`: `script(name, body)`, `waiter()` (waits for a cue file, then
  exits), `linger()`; `touch` / `read` for cue files; `track`,
  `outlived`, `daemon_exits_within`, `finish`. `session`, `pane`, `tabs`
  read `ply ls --json`.
- **`window.rs`**: `Window::attach(&p, session, cols, rows)`, a stand-in
  window. `focus(bool)` (and waits until plyd has it), `resize`, `send`,
  `sync`; `wait(what, timeout, |heard| ...)` on what it has heard
  (`Heard`: the layout, `front()` and `tabs()`, each pane's size and
  output, notices, marks, raises, ended sessions); `wait_text(pane,
  text)`.

## Adding a scenario

1. Pick the file in `tests/scenarios/` for the area (`run`, `panes`,
   `size`, `notices`, `daemon`), or add one and a `mod` line in
   `main.rs`.
2. Start with `let p = Ply::started("name");`. Run programs as scripts in
   the folder (`p.script`, `p.waiter()`), so they name it, and cue them
   with files (`p.touch("go")`) rather than timing.
3. Drive it as the user or the launcher did: the same `ply` commands and
   flags, a window attached at the size theirs was. Wait on state -
   `wait_for` on `ply ls --json` or a file, `w.wait` on what the window
   heard. Never sleep for a result. For "X never happens", make
   something later happen that plyd must handle after X would have (a
   second bell, a title the pane sets after its bell, `w.sync()`), wait
   for that, then assert X did not.
4. End with `drop(w); p.finish();`.
5. Sabotage the fix, watch it fail, keep the failure text for the report.

Keep a scenario under a few seconds: `START` (30 s) and `REACT` (10 s)
are hang catchers, not the assertion.
