# earwig architecture

How the code is organised, what each crate owns, how data gets from a
process to a table, and the rules that keep the SDK embeddable. Read this
before changing anything in `earwig-core`. [DEVELOPER.md](DEVELOPER.md)
has the build, the recipes and the SDK guide; this is the map.

## Contents

- [Crates](#crates)
- [The session model](#the-session-model)
- [Data flow](#data-flow)
- [Threading](#threading)
- [Capabilities: full and reduced](#capabilities-full-and-reduced)
- [Schema versioning](#schema-versioning)
- [Redaction pipeline](#redaction-pipeline)
- [AWS analysis](#aws-analysis)
- [Export format](#export-format)
- [Bounds](#bounds)
- [In-process helpers](#in-process-helpers)

## Crates

```
crates/
├── earwig-core/   the SDK: discovery, sessions, parsers, profilers,
│                  proxy, tap, install plan. No UI, no async runtime,
│                  no global state.
├── earwig-ui/     egui 0.36 widgets that draw earwig-core types.
└── earwig/        the product: eframe window + clap CLI. Thin.
```

```
            ┌────────────┐
            │   earwig   │  window (app.rs) + CLI (cli.rs)
            └─────┬──────┘
          ┌───────┴────────┐
          ▼                ▼
   ┌────────────┐   ┌─────────────┐
   │ earwig-ui  │──▶│ earwig-core │◀── another app (Pluck) links here,
   └────────────┘   └─────────────┘    with or without earwig-ui
```

Dependency rules:

- **`earwig-core` knows nothing about rendering.** No egui type, no
  colour, no pixel. Table logic (sort, filter, search, cell text) lives in
  core so a consumer with its own UI gets the same behaviour; flame graph
  *layout* lives in core (`profile::flame`) and only the drawing is in
  `earwig-ui`.
- **`earwig-core` has no async runtime and no global state.** Each
  `Session` owns its threads and stops them when dropped. Several run at
  once. Nothing is `static mut`, nothing is a lazily-initialised
  singleton.
- **`earwig-ui` only draws.** It holds no thread except the listener
  picker's scan thread and the two dialog workers (restart, enable
  capture). Widgets return an action enum; the host decides.
- **`earwig` is a shell.** `app.rs` wires the picker to session views;
  `cli.rs` turns flags into `SessionOptions` and prints events. Logic that
  another consumer would want belongs in core.

Cargo features of `earwig-core`. All three are off by default, so an
embedder needs no libpcap, no TLS stack and no `clang`. The `earwig`
crate turns them on (`default = ["pcap", "proxy", "interpose"]`, with
`interpose = ["earwig-core/interpose"]`):

| Feature | Adds | Pulls in |
| --- | --- | --- |
| `pcap` | live packet capture (`session/capture.rs`) | libpcap through the `pcap` crate |
| `proxy` | the HTTPS proxy server (`proxy/{ca,relay,server}.rs`, `session/proxy.rs`) | rustls (ring), rcgen, rustls-native-certs, webpki-roots |
| `interpose` | the [in-process interposer](#in-process-helpers), macOS only | a C file compiled by `build.rs` with the system `clang`; no crate |

The `earwig` binary turns all three on. The protocol parsers (`net::*`),
`redact`, `body`, `aws`, the proxy's option types and helpers, the shared
proxy state, the shell code and the install plan are public and compile
without any of them. `egui` and `eframe` are pinned to the same minor
as Pluck so the widgets embed there.

### `earwig-core` modules

| Module | Owns |
| --- | --- |
| `session/` | `Session`, the `Hub`, and the worker threads: `conns` (socket polling and the connection tracker), `logs` (file tails, unified log, pipes), `capture` (libpcap loop), `profile`, `proxy`, `ux` (overview, tap, restart) |
| `event`, `model`, `export`, `overview` | the wire types: `Envelope`, `Event`, rows, `SessionExport`, `ProcessOverview` |
| `table` | `Tabular`, `Query`, `TableData`, the column enums, sort and filter |
| `listeners/` | which processes listen, and what app each is (`AppInfo`) |
| `caps`, `install`, `admin` | what works here; the root script; the administrator prompt |
| `capture/` | frames to flows: attribution, reassembly, decode. Pure, no libpcap |
| `decode` | one plaintext TCP conversation to HTTP/1.x, HTTP/2 and gRPC flows |
| `net/` | `packet`, `reasm`, `http`, `h2`, `hpack`, `grpc`, `protobuf`, `dns`, `tls` |
| `logparse`, `accesslog` | log lines to level/time/message; access-log lines to requests |
| `proxy/`, `tap` | the HTTPS proxy, its CA, the shared-proxy state, the shell code; the inbound relay |
| `profile/` | `sample`, `heap`, `leaks`, `malloc_history`, Node inspector, flame layout |
| `aws`, `aws_ranges`, `services`, `body`, `redact` | naming and reading what was decoded |
| `inspect`, `restart` | gathering a `ProcessOverview`; planning a restart |
| `platform/` | every call into libproc, sysctl, `/proc` or a system tool. `macos.rs` and `proc_macos.rs` (macOS) and `linux.rs` and `proc_linux.rs` (Linux, from `/proc`; `procfs.rs` holds their pure parsers, compiled and tested everywhere) are real; `other.rs` and `proc_other.rs` are stubs |
| `config` | the window's `config.toml`: the options and their defaults, the commented template, a line reader that ignores (and names) what it cannot read, and a writer that changes one value and keeps every other byte |

### Keys, help and settings in the window

One table, `earwig-ui/src/keys.rs`, holds every key and `:` command
with its topic and hint word. The window's key handling (`Action`s fed
through a two-key `KeyState`), the help (`klug_help::Help`, laid out by
topic), the hint row (`klug_help::one_line`) and `earwig keys` are all
built from it, and its tests pin that every binding is in the help under
its topic, that no sequence shadows another, and the hint rows at 80 and
120 columns. `earwig/src/app/input.rs` reads the keys before any widget
(nothing fires while a text box has focus or a popup is open), runs the
command line and orders `Esc`: the help's filter then the help, the
command line, then Settings or the table's newest undo (details, filter,
selection) by when each was opened (`keys::tick`). `app/conf.rs` reads
`config.toml` at start and again when its size or mtime change (checked
every 2 s), applies it to the window and to sessions opened after, and
writes one value at a time. `app/titlebar.rs` is `xx`'s macOS title bar,
Ermine's approach (full-size content view, transparent bar, hidden title
and buttons; never in native fullscreen), re-checked every second and a
no-op without a window.

## The session model

A **`Session`** watches one process. It is created by `attach(pid)`,
`launch(argv)`, `proxy(..)` / `shared_proxy(..)` (no process, pid 0), or
`load(path)` / `open_export(..)` (a recording). It is a handle to an
`Arc<Hub>`.

The **`Hub`** (`session/hub.rs`) is the shared state of one session:

```
Hub
├── inner: Mutex<Inner>
│     ├── info: SessionInfo
│     ├── connections: TableData<Connection>   cap 10 000
│     ├── flows:       TableData<Flow>         cap 20 000
│     ├── logs:        TableData<LogRecord>    cap 50 000
│     ├── notices (200), profiles (50), heap (1000)
│     ├── leaks, alloc_sites, proxy, tap, overview   latest only
│     ├── resources: last 120 samples
│     ├── exited: Option<ExitInfo>
│     └── subscribers: Vec<(Sender<Envelope>, next_seq)>
├── stop: AtomicBool            every worker checks it
├── flow_ids: Arc<AtomicU64>    shared by capture, proxy, tap, access log
├── guards: Vec<Weak<ToolGuard>>   running sample/heap/... to cancel
└── launched: Mutex<Option<pid>>   the child to kill on stop
```

Everything a worker learns goes through one function, `Hub::emit(event)`:

1. for a `Flow`, compute its AWS reading (`aws::analyze`);
2. take the lock; if `exited` is already set, drop the event;
3. store it (upsert rows by id, replace "latest" values, append bounded
   lists);
4. wrap it in an `Envelope` per subscriber, with that subscriber's next
   `seq`, and send it. A subscriber whose receiver is gone is removed.

So the stored state and the stream are the same data, and there are two
ways to read a session:

- **Events.** `subscribe()` returns an `mpsc::Receiver<Envelope>`. Under
  the lock it first replays the current state (`started`, notices, every
  stored connection, flow and log line, profiles, heap snapshots, the
  last leak check and allocation sites, the proxy's and the tap's status,
  the overview, and `exited` if the process has ended), then registers
  the subscriber. Because
  replay and registration happen under the lock `emit` takes, no event is
  missed or duplicated. Each subscription counts `seq` from 0.
- **Tables.** `connections(&Query)`, `flows(&Query)`, `logs(&Query)`,
  `functions(&Query)` return sorted, filtered copies of the stored rows.

Rows are upserted by id: a `Connection` or `Flow` event with an id seen
before replaces the earlier row. A consumer does the same.

**One call, one row** (`session/samecall.rs`). Two sources can see the
same call: packet capture and earwig's interposer in a program earwig
started. The interposer's reading wins (it knows the process and the
call's real times), and it takes over the row capture already showed
rather than adding one: capture decodes a request as soon as its bytes
arrive, which can be before the app accepts the connection (the
interposer only registers the connection then). Per connection, in
order and of the same kind, each in-process call adopts the oldest
capture row not yet taken; when capture saw the request 50 ms or more
before the app read it, the row's note says how long it waited. A call
between two programs earwig started (each with the interposer) is the
server's row, with the caller as `Flow::peer_pid` / `peer_process`
(details: "Caller"); the client's outbound copy is not shown. Capture
leaves out requests that came through the tap (the tap's own row has
them). Kept only once a session has the interposer: 20 000 connections
of at most 16 rows, 50 000 row aliases, each let go after a day
(`aging::AgedMap`).

**`exited` is always the last event.** For a launched process the wait
thread records the exit and the poll thread finishes: it stops capture
and the proxy pump, lets a running profile window complete (up to 20 s),
closes every connection, waits 300 ms for the file tails to read their
last lines, emits `exited` and stops the session.

`stop()` (and `Drop`) sets the stop flag, runs stop hooks synchronously
(the shared proxy removes its state file here), kills the launched
process, cancels tool guards and stops the tap and unified log follower.

`signal_launched(sig)` passes a signal to the launched program, as
`earwig run` does with a SIGTERM or SIGHUP sent to it, and first
remembers the program's descendants (pid, start time and uid). `stop`
then SIGTERMs those that are still alive with the same start time and
uid, and SIGKILLs the ones left after 2 s, so a shell child's
grandchildren do not outlive a signal passed on. The launched program
starts with SIGINT and SIGQUIT at their defaults (an ignored signal
survives `exec`, and a script's background job ignores SIGINT).

## Data flow

```
 process ──┬─ sockets ── nettop / libproc ── poll ─┐
           │                                       ├─▶ Tracker ─▶ Connection
 lo0, en0 ─┼─ libpcap ─▶ Pipeline ─────────────────┘
           │               ├─ reasm ─▶ decode (http, h2, grpc) ─▶ Flow
           │               ├─ tls ClientHello ─▶ Flow + host name
           │               └─ dns answer ─▶ host name
 proxy ────┼─ CONNECT ─▶ TLS both sides ─▶ decode ─▶ Flow (decrypted)
 tap ──────┼─ relay ─▶ decode ─▶ Flow
 log file ─┼─ Tail ─┐
 stdout ───┼─ pipe ─┼─▶ LineSink ─▶ logparse ─▶ LogRecord
 os_log ───┼────────┘                   └─ accesslog ─▶ Flow (reduced mode)
 sample ───┼─ report ─▶ profile::sample ─▶ ProfileSample
 heap ─────┴─ report ─▶ profile::heap ─▶ HeapSnapshot
                                                │
                                   all of it ─▶ Hub::emit ─▶ tables + stream
```

### Listener discovery

`list_listeners()` asks `netstat2` for listening TCP sockets (`lsof` is
the fallback), reads each owner with libproc, and classifies it
(`listeners/app.rs`). `AppInfo::classify` is pure: it takes the process's
name, command line, executable and working directory plus a "does this
path exist" callback, and returns category, title, label, runtime and
project. The result is one `Listener` per (pid, port), sorted by port. `ListenerScanner` caches the result per (pid, start time) so a
list that refreshes every two seconds stays cheap. `process_overview`
uses the same code, which is why the left panel and the Overview always
agree on the project and runtime.

### Connections: polling

The poll thread (`session/conns.rs`) runs every `poll_interval` (500 ms):

1. is the process alive? If not, finish and emit `exited`;
2. list the process's sockets and its descendants' with one `nettop`
   sample (per-socket bytes in and out). If `nettop` fails, fall back to
   libproc without byte counts, with a notice;
3. hand the snapshot to the `Tracker`, which diffs it against the last
   one and returns the connections that are new, changed or closed;
4. emit each as a `Connection`.

The tracker names the remote end: reverse DNS on a background thread
(`dns.rs`, one resolver per session, cached), then `services::classify`
for a service label from the hostname, AWS's published IP ranges
(`aws_ranges`, a snapshot compiled into the binary), or the port.

### Packet capture

Only in full mode with the `pcap` feature.
`session/capture.rs` opens `lo0` and the default interface with libpcap
(immediate mode, snaplen 65 535, filter `tcp or udp`), one thread each,
feeding one shared `Pipeline` (`capture/mod.rs`):

```
frame ─▶ net::packet (link, IP, TCP/UDP)
      ─▶ attribution: is this the watched process's?
            known socket ─ listening port ─ lookup on a new outbound SYN
      ─▶ TCP: net::reasm per direction ─▶ AppDecoder
         UDP port 53 answers: net::dns ─▶ address → name
      ─▶ Output::{Flow, DnsName, ConnHost, ConnUpdate}
```

Capture sees every process's packets, so attribution decides what is
kept. The `Attribute` trait asks the `Tracker` whether a (protocol,
source, destination) belongs to the watched process tree: by its known
sockets, by its listening ports for inbound, and, for an opening
connection the last poll has not seen, by one on-demand socket lookup
(rate-limited to one every 2 ms). A pair of endpoints that is not the
process's is ignored for the next 2 s, so other processes' packets cost
one lookup, not one per packet, and are never reassembled.

`Pipeline` is pure: `packet(ts, link, bytes, attr)` in, `Output`s out. The
live loop and the tests both drive it; the tests replay pcap files through
libpcap, which needs no privileges.

Outputs update the tracker (so a connection too short for the poll still
gets a row, and gets its name from SNI, `Host` or a sniffed DNS answer)
and become `Flow` events. Polling stays the source of truth for
long-lived sockets and byte counts.

### Decoders

`decode.rs` turns one plaintext TCP conversation into flows and is shared
by capture, the proxy and the tap, which differ only in where the bytes
come from. `AppDecoder::detect` looks at a conversation's first bytes:
something that looks like an HTTP/1.x request or response selects `http1`
(which moves to HTTP/2 on `Upgrade: h2c`), the client's HTTP/2 preface
selects `h2`, and bare HTTP/2 frames with no preface select `h2` with
unknown HPACK state (the capture joined late). Anything else is not HTTP
and stays a `tcp` flow.

- `net::http`: streaming HTTP/1.x, one direction at a time. Heads parsed
  with `httparse`; Content-Length, chunked and read-to-close bodies;
  pipelining and keep-alive. Obsolete line folding (a header continued on
  the next line, starting with a space or tab) is unfolded to one space,
  in requests and responses.
- `net::h2` + `net::hpack`: frames, header blocks with CONTINUATION,
  padding, priority, trailers, RST_STREAM, GOAWAY. A hand-written HPACK
  that degrades instead of guessing when the dynamic table is unknown.
- `net::grpc` + `net::protobuf`: length-prefixed messages out of a
  stream's DATA, status from trailers, a schema-less field view.
- `net::tls`: SNI and ALPN from the ClientHello. Nothing is decrypted.

`summary.rs` fills `Flow::body_summary` (a public field, serde default)
for every flow, from the already redacted body preview:
`body_summary(&Flow)` and `summarize_body(&str)` read a JSON-RPC or MCP
method, a GraphQL operation, an `action`, `type`, `operation` or
`name`-like key, a model call or prompt-like text, or the first fields;
for gRPC it is the method. It also runs on flows loaded from older
exports. It skips credential-like keys and values. `FlowColumn::Summary`
shows it after Request.

Every parser is a pure function over bytes that returns `None` or an
error value on malformed input and never panics. Redaction happens inside
`decode.rs`, before a flow leaves it.

### The HTTPS proxy

Feature `proxy`. `proxy/server.rs` is a forward proxy on `127.0.0.1`: one
accept thread, one thread per client connection.

```
app ── CONNECT host:443 ──▶ proxy
app ── ClientHello ───────▶ proxy reads SNI and ALPN
                            proxy ── TLS ──▶ real server   (verified against
                                                            system roots)
app ◀─ cert for host, signed by the local CA, ALPN the server chose
app ◀═══ plaintext relayed both ways (proxy/relay.rs, poll(2)) ═══▶ server
                    │
                    └─▶ AppDecoder ─▶ ProxyEvent ─▶ pump ─▶ Hub::emit
```

For a launched session the proxy starts **before** the program, so its
address can go into the program's environment (`proxy::env_vars`, from the
single list `ENV_SPEC`). `session/proxy.rs` pumps `ProxyEvent`s into the
hub and links each flow to the program's connection. Capture is told to
skip the proxy's address so the same bytes are not decoded twice.

`Session::proxy` runs the proxy with no process; `Session::shared_proxy`
adds the state file shells follow (`proxy/shared.rs`), guarded by an
exclusive `flock` so one runs per state directory. `proxy/shell.rs`
generates the zsh and bash code from the same `ENV_SPEC`.

The "HTTPS proxy for my shells" toggle is built from three parts:

- **The rc block** (`proxy/rc.rs`): `BEGIN` and `END` markers, `block`,
  `find_block`, `with_block`, `without_block`, `plan_install`, `install`,
  `remove` and `rc_status`. `RcEnv {home, zdotdir}` (`from_env`,
  `rc_path`, `default_shells`) finds the files. The functions that
  produce text are pure; `install` and `remove` write a temporary file in
  the same directory and rename it, keep the file's mode, follow a
  symlink to its target, and refuse broken markers and dangling links.
  `RcChange` is `Added`, `Updated`, `Unchanged`, `Removed` or
  `NotPresent`. Removal is byte-exact.
- **The hook** (`shell-init --default-on`, from `proxy/shell.rs`): at each
  prompt (zsh `precmd` and `preexec` through `add-zsh-hook`; bash
  `PROMPT_COMMAND`) it reads the state file with builtins, checks the
  owner pid with `kill -0` and, once per new proxy, that the port
  answers, then exports the variables and `EARWIG_PROXY_ACTIVE=1`. When
  the proxy goes away it restores the user's earlier values exactly.
- **The stop request** (`proxy/shared.rs`): `request_stop` writes
  `shared-proxy.stop` (`pid=N` and `started_ms=M`) next to the state
  file. `Session::shared_proxy` runs a thread, `earwig-proxy-stop-request`,
  that checks it every 200 ms and stops the session when it names this
  proxy; a request for another pid or start time is ignored and cleared.
  `stop(dir, wait)` returns `StopOutcome`: `NotRunning`, `RemovedStale`,
  `Stopped` or `Requested` (asked, but still running after `wait`). The
  CLI falls back to SIGTERM only on `Requested` for a verified
  `earwig proxy` command.

`earwig proxy on` starts `earwig proxy --background` detached with
`setsid`, logging to `shared-proxy.log` (0600) in the state directory.

### The tap

`tap.rs`, in every build. A plain TCP relay on `127.0.0.1:<port>` to the
app's own port: one accept thread and two threads per connection, at most
256 connections. Both directions go through `AppDecoder`. It records its
own outbound connections (`Hub::tap_clients`) so the access-log path does
not add a second row for a request the tap already shows.

### Logs

`session/logs.rs`, one `earwig-files` thread per session:

- every 3 s, list the files the process tree has open (libproc, `lsof`
  as fallback) and keep the ones `is_log_like` accepts, plus stdout and
  stderr when they are redirected to a file;
- tail each (`Tail`): start 16 KiB before the end of a newly found file,
  read new bytes every 250 ms, follow rotation;
- once, decide whether to follow the unified log (`log stream
  --process`): per `UnifiedLog`, and in `Auto` only when there are no log
  files, the process is attached, and its output goes nowhere earwig can
  name. Otherwise emit a notice saying where the output goes and what to
  do.

A launched process's stdout and stderr are pipes read by one
`earwig-pipe` thread each.

Every line goes through a `LineSink`, which owns a `logparse::LineParser`
for that source: JSON, then logfmt, then text with a level word, else raw.
The parser carries level and target over to continuation lines. When no
packet capture runs, `accesslog::parse_access` also turns access-log lines
into `Flow` rows marked as from the access log.

### Overview

`inspect.rs` gathers a `ProcessOverview` with libproc and
`sysctl(KERN_PROCARGS2)`: resources every second (kept as 120 samples),
the rest every few seconds, the code section once and when the working
directory changes, git state every 15 s. An `overview` event is emitted
at start, when something other than the resource figures changes, and
about every 10 s.

For a launched command the first overview waits up to 6 s, polling every
300 ms, for a listener in the launched tree
(`session::ux::listening_app_pid`), and describes that process. If none
appears it describes the launched command. `start_overview(hub,
include_children, launched)` takes the launched pid for this. The CLI
prints the overview line once per app pid.

Project names: the code section carries the folder name (`project.name`)
and the manifest's name (`project.package`, present when it differs).
`overview::manifest_name(root)` reads `package.json`, `pyproject.toml`
(`[project]`, then `[tool.poetry]`), `Cargo.toml` `[package]` and `go.mod`;
`manifest_name_for(root, exe)` also resolves a virtual Cargo workspace root
to the `[package] name` of the member that builds `exe`. The same
`exe`-aware lookup picks the member whose dependencies feed the framework
hints (`overview::deps_text_for(root, exe)`), matching both
`dep = { workspace = true }` and `dep.workspace = true`. The SDK has
`ProjectNaming {Folder, Package}` (default `Folder`; `as_str`, `parse`,
`label`), `AppInfo::package` (serde default), `AppInfo::display_title`
and `ProjectInfo::display_name` / `other_name`. The UI keeps the choice
in `config.toml` (`project_names`; `window.json`'s `name_projects_by`
until 0.3.1, read once).

### Profilers

`session/profile.rs` runs each tool on a worker thread under a
`ToolGuard` that the session cancels on stop, so no `sample` or `heap`
outlives it.

| Request | Runs | Parser | Event |
| --- | --- | --- | --- |
| `start_profile` | `/usr/bin/sample`, or V8's profiler over the Node inspector (`profile/node.rs`, `ws.rs`) | `profile::sample`, `tree` | `profile_sample` |
| `start_heap_polling`, `snapshot_heap` | `heap`, `vmmap --summary` | `profile::heap` | `heap_snapshot` |
| `check_leaks` | `leaks` | `profile::heap` | `leaks` |
| `collect_alloc_sites` | `malloc_history -callTree` | `profile::tree` | `alloc_sites` |

`profile::capture` picks the profiler: the Node inspector when the target
(or a child) is node with its inspector reachable and the runtime is not
`Native`, else `sample`. A Python program earwig started is profiled by
earwig's agent (see [In-process helpers](#in-process-helpers)); one it
did not start is sampled natively with a warning.

**One call's profile.** Two profilers stamp their samples with their
time, and both are kept as `ProfileSample::timelines` (one
`SampleTimeline` per process: frames, stacks, `at_us`, `stack`):

- earwig's agent, asked with `"times": true` (as
  `session/profile.rs::python_window` always does), replies with each
  round's offset and the stacks it saw (`profile::python`);
- Node's inspector: the V8 cpuprofile's `samples`, `timeDeltas` and
  `startTime` (`profile::node::timeline_from_cpuprofile`). Those times
  are V8's clock, not the wall clock. `profile::node::match_clock` places
  them on earwig's: V8 reads `startTime` while handling `Profiler.start`
  and `endTime` while handling `Profiler.stop`, so each lies between
  earwig sending the command and its answer arriving (timed before the
  answer is parsed). The offset is the middle of where the two brackets
  agree, its error half that overlap plus any slew of the wall clock
  earwig measured meanwhile (wall against `Instant`, which counts like
  V8's clock: `Brackets::slew_us`), shown on the block
  (`SampleTimeline::clock_error_us`). Brackets that disagree by more
  than `MAX_DRIFT_PPM` of the window, or an error over
  `MAX_CLOCK_ERROR_US` (10 ms), keep no times and say why
  (`ProfileSample::untimed_reason`). The middle is not where V8 reads
  its clock: it reads early in each bracket (it starts the sampler, or
  writes the profile, after), so placements run late, by less than the
  stated error. The middle is the placement whose error can be promised
  smallest, so it stays. Measured against node's wall clock at
  millisecond edges, 270 windows under the full suite's load: the true
  offset inside both brackets every time; typically ±400 to ±500 µs
  stated and 300 to 440 µs late.

The Traffic details' This call pane (`earwig-ui/src/detail/profile.rs`)
asks `profile::timeline::slice_call` for the samples between a call's
first and last byte, per process: a call tree, functions, busy and
waiting samples, coverage, the clock error and a lane of up to 120
stretches. `sample` reports totals with no per-sample time, so its
windows are only named (`CallSlice::untimed`, with the reason when a
Node window's clock could not be matched) and their blocks say why in
words. Its sub-tabs (`CallTab`: Summary, Call path, Busiest functions,
Flame graph, Memory & GC) draw only the one shown; the choice and the `?`
help's open state are the window's (`window.json`'s `call_tab`,
`call_help_open`). Summary's "Slowest in your code" is
`callpath::own_costs`: each own function's samples where it is the
innermost own frame, split by the library frame beneath (an inner
`<genexpr>` / `<lambda>` folds into the function holding it), at most 5
shown.

**Your code without configuration.** `own_deps::own_packages(root)`
reads only `pyproject.toml`, `uv.lock` and `package.json` at the
project root and in its workspace members (each a regular file under
512 KB; 64 members, 200 names; member globs stay inside the root; never
`.env` or any other file) and names the packages built from a folder:
path, editable and workspace dependencies (a path to a built archive,
`.whl` or `.tar.gz`, does not count). A Python path source's folder is
listed (its `src/` and top level, 16 packages at most, nothing read) for
the packages it installs, since a distribution may import under another
name. The window works it out once
per project root (`SessionView::found_own`, one root's list) and adds
`profile_own_packages`.

**Steps without configuration.** With `profile_step_labels` empty, a
window's request sends `AUTO_STEP_LABELS` (`node_id`, `step`, `task`,
`tool`, `stage`, `node`; not `name`, which names a route or a flow
rather than a step) and `auto_labels`. The agent then reads
labels only from frames of the app's own code (`_origin() == "app"`), and
a function becomes a step (`_auto_step`) only when a second call carries
a different value of the same argument; the first sighting waits in
`timed["pending"]`. Confirmed functions (`_auto_steps`, at most
`MAX_STEP_CODES`) are timed exactly from the next window, as
`profile_step_functions` are, and dropped with the rest of the exact
timing state. Measured on a scratch shop server (median of 7 calls of
about 245 ms): bare 246.8 ms, under earwig with profiling off 247.0 ms,
profiling on 246.7 ms; the differences are within the run-to-run noise
(±8 ms).

The sampler's first window does not wait for a Node inspector port when
a Python agent is connected and no node process runs under the program
(`node::has_node`); the Run box opens the inspector for every program,
and that wait cost a Python program its first call after `p`. The agent
leaves its own frames (`_SELF_FILE`: its gc callback on the app's
thread) out of every sample.

**Removing rows.** `dd` / `dD` (`SessionView::remove_rows`) remove
Traffic or AWS rows from the window's table (`TableData::remove`, its
byte count and capacity with them) and the session's
(`Session::forget_flows`, `forget_all_flows`). The hub remembers the
removed ids (`Hub::forgotten`, `aging::RecentIds`, 50 000) so a late
update to a removed call is dropped instead of adding the row again; the
list goes a day after the last removal. Clear still hides only.

| Runtime | Per call | Why |
| --- | --- | --- |
| Python, agent (programs earwig started) | yes | the agent times each round |
| Python, attached | no | `sample` only: no times, no Python frames |
| Node.js, inspector open (`--inspect`, `earwig run --node-inspect`) | yes | V8's sample times, matched to earwig's clock per window |
| Node.js, inspector closed | no | earwig never opens it (no `SIGUSR1`) |
| Rust, Go, native | no | `sample` totals only |

"Profile the next calls" (`SessionView::profile_calls`, `p`,
`:profile on`) starts repeat windows where a process has the agent or a
reachable inspector (`profile::node::find_inspectors`: every node under
the program, not one that only started another), each on its own thread
so the windows run together; elsewhere it says why and what would make it
work (`detail::profile::cannot_profile`, by runtime and by whether earwig
started the program) and starts nothing. A program earwig started waits
for its Python agent before the first window only while no node's
inspector is open (a Node program's agent never comes). For an attached
program the pane offers the restart (`:restart`, or `:restart inspect`:
`RestartOptions::node_inspect`, `--inspect=127.0.0.1:0` added to the
program's own `NODE_OPTIONS`).
earwig's own connections to an inspector are remembered
(`profile::node::mark_own`, 256 at most, a day unused) so the interposer
in node does not report them as the app's requests.

**Steps timed exactly** (Python 3.12 and later). With
`profile_step_labels` set (`node_id`), each window's request carries
`labels`, and with `profile_step_functions` (`call_node.<locals>.run`)
also `step_functions`; the agent then times step calls with
`sys.monitoring` under its own tool id (4, else 3, else 2; none free:
it says so and stays sampled):

- which functions: with step functions named, PY_START is on globally
  until each function's first call, which either adopts it (its
  qualified name, or `module:name`, matches) or returns `DISABLE`; the
  named functions are the steps, and the labels name their calls. With
  labels only, a function is adopted when a sample first sees it
  carrying a label, so its calls before that read "timed from samples
  (first time this function was seen)" in the pane;
- adopted functions get local PY_START and PY_RETURN; PY_UNWIND cannot
  be local, so it is global with a callback that returns at once for
  functions not timed;
- per call: a sequence number, the timed call it runs inside, start and
  end (`perf_counter`), thread name and OS id, the label (read at the
  start, as the samples read it: `str`/`int` values only, cut at 80
  characters; a secret-looking name is dropped by `profile::python`),
  function, module, source, origin, and the exception type when it
  raised. A call passing its caller's label down (`run` to
  `execute_node`) is not a step of its own; a function only ever called
  so stops being timed after 32 calls;
- the reply's `times.calls` (offsets from the window's start, negative
  when a call began before it), `times.threads` and `times.exact`
  (`{on, functions, lost, first_seen}` or `{on: false, why}`);
  `profile::python::timeline_of` makes them `SampleTimeline::calls`,
  `threads` and `exact`;
- off: when profiling stops (`{"t": "exact_off"}`), after 2 s with no
  window, when earwig disconnects, and in a forked child. Off removes
  every event, unregisters the callbacks, frees the tool id and calls
  `restart_events()` (a `DISABLE` outlives the tool id).

`profile::callpath` builds `CallPath::exact` from the calls of the
call's own thread that overlap it (`exact_steps`): nested calls indent
under their parent, the time outside the steps gets rows (before /
between / after, named from the samples), and labelled calls the
samples saw that no timed call covers are rows marked as such (labels
only). Without a handler seen in the samples, the thread whose step
began first is the call's when every other thread's steps lie inside
one of its steps (the inner call it made to the app). The pane's rows
(`detail::profile::step_rows`) add busy and waiting from the samples,
the outbound calls made inside each step, the process's memory change
when two readings bracket the step and no neighbour, and GC.

Measured cost (`agent_exact.py`-style bench, 200 000 calls of a small
function, Apple M-series): per timed call 2.69 µs (3.12.13), 2.87 µs
(3.13.5), 2.47 µs (3.14.7); untimed functions with exact timing on, and
other functions in step-function mode once each was seen: no
measurable change (35.0 against 34.3 million calls a second on 3.12);
an exception passing through any frame: 0.07 to 0.10 µs more (the
global PY_UNWIND). The agent keeps 10 000 calls between replies (the
rest are counted as lost and said in the caption), 10 000 open calls
(a generator never closed), 1 000 timed functions and 16 patterns.

Node.js stays sampled: the inspector's Profiler only samples, and the
Debugger's breakpoints (the one exact hook it offers) pause the thread
for a round trip to earwig on every call, far above a microsecond.

**Which thread made an outbound call.** The interposer sends a
`K_THREAD` message (kind 6: the connection and the writing thread's
`pthread_threadid_np`, which Python's `threading.get_native_id()`
reports too) before the first write and whenever the writing thread
changes. The receiver keeps it per connection (`Conn::writer`) and
stamps outbound flows (`Flow::thread`); for a call between two of the
app's processes, `session/samecall.rs` copies the caller's thread onto
the server's row (`Flow::peer_thread`). The interposer reports a write
after it returns, so the server can read, and its row show, before the
caller's reading arrives: that row is remembered (`unnamed`, one per
connection) and shown again with the thread when it comes
(`Hub::caller_thread_late`). The pane ties each outbound
call (`callpath::link_outbound`): written by the call's own thread,
"made by this call"; by the thread of an inner call this call made to
the app (up to 8 looked at), folded under that call's row; by another
thread or with none known, "matched by time". asyncio calls share one
thread, so they stay matched by time.

### To the UI

`SessionView::new(session)` subscribes once. `pump()` drains up to 20 000
envelopes per frame into the view's own `TableView`s (so a flood of log
lines cannot stall a frame), and `show()` draws the active tab. The view
keeps its own copy of the rows because sort, filter, pause and "clear"
are per view. The app pumps background tabs too so their channels do not
grow, and repaints every 250 ms while a session is open.

## Threading

Plain `std::thread`, named, no runtime. Per session:

| Thread | When | Does |
| --- | --- | --- |
| `earwig-poll` | sessions with a process | socket polling, exit detection, the final `exited` |
| `earwig-files` | `logs: true` | file tails, unified-log decision |
| `earwig-overview` | sessions with a process | `ProcessOverview` refresh |
| `earwig-pipe` ×2, `earwig-wait` | launched | stdout, stderr, reaping the child |
| `earwig-capture-<dev>` | full mode | one per interface |
| `earwig-dns` | first lookup | reverse DNS |
| `earwig-oslog` | unified log on | reads `log stream` |
| `earwig-proxy`, `earwig-proxy-conn`, `earwig-proxy-pump`, `earwig-proxy-wait`, `earwig-proxy-stop-request` | proxy | accept, one per client, events to the hub, proxy-only lifetime |
| `earwig-tap`, `earwig-tap-conn` | tap | accept, two per connection |
| profile workers | on request | one per running tool |

Outside sessions: `earwig-listeners` (the picker's scan loop, ends when
the picker is dropped), `earwig-restart` and `earwig-enable-capture` (one
dialog action each).

Rules that hold this together:

- **One lock for session state.** `Hub::inner`. Workers compute outside
  it and take it only to store and send. The capture threads share a
  second lock, the `Pipeline`, and the poll and capture threads a third,
  the `Tracker`. The order is pipeline, then tracker or hub: attribution
  runs inside `Pipeline::packet`. The poll loop and attribution release
  the tracker before they emit, so tracker and hub are not nested there.
- **A poisoned lock is recovered** (`unwrap_or_else(|e| e.into_inner())`):
  a panicking worker must not take the session down.
- **Thread creation may fail.** `spawn_named` ignores the error; the
  session then lacks that source rather than failing.
- **Reaping happens under `Hub::launched`**, the lock `stop` kills under,
  so `stop` never signals a reused pid.
- **The UI thread never blocks on a session.** It only `try_recv`s. The
  slow actions (restart, the administrator prompt) run on their own
  threads and report back.

## Capabilities: full and reduced

`capabilities()` (`caps.rs`) answers, for this build on this machine,
which `Feature`s work, why each missing one is missing and what to do. It
is evaluated when a session starts and stored in `SessionInfo`, so a
recording remembers the mode it was made in.

```
Mode::Full     the build has `pcap`  AND  a /dev/bpf* device opens
Mode::Reduced  otherwise
```

`CaptureCheck::detect` probes a BPF device and reads the install state
(`install::status`: group, membership, whether this login session has the
group, boot script, launchd job, device permissions). `install::assess`
turns those facts into a state, a one-line summary and a next step; it is
a pure function of the facts.

What the mode changes inside a session:

| | Reduced | Full |
| --- | --- | --- |
| capture threads | none | `lo0` + default interface |
| `Flow`s come from | proxy, tap, in-process, access-log lines | capture, proxy, tap, in-process |
| access-log rows (`Hub::access_rows`) | on | off |
| connection names | reverse DNS, IP ranges, port | plus DNS answers, SNI, `Host` |

Profiling, heap, logs, the Overview, the tap and the proxy do not depend
on the mode. `SessionOptions::capture = false` forces a session to behave
as reduced.

## Schema versioning

The event stream and the export are a public contract: Pluck and scripts
read them. `SCHEMA_VERSION` is 1.

Within one schema version:

- **Fields are only added**, with `#[serde(default)]`, so an older line
  or file still deserializes. A new optional part of an export also gets
  `skip_serializing_if` so older readers see no surprise.
- **Event types may be added.** `Envelope` deserializes `event` through
  `lenient_event`: a `type` not in `KNOWN_TYPES` becomes `Event::Unknown`
  instead of failing the line.
- **Enum values may be added** where the enum has a catch-all
  (`Feature::Unknown` via `#[serde(other)]`, `FlowKind` reading unknown
  kinds as `unknown`).
- **Removing or renaming a field, or changing what one means, bumps
  `SCHEMA_VERSION`.**

A reader refuses an export whose `schema` is greater than its own
(`Error::Format`) and accepts anything lower or equal.

The Rust API follows the same idea: public enums a consumer matches on
(`Event`, `Error`, `Feature`, `FlowKind`, `HostSource`) and structs that
grow (`ProxyStatus`, `TapStatus`, `AppInfo`, `RestartPlan`, `Recorded`)
are `#[non_exhaustive]`.

The shared proxy's state file has its own `schema=1` line and the same
rule: readers ignore unknown keys.

`crates/earwig-core/tests/stream_roundtrip.rs` pins this: events
round-trip, an unknown type reads as `Unknown`, and lines written without
newer fields still parse.

## Redaction pipeline

```
bytes ─▶ AppDecoder ─▶ HttpMessage ─┬─ reveal? ── yes ─▶ as sent
                                    └─ no ─▶ redact_headers (headers, trailers)
                                             redact_target  (query string)
                                             redact_body    (preview)
                                             m.redacted = true
                                    ─▶ Flow ─▶ aws::analyze ─▶ emit
```

Redaction is in `decode.rs`, so it covers capture, the proxy and the tap
alike, and happens **before** a flow is stored, streamed, shown or
exported. AWS analysis runs after it and so never sees a redacted value.
A redacted value keeps its shape: `Bearer [redacted, 143 chars]`, cookie
names with redacted values, a SigV4 `Authorization` with its scope and
signed header names.

`reveal_secrets` is a per-session option fixed at start.

What redaction does not cover is listed in
[security.md](security.md#redaction): log lines, command lines, the first
bytes of non-HTTP flows, gRPC message fields, and body values whose key
does not look like a credential.

Environment values take a separate path: they are never in an overview,
an event or an export. `Session::environment(true)` reads them on request
and applies `overview::redact_env`.

## AWS analysis

`aws::analyze(&Flow) -> Option<AwsCall>` is a pure function called from
`Hub::emit` for every flow, and again when an export is reopened, so an
old export is read as the current version reads it.

1. **Is it AWS?** The host ends in `.amazonaws.com`, `.amazonaws.com.cn`
   or `.api.aws`, or the flow's service was already labelled AWS (from
   the IP ranges), or the request carries a SigV4 `Authorization` or an
   `X-Amz-Target`. The last test is what recognises DynamoDB Local and
   LocalStack on localhost.
2. **Which protocol?** Told from the request itself:

   | Protocol | Sign | Operation from | Services |
   | --- | --- | --- | --- |
   | JSON 1.0/1.1 | `X-Amz-Target` | the target's suffix | DynamoDB, SQS, KMS, Secrets Manager, SSM, CloudWatch Logs, Kinesis |
   | Query | `Action=` in the form body or query | `Action` | STS, SNS, IAM, EC2, CloudFormation |
   | REST-JSON | neither | method and path | Bedrock, Lambda, API Gateway |
   | REST-XML | neither, S3 host or signing name | method and path | S3 |

3. **Details per service**: `dynamodb()` (expressions with names and
   values substituted, consumed capacity, counts), `bedrock()` (model,
   tokens, stop reason, including from the decoded event stream),
   `s3_operation()`, `rest_operation()`.
4. **Outcome**: request id, error code and message, throttling (a list of
   error codes plus 429), the retry attempt from `amz-sdk-request`, the
   SDK from the user agent.

A TLS flow earwig could not decrypt yields only the service and region
from the server name, with `AwsCall::encrypted` set.

`body.rs` decodes `application/vnd.amazon.eventstream` bodies into one
line per event before analysis. `aws::summarize` groups calls per service
and operation; `AwsRow` is the `Tabular` row the AWS tab and `earwig aws`
share.

## Export format

One JSON object (`export.rs`, `SessionExport`):

```json
{"format":"earwig-session","schema":1,"exported_ms":1734567890123,
 "info":{ "session":"…","process":{…},"launched":false,
          "capabilities":{…},"earwig_version":"0.1.0" },
 "connections":[…],"flows":[…],"logs":[…],"notices":[…],
 "profiles":[…],"heap":[…],"leaks":null,"alloc_sites":null,
 "exit":{"code":0,"signal":null},
 "proxy":null,"overview":{…},"tap":{…},"resources":[…]}
```

| Field | Type | Notes |
| --- | --- | --- |
| `format` | `"earwig-session"` | checked on load |
| `schema` | integer | a file newer than the reader is refused |
| `exported_ms` | Unix ms | |
| `info` | `SessionInfo` | includes the capabilities at the time |
| `connections`, `flows`, `logs`, `notices` | arrays | the stored rows, the same types as the stream |
| `profiles`, `heap` | arrays, oldest first | |
| `leaks`, `alloc_sites` | object or null | the latest |
| `exit` | object or null | null when the process was still running |
| `proxy` | `ProxyStatus` or null | added within schema 1 |
| `overview`, `tap`, `resources`, `in_process` | optional | added within schema 1; omitted when empty |

`Session::open_export` builds a hub from the file and marks it
`Recorded`: the query methods and `subscribe()` work, and anything that
needs a process returns `Error::Unavailable`.
`SessionExport::events()` gives the file as the events a subscriber would
have seen.

## Bounds

Every table and buffer has a cap, so a busy or hostile peer costs bounded
memory. The ones that shape behaviour:

| What | Cap |
| --- | --- |
| stored connections / flows / logs per session | 10 000 / 20 000 / 50 000 (`SessionOptions`) |
| body preview per message | 16 KiB (`net::http::PREVIEW_MAX`) |
| body text searched | first 4 KiB |
| HTTP head | 64 KiB, 128 headers |
| TCP segments held out of order | 256 KiB or 128 segments per direction |
| HTTP/2 frame (non-DATA) and header block | 256 KiB each; 1 024 streams |
| gRPC messages kept | first 16 each way, 16 KiB each, inflate to 64 KiB |
| first bytes of a non-HTTP flow | 256 |
| traffic / log tables by memory | about 64 MB each (`table::FLOW_BYTES`, `LOG_BYTES`) |
| capture: tracked TCP connections / UDP sockets / names | 4 096 / 1 024 / 8 192 |
| proxy and tap client connections | 256 each |
| profiles / heap snapshots / notices | 50 / 1 000 / 200 (the newest 20 snapshots keep their breakdown) |
| a log line | 64 KiB (`session::logs::MAX_LINE`) |

### Memory

The window and the shared proxy run for days, so every long-lived map,
buffer and queue has two limits: a size bound, and a release of what
nothing has used for 24 hours. One helper does the second:
`aging::AgedMap` stamps each entry when it is used, and its `tick`
(called from a loop that runs anyway, sweeping at most every ten
minutes) drops what is a day old. At its bound it drops the
least-recently-used eighth. `aging::RecentIds` is the bounded "seen
already" set for id streams. The clock is a parameter, so tests move it
by days.

| Structure | Size bound | Released after a day unused |
| --- | --- | --- |
| traffic table (hub and window) | 20 000 rows and about 64 MB: the oldest rows lose their bodies first (`Flow::detail_dropped`), then the oldest rows go | proxy-only sessions (pid 0): rows untouched for a day |
| logs table, window console | 50 000 lines and about 64 MB | proxy-only sessions, as above |
| connections table | 10 000 rows | proxy-only sessions, as above |
| AWS table (window) | 20 000 rows and about 64 MB, as traffic | proxy-only sessions |
| heap snapshots | 1 000; the breakdown (types, size classes, regions, Python sites) kept for the first and newest 20 | user data: bound only |
| profiles | 50 | user data: bound only |
| profiles' per-sample times (`SampleTimeline`, hub and window) | 16 MB per list (`TIMELINE_BYTES`), 400 000 samples per process per window, the agent's 100 000 rounds per window: the oldest windows let theirs go first, said once | yes: a window's times nobody read for a day (its totals stay) |
| a call's This call pane (`detail::profile::CallBuilt`; "Slowest in your code" 5 rows, 3 callers each) | 12 blocks, 10 functions each, a call tree pruned as a window's | with its row, as the other panes |
| a call's story (`profile::callpath::CallPath`, built on demand for the open row) | 5 000 path nodes (`MAX_PATH_NODES`), 400 frames deep, 500 000 sample records while building, 40 flow stretches, 200 outbound calls, 200 GC spans, 200 named calls, 100 000 step labels while building | with its row |
| the pane's open/closed lines (`CallView::flipped`) | 10 000 | with its row |
| GC events / step labels per timeline (`SampleTimeline::gc`, `labels`) | 10 000 each (`MAX_GC_EVENTS`, `MAX_STEP_LABELS`), counted in `TIMELINE_BYTES` | with the timeline's times |
| step calls timed exactly per timeline (`SampleTimeline::calls`, `threads`) | 10 000 calls (`timeline::MAX_EXACT_CALLS`), 1 000 threads, counted in `TIMELINE_BYTES`; a call's story reads 20 000 and shows 500 rows | with the timeline's times |
| Python agent: exact timing (in the app's process) | 10 000 finished calls between replies, 10 000 open, 1 000 functions, 16 patterns | the app's process: all of it dropped 2 s after the last window, on disconnect and on fork |
| resource readings (`Hub::resource_log`, memory and CPU around a call) | 3 600 (an hour at one a second, `RESOURCE_LOG`) | yes |
| Python agent: distinct names of same-named threads (`_tid_names`, in the app's process) | 1 000 (ended threads go first) | the app's process, not earwig's |
| rows waiting while a table is paused | the table's cap, one per row id | with the table |
| ids hidden by Clear | the rows the table still has | with the table |
| removed flow ids (`Hub::forgotten`, `dd` / `dD`) | 50 000 (`FORGOTTEN`) | yes: a day after the last removal |
| own packages found from the project's manifests (`SessionView::found_own`) | one project root, 200 names (`own_deps::MAX_NAMES`) | with the window; worked out again when the root changes |
| Python agent: functions found as steps (`_auto_steps`, `timed["pending"]`, in the app's process) | `MAX_STEP_CODES` each | the app's process: dropped with the exact timing state |
| a launched program's processes (`Hub::tree`: which processes belong to the session, so a launcher's server is its own) | 512 pids (`ux::MAX_TREE`; later ones are found by their ancestry) | replaced at each overview reading (every few seconds), emptied when the program ends |
| processes the interposer said hello from (`InProcessStatus.traffic.pids`) | 64 (`MAX_HELLO_PIDS`, the newest kept) | with the session |
| reverse DNS (`dns.rs`) | 8 192 names | yes |
| tracker process names / DNS answers (`session/conns.rs`) | 4 096 / 8 192 | yes |
| capture DNS names (`capture/mod.rs`) | 8 192 | yes |
| tap and in-process client addresses (hub) | 50 000 each | yes |
| one call, one row (`session/samecall.rs`, sessions with the interposer only) | 20 000 connections × 16 rows; 50 000 row aliases; 20 000 connections' writing threads, and as many server rows waiting for their caller's thread | yes |
| proxy: refused hosts | 256 | yes (also from `ProxyStatus.rejected_hosts`) |
| proxy: CA leaf certificates | 1 024 | yes (remade after 7 days) |
| log files tailed | 256 | yes: a file the process no longer has open is closed a day later |
| a log line in progress | 64 KiB, then cut with a marker | — |
| a tailed file read per turn | 8 MiB (a rotated file is read in turns) | — |
| tap: request ids per connection | 1 024 | with the connection |
| in-process receiver: per connection | a flag, no ids | with the connection |
| Python agent reply buffer | released when it grew past 256 KiB | — |
| CLI `stream`: flow ids printed | 16 384 | — |
| window: listener scans waiting | the newest one | — |
| window: the run box's folders and commands (`app/projects.rs`, `projects.json`) | 20 folders × 5 commands, a command 2 000 characters; a folder unused 90 days forgotten | yes: read again from the file when next needed |
| window: the login shell's environment (`login_env::LoginEnv`) | one environment (the shell's output read up to 4 MiB) | yes: read again on the next start |
| session channels while the window is hidden | drained by `App::logic`, which eframe runs when `App::ui` is not | — |

Dropped data is said once: a notice per kind in the session (Traffic,
Logs, Connections, Heap), "N older dropped" in a table's status line, and
"bodies dropped" in a row's details. `Session::subscribe` channels stay
unbounded by design: an SDK caller must read them.

## In-process helpers

These docs were first written against commit `55bd8ac`. Commit `6a67d1d`
added this while they were being written. This section was checked
against `6a67d1d` by reading the source and running its tests. It is
shorter than the sections above; the module docs of `inproc` are the
fuller reference.

A launched session (never an attached one) can see inside the program it
started, when the options ask for it: `InProcessOptions::default()` is
`InProcessOptions::OFF` (nothing loaded, nothing written), and
`InProcessOptions::ON` turns both helpers on. The CLI's `run` and
`restart`, the window's "Run a command" and the restart options use `ON`
(the window builds both from one `launch_options`; "Run a command" also
opens Node's inspector, as `:restart inspect` does, and starts the typed
line directly, split by `start::plan`, with `Session::start_in`);
`--no-in-process` gives `OFF`. `Session::launch_with` prepares the helpers before the spawn,
because the program connects while it loads.

```text
   launched program (and its children)                 earwig (session)
  ┌──────────────────────────────────┐
  │ libearwig_interpose.dylib        │  unix datagram   ┌──────────────────┐
  │  wraps accept/connect/read/write │ ───────────────▶ │ inproc::receiver │─▶ AppDecoder ─▶ Hub
  │  send/recv/close/dup2/sendfile   │  40-byte header  │ thread            │   (Flow.in_process,
  ├──────────────────────────────────┤  + payload       └──────────────────┘    Connection rows)
  │ sitecustomize.py + earwig_agent  │  unix stream     ┌──────────────────┐
  │  (Python only, one idle thread)  │ ◀──────────────▶ │ inproc::agent    │─▶ profile::python ─▶ Hub
  └──────────────────────────────────┘  JSON lines      │ server            │   (ProfileSample, PyHeap)
                                                        └──────────────────┘
```

| Piece | Where | Notes |
| --- | --- | --- |
| the interposer | `crates/earwig-core/interpose/earwig_interpose.c`, built by `build.rs` into a universal dylib and embedded with `include_bytes!` | cargo feature `interpose` (off by default in `earwig-core`, on in `earwig`), macOS only; needs the system `clang` (`EARWIG_CLANG` overrides it and is checked again when it changes). With no clang, `build.rs` emits a `cargo:warning` and builds without the interposer; `earwig caps` then says so |
| the Python agent | `crates/earwig-core/agent/{sitecustomize.py, earwig_agent.py}`, embedded with `include_str!` | standard library only |
| helper files on disk | `inproc::helpers_dir()`: `<state dir>/helpers/<version>-<hash of the helpers>` | written once, directory 0700 |
| sockets | `inproc::socket_dir()`: a fresh 0700 directory per session under the temporary directory | removed when the session ends |
| will dyld load it? | `inproc/macho.rs`: `dyld_policy`, `read_signature` | reads the program's code signature and path |
| wire format | `inproc/proto.rs` | additive: unknown message kinds are skipped |
| receiver | `inproc/receiver.rs` | thread `earwig-inproc`; at most 4 096 open connections followed; non-HTTP connections keep 256 bytes each way |
| agent server | `inproc/agent.rs` | threads `earwig-agents` (accept) and `earwig-agent` (one per Python process); newline-delimited JSON |
| session glue | `session/inproc.rs` | builds the environment, publishes `InProcessStatus`, thread `earwig-inproc-watch` |
| Python profile | `profile/python.rs` | agent stacks become the same `ProfileSample` as native ones; `ProfileSource::PythonAgent`, `FunctionTime::origin` |
| guidance lines | `earwig-ui/src/lead.rs` | one line and one button per tab, from session state |

Environment given to the launched program, and only to it:
`DYLD_INSERT_LIBRARIES`, `EARWIG_IP_SOCK`, `EARWIG_IP_DYLIB`,
`PYTHONPATH` (earwig's directory first), `EARWIG_AGENT_SOCK`,
`EARWIG_PROJECT_ROOT`, and `PYTHONUNBUFFERED` unless already set.
Children inherit them, which is how forks, workers and reloaders are
followed.

Additions to the wire format, all within schema 1: event `in_process`
(`Event::InProcess(InProcessStatus)`, replaces the previous one; also
`SessionExport::in_process`), `Flow::in_process`, `FunctionTime::origin`
(`CodeOrigin`), `HeapSnapshot::python` (`PyHeap`),
`ProfileSource::PythonAgent`, and (0.11) `Flow::thread`,
`Flow::peer_thread`, `SampleTimeline::calls` / `threads` / `exact`
(all optional, left out when empty). `KNOWN_TYPES` has 15 entries.

The bytes the interposer sends go through the same `AppDecoder` and the
same redaction as capture, the proxy and the tap. Outbound plain-HTTP
calls of the app (`urllib`, asyncio and `httpx` style) become in-process
flows too, shown as `->` rows. The agent server reports changes of the
Python process list one at a time (a lock held across the report), so a
stale list cannot arrive last.

Not described here because it was not traced in detail: the interposer's
internal re-entrancy and fork handling, and how the receiver's sink waits
for the hub (`session/inproc.rs`, `Late`).
