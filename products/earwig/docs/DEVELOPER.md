# earwig developer guide

Building, the gates, where things live, how to add the common things, the
conventions that keep the SDK embeddable, and how another Rust app embeds
`earwig-core`. [ARCHITECTURE.md](ARCHITECTURE.md) explains the design;
[TESTING.md](TESTING.md) the tests.

## Contents

- [Build and run](#build-and-run)
- [The gates](#the-gates)
- [Repository layout](#repository-layout)
- [Conventions](#conventions)
- [Adding things](#adding-things)
- [SDK integration guide](#sdk-integration-guide)
- [Refreshing the AWS IP ranges](#refreshing-the-aws-ip-ranges)
- [In-process helpers](#in-process-helpers)

## Build and run

Rust 1.97, edition 2024, macOS. libpcap ships with macOS; nothing else
needs installing.

```sh
cargo build --workspace
cargo run -p earwig                       # the window
cargo run -p earwig -- list               # any CLI command after --
cargo run -p earwig -- run -- python3 -m http.server 8000
cargo run -p earwig-core --example consumer -- 8000     # the SDK, no UI
```

A debug build is fine for everything except judging the window's frame
rate.

Two known programs to point earwig at:

```sh
cargo run -p earwig-core --example profile_target   # a slow function, a growing buffer, a small leak
node crates/earwig-core/examples/profile_target.js  # the same idea for the Node adapter
```

There is no installer and no release process yet. Version 0.1.0 is
unreleased.

## The gates

All of these pass on a change before it is committed:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo check -p earwig-core                       # the SDK with no libpcap and no TLS
cargo check -p earwig-core --features pcap
cargo check -p earwig-core --features proxy
cargo check -p earwig-core --features pcap,proxy
RUSTDOCFLAGS="-D warnings" cargo doc -p earwig-core -p earwig-ui --no-deps
```

The four `cargo check` lines matter because `cargo test --workspace`
builds `earwig-core` with both features on (the `earwig` crate enables
them and Cargo unifies features across the workspace). A consumer that
links `earwig-core` alone gets neither, and code that only compiles with
a feature on breaks that consumer without breaking any test.

`cargo test --workspace` takes about two and a half minutes in a debug
build; almost all of it is the two screenshot tours. While iterating:

```sh
cargo test -p earwig-core                 # ~15 s; without pcap and proxy (their tests are skipped)
cargo test -p earwig-core --features pcap,proxy
cargo test -p earwig-ui
```

## Repository layout

```
earwig/
├── Cargo.toml                 workspace; version, edition, egui/eframe pins
├── README.md                  the short entry point
├── CHANGELOG.md
├── docs/
└── crates/
    ├── earwig-core/
    │   ├── src/
    │   │   ├── lib.rs         the public surface (re-exports)
    │   │   ├── session/       Session, Hub, worker threads
    │   │   ├── event.rs  model.rs  export.rs  overview.rs    wire types
    │   │   ├── table.rs       Tabular, Query, columns
    │   │   ├── listeners/     discovery and AppInfo
    │   │   ├── capture/  decode.rs  net/                     packets to flows
    │   │   ├── logparse.rs  accesslog.rs
    │   │   ├── proxy/  tap.rs
    │   │   ├── profile/
    │   │   ├── aws.rs  aws_ranges.rs  services.rs  body.rs  redact.rs
    │   │   ├── caps.rs  install.rs  admin.rs
    │   │   ├── inspect.rs  restart.rs
    │   │   └── platform/      the only place that calls the OS
    │   ├── data/aws-ip-ranges.txt
    │   ├── examples/          consumer.rs, profile_target.{rs,js}, aws_ranges.rs
    │   └── tests/             integration tests and fixtures/
    ├── earwig-ui/
    │   ├── src/               one file per widget; lib.rs re-exports
    │   └── tests/             render.rs, glyphs.rs
    └── earwig/
        ├── src/
        │   ├── main.rs        clap definitions and dispatch
        │   ├── cli.rs  cli/   one function per command
        │   ├── app.rs  app/   the window shell; app/tour.rs for the tours
        │   ├── detach.rs      the window started from a terminal runs on its own (window.log)
        │   └── lib.rs         exposes `app` to the tests
        └── tests/             ui_tour.rs, ux_tour.rs, cli_shared_proxy.rs, support/
```

`.gitignore` keeps `*.pem`, `*.key`, `*.pcap`, `*.pcapng` and `.env*` out
of the repository. Do not commit a capture or a CA.

## Conventions

These are the rules a reviewer checks. Each exists because another app
links `earwig-core`.

### Core stays UI-free

Nothing in `earwig-core` may name an egui type, a colour or a pixel size.
If a consumer with its own UI would need the logic, it goes in core:
sort and filter (`table`), cell text (`Tabular::cell`), details text,
flame graph layout (`profile::flame`), the picker's grouping
(`earwig-ui/src/picker/model.rs` is the one deliberate exception: it is
egui-free but lives beside its widget).

### No async runtime, no global state

Threads and blocking I/O only. A consumer must not have to bring tokio,
and must be able to run several sessions and drop them in any order. No
`static` state: a `Session` owns everything it starts and `Drop` stops
it. Every helper tool runs under a `ToolGuard` the session cancels.

### The public API is additive

- Public enums a consumer matches on are `#[non_exhaustive]`: `Event`,
  `Error`, `Feature`, `FlowKind`, `HostSource`, `WireType`,
  `AdminOutcome`, `proxy::EnvValue`. Add variants at the end.
- Public structs that will grow are `#[non_exhaustive]` too
  (`ProxyStatus`, `TapStatus`, `AppInfo`, `AccessLog`, `RestartPlan`,
  `Recorded`). Option structs a consumer builds (`SessionOptions`,
  `ProxyOptions`, `ProfileRequest`, `RestartOptions`) are not, so they
  implement `Default` and every example writes `..Default::default()`.
  Do the same in new code and adding a field breaks nobody.
- Do not remove or rename a public item without a major version.

### Serde: defaults in, nothing removed

The JSON stream and the export are read by other programs and by older
and newer earwigs.

- A new field on a wire type gets `#[serde(default)]`.
- A new optional part of `SessionExport` also gets
  `skip_serializing_if`.
- A new `Event` variant is added to `KNOWN_TYPES` in `event.rs` and to
  `Event::kind`.
- An enum that may gain values has an `Unknown` variant with
  `#[serde(other)]`.
- Removing or renaming a field, or changing its meaning, bumps
  `SCHEMA_VERSION`. Do not do it casually.

`tests/stream_roundtrip.rs` is where a wire change gets its test.

### Parsers never panic and never grow without bound

Anything that reads bytes from the network or text from a tool is a pure
function that returns `None` or an error value on input it does not
understand. Every buffer and table has a named `MAX_*` constant. A parser
gets a test with truncated and garbled input.

### Platform code lives in `platform/`

Only `platform/` calls libproc, sysctl or a system tool. The rest of the
crate sees plain data, and the parsers for tool output (`parse.rs`,
`profile/`) are tested with captured fixtures. A new macOS call needs a
stub in `platform/other.rs` or `proc_other.rs` so other targets still
compile.

### Never root, never the user's files

earwig does not run as root and does not run `sudo` except in the
packet-capture step of `earwig install` / `uninstall`. The one dotfile
edit is the marked block that `earwig install` (or `--shell-only`, or the
window's button) adds to `${ZDOTDIR:-$HOME}/.zshrc` and, if it exists,
`~/.bashrc`, and that `uninstall` removes again; it goes through
`earwig_core::proxy::rc` (atomic, mode kept, nothing else touched).
`shell-init` itself only prints. earwig does not touch a keychain or
trust store. See
[security.md](security.md#what-earwig-never-does).

### Other

- Fix clippy by restructuring, not with `#[allow]`.
- Comments say why. Module docs (`//!`) say what the module owns; keep
  them true, they are the first thing the next reader sees.
- Every non-ASCII character the window draws must be in egui's default
  fonts; `earwig-ui/tests/glyphs.rs` fails otherwise.
- A user-visible change gets a `CHANGELOG.md` entry under `[Unreleased]`
  in the same commit.

## Adding things

### A log format

Line formats are tried in order in `logparse::parse_line`: JSON, Rust
panic lines, logfmt, text with a level word, else raw.

1. For a text shape, extend `parse_text` (the level-word scan) rather
   than adding a parallel parser. For a new structured format, add a
   `parse_<name>` that returns `Option<ParsedLine>` and call it from
   `parse_line` before the more general ones.
2. Return `None` quickly for lines that are not yours. `parse_line` runs
   on every line of every session.
3. Add tests beside the others in `logparse.rs` with real lines, and one
   with garbage.

For an **access-log** format (so lines become request rows): add a
function in `accesslog.rs` returning `Option<AccessLog>`, call it from
`parse_access`, and list the format in the module doc. `parse_access`
rejects lines without an HTTP method word first; keep that cheap path.

### A protocol decoder

1. Write the parser in `net/<name>.rs` as a pure state machine: feed
   bytes in order, get events out, bounded, never panics. Test it there
   with captured bytes (put a fixture in `tests/fixtures/` if it is
   large).
2. Teach `decode.rs` about it: a variant of its `Mode`, detection in
   `AppDecoder::detect` from the first bytes, and the mapping from the
   parser's events to `Flow` updates in `feed`. Capture, the proxy and
   the tap then all get it.
3. Add a `FlowKind` variant (at the end; the enum is `#[non_exhaustive]`
   and unknown kinds deserialize as `Unknown`) and its `as_str`.
4. Put protocol-specific data on `Flow` as an `Option<...>` field with
   `#[serde(default)]`, as `grpc` is.
5. Apply redaction to anything that can carry credentials, in
   `decode.rs`, before the flow leaves.
6. Add a `Feature` in `caps.rs` (variant, `label`, a line in `build`) if
   users should see whether it works.
7. In `table.rs`, give the kind its cell text and summary; in
   `earwig-ui/src/views.rs`, its details and badge.
8. Add a row to the tour data (`earwig/tests/support/mod.rs`) so the
   screenshot tour shows it.

### An AWS service or protocol

Everything is in `aws.rs`, tested in `aws/tests.rs`.

- **A service on an existing protocol.** Make the host name resolve:
  `services::aws_label` maps a hostname label to the display name. For a
  JSON-protocol service, add its `X-Amz-Target` prefix to
  `target_service`. For a REST service, add its paths to
  `rest_operation`. Then name its resources: `json_resources` picks the
  common request keys (`TableName`, `QueueUrl`, ...).
- **Service-specific detail.** Add a function like `dynamodb()` or
  `bedrock()` that fills `AwsCall::details`, and call it from `analyze`.
- **A protocol.** Add an `AwsProtocol` variant and its branch in
  `analyze`.

Work only from `Flow::http` and `Flow::response`: they are bounded and
already redacted. Never try to recover a redacted value. A test builds a
`Flow` from a real request and response and asserts on the `AwsCall`.

### A table column

1. Add the variant to the column enum in `table.rs` (`FlowColumn`, ...).
2. In the row's `Tabular` impl: add it to `columns()`, at the end unless
   it reads better elsewhere (`FlowColumn::Process` went at the end;
   `FlowColumn::Summary` sits after Request, and `FlowColumn` is not
   `#[non_exhaustive]`, so a new variant is visible to matchers), and handle it in `column_title`, `cell` and `sort_key`.
   `sort_key` decides what `>N` filters compare against.
3. In `earwig-ui`, add its width to the table's `TableStyle::widths`
   (same order as `columns()`), its hide priority with
   `TableView::with_priorities` (0 stays, higher hides first when the
   window is narrow), a minimum width with `with_min_widths`, hover text
   with `with_hover` if the cell has more to say, and a tone in the `color` function if it
   has one.
4. The CLI's human output is separate (`cli.rs`, `human_flow` and
   friends); add it there if it belongs on a terminal line.

Column enums serialize in snake case and are part of the public API.

### A session source

A source is a thread that learns something about the process and emits
it.

1. Put it in `session/<name>.rs`. Its entry point takes `Arc<Hub>`.
2. Start it from `Session::start` (always) or `start_network` (needs the
   connection tracker) with `spawn_named("earwig-<name>", ...)`. If it is
   optional, add a field to `SessionOptions` with a default that keeps
   existing behaviour.
3. Loop on `hub.stopping()`. Sleep in short naps so `stop` is prompt.
4. Emit through `hub.emit(Event::...)` and explain gaps with
   `hub.notice(level, ...)`. Never write to stdout or stderr from core.
5. If it runs a helper process, hold a `ToolGuard` from
   `hub.new_guard()`.
6. If work must complete before `exited` (flushing, a last window),
   return a `Finisher` and add it to the chain in `start_network`.
7. If it produces a new kind of data, add the `Event` variant and store
   it in `Hub::emit`, replay it in `Hub::subscribe`, and add it to
   `SessionExport` and `Session::open_export`. Miss one and live,
   subscribed-late and reopened sessions disagree.
8. If users should know whether it works here, add a `Feature`.

### A CLI command

1. Add a variant to `Cmd` in `earwig/src/main.rs`. The doc comment is the
   help text. Reuse `StreamOpts`, `ProfileArgs` and `LaunchArgs` with
   `#[command(flatten)]` rather than redefining flags.
2. Add `pub fn <name>(..., json: bool) -> i32` in `cli.rs` (or a file
   under `cli/`) and dispatch to it from `main`.
3. Support `--json`: one object through `print_json` for a one-shot
   command. Report failure with `fail(json, msg)`, which prints
   `{"error": ...}` or `earwig: ...` and returns 1.
4. A command that follows a session must stop on SIGINT, SIGTERM and
   SIGHUP and still write its export: use `pump`, as `stream` does.
5. If it runs the real binary against state, test it like
   `tests/cli_shared_proxy.rs`: temporary `EARWIG_STATE_DIR` and
   `EARWIG_CA_DIR`.
6. Add it to [USER_GUIDE.md](USER_GUIDE.md#command-reference).

### A UI tab

1. Write the view in `earwig-ui/src/<name>.rs`: a struct with
   `push`/`set` methods fed from events and a `show(&mut self, ui)`.
   Export it from `lib.rs` so a consumer can use it without
   `SessionView`.
2. Add a `Tab` variant in `views.rs`, feed the view in
   `SessionView::pump`, list the tab in `SessionView::show` (see how AWS
   appears only when it has rows) and draw it.
3. Use `Tone` and `Hue` from `theme.rs` for colour; never a literal
   colour. Check both themes.
4. Say why when the tab is empty; an empty table with no explanation is a
   bug.
5. Add a render test in `earwig-ui/tests/render.rs` and scenes to
   `earwig/tests/ui_tour.rs`. Look at the PNGs.

## SDK integration guide

This is for another Rust app (Pluck is the intended first one) that wants
earwig's data, with or without earwig's widgets.

Every example below was compiled, as written, against the committed API
(`earwig-core` with the `proxy` feature, `earwig-ui`, egui and eframe
0.36). The repository's own end-to-end consumer is
`crates/earwig-core/examples/consumer.rs`; when an example here and that
file disagree, the file is right and this page needs fixing.

### Depend on it

```toml
[dependencies]
earwig-core = { path = "../earwig/crates/earwig-core" }                 # no libpcap, no TLS, no interposer, no C build
# earwig-core = { path = "...", features = ["interpose"] }              # + the in-process interposer (needs clang)
# earwig-core = { path = "...", features = ["pcap"] }                   # + packet capture
# earwig-core = { path = "...", features = ["proxy"] }                  # + the HTTPS proxy
# earwig-ui   = { path = "../earwig/crates/earwig-ui" }                 # egui 0.36 widgets
```

Without `pcap` the crate never links libpcap and every session is in
reduced mode. Without `proxy`, `Session::proxy` and
`Session::shared_proxy` do not exist and launching with
`SessionOptions::proxy` set fails with `Error::Proxy`. Everything else is
the same.

`earwig-ui` needs your app on egui 0.36.

### What you get

| Need | Call |
| --- | --- |
| what works on this machine | `capabilities()` |
| what is listening | `list_listeners()`, `ListenerScanner` |
| what a process is, once | `process_overview(pid, cpu_window)` |
| watch a running process | `Session::attach(pid)`, `attach_with(pid, opts)` |
| start and watch a command | `Session::launch(&argv)`, `launch_with(&argv, opts)` |
| live events | `session.subscribe()` |
| stored rows | `session.connections(&q)`, `flows(&q)`, `logs(&q)`, `functions(&q)` |
| profiling | `start_profile`, `start_heap_polling`, `snapshot_heap`, `check_leaks`, `collect_alloc_sites` |
| see full requests without privileges | `start_tap`, `stop_tap`, `tap_status` |
| restart under earwig | `restart_plan()`, `restart(&plan, &opts, session_opts)` |
| save and reopen | `export_to(path)`, `Session::load(path)` |
| stop | `session.stop()`, or drop it |

### Lifetime rules

- A `Session` owns its threads, any helper tool it runs, and any process
  it launched. `stop()` or dropping it stops and kills all of them. Keep
  the `Session` alive for as long as you want data.
- `subscribe()` may be called any number of times, at any time. Each
  receiver gets the state so far, then live events.
- `Event::Exited` is always the last event. After it the session is
  stopped; the query methods still work on what was stored.
- No method blocks for long except `restart` (it waits for the process to
  stop and its ports to free) and the `Session::launch*` spawn itself.
  Profiling calls return at once and deliver results as events.
- `Error` is `#[non_exhaustive]`. `Error::Unavailable` means "not
  possible for this session now": the process has exited, or the session
  is a recording.

### Capabilities and listeners

```rust
use earwig_core::{AppCategory, Feature, ListenerScanner, capabilities, list_listeners};

fn main() -> earwig_core::Result<()> {
    // What this build can observe on this machine, and how to fix what it cannot.
    let caps = capabilities();
    println!("{}", caps.summary);
    if !caps.has(Feature::PacketCapture) {
        for f in caps.missing() {
            println!("  no {}: {}", f.feature.label(), f.detail);
        }
    }

    // One row per (port, pid). `app` says what the process is.
    for l in list_listeners()? {
        let title = l.app.as_ref().map_or(l.name.as_str(), |a| a.title.as_str());
        println!(":{:<5} pid {:<6} {title}", l.port, l.pid);
    }

    // For a list that refreshes: the scanner caches the per-process work.
    let mut scanner = ListenerScanner::new();
    let mine: Vec<_> = scanner
        .scan()?
        .into_iter()
        .filter(|l| l.app.as_ref().is_some_and(|a| a.category == AppCategory::Project))
        .collect();
    println!("{} of them are your projects", mine.len());
    Ok(())
}
```

Run `ListenerScanner::scan` on a background thread: the first scan reads
a few files per process.

### Attach and subscribe

```rust
use std::time::Duration;

use earwig_core::{Event, Session, SessionOptions, UnifiedLog};

fn main() -> earwig_core::Result<()> {
    let pid: u32 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(4242);

    let session = Session::attach_with(
        pid,
        SessionOptions {
            poll_interval: Duration::from_millis(250),
            unified_log: UnifiedLog::Never,
            ..Default::default()
        },
    )?;

    // The receiver first replays the state so far (`started`, notices,
    // stored rows), then carries live events. `exited` is always last.
    let events = session.subscribe();
    loop {
        let Ok(env) = events.recv_timeout(Duration::from_millis(200)) else {
            continue; // nothing new; a UI would repaint here
        };
        match env.event {
            Event::Started(info) => println!("watching {} in {:?} mode", info.process.name, info.capabilities.mode),
            Event::Connection(c) => println!("conn {} {}:{}", c.state.as_str(), c.host_or_ip(), c.remote.port()),
            Event::Flow(f) => println!("flow {} {}", f.kind.as_str(), f.summary()),
            Event::Log(l) => println!("log  {} {}", l.level.as_str(), l.message),
            Event::Notice(n) => println!("note {}", n.message),
            Event::Exited(e) => {
                println!("exited: code {:?} signal {:?}", e.code, e.signal);
                break;
            }
            // Event is #[non_exhaustive]: always keep a catch-all arm.
            _ => {}
        }
    }
    Ok(())
}
```

`Connection` and `Flow` events are **upserts**: a later event with the
same `id` replaces the earlier row. `Leaks`, `AllocSites`, `Proxy`,
`Overview` and `Tap` each replace the previous one of their kind.

In a UI, do not block on the receiver. Call `try_recv` in a bounded loop
each frame, as `SessionView::pump` does.

`SessionOptions` defaults: connections, capture and logs on; children
included; 500 ms poll; 16 KiB log backfill; caps of 10 000 connections,
20 000 flows and 50 000 log lines; no profiling; secrets redacted; no
proxy.

### Read the tables

```rust
use earwig_core::{ConnColumn, FlowColumn, LogColumn, Query, Session, SortDir};

fn main() -> earwig_core::Result<()> {
    let session = Session::attach(4242)?;
    std::thread::sleep(std::time::Duration::from_secs(2));

    // Sort, per-column filters and search are the same ones the window uses.
    let busiest = session.connections(&Query::default().sorted(ConnColumn::BytesOut, SortDir::Desc));
    let errors = session.flows(
        &Query::default()
            .filter(FlowColumn::Status, ">=500")
            .filter(FlowColumn::Host, "!localhost")
            .sorted(FlowColumn::Duration, SortDir::Desc),
    );
    let timeouts = session.logs(&Query::default().filter(LogColumn::Level, "error").search("timeout db"));

    println!(
        "{} connections, {} failing requests, {} matching log lines (of {} stored)",
        busiest.len(),
        errors.len(),
        timeouts.len(),
        session.log_count()
    );
    for c in busiest.iter().take(5) {
        println!("{:>10} out  {}", c.bytes_out.unwrap_or(0), c.host_or_ip());
    }
    Ok(())
}
```

Filter syntax per column, case-insensitive: `text`, `!text`, `>N`, `>=N`,
`<N`, `<=N`, `=N`. Search: every whitespace-separated term must appear in
the row. The query methods return clones; call them when you need a
snapshot, not every frame on a large table. For your own row type,
implement `Tabular` and use `TableData<T>` and `table::select`.

### Launch a command

```rust
use earwig_core::{Event, ProfileOptions, Session, SessionOptions};

fn main() -> earwig_core::Result<()> {
    let session = Session::launch_with(
        &["python3", "server.py"],
        SessionOptions {
            profile: ProfileOptions { malloc_stacks: true, ..Default::default() },
            ..Default::default()
        },
    )?;
    for env in session.subscribe() {
        match env.event {
            Event::Log(l) => println!("{} {}", l.source_label(), l.message),
            Event::Exited(e) => {
                println!("exit code {:?}", e.code);
                break;
            }
            _ => {}
        }
    }
    Ok(())
    // Dropping `session` kills the program if it still runs.
}
```

The command is an argv, not a shell line. To accept what a user typed,
pass `["/bin/sh", "-c", line]` as the window does. The child's stdin is
`/dev/null` unless `SessionOptions::inherit_stdin` is set.

`SessionOptions::in_process` is `InProcessOptions::OFF` by default: set
`InProcessOptions::ON` to get requests and Python functions of the
launched program (see [In-process helpers](#in-process-helpers)).

To pass a signal on, as `earwig run` does, call
`session.signal_launched(libc::SIGTERM)` instead of killing the pid
yourself. It signals the program and remembers its descendants, and
`Session::stop` then ends the ones that outlive it (SIGTERM, SIGKILL after
2 s). It returns `false` when nothing was launched or it has been reaped.
The overview of a launched session describes the process in the launched
tree that listens (so `uv run server.py` shows the Python server), once
one does or after 6 s.

### Profile and heap

```rust
use std::time::Duration;

use earwig_core::{Event, FuncColumn, ProfileRequest, Query, Session, SortDir};

fn main() -> earwig_core::Result<()> {
    let session = Session::attach(4242)?;
    let events = session.subscribe();

    session.start_profile(ProfileRequest { duration: Duration::from_secs(3), ..Default::default() })?;
    session.start_heap_polling(Duration::from_secs(2))?;

    // Results arrive as events; the window ends with a ProfileSample.
    for env in &events {
        match env.event {
            Event::ProfileSample(p) => {
                println!("{} samples, {} warnings", p.sample_count, p.warnings.len());
                break;
            }
            Event::HeapSnapshot(h) => println!("footprint {:?}", h.physical_footprint),
            Event::Exited(_) => break,
            _ => {}
        }
    }
    session.stop_heap_polling();

    for f in session
        .functions(&Query::default().sorted(FuncColumn::SelfTime, SortDir::Desc))
        .iter()
        .take(10)
    {
        println!("{:5.1}% {}", f.self_pct(), f.function);
    }
    println!("heap trend: {:?} bytes/s", session.heap_growth().bytes_per_sec);

    session.check_leaks()?; // -> Event::Leaks
    if session.profile_status().malloc_stacks {
        session.collect_alloc_sites()?; // -> Event::AllocSites
    }
    Ok(())
}
```

Profiling pauses the target briefly, so it is never on by default. Show
`ProfileSample::warnings` to the user: they say when frames have no
symbols, when a Node process was sampled natively, when the process
exited mid-window. `ProfileRequest { repeat: true, .. }` captures window
after window until `stop_profile()`. Heap polling is never faster than
once a second. `profile::flame_layout` gives flame graph rectangles in a
unit-wide space for your own drawing.

### Tap, export, reopen

```rust
use earwig_core::{Session, SessionExport};

fn main() -> earwig_core::Result<()> {
    let session = Session::attach(4242)?;

    // Relay 127.0.0.1:<free port> -> the app's lowest listening port.
    let tap = session.start_tap(None, None)?;
    println!("send requests to {}", tap.url().unwrap_or_default());
    std::thread::sleep(std::time::Duration::from_secs(30));
    session.stop_tap();

    // Everything the session stored, as one versioned JSON file.
    let path = std::env::temp_dir().join(session.export().file_name());
    session.export_to(&path)?;

    // Reopen it: the query methods and subscribe() work offline.
    let recorded = Session::load(&path)?;
    assert!(recorded.recorded().is_some());
    println!("{} flows in the export", recorded.flow_count());

    // Or handle the document yourself.
    let doc = SessionExport::load(&path)?;
    println!("format {} schema {}", doc.format, doc.schema);
    Ok(())
}
```

An export holds whatever the session saw. Read
[security.md](security.md#what-an-export-can-contain) before your app
writes one somewhere shared.

### HTTPS of a launched program (feature `proxy`)

```rust
use earwig_core::proxy::ProxyOptions;
use earwig_core::{Event, Session, SessionOptions};

fn main() -> earwig_core::Result<()> {
    let session = Session::launch_with(
        &["curl", "-s", "https://example.com/"],
        SessionOptions {
            proxy: Some(ProxyOptions { passthrough: vec![".pinned.example".into()], ..Default::default() }),
            ..Default::default()
        },
    )?;
    for env in session.subscribe() {
        match env.event {
            Event::Flow(f) if f.decrypted => println!("{}", f.summary()),
            Event::Proxy(p) => println!("proxy on {:?}, {} decrypted", p.address, p.decrypted),
            Event::Exited(_) => break,
            _ => {}
        }
    }
    Ok(())
}
```

Only the launched program gets the proxy and CA variables. Setting
`proxy` on `attach_with` adds a notice and decrypts nothing. Show
`ProxyStatus::rejected_hosts` to the user: those are hosts whose client
refused the certificate. If your app has its own data directory, set
`ProxyOptions::ca_dir` so the CA lives there, and tell the user where it
is. `Session::proxy(opts, reveal)` runs the proxy with no process;
`Session::shared_proxy(opts)` also writes the state file that shells
follow, and fails with `Error::SharedProxyRunning` when one already runs.
It also honours stop requests: `proxy::shared::request_stop` writes
`shared-proxy.stop` and `proxy::shared::stop(dir, wait)` writes it and
waits, returning `StopOutcome` (`NotRunning`, `RemovedStale`, `Stopped`,
`Requested`). That is how `earwig proxy off` stops a proxy that another
process runs. To offer the shell-integration step in your own app, use
`proxy::rc` (`RcEnv::from_env`, `rc_status`, `plan_install`, `install`,
`remove`; `RcChange` and `RcResult` say what happened); the earwig window
does the same through `earwig_ui::shell_proxy_panel`.

### Name projects

`AppInfo::project` is the folder name and `AppInfo::package` is the
manifest's name, when there is one. Pick by the user's choice:
`ProjectNaming {Folder, Package}` (default `Folder`; `as_str`, `parse`,
`label`) with `AppInfo::display_title(naming)`,
`ProjectInfo::display_name(naming)` and
`ProjectInfo::other_name(naming)`, which returns the other name as
`Option<(&'static str, &str)>` for a secondary row. `overview::manifest_name(root)`
and `manifest_name_for(root, exe)` read the manifest directly (the second
resolves a virtual Cargo workspace root to the member that builds
`exe`). `ListenerPicker::naming` / `set_naming` carry the choice in the
list.

### Read the stream from the CLI instead

If linking is not wanted, run `earwig stream <pid>` and parse its lines
with the same types:

```rust
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

use earwig_core::{Envelope, Event, SCHEMA_VERSION};

fn main() -> std::io::Result<()> {
    let mut child = Command::new("earwig")
        .args(["stream", "4242", "--for", "30"])
        .stdout(Stdio::piped())
        .spawn()?;
    let out = BufReader::new(child.stdout.take().expect("piped"));
    for line in out.lines() {
        let Ok(env) = Envelope::from_json_line(&line?) else {
            continue;
        };
        if env.schema != SCHEMA_VERSION {
            eprintln!("earwig speaks schema {}, this consumer {}", env.schema, SCHEMA_VERSION);
            break;
        }
        match env.event {
            Event::Log(l) => println!("{}", l.message),
            Event::Unknown => {} // a type a newer earwig added
            _ => {}
        }
    }
    child.wait()?;
    Ok(())
}
```

From any other language: one JSON object per line, check `schema`, skip
`type`s you do not know, ignore fields you do not know. `seq` counts a
stream's lines from 0 with no gaps.

### Embed the widgets (`earwig-ui`)

The whole thing, picker plus session tabs, in an eframe 0.36 app:

```rust
use std::time::Duration;

use earwig_core::Session;
use earwig_ui::{ListenerPicker, PickerAction, SessionView};

struct Panel {
    picker: ListenerPicker,
    view: Option<SessionView>,
}

impl eframe::App for Panel {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::left("apps").show(root, |ui| {
            if let Some(PickerAction::Open(pids)) = self.picker.show(ui)
                && let Some(pid) = pids.first()
                && let Ok(session) = Session::attach(*pid)
            {
                self.view = Some(SessionView::new(session));
            }
        });
        egui::CentralPanel::default().show(root, |ui| match &mut self.view {
            Some(view) => view.show(ui), // drains the session's events, then draws its tabs
            None => {
                ui.label("pick an app");
            }
        });
        root.ctx().request_repaint_after(Duration::from_millis(250));
    }
}

fn main() -> eframe::Result {
    eframe::run_native(
        "embedded earwig",
        eframe::NativeOptions::default(),
        Box::new(|cc| {
            Ok(Box::new(Panel {
                picker: ListenerPicker::new(&cc.egui_ctx, Duration::from_secs(2)),
                view: None,
            }))
        }),
    )
}
```

- `SessionView::new` takes ownership of the `Session`; dropping the view
  ends it. `view.session()` gives it back by reference.
- `SessionView::show` calls `pump` itself. For a view that is not being
  shown, call `pump()` each frame so its channel does not grow.
- `ListenerPicker::new` starts a scan thread that ends when the picker is
  dropped. `ListenerPicker::with_listeners` takes a fixed list and starts
  nothing.
- `PickerAction::Launch { folder, command }` is returned by the picker's run box
  (`picker.run_box(ui, &mem)`, `earwig_ui::runbox`: give it a `RunMemory`).
- "Enable full capture" runs an administrator prompt. Replace who shows
  it with `SessionView::set_admin_runner` if your app has its own flow.

Or one table of your own, fed from a session you keep:

```rust
use earwig_core::{Event, LogRecord, Session};
use earwig_ui::{TableView, logs_table};

/// One table of your own, fed from a session you own.
struct Logs {
    events: std::sync::mpsc::Receiver<earwig_core::Envelope>,
    table: TableView<LogRecord>,
}

impl Logs {
    fn new(session: &Session) -> Logs {
        Logs { events: session.subscribe(), table: logs_table() }
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        while let Ok(env) = self.events.try_recv() {
            if let Event::Log(l) = env.event {
                self.table.push(l);
            }
        }
        self.table.show(ui, "my-logs");
    }
}
```

The other parts are exported the same way: `flows_table()`,
`connections_table()`, `functions_table()`, `ProfileView`, `FlameGraph`,
`AwsView`, `OverviewView`, `ConsoleView`, `capture_banner`,
`capabilities_line`, `shell_proxy_panel`. `TableView<T>` works over any
`Tabular` row type. Colours come from `Tone` and follow the egui theme.

### What is stable

`earwig-core` is 0.1.0 and unreleased, so nothing is promised yet. The
intent, and what the conventions above protect: the JSON schema is
additive within `SCHEMA_VERSION`; public enums and growing structs are
`#[non_exhaustive]`; option structs have `Default`. Items marked
`#[doc(hidden)]` (`Session::open_demo`, `earwig::app::tour`) exist for
the screenshot tours and are not API.

## Refreshing the AWS IP ranges

When no hostname identifies an AWS endpoint, the remote address is looked
up in a snapshot of AWS's published ranges compiled into the binary
(`crates/earwig-core/data/aws-ip-ranges.txt`). earwig never fetches it at
runtime. To refresh it:

```sh
curl -sSfo /tmp/ip-ranges.json https://ip-ranges.amazonaws.com/ip-ranges.json
cargo run -p earwig-core --example aws_ranges -- /tmp/ip-ranges.json \
  > crates/earwig-core/data/aws-ip-ranges.txt
```

The file is `#` comments, `@SERVICE region` lines starting a group, then
one CIDR prefix per line, each under its most specific service.

## In-process helpers

These docs were first written against commit `55bd8ac`. Commit `6a67d1d`
added this while they were being written. This section was checked
against `6a67d1d` by reading the source and compiling the example below.

**Building.** The `interpose` feature compiles
`crates/earwig-core/interpose/earwig_interpose.c` in `build.rs` with
`clang -dynamiclib -O2 -Wall -Wextra -Werror` for arm64 and x86_64. It is
off by default in `earwig-core`, so an embedder needs no clang, and on
by default in the `earwig` crate (`interpose = ["earwig-core/interpose"]`
in its `default`). `earwig-core`'s own tests turn it on through a
dev-dependency on itself. `EARWIG_CLANG` names another clang and is
checked again when it changes. If clang cannot be run, `build.rs` prints
a `cargo:warning` and builds without the interposer; `earwig caps` then
says "no requests in-process  this build has no interposer: no clang was
found when it was built". The same happens without the feature and off
macOS. The Python agent does not need it.

**Opt in.** `InProcessOptions::default()` is `InProcessOptions::OFF`:
nothing is loaded and nothing is written to disk. `InProcessOptions::ON`
turns both helpers on. A consumer that wants them sets
`SessionOptions::in_process`. `earwig run`, `earwig restart`, the
window's "Run a command" and `SessionView`'s restart options use `ON`;
`--no-in-process` gives `OFF`.

```rust
use earwig_core::{Event, InProcessOptions, Session, SessionOptions};

fn main() -> earwig_core::Result<()> {
    // `ON` loads both helpers. This keeps the Python agent and leaves the
    // interposer out; the default, `InProcessOptions::OFF`, loads neither.
    let opts = SessionOptions {
        in_process: InProcessOptions {
            traffic: false,
            ..InProcessOptions::ON
        },
        ..SessionOptions::default()
    };
    let session = Session::launch_with(&["python3", "app.py"], opts)?;

    for env in session.subscribe() {
        match env.event {
            // Replaces the previous one each time it changes.
            Event::InProcess(status) => {
                println!("traffic: {:?} {:?}", status.traffic.state, status.traffic.detail);
                println!("python:  {:?} {:?}", status.python.state, status.python.detail);
            }
            Event::Flow(flow) if flow.in_process => println!("{flow:?}"),
            Event::Exited(_) => break,
            _ => {}
        }
    }
    Ok(())
}
```

`InProcessOptions::helpers_dir` moves where the dylib and the agent are
written (default `inproc::helpers_dir()`, under the state directory).

**Where things are.** See
[ARCHITECTURE.md](ARCHITECTURE.md#in-process-helpers) for the table of
files. Rules when changing them:

- The interposer's protocol (`inproc/proto.rs`) is additive. Add message
  kinds and header flags; do not change existing ones. The C file and
  `proto.rs` change in the same commit.
- The interposer must never block or fail the program: sends are
  non-blocking and bounded, and a full buffer means a counted drop.
- The agent stays standard-library-only and must run any existing
  `sitecustomize`.
- New fields on `Flow`, `FunctionTime` and `HeapSnapshot` follow the
  serde rules above.

Not covered: a recipe for interposing another call or adding an agent
request. Nobody has done either since the first version; read
`receiver.rs` and `agent.rs`.
