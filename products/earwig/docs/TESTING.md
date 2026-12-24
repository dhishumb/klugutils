# Testing earwig

What is tested, how to run it, what the screenshot tours are for, and
what no test covers. The gates a change must pass are in
[DEVELOPER.md](DEVELOPER.md#the-gates).

Tests use no network beyond loopback and no privileges. Nothing in the
suite runs `sudo`, opens a BPF device, or touches your keychain, your
shells, the CA or the shared proxy's state, and writes only to temporary
directories. `earwig-core`'s unit tests use
`$TMPDIR/earwig-unit-tests-<pid>` as the data directory
(`proxy::data_dir()` under `cfg(test)`). Tests that run the `earwig`
binary set a temporary `HOME`, `EARWIG_STATE_DIR` and `EARWIG_CA_DIR`
(and `ZDOTDIR` where a shell starts), so no dotfile and no data directory
of yours is read or written. The in-process helpers are off by default, so
a test launches a program without writing helper files; tests that turn
them on (`in_process.rs`, `ux_real.rs`) give `InProcessOptions::helpers_dir`
a temporary folder.

Since 0.2.0 earwig's folder is `$KLUG_HOME/data/earwig` and the first
start moves 0.1.0's `~/Library/Application Support/earwig` into it
(`datadir.rs`). Integration tests build `earwig-core` without
`cfg(test)`, so run the suite with a scratch home; then nothing of yours
is read, written or moved even by a test that forgets a variable:

```sh
S=$(mktemp -d); mkdir -p "$S/home" "$S/klug"
HOME="$S/home" KLUG_HOME="$S/klug" CARGO_HOME="$HOME/.cargo" RUSTUP_HOME="$HOME/.rustup" \
    cargo test --workspace --no-fail-fast -j 4
```

The move itself is tested on folders in the temporary directory
(`datadir::tests`): 0.1.0's folder with a CA (moves whole, modes kept, the
old folder goes, once only), no old folder (nothing happens, no marker),
both folders (the new one's entries win, the old ones stay untouched),
an empty folder klug made (filled and tightened to 0700) and an
unwritable one (nothing moved, nothing lost).

The installer is tested in a scratch `HOME` with `KLUG_SCRATCH=1` (it
refuses the real home and signs ad hoc), with `EARWIG_BIN` or
`SKIP_BUILD=1` and `EARWIG_INSTALL_FAIL_AT=stage|check|swap` for the way
back. klug's side (selection, status, doctor, `klug admin earwig` against
a fake earwig and a fake sudo) is `tools/klug/tests/earwig.rs` in
klugutils.

## The layers

Cheapest first. Counts are for commit `6a67d1d`, except the rows marked
new, which are counted from the files.

| Layer | Where | Tests | Time (debug) |
| --- | --- | --- | --- |
| Unit | `#[cfg(test)]` beside the code, plus `capture/tests.rs`, `session/capture/tests.rs`, `aws/tests.rs`, `proxy/tests.rs`, `proxy/shell_tests.rs` | 284 in `earwig-core` (264 without the `pcap` and `proxy` features), 10 in `earwig-ui`, 1 in `earwig` | about 1 s |
| Wire format | `crates/earwig-core/tests/stream_roundtrip.rs` | 8 | instant |
| Real processes | `crates/earwig-core/tests/profile_session.rs`, `ux_real.rs`, `in_process.rs`, `launched_app.rs` | 5 + 1 + 3 (4 now in `in_process.rs`) + 1 (new) | about 13 s, before the additions |
| Widgets | `crates/earwig-ui/tests/render.rs`, `glyphs.rs` | 8 + 2 (render.rs has 3 more now: narrow columns, selection and Follow, Summary search and sort) | under 1 s |
| CLI | `crates/earwig/tests/cli_shared_proxy.rs`, `cli_signals.rs` (new), `shell_integration.rs` (new) | 3 + 8 + 2 | about 2 s before the additions |
| Screenshot tours | `crates/earwig/tests/ui_tour.rs`, `ux_tour.rs` | 1 + 1 | about 90 s and 35 s |
| Run a command (new) | `crates/earwig/tests/run_project.rs`: the real app shell starting this test binary in a scratch project folder (its folder, a secret in front kept nowhere, the same helper variables as a restart, the per-folder memory, a stand-in login shell that answers and one that hangs), and pictures of the run box into `$EARWIG_RUN_PICTURES` | 7 | about 3 s |
| A call profiled from the Run box (new) | `crates/earwig/tests/run_box_profile.rs`: a scratch Python 3.12+ shop server (a path dependency in `pyproject.toml`, `run_step(step=…)` three times a call) started through the Run box's path; the interposer and agent are in it, `p` profiles the next calls with no restart (same pid), steps are found without settings, Slowest in your code names `spin` and the library beneath, the program is gone after; overhead bare / off / on measured; pictures into `$EARWIG_TABS_PICTURES` | 1 | about 15 s |
| A Node program from the Run box (new) | `run_box_profile.rs`, `a_node_program_started_from_the_run_box_profiles_with_p_and_no_restart`: a scratch Node shop, its inspector opened by the Run box; `p` with no restart, Slowest in your code and steps from samples; skips without node | 1 | about 13 s |
| Removing rows (new) | `crates/earwig/tests/remove_rows.rs`: `dd` / `dD` let rows and their data go, the rest stay, an export has what is left, on Traffic and on AWS | 3 | instant |
| The agent's own frames (new) | `crates/earwig-core/tests/agent_frames.rs`: the sampling loop in a plain Python never records the agent's code as the app's | 1 | under 1 s |
| A real project (new, ignored) | `crates/earwig/tests/real_project.rs`: a project of yours started as the Run box starts one, `p`, N calls, every sub-tab drawn as `real-*.png`; then stopped, port checked free. Run by hand with `EARWIG_REAL_DIR`, `_LINE`, `_PORT`, `_REQUEST`, `_BODY` (`--ignored --nocapture`) | 1 | |
| Doc tests | the examples in `earwig-core`'s crate docs | 2 (compile only, `no_run`) | |

