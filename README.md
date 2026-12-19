# earwig

Watch a local app's connections and logs on macOS. Pick a process listening
on a local port (or start one under earwig) and see what it connects to and
what it logs, in sortable, filterable tables.

Status: phase 1. Connections, logs, the CLI and the SDK work without any
privileges ("reduced mode"). Traffic (packet capture, HTTP decode, SNI),
Profile (sampling, heap) and `earwig install` arrive in later phases; their
tabs say so.

## Use

```sh
cargo run --release              # the window
earwig list [--json]             # processes listening on local TCP ports
earwig caps [--json]             # full or reduced mode, and what is missing
earwig stream <pid> [--for SECS] # events as newline-delimited JSON
earwig run [--json] -- <cmd...>  # start <cmd> under earwig; stdout/stderr become log lines
```

`stream` and `run` options: `--no-connections`, `--no-logs`,
`--unified-log auto|always|never`, `--no-children`, `--poll-ms N`.
`stream` prints JSON whenever stdout is not a terminal. `run` exits with the
command's exit code; Ctrl-C goes to the command, and earwig exits after it.

In the window: tick processes on the left and press Open (or double-click
one), or type a command to run. Each session has Traffic, Connections, Logs
and Profile tabs. Click a header to sort (again to reverse), type in the box
under a header to filter that column (`text`, `!text`, `>N`, `<=N`, `=N`),
search across all columns, pause, clear, click a row for details.

## What it sees (reduced mode, no sudo)

- **Connections**: the process's sockets (and its children's), polled with
  `nettop` (per-socket bytes in/out; libproc without bytes as a fallback).
  Remote IPs are named by reverse DNS; services are labelled from the
  hostname (AWS service and region from `*.amazonaws.com`, other cloud APIs)
  or the port (Postgres, Redis, MySQL, MongoDB, Kafka, ...). Connections that
  open and close between two polls (default 500 ms) are not seen; packet
  capture in a later phase closes that gap.
- **Logs**: log-like files the process has open (found with libproc,
  `lsof` as fallback), else the unified log (`log stream --process`). For
  `earwig run`, stdout and stderr. Lines are parsed as JSON, logfmt or
  `LEVEL msg` text (tracing, env_logger, Python logging, Rails, ...);
  anything else keeps its raw text as the message.

## SDK

Three crates:

- `earwig-core`: the SDK. No UI, no async runtime, no global state; each
  session owns its threads. Cargo feature `pcap` is reserved for packet
  capture, so consumers can build without libpcap.
- `earwig-ui`: egui 0.36 widgets drawing core types (`TableView`,
  `ListenerPicker`, `SessionView`).
- `earwig`: this app (eframe window + CLI).

```rust
use earwig_core::{list_listeners, Session, Event, Query, LogColumn, SortDir};

let listeners = list_listeners()?;                 // Vec<Listener>: port, pid, name, command
let session = Session::attach(listeners[0].pid)?;  // or Session::launch(&["cargo", "run"])
println!("{}", session.capabilities().summary);    // "reduced mode: no packet capture, ..."

for env in session.subscribe() {                   // current state first, then live events
    match env.event {
        Event::Connection(c) => { /* upsert by c.id */ }
        Event::Log(l) => { /* l.level, l.source_label(), l.message */ }
        Event::Exited(_) => break,
        _ => {}
    }
}
let worst_first = session.logs(&Query::default().sorted(LogColumn::Level, SortDir::Desc));
```

See `crates/earwig-core/examples/consumer.rs`.

### Stream format

`earwig stream` (and `run --json`) print one `Envelope` per line:

```json
{"schema":1,"session":"4242-1734567890123","seq":0,"pid":4242,"ts_ms":1734567890124,
 "event":{"type":"started","data":{...}}}
```

Event types: `started`, `connection` (upsert by `data.id`; a final one has
`state: "closed"`), `log`, `notice`, `exited`, and, in later phases, `flow`,
`profile_sample`, `heap_snapshot`. `seq` counts a stream's lines from 0 with
no gaps. Within one `schema` version fields are only added; consumers should
skip unknown `type`s (the Rust types map them to `Event::Unknown`).

## Develop

```sh
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
```

Rust 1.100, edition 2024, egui/eframe 0.36 (matching Pluck).
