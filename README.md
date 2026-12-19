# earwig

Watch a local app's connections, traffic and logs on macOS. Pick a process
listening on a local port (or start one under earwig) and see what it
connects to, the HTTP it serves and sends, and what it logs, in sortable,
filterable tables.

Status: phase 2. Connections, logs, the CLI and the SDK work without any
privileges ("reduced mode"). After a one-time `earwig install`, packet
capture adds the Traffic tab ("full mode"). Profile (sampling, heap) arrives
in a later phase; its tab says so.

## Use

```sh
cargo run --release              # the window
earwig list [--json]             # processes listening on local TCP ports
earwig caps [--json]             # full or reduced mode, what is missing, how to fix it
earwig stream <pid> [--for SECS] # events as newline-delimited JSON
earwig run [--json] -- <cmd...>  # start <cmd> under earwig; stdout/stderr become log lines
earwig install                   # one-time, with sudo: allow packet capture (see below)
earwig install --status          # what is installed and whether capture works (no sudo)
earwig install --dry-run         # print the script install would run as root
earwig uninstall [--dry-run]     # undo install
```

`stream` and `run` options: `--no-connections`, `--no-capture`,
`--no-logs`, `--unified-log auto|always|never`, `--no-children`,
`--poll-ms N`. `stream` prints JSON whenever stdout is not a terminal. `run`
exits with the command's exit code; Ctrl-C goes to the command, and earwig
exits after it.

In the window: tick processes on the left and press Open (or double-click
one), or type a command to run. Each session has Traffic, Connections, Logs
and Profile tabs. Click a header to sort (again to reverse), type in the box
under a header to filter that column (`text`, `!text`, `>N`, `<=N`, `=N`),
search across all columns, pause, clear, click a row for details.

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
  `ListenerPicker`, `SessionView`, `flows_table`, `capture_banner`).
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
- in later phases, `profile_sample` and `heap_snapshot`.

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

Tests use no network and no privileges. Capture is tested by writing pcap
files and replaying them through libpcap. Rust 1.100, edition 2024,
egui/eframe 0.36 (matching Pluck).