```sh
cargo test --workspace                           # everything, about 2.5 minutes
cargo test -p earwig-core                        # no pcap, no proxy
cargo test -p earwig-core --features pcap,proxy  # what the workspace run uses
cargo test -p earwig-core aws::                  # by name
```

### Unit tests

Most of the suite. What they pin:

- **Parsers** (`net/*`, `logparse`, `accesslog`, `parse`, `profile/*`,
  `body`): real captured input, then the same input cut and garbled. A
  parser test that only feeds well-formed input is incomplete; "garbage
  is an error, never a panic" is a test in each.
- **The capture pipeline** (`capture/tests.rs`): frames built from real
  payloads (curl's request, Python `http.server`'s response, curl's TLS
  ClientHello, a resolver's DNS answer) with a fake attribution.
- **The live capture loop without privileges**
  (`session/capture/tests.rs`, feature `pcap`): the test writes a classic
  pcap file and replays it through libpcap, the pipeline, the connection
  tracker and the hub, and checks the events that come out. libpcap reads
  files without access to `/dev/bpf*`.
- **The proxy end to end** (`proxy/tests.rs`, feature `proxy`): in
  process, against local TLS servers with their own test CA. Every CA a
  test creates lives in a temporary directory that is removed.
- **The shell code in real shells** (`proxy/shell_tests.rs`): the
  generated code runs in `/bin/zsh -f`, and `/bin/bash --norc` when
  present, with a temporary `HOME`, `ZDOTDIR` and state directory and an
  otherwise empty environment. The hook function is called directly, as
  a prompt would call it.
- **The install plan** (`install.rs`): the generated scripts and the
  judgement of the install state from given facts. The scripts are
  checked with `sh -n` (and `shellcheck` when it is installed) and the
  plist with `plutil -lint`. They are never run.
- **The administrator prompt** (`admin.rs`): command construction, cancel
  and failure handling, with a fake `AdminRunner`.
- **AWS reading** (`aws/tests.rs`): a `Flow` built from a real request
  and response per protocol and service.
- **Request summaries** (`summary.rs`): 9 tests, one per kind of body
  (JSON-RPC and MCP, GraphQL, action keys, prompts, first fields, gRPC)
  and that credential-like keys never show.
- **Redaction** (`redact.rs`, `overview.rs`): what is replaced, what is
  kept, what is deliberately not matched.

### Wire format

`stream_roundtrip.rs` is the contract with other programs. Every event
type round-trips as one JSON line; lines carry the schema version and the
type tag; an unknown event type reads as `Event::Unknown`; lines and
flows from an older producer (without newer fields) still parse; new
kinds degrade for older and newer consumers. A change to a wire type adds
a case here.

### Real processes

- `profile_session.rs` attaches to the test process itself while a
  thread burns CPU, and profiles it and polls its heap with the real
  `sample`, `heap` and `vmmap`. It also checks that stopping a session
  kills running helpers and a launched process at once, and round-trips
  an export.
- `launched_app.rs` launches `sh -c` with a Python server as its child,
  as `uv run` or `npm start` would, and checks that the overview names the
  listening Python child, not the shell, with both the folder and the
  manifest's project names. In-process helpers are off in it.
- `ux_real.rs` starts a throwaway Python HTTP server in a pseudo-terminal
  (as when run from Terminal), then attaches, taps, plans a restart and
  restarts it under earwig. Only processes the test starts are stopped.
  It prints `no python3; skipped` and passes when there is no `python3`.

### Widgets

- `render.rs` draws each widget for a few frames with real data and
  fails on a panic: index, borrow and layout bugs.
- `glyphs.rs` reads the string and char literals of the UI sources and
  looks every non-ASCII character up in the charmaps of egui's default
  fonts. A character that is missing would render as an empty box.

### CLI

`cli_shared_proxy.rs` runs the real `earwig` binary with temporary
`EARWIG_STATE_DIR` and `EARWIG_CA_DIR`: `earwig proxy` writes the state
file, `--status [--json]`, a second start is refused, Ctrl-C, `--stop`,
stale files, and `earwig shell-init`.

`cli_signals.rs` runs `earwig run`, `stream`, `export` and `export --tap`
under SIGTERM and SIGINT, and `run` as a background job of a script. It
checks that the command and whatever it started are gone, and that the
export file is written.

`shell_integration.rs` drives a real interactive `zsh -i` through
`/usr/bin/script`, under a temporary `HOME`, `ZDOTDIR`,
`EARWIG_STATE_DIR` and `EARWIG_CA_DIR`. It installs twice and finds one
block, runs `earwig proxy on` and checks the variables at the next prompt,
`earwig proxy off` and checks the user's own values are back exactly, a
stale state file sets nothing, `uninstall --shell-only` leaves the rc file
byte-identical, and a symlinked `.zshrc` is edited through the link.

No other command has a test that runs the binary. For `list`, `caps`,
`info`, `stream`, `run`, `restart`, `profile`, `export`, `aws` and
`install`, the SDK functions underneath are tested; the argument
handling and the human output in `cli.rs` are not.

## The window's launch

`tests/scenarios.rs` runs the real binary in a pty (`klug-scenario`) to
check how `earwig` starts its window from a terminal (`detach.rs`): the
prompt back within 5 s with exit 0, the window in its own session and
process group, surviving a SIGHUP to the shell's group and the terminal
closing, its output in `window.log`; `--foreground` and a start with no
terminal keep it attached; a window that cannot open says so in the
terminal. No window opens: `EARWIG_TEST_NO_WINDOW=1` makes the window
process a stand-in (it says its pid, tells the launcher it is up and
waits at most two minutes to be killed), `=fail` one that fails as a
window with no display does. Each scenario kills the stand-in by its
exact pid.

## The owner's journey (headless, in the suite)

`crates/earwig/tests/journey.rs` walks the window the way the owner did
on 2026-12-23 with 0.12.0, and every bug reported that day is a step
with an assertion after it: a scratch project started from the Run box
through a launcher that starts the listening server as its child (as
`uv run server.py` does); the bottom row naming the server with the bars
hidden; its Overview without "did not start" or a Restart button; the
list marking the server open; a click on it (and `:attach PID`) showing
the launched tab, not a second one; a program started outside earwig
told "did not start", restarted under earwig and replaced in its tab
(no ended tab); `J`/`K` and `gt`/`gT`; `xx`, then clicks on session and
view tabs; `p` and calls profiled with the server's pid; a row opened,
This call's sub-tabs by click and by `[`/`]`; `dd`/`dD`; `q` twice. A
second test clicks tabs and views after `xx` with export, demo and ended
sessions present, and with the Export box holding the keyboard. A third
(`no_surface_eats_input_unseen`) opens every surface the window has (the
restart plan, the restart refused or failed after its target died, the
enable-capture dialog, Settings, the help, the command line, `:` and `?`
over the restart plan, the list's filter box, a row's details, `q`'s
question) and checks a tab click, `J` and `gt` either act or the surface
is shown and Esc closes it, then that the tabs act again; also a restart
that lands while another tab is shown. Real launchers:
`uv_run_is_its_server` (`uv run server.py`, offline, with its own cache;
skipped without uv), `sh_c_is_its_server` and
`npm_run_and_npx_are_their_server` (skipped without node and npm): the
server under the launcher is the tab's, marked open, a click on it shows
that tab, no "did not start"; through uv, `p` profiles its calls.
`EARWIG_JOURNEY_PICTURES=DIR` sets where its pictures go (default
`target/journey`). It needs Python 3.12 or later (`EARWIG_TEST_PYTHON`)
and skips without one.

## The pre-release check: the journey in the real window

The headless harness feeds egui directly; it cannot see what AppKit,
winit or the GPU surface do to a real window (a title bar over the tabs,
a drawing that does not fit its view). Before a release, run the same
journey in the real window:

```sh
scripts/drive-journey.sh                       # builds target/debug/earwig
scripts/drive-journey.sh target/release/earwig /tmp/earwig-drive-out
```

It makes a scratch folder (state, `KLUG_HOME`, `ZDOTDIR`, two Python
projects with a launcher and a server on ports the system picks: never
8000, 5005 or 5006) and runs `earwig drive scripts/drive/journey.drive`
there; then, when `uv` is installed, `scripts/drive/uv.drive` in a second
window with fresh state (`uv run server.py`, offline, a uv cache in the
scratch folder; pictures in `OUT/uv`). `earwig drive SCRIPT --out DIR`
(hidden from `--help`) is the real
window, with eframe's own event loop and GPU drawing, driven by a
script:

- It refuses to run without `KLUG_SCRATCH=1` and a scratch
  `EARWIG_STATE_DIR` (not earwig's own folder): it starts programs and
  writes settings.
- Input goes into the window's own event queue (`raw_input_hook`):
  pointer moves, presses and releases at a widget's place, keys and
  typed text. No synthetic OS input, so no Accessibility or Screen
  Recording permission. The window opens without activating the app, so
  the keyboard stays with the app in front (a real pointer moved over
  the window during the run does reach it, as any window).
- Widgets are found by the labels egui gives them (its AccessKit tree,
  read in an output hook), as the headless tests find them.
- Pictures are the window's own frames (egui's screenshot command)
  written as PNG; nothing reads the screen.
- On macOS, `hit-tab N` asks AppKit which view a real click at session
  tab N would reach (`hitTest:` on the window's frame view), and
  `geometry` compares egui's drawing size with its view's and checks the
  title bar does not cover the drawing while the bars are shown. These
  are what injected input cannot tell.
- Every step is a PASS or FAIL line (with its time) in `DIR/drive.log`
  and on stderr. The first FAIL takes a picture (`FAIL-line-N.png`) and
  ends the run. The window then closes, which stops every program it
  started; programs the script spawned itself are ended with their
  whole job. Exit code 0 only when every step passed; the script also
  fails when anything it started is still running afterwards.

The step and condition list is at the top of `crates/earwig/src/app/drive.rs`.
A new reported window bug gets a step in `journey.drive` as well as in
`journey.rs`. A run takes about a minute; check the pictures, then
`DIR` can go.

## The screenshot tours

Two tests drive the real app shell (`app.rs`) and its widgets headlessly
with `egui_kittest`, render with wgpu (Metal on macOS) and write PNG files
a reviewer opens.

```sh
cargo test -p earwig --test ui_tour -- --nocapture   # target/ui-tour/
cargo test -p earwig --test ux_tour -- --nocapture   # target/ux-tour/
```

| | `ui_tour` | `ux_tour` |
| --- | --- | --- |
| Covers | the shell, the left panel (groups, filter, multi-select, tooltips, narrow widths, the Folder / Package naming toggle), the run box, Traffic (full, reduced, HTTP, HTTP/2, gRPC, proxied and decrypted), Connections, Logs, Profile (functions, modules, call tree, flame graph, heap, leaks, allocation sites, a Node profile), empty and exited sessions, opening and exporting a session, the shell proxy (not installed, installed and off, running, stopped, run by another process, fish), the AWS tab | the Overview, the Logs explanations, the restart and enable-capture dialogs, the launched-program console, access-log rows, the reduced-mode banner, the running tap, coloured tabs and badges, a project card named by package |
| Sizes | dark and light at 1400×900, dark at 900×600 | dark and light at 1400×900 and 900×600 |
| Output | 167 PNGs, 447 checks, 0 layout findings | 80 PNGs, 216 checks |

What makes them tests and not only pictures:

- **Clicks and typing go through the same input path as a real window**,
  and each step asserts the result: a header click sorts, typing in a
  filter box leaves the expected rows, ⌘-click selects without opening,
  pause holds rows back, Clear and "Show cleared" round-trip, a flame
  graph click zooms, Export writes a file that opens again. A failed
  assertion fails the test.
- **Every assertion is written to `assertions.txt`** as an `ok` line
  with the theme and size. Lines starting `FINDING` are observations the
  tour records without failing, such as a column that is only reached by
  scrolling sideways at 900 px.
- **Nothing is compared against stored images.** The PNGs are for a
  person. After a UI change, run the tour and look at the scenes you
  touched in both themes and at 900×600.

The data is fixed. `crates/earwig/tests/support/mod.rs` builds sessions
as reopened exports from the real fixtures, run through earwig's own
parsers, plus generated rows so the tables have dozens to hundreds of
entries. Timestamps and the pseudo-random sequence are fixed: the same
data every run.

What the tours start:

- `ui_tour`'s table scenes added: `06c-traffic-columns-menu`,
  `60-traffic-live-selected`, `62-traffic-summary`, `63-proxy-only-tabs`
  and `64-aws-status-hover`. A check that recorded tables have no Pause or
  Follow replaces the old `12-logs-paused` screenshot. `ux_tour` scene
  `56` is the tap port picker.
- `ui_tour`'s shell scenes are `32-shells-not-installed`,
  `32b-shells-installed-off`, `33-shells-running`, `33b-shells-stopped`,
  `34-shells-elsewhere` and `35-shells-fish`; the naming toggle is
  `40b-side-names-package`. They start the shared proxy in the test
  process with a temporary state directory and CA (removed afterwards),
  and pose a `sleep` child as a proxy run by another earwig.
- `ux_tour` uses demo sessions (`Session::open_demo`): they look live but
  watch no process and refuse every action on one, so clicking Restart or
  Tap shows the refusal. "Enable full capture" runs with a fake
  administrator prompt that only records the call. One scene starts a
  throwaway Python server, clicks its card and checks that the session
  opens on the Overview (`47-overview-launched` shows the Python child of
  `uv run`, not `uv`; `52-project-card-named-by-package` shows a card
  named by package), that the Overview names the same project and
  runtime as the card, and that the card is marked in the colour of the
  tab's dot.

The tours are part of `cargo test --workspace`. They need a GPU adapter
wgpu can use. They have only been run on macOS.

## Fixtures

`crates/earwig-core/tests/fixtures/`:

| File | Is |
| --- | --- |
| `lsof_listen.txt`, `lsof_files.txt` | `lsof -F` output |
| `nettop.csv` | one `nettop -L` sample |
| `http_request.bin`, `http_response.bin` | curl's request, Python `http.server`'s response |
| `tls_clienthello.bin` | curl's TLS ClientHello |
| `dns_sts_a.bin` | a resolver's answer for an STS hostname |
| `profile/sample_rust.txt`, `sample_nosymbols.txt` | `sample` reports, with and without symbols |
| `profile/heap.txt`, `heap_msl.txt` | `heap`, without and with MallocStackLogging |
| `profile/vmmap_summary.txt` | `vmmap --summary` |
| `profile/leaks.txt`, `leaks_msl.txt` | `leaks`, without and with stacks |
| `profile/malloc_history_calltree.txt`, `malloc_history_nostacks.txt` | `malloc_history -callTree` |
| `profile/node_cpuprofile.json` | a V8 CPU profile |

All were captured on macOS. User names and paths in them are
placeholders. A fixture is real tool output; when a tool's format
changes with a macOS release, capture a new fixture beside the old one
rather than editing it, so both formats stay tested.

Adding a fixture: keep it small, strip anything personal, and never
commit a packet capture (`*.pcap` is git-ignored; the capture tests write
their own).

## Writing a test

- **Fail without the fix.** Break the fix once and watch the test go red
  before trusting the green.
- **Wait on conditions, not on sleeps.** Poll the session's state or its
  events with a deadline.
- **Use temporary directories** for anything on disk, and
  `EARWIG_STATE_DIR` / `EARWIG_CA_DIR` when running the binary. A test
  must never see your real data directory.
- **Stop only what you started.** Match processes by the pid you spawned,
  never by name.
- **No network.** Local servers on `127.0.0.1` with a free port.
- **A parser gets a garbage case.**
- **A UI change gets a tour scene** and a look at the PNGs.

## Verified by hand only

These work as far as someone has checked at a keyboard. No automated
test covers them.

- **The proxy with real clients and a temporary CA**: curl (HTTP/1.1 and
  HTTP/2), Node 24 `fetch` and `https.get`, Python `urllib` and
  `requests`, and the AWS CLI (`sts get-caller-identity`) used the proxy
  through the environment variables alone.
- **AWS call tracking against real services**: a host server and podman
  flows through taps, with three Bedrock calls and one STS call (the
  session that produced the AWS commit).
- **The window on a real display**: the tours render headlessly; nobody
  has automated a check of the real window's focus, scrolling feel or
  frame rate.
- **The CLI's human output** for `list`, `caps`, `info`, `run`,
  `restart --dry-run`, `install --status`, `install --dry-run`,
  `uninstall --dry-run`, `proxy --status` and `proxy ca`. These were run
  on macOS while writing these docs and the examples in the
  [user guide](USER_GUIDE.md) are their output.

## Not verified on a real machine

The repository holds no record that any of the following has been run
for real. Treat each as untested until someone does and writes it down.

- **`earwig install` executed as root.** The script is generated,
  syntax-checked and printed by `--dry-run`. On the machine these docs
  were written on, `earwig install --status` reports nothing installed.
- **Full mode with live capture on a real interface.** Capture is tested
  by replaying files through libpcap. Opening `lo0` and the default
  interface, attribution against a live process under load, and what
  macOS does with checksum offload or a VPN interface are not.
- **The "Enable full capture" administrator prompt** (`osascript`). The
  tests use a fake runner.
- **`earwig uninstall`**, including that it restores `/dev/bpf*` and
  leaves Wireshark's ChmodBPF alone when it is installed.
- **Persistence across a reboot** of the launchd job, and the
  log-out-and-in step.
- **The shell integration with your own rc file.** The hook is tested by
  calling it in real `zsh` and `bash` processes, and the installed block
  runs in a real interactive `zsh -i` (`shell_integration.rs`), but with a
  clean temporary rc file: not with a user's own plugins or prompt
  framework, and bash is not driven interactively.
- **The Node adapter against a real `node --inspect`.** Its parser is
  tested against a captured V8 profile and its WebSocket client against
  an in-process server; no test starts node.
- **Any platform other than macOS.** The stubs compile; nothing more.
- **Long runs.** No test runs a session for hours, so the caps on tables
  and buffers are tested individually, not under sustained load.

## In-process helpers

These docs were first written against commit `55bd8ac`. Commit `6a67d1d`
added this while they were being written. This section was checked
against `6a67d1d` by reading the source and running the suite once.

`cargo test -p earwig-core --test in_process` (4 tests; 3 and about 8 s when this was written) starts
a Python HTTP server and a plain Rust `std::net` server under earwig,
sends requests to their real ports, and checks the decoded flows, the
connection rows and the log lines; for Python also the profile (the app's
own function) and a `tracemalloc` site. A further test checks that
a Python app's outbound plain-HTTP calls (`urllib`, asyncio and `httpx`
style) to a local server show as in-process `->` flows.

Each test **prints why and passes** when it cannot run: the build has no
interposer, no Python 3.8+ is found (`EARWIG_TEST_PYTHON` picks one; else
`uv python find`, then `python3`), or the interpreter is one macOS keeps
the interposer out of. A green run is therefore not proof the path was
exercised; read the output with `-- --nocapture`. On the machine these
docs were written on, the Python found was a uv-managed CPython 3.13 and
a real `earwig run` of a Python server showed an `[in-process]` row.

Unit tests beside the code cover the wire format (`inproc/proto.rs`), the
receiver's decoding, the code-signature reading (`inproc/macho.rs`) and
the agent server. `ux_tour` covers the new guidance lines.

**A flaky test, fixed.** In one full `cargo test --workspace` run,
`inproc::agent::tests::hello_request_reply_and_disconnect` failed at its
last assertion (`seen == [1, 0]`). The cause was a race in the agent
server: concurrent change reports could deliver a stale list last. Reports
now go one at a time, and the test waits for the report, not the list.
It has not been re-run in a loop for this guide.

Not verified: Node and Go servers under the interposer by test; the
overhead figures in the README; hardened-runtime and SIP-protected
programs for real (the prediction is unit-tested against signatures).
