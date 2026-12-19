# Testing earwig

What is tested, how to run it, what the screenshot tours are for, and
what no test covers. The gates a change must pass are in
[DEVELOPER.md](DEVELOPER.md#the-gates).

Tests use no network beyond loopback and no privileges. Nothing in the
suite runs `sudo`, opens a BPF device, or touches your keychain, your
shells, the CA or the shared proxy's state. One exception to "writes only
to temporary directories": tests that launch a program with default
options (`profile_session.rs`, `ux_real.rs`, a unit test in
`session/mod.rs`) make earwig write its
[in-process helper files](#in-process-helpers) to
`~/Library/Application Support/earwig/helpers/`. `in_process.rs` uses its
own directory.

## The layers

Cheapest first. Counts are for commit `6a67d1d`.

| Layer | Where | Tests | Time (debug) |
| --- | --- | --- | --- |
| Unit | `#[cfg(test)]` beside the code, plus `capture/tests.rs`, `session/capture/tests.rs`, `aws/tests.rs`, `proxy/tests.rs`, `proxy/shell_tests.rs` | 284 in `earwig-core` (264 without the `pcap` and `proxy` features), 10 in `earwig-ui`, 1 in `earwig` | about 1 s |
| Wire format | `crates/earwig-core/tests/stream_roundtrip.rs` | 8 | instant |
| Real processes | `crates/earwig-core/tests/profile_session.rs`, `ux_real.rs`, `in_process.rs` | 5 + 1 + 3 | about 13 s |
| Widgets | `crates/earwig-ui/tests/render.rs`, `glyphs.rs` | 8 + 2 | under 1 s |
| CLI | `crates/earwig/tests/cli_shared_proxy.rs` | 3 | about 2 s |
| Screenshot tours | `crates/earwig/tests/ui_tour.rs`, `ux_tour.rs` | 1 + 1 | about 90 s and 35 s |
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

No other command has a test that runs the binary. For `list`, `caps`,
`info`, `stream`, `run`, `restart`, `profile`, `export`, `aws` and
`install`, the SDK functions underneath are tested; the argument
handling and the human output in `cli.rs` are not.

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
| Covers | the shell, the left panel (groups, filter, multi-select, tooltips, narrow widths), the run box, Traffic (full, reduced, HTTP, HTTP/2, gRPC, proxied and decrypted), Connections, Logs, Profile (functions, modules, call tree, flame graph, heap, leaks, allocation sites, a Node profile), empty and exited sessions, opening and exporting a session, the shell proxy, the AWS tab | the Overview, the Logs explanations, the restart and enable-capture dialogs, the launched-program console, access-log rows, the reduced-mode banner, the running tap, coloured tabs and badges |
| Sizes | dark and light at 1400×900, dark at 900×600 | dark and light at 1400×900 and 900×600 |
| Output | 150 PNGs, `assertions.txt` (385 lines) | 72 PNGs, `assertions.txt` (184 lines) |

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

- `ui_tour`'s shell-proxy scenes start the shared proxy in the test
  process with a temporary state directory and CA (removed afterwards),
  and pose a `sleep` child as a proxy run by another earwig.
- `ux_tour` uses demo sessions (`Session::open_demo`): they look live but
  watch no process and refuse every action on one, so clicking Restart or
  Tap shows the refusal. "Enable full capture" runs with a fake
  administrator prompt that only records the call. One scene starts a
  throwaway Python server, clicks its card and checks that the session
  opens on the Overview, that the Overview names the same project and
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
- **The shell integration at a real interactive prompt.** The hook is
  tested by calling it in real `zsh` and `bash` processes, not through
  an interactive session with a user's own rc file, plugins or prompt
  framework.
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

`cargo test -p earwig-core --test in_process` (3 tests, about 8 s) starts
a Python HTTP server and a plain Rust `std::net` server under earwig,
sends requests to their real ports, and checks the decoded flows, the
connection rows and the log lines; for Python also the profile (the app's
own function) and a `tracemalloc` site.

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

**One flaky test seen.** In one full `cargo test --workspace` run,
`inproc::agent::tests::hello_request_reply_and_disconnect` failed at its
last assertion (`seen == [1, 0]`, `agent.rs:352`). It passed in nine
reruns. The test waits for the agent list to empty and then reads what
the change callback recorded, which looks like a race between the two.
Not fixed here.

Not verified: Node and Go servers under the interposer by test; the
overhead figures in the README; hardened-runtime and SIP-protected
programs for real (the prediction is unit-tested against signatures).
