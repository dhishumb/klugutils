# Testing issei

Three layers, cheapest first:

1. **Unit tests** next to the code (`#[cfg(test)] mod tests`): the
   secret rule, the env-file grammar, plans, `closed_by`.
2. **Integration tests** in `tests/*.rs`: views headless over
   `TestBackend` (`views.rs`, `areas.rs`), the orchestrator against
   `issei fake` (`orchestrator.rs`), the CLI's output (`cli.rs`).
3. **Scenarios** (`tests/scenarios/`): the real debug `issei` started as
   a user starts it - a CLI call, a headless `issei launch`, the TUI in
   a pseudo-terminal read as a terminal reads it - over a work-shaped
   project in a scratch home. They catch what only the whole program
   shows: which processes are left after a stop, what a `.env` looks
   like afterwards, what reaches `ps`, the screen at 80x24.

## The rule

**Every bug a user reports gets a scenario that fails before the fix
and passes after it, in the same change.** If no scenario can show it
(it needs a real VS Code, a real Keychain, the network), say so in the
change and add the closest unit test.

Show the "fails before" by running the new scenario against the build
before the fix (`ISSEI_SCENARIO_BIN`, below) and quote the failure in
the report.

## Running the scenarios

```sh
cargo test --test scenarios          # all, ~5 s warm
cargo test --test scenarios launch   # the ones matching a word
```

They are part of `cargo test` (and so of `scripts/check.sh`). Cargo
builds the debug `issei` first (`CARGO_BIN_EXE_issei`).

| Variable | Does |
| --- | --- |
| `ISSEI_SCENARIO_BIN=<path>` | Drive another binary - an older debug build, to show a scenario fails before its fix |
| `ISSEI_SCENARIO_JOBS=<n>` | How many scenarios run at once (default 4) |
| `ISSEI_SCENARIO_KEEP=1` | Keep every scratch home (a failed scenario's is always kept, and its path printed) |

An older build to compare against, without touching your checkout:

```sh
mkdir -p /tmp/old && git archive <rev> products/issei shared | tar -x -C /tmp/old
CARGO_TARGET_DIR=/tmp/old/target cargo build \
  --manifest-path /tmp/old/products/issei/Cargo.toml
ISSEI_SCENARIO_BIN=/tmp/old/target/debug/issei \
  cargo test --test scenarios <name>
```

Only debug builds: a scenario refuses a binary without the test store
key (`ISSEI_TEST_KEY`, compiled into debug builds only), so a release
build never reaches the Keychain.

## What a scenario is isolated from

Each scenario has a scratch home under the temp dir (`isc-<pid>-<n>`):
`HOME`, `KLUG_HOME`, `ISSEI_HOME`, `XDG_*` all point inside it, and the
child gets only those variables plus `PATH=<home>/bin:/usr/bin:/bin`,
`TERM`, `LANG`, `SHELL=/bin/sh`, `TMPDIR` (`env_clear`), and the
variables `.cargo/config.toml` gives every test (the test store key, a
kludge and a `gh` that are not there, a recovery recipient nobody
holds). `ISSEI_LOGIN_SHELL` is empty, so no login shell is read; a
scenario about the shell env sets a fixture shell. It never sees your
store, Keychain, projects, kludge or the network, and opens no window.

The project is `home/work/acme` inside the scratch home, shaped like a
work project: two Python apps in their own folders (`api`, `worker`),
each with a uv-style `.venv` whose `bin/python` is a stand-in script
(it prints a line and serves its port with `issei fake listen`), a root
`.env` with two secrets and a plain key, and a gitops folder
(`home/work/ops/acme`: base values, envs `dit`, `xq1`, `prod`). A
stand-in `uv` on the scratch `PATH` runs what follows `uv run`, staying
its parent as the real one does. It is onboarded through the CLI, as a
user does.

At the end every process still naming the home is killed - with every
process under it and every group it leads - and fails the scenario
(`finish`), so a leak is a test failure, not a stray process. A
scenario about a launch also checks each app's process group is gone.

## The harness

The generic part - a pty with a `vt100` screen, scratch homes, process
lookups - is `shared/klug-scenario` in klugutils, shared with Kludge and
Ply (a dev-dependency: never built into the binary, never compiled by
an install). Issei's own part is `tests/scenarios/common.rs`:

- **`Home`**: the scratch home. `new(name)`, `path`, `issei(args)` /
  `issei_stdin(args, stdin)` (a CLI call, capped), `ok(args)` (asserts
  exit 0, returns stdout), `tui(rows, cols)` (a `Term`), `launch(args)`
  (a headless `issei launch --events <file>`, a `Launch`), `finish`.
- **`Launch`**: `wait_event(what, pred)`, `wait_type(type)`,
  `events()`, `spawned()` (each app and its group's pid), `stdout`,
  `stderr`, `term()` (SIGTERM and wait), `wait()`.
- **`Acme`**: the fixture. `new(&h)`, `with(&h, api, worker)` where
  each is `Behaves::Serves`, `Fails` (prints a line with the DB
  password, exits 3) or `Lingers` (keeps running, never opens its
  port); `files_only` without onboarding; `files()` (every path under
  the project, to compare before and after), `dotenv()`.
- **`groups_gone(spawned)`**, `read_events`, `free_port` / `free_ports(n)`
  (never `bind(0)`: the kernel gives those out in order, so a scenario
  running beside yours got the port after yours, which issei takes for a
  second debugged app; these come from 20000-32000, below every
  ephemeral range, each once per run), `port_open`,
  `wait_ready(term)`. Wait for a state on screen or in the events
  (`wait_text`, `wait_event`), never assert a frame taken right after
  another line: the next event may not be drawn yet.
- From `klug-scenario`: `Term` (`keys`, `type_text`, `resize`, `shot`,
  `wait_text`, `wait_until`, `watch` / `seen`, `tty_modes`,
  `wait_exit`), the `keys` constants, `procs` (`alive`, `group_alive`,
  `signal`, `signal_group`, `children_of`, `descendants`), `wait_for`,
  `poll_until`.

## Adding a scenario

1. Pick the file in `tests/scenarios/` for the area (`launch`,
   `failures`, `secrets`, `env`, `tui`), or add one and a `mod` line in
   `main.rs`.
2. `let h = Home::new("<short-name>"); let acme = Acme::new(&h);`
3. Drive it as the user did - the command, the keys, the width - and
   wait on what the program says: an event (`l.wait_type("all_up")`), a
   screen (`t.wait_text(..)`). Never sleep for a result.
4. For "X never happens", `t.watch("X")` before driving and
   `assert!(!t.seen("X"))` after a positive wait that proves the moment
   passed.
5. End with `drop(l); drop(t); h.finish();`.
6. Run it against the build before the fix and keep the failure for the
   report.

Keep a scenario under ~2 s: the timeouts (`START` 30 s, `REACT` 15 s)
are hang catchers for a debug build under load, not the assertion.
