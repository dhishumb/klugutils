# Testing kludge

Three layers, cheapest first:

1. **Unit tests** next to the code (`#[cfg(test)] mod tests`): pure
   functions, state machines (the leader, the which-key sheet, the help
   modal), a tab driven through `handle_event` over a test `Services`.
2. **In-process session tests** in kludge-core (`server::tests`,
   `ws_list_tests`, `debug_set_ended_tests`): a real server loop over
   socket pairs, several clients, no terminal.
3. **Scenarios** (`crates/kludge-core/tests/scenarios/`): the real
   `kludge` binary in a pseudo-terminal, read as a terminal reads it.
   They catch what only a terminal shows: the size a pane starts at, raw
   mode and echo, what reaches the status row, the layout at a width.

## The rule

**Every bug a user reports gets a scenario that fails before the fix
and passes after it, in the same change.** If no scenario can show it
(it needs a real Ply window, a real Issei, a real network), say so in
the change and add the closest unit test.

Show the "fails before" by running the new scenario against the build
before the fix (`KLUDGE_SCENARIO_BIN`, below), and quote the failure in
the report.

## Running the scenarios

```sh
cargo test -p kludge-core --test scenarios          # all, ~8 s warm
cargo test -p kludge-core --test scenarios explorer # the ones matching a word
```

They are part of `cargo test --workspace`. Cargo builds the debug
`kludge` first (`CARGO_BIN_EXE_kludge`).

