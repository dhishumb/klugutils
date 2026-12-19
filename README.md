# earwig

Watch a local app's connections, traffic, logs, CPU profile and heap on
macOS. Pick a process listening on a local port (or start one under earwig)
and see what it connects to, the HTTP it serves and sends, what it logs,
where its time goes and how its memory grows, in sortable, filterable
tables.

Status: phase 3. Connections, logs, profiling, heap analysis, export, the
CLI and the SDK work without any privileges ("reduced mode"). After a
one-time `earwig install`, packet capture adds the Traffic tab ("full
mode").

## Use

```sh
cargo run --release              # the window
earwig list [--json]             # processes listening on local TCP ports
earwig caps [--json]             # full or reduced mode, what is missing, how to fix it
earwig stream <pid> [--for SECS] # events as newline-delimited JSON
earwig run [--json] -- <cmd...>  # start <cmd> under earwig; stdout/stderr become log lines
earwig profile <pid> [--for SECS] [--heap] [--leaks] [--alloc-sites] [--json]
                                 # where the time goes (sampled), heap growth, leaks
earwig export <pid> [--for SECS] [-o FILE]  # record, then write one JSON file
earwig open FILE                 # open an exported session in the window
earwig install                   # one-time, with sudo: allow packet capture (see below)
earwig install --status          # what is installed and whether capture works (no sudo)
earwig install --dry-run         # print the script install would run as root
earwig uninstall [--dry-run]     # undo install
```

`stream`, `run` and `export` options: `--no-connections`, `--no-capture`,
`--no-logs`, `--unified-log auto|always|never`, `--no-children`,
`--poll-ms N`; profiling (off by default): `--profile` (continuous
windows of `--profile-secs N`, default 5), `--runtime auto|native|node`,
`--heap` (every `--heap-every SECS`, default 10), and `--export FILE` to
write the session when done. `run` only: `--malloc-stacks` (allocation
sites and leak stacks; the program runs slower) and `--node-inspect` (opens
node's inspector on a free port for JavaScript profiles). `stream` prints
JSON whenever stdout is not a terminal. `run` exits with the command's exit
code; Ctrl-C goes to the command, and earwig exits after it.

`earwig profile` options: `--for SECS` (default 3), `--interval-ms N`
(default 1), `--runtime`, `--no-sample`, `--heap`, `--heap-every SECS`
(default 1), `--leaks`, `--alloc-sites`, `--top N`, `--no-tree` (JSON
without the call tree). It prints the busiest functions by self time with
their module and source line, modules, heap snapshots and growth; `--json`
prints one object `{schema, pid, profile, heap, heap_growth, leaks,
alloc_sites, notices}`.

In the window: tick processes on the left and press Open (or double-click
one), or type a command to run. Each session has Traffic, Connections, Logs
and Profile tabs. Click a header to sort (again to reverse), type in the box
under a header to filter that column (`text`, `!text`, `>N`, `<=N`, `=N`),
search across all columns, pause, clear, click a row for details. Export
(top right of a session) writes the session to one JSON file; "Open an
exported session" on the left (or `earwig open FILE`) brings it back as a
finished session.

## Full and reduced mode

Packet capture reads `/dev/bpf*`, which macOS makes root-only. earwig never
runs as root to watch an app. Instead, `earwig install` does once what
Wireshark's ChmodBPF does:

1. creates the `access_bpf` group (or reuses it, e.g. from Wireshark) and
   adds you to it;
2. installs `/Library/Application Support/earwig/ChmodBPF` and the launchd
   job `/Library/LaunchDaemons/local.earwig.ChmodBPF.plist`, which at every
   boot gives that group **read** access to `/dev/bpf*` (capture, not
   packet injection);
3. runs the job now.

It runs one shell script through `sudo` and is safe to run again. Read the
script first with `earwig install --dry-run`; without admin rights, an
administrator can run `earwig install --dry-run --user <you> | sudo sh`.
Log out and back in afterwards so your login session picks up the group.
`earwig install --status` shows each piece (group, membership, files, job,
device permissions, whether a device opens) and the next step.
`earwig uninstall` removes the job and files and takes back the
memberships it added; it deletes the group only if earwig created it and
Wireshark's ChmodBPF is not installed.

earwig is in **full mode** when it was built with the `pcap` feature (the
`earwig` binary has it by default) and a BPF device opens. Otherwise it is
in **reduced mode** and `earwig caps`, the window's header and the Traffic
tab say what is missing and how to fix it.

## What it sees

Always (reduced mode, no sudo):

- **Connections**: the process's sockets (and its children's), polled with
  `nettop` (per-socket bytes in/out; libproc without bytes as a fallback).
  Services are labelled from the hostname (AWS service and region from
  `*.amazonaws.com`, other cloud APIs), the port (Postgres, Redis, MySQL,
  MongoDB, Kafka, ...), or AWS's published IP ranges. Remote IPs are named
  by reverse DNS. Connections that open and close between two polls
  (default 500 ms) are not seen.
- **Logs**: log-like files the process has open (found with libproc,
  `lsof` as fallback), else the unified log (`log stream --process`). For
  `earwig run`, stdout and stderr. Lines are parsed as JSON, logfmt or
  `LEVEL msg` text (tracing, env_logger, Python logging, Rails, ...);
  anything else keeps its raw text as the message.
- **Traffic** shows the polled connections with their byte counts, and a
  banner explaining what capture would add.

With packet capture (full mode), on `lo0` and the default interface:

- **Traffic**: one row per plaintext HTTP/1.x exchange (method, path,
  status, headers, sizes, timing, a bounded body preview; chunked bodies,
  pipelining and keep-alive handled), one per TLS connection (server name
  from the ClientHello, ALPN), one per other TCP or UDP flow (bytes each
  way, duration, first bytes). TCP streams are reassembled with bounded
  buffers; lost or out-of-order segments are skipped and noted, never
  fatal.
- **Short connections**: packets are attributed to the process through its
  sockets, listening ports (inbound) and a socket lookup on each new
  outbound SYN, so connections shorter than the poll interval show up in
  Connections too, with byte counts and a close time.
- **Better names**: DNS answers (sniffed on the wire, since macOS resolves
  through mDNSResponder, not the app), TLS SNI and HTTP `Host` name
  connections; the name's source is shown, and the service is re-labelled.

HTTPS contents stay encrypted; earwig shows only the server name and sizes.

### Profile

Off until asked for (the Profile tab's Capture / Poll heap buttons,
`earwig profile`, or `--profile` / `--heap`): the tools pause the target
briefly. All work on your own processes without sudo; helper tools are
killed when the session stops.

- **Functions**: `/usr/bin/sample` snapshots every thread's stack every
  1 ms for the window. This is **sampling, not tracing**: *self* counts
  samples with the function on top of the stack, *total* samples with it
  anywhere (recursion counted once); times are samples × the effective
  interval (window ÷ samples per thread, shown in the header, usually a
  bit over the requested 1 ms). Rust symbols are demangled
  (`rustc-demangle`); the **module** is the Rust/C++ path from the symbol
  (`myapp::db::pool`), else the binary image. Frames blocked in the kernel
  (sleep, accept, read, locks) are marked *waiting*, and can be hidden.
  Code without symbols shows as `??? +offset` with a note: build with debug
  info and keep the `.dSYM`. Views: function table, module rollup (by path
  or by image), call tree, flame graph (click to zoom). One window, or
  repeated windows.
- **Node**: with the inspector open (`node --inspect`, or
  `earwig run --node-inspect`), auto mode uses the V8 CPU profiler over the
  inspector protocol instead, so functions are JavaScript (`file:line`,
  module = script); the JS heap size joins heap snapshots. V8 attributes
  time to the caller when it has inlined a small function. Without the
  inspector, node is sampled natively (V8/C++ frames) and a note says how
  to get JavaScript.
- **Python**: py-spy needs root on macOS and earwig never runs sudo, so
  Python processes are sampled natively (interpreter frames);
  `earwig caps` says so. Python-level profiling is not supported yet.
- **Heap**: `heap` and `vmmap --summary` on an interval (Poll heap,
  `--heap`): footprint, live malloc bytes and blocks, a growth chart and
  trend, live memory by type (Objective-C/Swift/C++ classes; plain malloc
  blocks as `malloc` by size), size classes, malloc zones and regions.
- **Leaks**: `leaks` on demand (Check leaks, `--leaks`). With
  MallocStackLogging, each leak group has its allocation stack.
- **Allocation sites**: start the program with `earwig run
  --malloc-stacks` (sets `MallocStackLogging=1`); then `malloc_history
  -callTree` gives live memory by allocating function and line (allocator
  frames skipped), refreshed with each heap poll.

### AWS IP ranges

When no hostname identifies an AWS endpoint, the remote IP is looked up in
a snapshot of AWS's published ranges embedded in the binary
(`crates/earwig-core/data/aws-ip-ranges.txt`; nothing is fetched at
runtime). To refresh it:

```sh
curl -sSfo /tmp/ip-ranges.json https://ip-ranges.amazonaws.com/ip-ranges.json
cargo run -p earwig-core --example aws_ranges -- /tmp/ip-ranges.json \
  > crates/earwig-core/data/aws-ip-ranges.txt
```

## SDK

Three crates:

- `earwig-core`: the SDK. No UI, no async runtime, no global state; each
  session owns its threads. Cargo feature `pcap` (off by default) adds
  packet capture through libpcap, so consumers can build without it. The
  protocol parsers (`net::{packet, reasm, http, dns, tls}`), the install
  plan (`install`) and the AWS ranges (`aws_ranges`) are public and do not
  need the feature.
- `earwig-ui`: egui 0.36 widgets drawing core types (`TableView`,
  `ListenerPicker`, `SessionView`, `ProfileView`, `FlameGraph`,
  `flows_table`, `functions_table`, `capture_banner`).
- `earwig`: this app (eframe window + CLI); feature `pcap` on by default.

```rust
use earwig_core::{list_listeners, Session, Event, Query, LogColumn, SortDir};

let listeners = list_listeners()?;                 // Vec<Listener>: port, pid, name, command
let session = Session::attach(listeners[0].pid)?;  // or Session::launch(&["cargo", "run"])
println!("{}", session.capabilities().summary);    // "reduced mode: no packet capture, ..."

for env in session.subscribe() {                   // current state first, then live events
    match env.event {
        Event::Connection(c) => { /* upsert by c.id */ }
        Event::Flow(f) => { /* upsert by f.id; f.http, f.response, f.sni */ }
        Event::Log(l) => { /* l.level, l.source_label(), l.message */ }
        Event::Exited(_) => break,
        _ => {}
    }
}
let worst_first = session.logs(&Query::default().sorted(LogColumn::Level, SortDir::Desc));
```

See `crates/earwig-core/examples/consumer.rs`.

## Using earwig from another app

Two ways, same data and the same versioned types.

**Link `earwig-core`** (Rust; no UI, no async runtime, no global state):

```toml
[dependencies]
earwig-core = { path = "../earwig/crates/earwig-core" }               # no libpcap
# earwig-core = { path = "...", features = ["pcap"] }                 # + packet capture
# earwig-ui = { path = "../earwig/crates/earwig-ui" }                 # egui 0.36 widgets
```

```rust
use std::time::Duration;
use earwig_core::*;

let caps = capabilities();                         // what works here, and how to fix what does not
let s = Session::attach(pid)?;                     // or Session::launch_with(&cmd, SessionOptions { .. })
let events = s.subscribe();                        // Receiver<Envelope>: state so far, then live

// Profiling and heap, on demand (or SessionOptions::profile at start):
s.start_profile(ProfileRequest { duration: Duration::from_secs(3), ..Default::default() })?;
s.start_heap_polling(Duration::from_secs(5))?;
s.check_leaks()?;
// ... events bring Event::ProfileSample / HeapSnapshot / Leaks / AllocSites ...
let top = s.functions(&Query::default().sorted(FuncColumn::SelfTime, SortDir::Desc));
let growth = s.heap_growth();                      // deltas and bytes/sec trend

s.export_to("session.json")?;                      // SessionExport: one versioned JSON file
let again = Session::load("session.json")?;        // queries and subscribe() work offline
```

Everything that runs (pollers, readers, `sample`, `heap`, ...) belongs to
the `Session` and stops with `stop()` or drop. Parsers for the tools'
output are public too (`profile::{sample, heap, node, symbols, tree,
flame}`) and never panic on unexpected input.

**Shell out to the CLI** (any language). One-shot commands take `--json`
and print one object; `earwig stream <pid>` (and `earwig run --json --
cmd`) print one event per line until the process exits or `--for` ends:

```sh
earwig caps --json
earwig list --json
earwig profile 4242 --for 3 --heap --json      # {schema, pid, profile, heap, heap_growth, leaks, alloc_sites, notices}
earwig stream 4242 --profile --heap | your-consumer
earwig export 4242 --for 30 -o session.json    # then: earwig open session.json
```

Check `schema` (currently 1), skip event types you do not know, and ignore
unknown fields: within a schema version fields are only added.

### Stream format

`earwig stream` (and `run --json`) print one `Envelope` per line:

```json
{"schema":1,"session":"4242-1734567890123","seq":0,"pid":4242,"ts_ms":1734567890124,
 "event":{"type":"started","data":{...}}}
```

Event types:

- `started`;
- `connection`, upserted by `data.id`; the final one has `state: "closed"`,
  and `host_source` says where `host` came from;
- `flow` (full mode), upserted by `data.id`. `kind` is `http`, `tls`,
  `tcp`, `udp` or `socket`. `connection_id` links the flow to its
  connection. An HTTP flow has `http` (the request) and later `response`,
  each with `headers`, `body_len`, `body_preview` and `complete`. A TLS
  flow has `sni` and `alpn`. `note` explains a gap or a cut-off;
- `log`;
- `notice`;
- `exited`;
- `profile_sample`: one profiling window. `source` (`sample`,
  `node_inspector`), `sample_count`, `interval_us`, `threads`,
  `waiting_samples`, `functions` (self/total samples and estimated µs,
  `namespace`, `source` line, `waiting`), `modules` (by path) and `images`,
  `call_tree`, `warnings`, `partial`;
- `heap_snapshot`: `physical_footprint`, `malloc_bytes`, `malloc_count`,
  `by_type`, `size_classes`, `zones`, `regions`, `js_heap`;
- `leaks`: `leak_count`, `leaked_bytes`, `groups` (with `stack` when the
  process has MallocStackLogging);
- `alloc_sites`: live memory by allocating function, with stacks.

An export file (`earwig export`, the window's Export) is one object:
`{"format":"earwig-session","schema":1,"exported_ms",info,connections,
flows,logs,notices,profiles,heap,leaks,alloc_sites,exit}` using the same
types.

`seq` counts a stream's lines from 0 with no gaps. Within one `schema`
version fields are only added; consumers should skip unknown `type`s (the
Rust types map them to `Event::Unknown`).

## Develop

```sh
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
cargo check -p earwig-core                  # SDK without libpcap
cargo check -p earwig-core --features pcap
```

Screenshot tour: `cargo test -p earwig --test ui_tour -- --nocapture` drives the real window headlessly
(fixed data, clicks and typing checked) and writes PNGs of every screen to `target/ui-tour/`.

Tests use no network and no privileges. Capture is tested by writing pcap
files and replaying them through libpcap. Profiling parsers are tested
against real output of `sample`, `heap`, `vmmap`, `leaks`,
`malloc_history` and a V8 CPU profile captured on macOS
(`crates/earwig-core/tests/fixtures/profile/`), cut and garbled. To try
the profiler on a known program: `cargo run -p earwig-core --example
profile_target` (a slow function, a growing buffer and a small leak), or
`node crates/earwig-core/examples/profile_target.js`. Rust 1.100, edition 2024,
egui/eframe 0.36 (matching Pluck).
