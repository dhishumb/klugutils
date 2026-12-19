# Changelog

All notable changes to earwig will be documented here. Format adapted from
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); earwig follows
[semantic versioning](https://semver.org/spec/v2.0.0.html).

The JSON event stream and the export file carry their own version,
`schema` (currently 1). Within one schema version fields and event types
are only added; anything else bumps it and is called out here.

## [Unreleased]

Version 0.1.0, not yet released. Everything below is the history so far,
reconstructed from the commit log (2026-12-18 to 2026-12-19), newest
work last. macOS only.

### Added

- **The SDK, the widgets and the app, as three crates.** `earwig-core` finds processes listening on local TCP ports, attaches to one or launches a command, and gives its connections and logs as an event stream and as sortable, filterable tables. It has no UI, no async runtime and no global state: each `Session` owns its threads and stops them when dropped. `earwig-ui` draws those types with egui 0.36 (a sortable table, the listener picker, a session's tabs). `earwig` is the eframe window and the CLI: `list`, `caps`, `stream`, `run`, each with `--json`. `earwig stream` prints one schema-versioned event per line.
- **Connections without privileges.** A process's sockets and its children's are polled with `nettop` (per-socket bytes in and out; libproc without bytes as the fallback) every 500 ms. Remote ends are named by reverse DNS and labelled as a service from the hostname, the port, or a snapshot of AWS's published IP ranges compiled into the binary.
- **Logs.** Log-like files the process has open are tailed, with rotation followed; the macOS unified log is followed when nothing else exists; a launched command's stdout and stderr are read. Lines are parsed as JSON, logfmt or text with a level word; indented lines continue the line before them.
- **Packet capture and `earwig install`.** Behind the `pcap` feature, a session captures on `lo0` and the default interface, attributes packets to the watched process, reassembles TCP, decodes plaintext HTTP/1.x, and names hosts from sniffed DNS answers and TLS SNI. This is "full mode"; without it earwig is in "reduced mode" and `earwig caps` says what is missing and how to fix it. Capture needs read access to `/dev/bpf*`: `earwig install` sets that up once through sudo (an `access_bpf` group, a boot script and a launchd job, as Wireshark's ChmodBPF does), with `--dry-run` to print the script and `--status` to report each piece. `earwig uninstall` undoes it. The Traffic tab replaces its placeholder.
- **Profiling and heap.** On request only: sampled per-function and per-module time, a call tree and a flame graph from macOS `sample`; heap totals, growth, live memory by type, leaks, and allocation call sites for a program started with `earwig run --malloc-stacks`. Node processes with their inspector open are profiled as JavaScript over the inspector protocol (`earwig run --node-inspect` opens it). Python attached to is sampled natively: py-spy needs root on macOS and earwig never runs sudo. `earwig profile <pid>` on the command line, the Profile tab in the window.
- **Export and reopen.** A session saves to one versioned JSON file (`earwig export`, `--export FILE`, the window's Export) and reopens as a recorded session (`earwig open`, "Open an exported session", `Session::load`).
- **HTTP/2 and gRPC.** Cleartext h2c from capture and HTTPS through the proxy: a hand-written HPACK, multiplexed streams, `Upgrade: h2c`, and joining a connection mid-stream without guessing header fields it cannot know. A stream with `content-type: application/grpc` is a gRPC call: service, method, status, message counts and sizes, and a schema-less protobuf view of the first messages.
- **An opt-in HTTPS-decrypting proxy.** Behind the `proxy` feature, `earwig run --proxy -- <cmd>` starts a forward proxy on 127.0.0.1 and gives only that command the proxy and CA variables. The proxy presents certificates signed by a local CA created on first use (key mode 0600), opens its own verified TLS connection to the real server, and decodes the plaintext. System trust is never changed and upstream certificates are always verified. Hosts that refuse the certificate are reported; `--proxy-passthrough HOST` tunnels them untouched. `earwig proxy ca` prints the CA's path, prints (does not run) trust instructions, and removes it.
- **Redaction by default.** Credentials in headers, query strings and body previews are shown as their scheme and length (`Bearer [redacted, 143 chars]`) in events, the window and exports, on every decode path. `--reveal-secrets` turns it off for a session.
- **A shared proxy for shells.** `earwig proxy`, or the window's "HTTPS proxy for my shells" toggle, runs one shared proxy per user and publishes its address in a validated state file (0600 in a 0700 directory). `eval "$(earwig shell-init zsh)"` (or `bash`) in your rc file adds `earwig-proxy on|off|status`: an opted-in shell sets the proxy and CA variables while the proxy is up and restores your own values exactly when it stops. The shell reads the state file as data and never evaluates it. Proxied flows name the client process. `earwig proxy --status` and `--stop`.
- **The Overview tab and `earwig info`.** What a process is, read without privileges and without touching it: command line, folder, parent, where stdin, stdout and stderr go; CPU and memory with two minutes of history; listening ports and busiest remotes; runtime, frameworks, project and git state; environment variable names (values on request, secrets redacted, never in events or exports).
- **Restart under earwig.** When an app prints to its terminal, which macOS lets no other program read, the Logs tab says so and offers to restart it under earwig with the same command, folder and environment so its output is captured. It shows the plan and asks first, restarts the whole wrapper chain (`uv run`, `npm run`, a reloader), and refuses shells, multiplexers, other users' and system processes. `earwig restart <pid>` with `--dry-run` and `--yes`.
- **Requests in reduced mode.** Without packet capture, the Traffic tab shows rows read from the app's access log (uvicorn, hypercorn, gunicorn, common and combined log format, werkzeug, morgan, tower_http, actix): method, path, status. A request tap (`--tap [PORT]`, "Tap incoming requests") listens on 127.0.0.1, relays to the app's port and decodes every request sent to it in full, with no privileges. "Enable full capture" runs the install script through macOS's own administrator prompt.
- **A left panel built around apps, not processes.** Listeners carry a project, runtime, label and category, and are grouped: your projects first as cards with port chips, then developer tools, apps and system, folded with counts. Identical processes fold into one row, command lines move to a hover, one click opens or focuses a session. Run a command, open an export and the shell proxy fold into a tools area at the bottom. Folding is remembered. The list and the Overview share one project and runtime detection, so they always agree, and the list marks open sessions in the colour of the tab's dot.
- **AWS call tracking.** Each decoded flow to AWS gets a reading: service, operation, region, the resources it names, request id, error code and message, throttling, the SDK's retry attempt, and per-service detail (DynamoDB expressions with names and values filled in, consumed capacity and counts; Bedrock model, tokens and stop reason). JSON, Query, REST-JSON and REST-XML protocols; local emulators are recognised by their SigV4 signature. The window gains an AWS tab with a per-operation summary; `earwig aws FILE` prints the same for an export. `Flow::aws` is optional and additive; the schema stays 1.
- **AWS event-stream bodies.** `application/vnd.amazon.eventstream` bodies (Bedrock's streaming calls, Lambda response streams) are decoded into one line per event. Body previews keep 16 KiB, and the Traffic search reads the first 4 KiB of each body.
- **`--tap-to PORT`**, for a process that listens on several ports (podman's `gvproxy`): which app port the tap relays to.
- **Requests, logs and Python code for apps started under earwig, with no sudo.** A plain local API server showed nothing useful when attached in reduced mode. A program earwig starts or restarts now gets two helpers through its environment. An interposer (a C library loaded with `DYLD_INSERT_LIBRARIES`, built by `build.rs` and embedded) copies the program's socket I/O to earwig, which decodes it into ordinary flows on the app's real port, marked `in_process`. earwig reads the program's code signature to predict when macOS will ignore the library and says so. A standard-library Python agent, loaded by a `sitecustomize`, gives function-level profiles and `tracemalloc` heap sites, with each function marked as your code, a library or the standard library. `--no-in-process` on `run` and `restart`, and `SessionOptions::in_process`, turn them off. New within schema 1: the `in_process` event, `Flow::in_process`, `FunctionTime::origin`, `HeapSnapshot::python`, `ProfileSource::PythonAgent`. New default cargo feature `interpose` on `earwig-core`, which needs the system `clang`.
- **One line of guidance where something is missing.** Traffic, Logs, Profile and the Overview say why a view is empty and offer the fix, usually Restart under earwig.
- **A screenshot tour.** `cargo test -p earwig --test ui_tour` and `--test ux_tour` drive the real app shell headlessly with scripted clicks and typing, assert the results, and write a PNG of every screen to `target/ui-tour/` and `target/ux-tour/` in both themes.

### Changed

- Public `Error`, `Event` and `Feature` enums are `#[non_exhaustive]`, so additions do not break consumers.
- SigV4 `Authorization` values keep their credential scope and signed header names when redacted, and lose only the key id and signature. Session keys are matched exactly (`session`, `sessionId`, `sid`), so keys that merely contain the word are no longer redacted.
- Trailing `key=value` pairs on a text log line (tracing's `prompt done agent=a ms=9647`) become the record's fields. Cargo's own status lines (`Compiling`, `Finished`, `Running`) keep their own level instead of continuing the line before them.
- Stopping a session kills the launched program's whole process tree, not only the program.
- Heap polls of a Python program earwig started use the agent and no longer pause the app with `/usr/bin/heap`.
- Method, status, level and tab-state colours come from one theme palette that reads on both egui themes.

### Fixed

- **`run`, `stream` and `export` stop cleanly on a signal.** SIGINT, SIGTERM and SIGHUP now end the session in order and the export file is still written. `earwig run` passes SIGTERM and SIGHUP on to the command and waits up to 10 s for it.
- **`earwig export --tap` starts the tap**, as `stream --tap` does.
- **Sorting a table that was following new rows** now scrolls to the top, so the sorted order is visible.
- **Layout problems found by the screenshot tour.** Tables scroll sideways and fit their columns to the window; the details pane stays inside it; glyphs missing from egui's default fonts are replaced (a test now checks every character the window draws); empty tables say why they are empty; recorded sessions are labelled as such; Clear is reversible; listener selection is per row.
- **Rust panic lines** (`thread 'main' panicked at ...`) are parsed as errors.

### Security

- The trust model is documented in `docs/security.md`: what earwig reads, the one privileged step and how to undo it, the local CA, the proxy's scope, redaction and its limits, and what an export can contain.