| Variable | Does |
| --- | --- |
| `KLUDGE_SCENARIO_BIN=<path>` | Drive another binary - an older debug build, to show a scenario fails before its fix |
| `KLUDGE_SCENARIO_JOBS=<n>` | How many scenarios run at once (default 4; each has its own server) |
| `KLUDGE_SCENARIO_KEEP=1` | Keep every scratch home (a failed scenario's is always kept, and its path printed) |

An older build to compare against, without touching your checkout:

```sh
mkdir -p /tmp/old && git archive <rev> products/kludge shared | tar -x -C /tmp/old
CARGO_TARGET_DIR=/tmp/old/target cargo build -p kludge-core \
  --manifest-path /tmp/old/products/kludge/Cargo.toml
KLUDGE_SCENARIO_BIN=/tmp/old/target/debug/kludge \
  cargo test -p kludge-core --test scenarios <name>
```

Only debug builds: a scenario refuses a binary that does not honour the
test store key (`KLUDGE_TEST_DB_KEY`), so a release build never reaches
the Keychain.

## What a scenario is isolated from

Each scenario has a scratch home under the temp dir (`ksc-<pid>-<n>`):
`HOME`, `KLUG_HOME`, `XDG_*`, `KLUDGE_DB_PATH`, `KLUDGE_CONFIG_PATH`,
`ISSEI_HOME` and the socket all point inside it, and the child gets only
those variables plus `PATH=<home>/bin:/usr/bin:/bin`, `TERM`, `LANG`,
`SHELL=/bin/sh`, `TMPDIR` (`env_clear`). The config turns off the update
check, the embedder and indexing. It never sees your config, store,
server, Keychain or the network, and opens no window.

Each scenario starts its own server and stops it when it ends (`kludge
server stop`, then SIGKILL after 15 s). Any process still naming the
home (a fake Issei, a client) is killed, with every process under it and
every group it leads, and fails the scenario
(`Scratch::finish`), so a leak is a test failure, not a stray process.

## The harness (`crates/kludge-scenario`)

A dev-only crate: kludge-core's dev-dependency, never in the binary. The
generic half - `Term`, `keys`, the scratch folder with its env
allowlist and leftover check, process lookups - lives in klugutils'
`shared/klug-scenario`, shared with Issei and Ply; `kludge-scenario`
re-exports it and adds Kludge's own: the config, the server, the fakes.

- **`Scratch`** (`scratch.rs`): the home. `new(bin, name)`, `path`,
  `write`, `install(name, script)` (an executable on the child's `PATH`),
  `config(toml)`, `set_env`, `kludge(args)` (a CLI call, 60 s cap),
  `start_server`, `client(args, cwd, rows, cols)` /
  `client_with(args, cwd, TermOptions)`, `server_log`, `finish`.
- **`Term`** (`term.rs`): one program in a pty, fed to a `vt100`
  emulator. `keys(&[..])` / `type_text` / `send`, `resize`, `shot()` (a
  `Shot`: `text`, `row`, `region`, `contains`, `find`, `find_in`,
  `highlighted`, `selected_in`, `cursor`, `size`, `alternate_screen`,
  `painted_extent`, `dump`), `tty_modes()` (echo / canonical from
  `tcgetattr` on the pty), `watch(text)` + `seen(text)` (checked on
  every frame, so a flash between two shots is caught), `wait_until` /
  `wait_text` (panic with the screen dumped), `settle`, `wait_exit`.
  `TermOptions::answer_queries` makes it answer the status, cursor and
  device questions the way a terminal does; off, it is a pane that
  answers nothing.
- **`keys`**: `ESC`, `ENTER`, `TAB`, `BACKSPACE`, `SPACE`, arrows, `F1`,
  `F2`, `F3`, `F4`, `F5`, `F9`, `HOME`, `END`, `PGUP`, `PGDN`, `ctrl(c)`.
- **`fakes`**: `issei_script(events)` (a fake `issei` that writes a
  scripted launch to `--events` and stops on SIGTERM) and `FakeDap` (a
  debug adapter over TCP that answers every request, sends `output`
  events after `initialize` and on demand, and records the commands).

## Adding a scenario

1. Pick the file in `tests/scenarios/` for the area, or add one and a
   `mod` line in `main.rs`.
2. Start from `common.rs`: `started(name)` (a home with its server),
   `project(&s)` (a `.git` project and a loose folder), `wait_ready`.
3. Drive it as the user did - the keys, the width, the terminal kind -
   and wait on what the screen shows: `t.wait_text(..)`,
   `t.wait_until(..)`. Never sleep for a result; a sleep is only the
   thing under test (a resize 200 ms after start).
4. For "X never happens", `t.watch("X")` before driving and
   `assert!(!t.seen("X"))` after a positive wait that proves the moment
   passed (the line after it arrived).
5. End with `drop(t); s.finish();`.
6. Run it against the build before the fix and keep the failure for the
   report.

Keep a scenario under ~5 s: a debug build, a fresh store and several at
once are already in the timeouts (`START` 30 s for a first frame,
`REACT` 10 s for a key's effect) - those are hang catchers, not the
assertion.

## Hand-run: Rust inside a Python app (a container only)

The native side of a debug (lldb-dap attached to a Python app's own
interpreter beside debugpy) is never attached on the host: no test
starts lldb-dap, `debugserver` or `lldb` against a live process, and
the unit tests (`kludge-dap` `native_tests`, `kludge-tab-editor`
`debug_native_tests`) run fake adapters and a stand-in `brew` on a
scratch `PATH`. The real thing is proved by hand in a throwaway Linux
container:

```sh
products/kludge/tests/native-debug/run-in-container.sh             # lldb-dap from apt.llvm.org
products/kludge/tests/native-debug/run-in-container.sh --lldb debian  # bookworm's lldb-vscode-14
```

It builds a pyo3 crate with maturin, runs a Python app under debugpy,
attaches lldb-dap to the same pid and checks: a Python stop, a Rust stop
with its locals, debugpy answering nothing while Rust is stopped (and
again after the continue), a detach that leaves the app running.
Podman with `--cap-add=SYS_PTRACE`, `--rm`; about 3 minutes, network
inside the container only. `tests/native-debug/README.md` has the
details. `kludge debug --native-check` is safe anywhere: it reads, never
attaches (scenario `native`).

`tests/native-debug/real-kludge.sh [--case attach|blocked|install|all]`
is the same in the real binaries: the debug `kludge` and `issei` built in
the container, `kludge debug --project` in a terminal and the scenario
`native_real` (ignored in the normal suite) pressing the keys - the Rust
and Python breakpoints, the pauses, `<leader> d m`, `<leader> d q` and a
closed pane while stopped in Rust, and nothing left after (no app
process, no lldb, the tty restored). Its README lists each step's
screen.
