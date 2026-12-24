# earwig

Watch a local app's connections, traffic, logs, CPU profile and heap on
macOS, and (with less) on Linux: see [Linux](#linux). Pick a process listening on a local port (or start one under earwig)
and see what it connects to, the HTTP it serves and sends, what it logs,
where its time goes and how its memory grows, in sortable, filterable
tables.

Status: phase 3. Connections, logs, profiling, heap analysis, export, the
CLI and the SDK work without any privileges ("reduced mode"). After a
one-time `earwig install`, packet capture adds the Traffic tab ("full
mode"). HTTPS contents of a program you start through earwig's opt-in
local proxy (`earwig run --proxy`) are decrypted in either mode.

## Use

```sh
cargo run --release              # the window
earwig                           # the window, on its own: the prompt comes back at once
earwig --foreground              # the window in this terminal (its output here; -f)
earwig list [--json]             # processes listening on local TCP ports
earwig caps [--json]             # full or reduced mode, what is missing, how to fix it
earwig stream <pid> [--for SECS] # events as newline-delimited JSON
earwig run [--json] -- <cmd...>  # start <cmd> under earwig; stdout/stderr become log lines
earwig run --proxy -- <cmd...>   # ... and decrypt its HTTPS through a local proxy (see below)
earwig proxy on | off | status   # the "HTTPS proxy for my shells" toggle (on: runs in the background)
earwig proxy [--port N]          # the proxy in the foreground, for programs you start with the variables it prints
earwig proxy ca --path | --trust-instructions | --remove   # earwig's local CA
earwig profile <pid> [--for SECS] [--heap] [--leaks] [--alloc-sites] [--json]
                                 # where the time goes (sampled), heap growth, leaks
earwig export <pid> [--for SECS] [-o FILE]  # record, then write one JSON file
earwig open FOLDER               # the window with that project in its run box, its last command filled in
earwig open FILE                 # open an exported session in the window
earwig aws FILE [--top N] [--json]   # the AWS calls in an export, by service and operation
earwig info <pid> [--json]       # what the process is: command, folder, output, resources, runtime, project, git
earwig info <pid> --env [--reveal-secrets]   # ... and its environment's values (secrets redacted)
earwig restart <pid> [--dry-run] [--yes] [--proxy]   # stop it and start it again under earwig (see below)
earwig install                   # one-time: shell integration (no sudo), then packet capture (sudo; see below)
earwig install --shell-only      # only the shell integration: no sudo (for installer scripts)
earwig install --status          # what is installed and whether capture works (no sudo)
earwig install --dry-run         # print the script install would run as root
earwig uninstall [--shell-only] [--dry-run]   # undo install (the shell block alone with --shell-only)
```

`stream`, `run` and `export` options: `--no-connections`, `--no-capture`,
`--no-logs`, `--unified-log auto|always|never`, `--no-children`,
`--poll-ms N` (socket polling interval, at least 100), `--reveal-secrets` (show credentials instead of redacting
them), `--tap [PORT]` and `--tap-to PORT` (see "Tap incoming requests"); `--proxy` (with `--proxy-port N`, `--proxy-passthrough HOST`,
`--ca-dir DIR`; only `run` and `restart` can use it); profiling (off by default): `--profile` (continuous
windows of `--profile-secs N`, default 5), `--runtime auto|native|node`,
`--heap` (every `--heap-every SECS`, default 10), and `--export FILE` to
write the session when done. `run` only: `--malloc-stacks` (allocation
sites and leak stacks; the program runs slower) and `--node-inspect` (opens
node's inspector on a free port for JavaScript profiles). `stream` prints
JSON whenever stdout is not a terminal. `run` exits with the command's exit
code; Ctrl-C goes to the command, and earwig exits after it. SIGTERM and
SIGHUP sent to earwig (a script's `kill`, a closed terminal) are passed on
to the command too; earwig waits up to 10 s for it to exit, then writes
`--export` and exits. `stream` and `export` stop on SIGINT, SIGTERM or
SIGHUP and still write `--export` / the export file. When `run` passes a
signal on, whatever the command started that outlives it (a shell's
children, say) is stopped too (SIGTERM, then SIGKILL after 2 s). The
command always starts with the default Ctrl-C handling, even when earwig
itself was started as a script's background job (which ignores SIGINT).

`earwig profile` options: `--for SECS` (default 3), `--interval-ms N`
(default 1), `--runtime`, `--no-sample`, `--heap`, `--heap-every SECS`
(default 1), `--leaks`, `--alloc-sites`, `--top N`, `--no-tree` (JSON
without the call tree). It prints the busiest functions by self time with
their module and source line, modules, heap snapshots and growth; `--json`
prints one object `{schema, pid, profile, heap, heap_growth, leaks,
alloc_sites, notices}`.

In the window, the left panel lists what is listening by app, not by
process: **Your projects** first (named after the project directory, so
`.venv/bin/python3 server.py` in `~/src/apiserver` is `apiserver`; a binary
under `target/` is its project's; projects in your home folder or in a
scratch folder such as `/tmp` count; **Names: Folder | Package** at the
top switches to the name the project's manifest gives, `Cargo.toml`'s
`[package] name`, `package.json`'s `name`, `pyproject.toml`'s or `go.mod`'s
module, falling back to the folder when there is none: the list, the tab
titles and the Overview heading follow, the filter matches both names,
and the choice is remembered), each with its ports, runtime and a short
label (`server.py`, `vite`, `uvicorn app:app`); then **Developer tools**
(databases, podman, ollama, AI CLIs, ...), **Apps** and **System**, folded
with a count (folding is remembered). Identical processes fold into one row
(`claude ×4`). Click an app to open its session, named after the
project (or show it, when open already); ⌘- or shift-click to select several, then "Open N". Hover for the
full command line, directory and executable. The filter matches project,
name, port, pid, command and directory. At the bottom, folded: "Run a
command" (with "Decrypt HTTPS (launch through proxy)" to see its HTTPS
contents), "Open an exported session" and the shell proxy.

Each session has Overview, Traffic, Connections, Logs and Whole program tabs,
plus an AWS tab once it has seen an AWS call (a shell-proxy session, which
watches no process, has only Traffic, and AWS when there is an AWS call). An
attached app opens on its Overview, a launched command on its Logs. The dot
on a session's tab is green while it runs, grey once it ended (red if it
failed) and blue for a recorded session; the app's row on the left carries
a dot of the same colour while its session is open. The project name and
runtime on the left and in the Overview come from the same detection, so
they always agree. Click a header to sort (again to reverse), type in the box
under a header to filter that column (`text`, `!text`, `>N`, `<=N`, `=N`),
search across all columns, pause, clear (hides the rows so far; "Show
cleared" brings them back), click a row for details. Selecting a row turns
Follow off so the row stays in view (deselecting turns it back on). A
recorded session (reopened, or ended) has no Pause or Follow. When the
window is narrow, low-priority columns hide first (byte counts, service,
protocol; never Request and Status, or Operation and Status in AWS):
"Columns (N hidden)" in the toolbar lists them and turns any back on (the
table then scrolls sideways, its vertical scroll bar staying at the
visible edge). A cell with more to say shows it on hover (the full AWS
error code and message, a gRPC status message). Export (top right of a session) writes the session
to one JSON file; "Open an exported session" at the bottom left (or `earwig open
FILE`) brings it back as a recorded session, labelled with the time it was
exported and, if the process had ended by then, how.

The keyboard works Ermine's way, with a one-row hint at the bottom:
`j/k` rows, `gg/G`, `ctrl+d/u`, `Enter`/`o` details, `Esc` back one
thing, `/` filter, `n/N`, `yy` copy the row (an HTTP request as curl),
`yu` its URL, `dd` / `dD` remove the row / every row for good, `gt/gT`
and `1`-`9` views, `J/K` sessions, `xx` show or hide the title bar and
tab strips (hidden at first: the bottom row names the session and view),
`p` profile the next calls, `[` / `]` a call's sub-tabs, `q` quit, and
`:` for commands (`:run [COMMAND]`, `:attach`, `:restart`, `:restart
decrypt`, `:restart inspect`, `:proxy on|off`, `:profile on|off`,
`:export`, `:close`, `:settings`, `:help`). A gear (Settings, `⌘,`) and
`?` (Help) sit at the right end of the top strip when it shows; there is
no menu bar. Settings live in a commented
`config.toml` in earwig's folder (`earwig config` shows it). See
[Keys, help and Settings](docs/USER_GUIDE.md#keys-help-and-settings).

### Overview

An attached program opens on its Overview (`earwig info <pid>` prints the
same; `--json` gives the `ProcessOverview` object):

- **Process**: name, pid, user, parent, the full command line, working
  folder, executable, start time, state, children, and where stdin, stdout
  and stderr go (a terminal, a file, a pipe to which program, `/dev/null`).
- **Resources**: CPU and memory with the last two minutes as sparklines,
  threads, open files, sockets, CPU time.
- **Network**: listening ports, open connections, the busiest remotes.
- **Code**: runtime and version (Python with its virtualenv and
  interpreter, Node, Go from the binary's build info, Rust, ...), framework
  hints (uvicorn, FastAPI, Django, Flask, Express, Next.js, Rails, axum, ...;
  in a Cargo workspace from the member crate that builds the binary, its
  `workspace = true` dependencies included), the entry
  script, the project (the same one the left panel names: the script's,
  virtualenv's or build's folder with a `pyproject.toml`, `package.json`,
  `Cargo.toml`, `go.mod`, ... marker, else the working folder's; with the
  name its manifest gives as "Package name" when that differs, or the
  folder as "Folder" when naming by package) with its git branch,
  commit and whether it has uncommitted changes, the project's own source
  files the process holds open, and for native binaries whether symbols and
  debug info (in the binary or a `.dSYM`) are there.
- **Environment**: the variable **names** only. "Show values" reads the
  values on request; tokens, keys, passwords and passwords inside URLs stay
  redacted unless the session reveals secrets. Values are never put in
  events or exports.

All of it is read without privileges and without touching the process
(libproc, `sysctl(KERN_PROCARGS2)`, the files themselves; `git status` runs
read-only with optional locks off). A section that cannot be read (another
user's process, say) says why.

### When the logs are empty: restart under earwig

macOS does not let one program read another's terminal or pipe. When the
app prints to its terminal, the Logs tab says so and offers **Restart under
earwig** (`earwig restart <pid>` on the command line):

- It shows exactly what will run: the command, executable, folder, the same
  environment (plus `PYTHONUNBUFFERED=1` for Python, so lines arrive as
  they are printed), which processes stop and the ports it waits for.
  Nothing happens until you confirm (`--yes`, or answer `y`).
- For wrappers it restarts the whole chain: with `uv run server.py`,
  `npm run dev` or a `--reload` reloader it restarts the top-most program
  started from your shell (`uv`, `npm`), not the Python or Node process
  under it. It never stops a shell, a terminal multiplexer, a supervisor in
  another process group, another user's process, a system program or
  earwig itself.
- It sends SIGTERM (SIGKILL after 8 s if still running), waits for the
  ports to be free, starts it again under earwig and replaces the tab. The
  terminal it ran in shows that it ended; it now stops when you close the
  tab or quit earwig.
- Options: "Decrypt HTTPS (launch through proxy)" and "Record allocation
  stacks".

The unified log (`log stream --process`) is a separate, labelled checkbox:
it carries what the app sends to os_log, which is rarely its output.

A launched program is named and typed after the app it starts, not the
launcher: with `earwig run -- uv run server.py` (or `npm start`, `sh -c
...`) the Overview, the tab and `run`'s line describe the process in the
tree that listens (`python3.13 (pid N) · Python 3.13 · project apiserver`),
not `uv`. The first overview waits up to 6 s for it to listen; when
nothing does, it describes the launched command itself.

**Run a command** (bottom left) starts a program in a project folder with
what a restart under earwig would give it, so `p` never needs a restart
later: type or pick the folder (⏷: recent folders, your running projects),
then the command; the folder's last command is filled in, so opening a
project again and pressing Enter runs it again. `earwig open ~/src/api`
opens the window that way; nothing starts until Enter. The program gets
the environment a terminal in that folder would: earwig's own when a
terminal started earwig, else your login shell's (read once, at most 3 s;
when it cannot be read, earwig's own, and the session's first line says
so). Leading `NAME=value` words are set for that run and remembered with
it, except a secret-named one (TOKEN, `*_KEY`, PASSWORD, …), whose value is
never shown, logged or kept (its name is, as a hint). The line is
started directly, not through `/bin/sh` (which would keep the interposer
out); a pipe, `&&`, a redirection or `$VAR` sends it through `/bin/sh -c`,
and the first line says so. Folders and commands (20 folders, 5 commands
each, forgotten after 90 days unused) are kept in `projects.json` in
earwig's folder; nothing is written into the project.

A launched program's logs show as a console: newest at the bottom (Follow),
levels in colour, a Raw toggle, and a Table button for the sortable table.
Access-log lines (uvicorn/hypercorn, gunicorn and the common/combined log
format, werkzeug, morgan, tower_http, actix) are read as client, method,
path and status.

## Programs started under earwig: seen from inside

For a program earwig starts (`earwig run`, Run a command, or **Restart under
earwig**), earwig also loads two small helpers into it, with no sudo and no
setup. So after a restart, the app's requests, output, Python functions and
memory show without packet capture, a proxy or a password:

- **Requests (the interposer)**: a small library loaded through
  `DYLD_INSERT_LIBRARIES` sees the program's socket calls (accept,
  connect, read, write, send, recv and their variants, close, dup2,
  sendfile). It copies the bytes of HTTP-looking connections (first 4
  bytes an HTTP method, `PRI ` or `HTTP`) to earwig over a unix datagram
  socket. Other connections get only their first message each way (enough
  for a TLS server name). earwig decodes them like captured packets: a
  request to the app's real port is a Traffic row with method, path,
  status, headers, body preview and timing, marked `[in-process]`, plus a
  Connections row with its byte counts. A plain-HTTP call the app makes
  to another server (a local model server, say) is an outbound row the
  same way, with both bodies. Children and forks are followed;
  so are `uv run`, `npm` and reloader chains.
  - It never blocks or slows the program beyond a send. Messages are
    bounded (60 KB) and non-blocking. When earwig falls behind they are
    dropped and counted (the Traffic line says how many). It is
    re-entrancy safe and fork safe, and goes inert when earwig is gone.
  - Measured with `ab -c 8` against `/health` of a FastAPI app (uvicorn
    and uvloop), on two runs: about 1,890 requests/s without earwig, 5–8%
    fewer with in-process capture, and 7–11% fewer while Python
    profiling runs. For a Node `http` server at about 20k requests/s:
    about 7% fewer.
  - macOS ignores it in protected programs (`/usr/bin`, `/bin`,
    `/System`), in programs started through them (`/bin/sh`,
    `/usr/bin/env` drop `DYLD_*` for their children), and in hardened-runtime
    programs without the `allow-dyld-environment-variables` entitlement.
    earwig predicts this from the program's code signature and says so
    plainly, pointing to Enable full capture or the tap. A Python started
    through a shell or `env` restores it by itself: earwig's
    `sitecustomize` re-executes the interpreter once with the library.
  - HTTPS stays encrypted: OpenSSL in `uv`'s Python and in Node is linked
    statically, so `SSL_read`/`SSL_write` cannot be interposed. Only the
    server name shows (use the HTTPS proxy for contents).
- **Python (the agent)**: a standard-library-only agent (Python 3.8+) loaded
  by a `sitecustomize` earwig puts first on `PYTHONPATH`. Any existing
  `sitecustomize` still runs. It works through `uv run`, virtualenvs and
  uvicorn's reloader and workers (each process connects). It costs nothing
  until asked: a blocked thread on a unix socket.
  - **Capture** in Whole program samples every thread's Python stack
    (`sys._current_frames`, about every 5 ms). Functions are named
    `Class.method` with `file:line`. Your code (under the project folder)
    is marked and coloured apart from libraries (site-packages) and the
    standard library. Known waits (selectors, lock and queue waits, an
    event loop running in C) are marked waiting. Time inside a C call
    counts toward the Python function that made it.
  - The sampler is a thread inside the program, so it needs the GIL to
    look. Python code that holds the GIL for less than about a millisecond
    at a time is rarely caught: short request handlers, and C code that
    holds the GIL, such as uvloop's. For a window the switch interval is
    shortened (and then restored) to narrow this. Request times are in
    Traffic; CPU-heavy functions show plainly.
  - **Snapshot** and **Poll heap** use `tracemalloc`: the Python memory
    the app holds by allocating line, what grew since the last snapshot,
    and where it was allocated from. Tracing starts with the first snapshot
    and stops with Stop polling (it slows allocation while on). A one-off
    Snapshot traces for 2 s and stops. earwig's own allocations are left
    out.

`earwig run --no-in-process` (and `restart`) starts a program without
them. `earwig caps` lists "requests in-process"; the session reports what
works as an `in_process` event (Traffic and Python each `waiting`,
`active`, `unavailable` or `off`, with the reason).

When earwig did not start the app, Traffic, Logs and Whole program each say why
in one line and offer the fix: **Restart under earwig**, which restarts the
app with the same command, folder and environment (Traffic also offers
Enable full capture and the tap). The Overview leads with the same.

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

**Installed through klug** (`./klug setup earwig`, and every `./klug
update` after it), the run ends with both steps by default, each only
when it is not done yet, so a later update asks no password and rewrites
no rc file: first the shell integration (`earwig install --shell-only`,
below), then packet capture. klug prints what will change under
`/Library` and why a password is needed (the one-time `/dev/bpf*`
access), then `sudo` asks for it in the terminal; there is no extra y/n
question. Ctrl-C at the prompt skips it, and a cancelled or failed sudo
never fails the update: earwig stays installed in reduced mode with one
line saying so, and the next update does not ask again (`./klug admin
earwig`, or `./klug setup earwig`, does). Away from a terminal (a script,
CI) and in klug's scratch rehearsals there is no sudo, only one line
naming `./klug admin earwig`. `--no-admin` and `--no-shell` on `setup`
or `update` leave either step out on that machine (`--admin`, `--shell`
put them back); `./klug admin earwig [--dry-run | --undo]` stays the
manual way, showing the script first and asking before it runs.

earwig is in **full mode** when it was built with the `pcap` feature (the
`earwig` binary has it by default) and a BPF device opens. Otherwise it is
in **reduced mode** and `earwig caps`, the window's header and the Traffic
tab say what is missing and how to fix it.

## Linux

earwig builds and runs on Linux (X11; x86_64 and aarch64). The build needs
libpcap (`sudo pacman -S libpcap`, `sudo apt install libpcap-dev`);
`./klug setup earwig` installs it as on a Mac. What is the same, what Linux
does its own way, and what is not there:

| | macOS | Linux |
|---|---|---|
| Apps and connections | libproc, `nettop`, `lsof` | `/proc` (each process's own network namespace), `lsof` as a fallback |
| Bytes per connection | `nettop` | not available on Linux |
| Packet capture | `/dev/bpf*`, read by the `access_bpf` group | a raw socket: as root, or through the capture helper below; loopback is `lo` |
| Logs | files, programs earwig starts, the unified log | files and programs earwig starts; the unified log is macOS's |
| Another program's terminal | not readable | not readable either (`:restart` runs it under earwig) |
| Profiling | `sample`, `heap`, `leaks`, `vmmap`, `malloc_history`; Python's agent; Node's inspector | Python's agent and Node's inspector; native sampling, heap, leaks and allocation sites are not available on Linux (macOS tools) |
| In-process capture | the interposer library | not available on Linux: packet capture, the tap or the HTTPS proxy instead |
| HTTPS proxy and its CA | per process and per opted-in shell, through environment variables | the same; system trust is never touched on either |
| Shell integration | `~/.zshrc`, `~/.bashrc` | the same |
| Title bar (`xx`) | hidden with the tab strips | the window manager's: `xx` hides earwig's own bars only |
| Settings key | `⌘,` | `ctrl+,` (the help, the hint row and the gear's tooltip say so) |

**Packet capture on Linux.** earwig never runs as root to watch an app.
`earwig install` (through `sudo`, at a terminal) copies earwig to
`/usr/local/lib/earwig/earwig-capture`, owned by root, runnable by your
group only (0750), and gives that copy one capability, `cap_net_raw` (raw
sockets; not `cap_net_admin`: capture is never promiscuous). earwig starts
it to read packets: it opens the interface, drops every capability, and
streams packets to earwig over a pipe until earwig goes. A capability on
`~/.local/bin/earwig` itself would be lost at every update (the new build
is a new file), so the helper is its own file and an update never asks
again; `/usr/local/lib/earwig/helper-version` says which helper protocol it
speaks. `earwig install --status` shows each piece; `earwig uninstall`
removes the folder. There is no group and no re-login. The window cannot
ask for a password on Linux: its "Enable" names the command to run in a
terminal (`earwig install`, or `./klug admin earwig`). `setcap` comes with
libcap (`pacman -S libcap`, `apt install libcap2-bin`).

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
  anything else keeps its raw text as the message. `key=value` pairs that
  end a text line (tracing's `prompt done agent=a ms=9647`) also become
  the record's fields. Indented lines continue the line before them (stack
  traces), except cargo's own status lines (`Compiling`, `Finished`,
  `Running`).
- **Traffic**: requests from the app's access log when its output is read
  (marked "from access log": method, path, status, size and time when
  logged; no headers or bodies), requests through the tap (below), and the
  polled connections with their byte counts. For a program earwig
  started, the requests themselves (read in-process, above). For an app it
  did not start, one line says why and offers Restart under earwig, with
  Enable full capture, Tap incoming requests and Restart under earwig with
  HTTPS decryption as the other ways.

#### Tap incoming requests

"Tap incoming requests" (or `--tap [PORT]` on `stream`, `run`, `export`)
listens on `127.0.0.1` on a free port (or the one given) and relays every
connection to the app's port, decoding the HTTP/1.x and cleartext HTTP/2
in between: full requests and responses, as with capture. Send the
requests you want to see to `http://127.0.0.1:PORT` instead of the app's
port (the window shows the address with a Copy button); everything else
keeps going to the app directly and unchanged. No password, nothing
system-wide; the relay stops with the session. Non-HTTP connections are
relayed without decoding. The tap relays to the app's lowest listening
port; `--tap-to PORT` picks another (implies `--tap`; in the window, "Tap
incoming requests" on an app with several ports asks which), for a process that
listens on several, such as podman's `gvproxy` forwarding one port per
container: `earwig stream <gvproxy pid> --tap 64081 --tap-to 8081`.

#### Enable full capture

"Enable full capture" in the window runs the same script as `earwig
install` through macOS's own administrator prompt (`osascript ... with
administrator privileges`). The dialog first says why a password is needed
(the one-time change to `/dev/bpf*` permissions), lists what changes and
shows the script; macOS asks for the password and earwig never sees it.
Cancel changes nothing. Afterwards it reports the result, including when
you need to log out and back in.

With packet capture (full mode), on `lo0` and the default interface:

- **Traffic**: one row per plaintext HTTP/1.x exchange (method, path,
  status, headers, sizes, timing, a bounded body preview; chunked bodies,
  pipelining, keep-alive and obsolete folded header lines handled), one per cleartext HTTP/2 stream and
  gRPC call (below), one per TLS connection (server name from the
  ClientHello, ALPN), one per other TCP or UDP flow (bytes each way,
  duration, first bytes). TCP streams are reassembled with bounded
  buffers; lost or out-of-order segments are skipped and noted, never
  fatal.
- **Short connections**: packets are attributed to the process through its
  sockets, listening ports (inbound) and a socket lookup on each new
  outbound SYN, so connections shorter than the poll interval show up in
  Connections too, with byte counts and a close time.
- **Better names**: DNS answers (sniffed on the wire, since macOS resolves
  through mDNSResponder, not the app), TLS SNI and HTTP `Host` name
  connections; the name's source is shown, and the service is re-labelled.

Without the proxy, HTTPS contents stay encrypted (a lock in the Kind
column); earwig shows only the server name and sizes.

### HTTP/2 and gRPC

HTTP/2 is decoded from cleartext h2c (prior knowledge, or `Upgrade: h2c`
from HTTP/1.1) in packet capture, and from HTTPS through the proxy. Each
stream is one Traffic row (`kind` `http2`, `stream_id`, linked to its
connection): HPACK headers (static and dynamic table, Huffman),
CONTINUATION, padding and priority, trailers, a bounded body preview,
RST_STREAM and GOAWAY as notes. When capture joins a connection
mid-stream, the HPACK state is unknown: fields that need it are counted as
"not decodable" (`undecoded_headers`) rather than guessed, until a
dynamic-table reset resynchronises. Every table and buffer is bounded and
malformed input is never fatal.

A stream with `content-type: application/grpc*` is a gRPC call (`kind`
`grpc`): service and method from `:path`, `grpc-status` and
`grpc-message` from the trailers, message counts, sizes and times, the
compressed flag (gzip messages are inflated when small), and a
**schema-less** protobuf view of the first messages: field numbers, wire
types and values as the wire shows them. Without the `.proto` there are no
field names and some readings are guesses (a length-delimited field may be
a string, bytes or a nested message).

### HTTPS decryption (opt-in proxy)

`earwig run --proxy -- <cmd>` (or "Decrypt HTTPS" in the window's run box)
starts a forward proxy on `127.0.0.1` and starts `<cmd>` with
per-process variables only:

- `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` (and lowercase) point at the
  proxy; `NO_PROXY` keeps `localhost` direct;
- `SSL_CERT_FILE`, `CURL_CA_BUNDLE`, `REQUESTS_CA_BUNDLE`, `AWS_CA_BUNDLE`,
  `GIT_SSL_CAINFO`, `PIP_CERT`, `CARGO_HTTP_CAINFO`,
  `GRPC_DEFAULT_SSL_ROOTS_FILE_PATH`, `DENO_CERT` point at a bundle of the
  system roots plus earwig's CA; `NODE_EXTRA_CA_CERTS` at the CA;
  `NODE_USE_ENV_PROXY=1` makes Node 24+ use the proxy.

For each `CONNECT` the proxy reads the ClientHello, opens its own TLS
connection to the real server (verified against the system roots; never
bypassed: a failure is a 502 to the app plus a notice), offers the app the
ALPN the server chose (`h2` or `http/1.1`), presents a certificate for the
host signed by earwig's CA, relays both ways, and decodes the plaintext as
HTTP/1.x, HTTP/2 or gRPC. Those flows are marked `decrypted` (an open lock
in the window, `[decrypted]` in the CLI) and carry the host and service
(e.g. `AWS STS`). Plain `http://` requests through the proxy are decoded
too (`proxied`). WebSocket and other upgrades are relayed as they are.

Checked by hand on macOS with a temporary CA: curl (HTTP/1.1 and HTTP/2),
Node 24 `fetch` and `https.get`, Python `urllib` and `requests`, and the
AWS CLI (`sts get-caller-identity`) all used the proxy through these
variables alone. Programs that ignore the variables, or pin certificates,
are not decrypted: when a program refuses earwig's certificate, a notice
names the host; `--proxy-passthrough HOST` (repeatable; `.example.com`
covers subdomains) tunnels it untouched. A process that is already running
cannot be redirected, so attaching never decrypts (earwig says so).
`earwig proxy` runs the proxy alone and prints the variables to set.

### HTTPS proxy for your shells (zsh, bash)

Commands you type in a terminal can go through earwig's proxy too, so
their HTTPS is decrypted without `earwig run`. It is one toggle: **HTTPS
proxy for my shells** under "Shell proxy" at the bottom of the window's
side panel, or `earwig proxy on` / `earwig proxy off` without the window.
Every shell with earwig's integration follows it at its next prompt; you
never type anything in the shell.

**Install once** (no sudo): `./klug setup earwig` does it by default
(above), `earwig install` does it along with packet capture, `earwig
install --shell-only` does only this (for an installer script:
non-interactive, exit 0 on success), and the window's panel has
**Install shell integration** when it is missing. It writes the code of
`earwig shell-init zsh --default-on` to `shell-init.zsh` (and
`shell-init.bash`) in earwig's folder (mode 0600; `$EARWIG_STATE_DIR`
moves it) and adds one marked block that loads it to
`${ZDOTDIR:-$HOME}/.zshrc` (and to `~/.bashrc` when that file exists;
`--shell zsh|bash` chooses):

```sh

# >>> earwig shell integration >>>
# Follows earwig's "HTTPS proxy for my shells" toggle (the window, or
# `earwig proxy on|off`) at each prompt. Added by `earwig install`;
# `earwig uninstall --shell-only` removes this block. Starts no process.
if command -v earwig >/dev/null 2>&1 && [ -f '/Users/you/.klugutils/data/earwig/shell-init.zsh' ] && [ -r '/Users/you/.klugutils/data/earwig/shell-init.zsh' ]; then IFS= read -r _earwig_l < '/Users/you/.klugutils/data/earwig/shell-init.zsh'; case "$_earwig_l" in '# earwig shell integration'*) . '/Users/you/.klugutils/data/earwig/shell-init.zsh' ;; esac; unset _earwig_l; fi
# <<< earwig shell integration <<<
```

(with earwig's full path, checked with `[ -x ]`, when it is not on your
`PATH`). A new shell starts no process for earwig: every test in the block
is a shell builtin, so a hung or broken `earwig` binary can never hold up
a new terminal. A shell never breaks on earwig's account: with earwig
missing the block does nothing, and when the file is missing, is not a
regular readable file (never a FIFO that would block), or its first line is
not earwig's header, nothing is loaded and nothing is shown. Installing
again changes nothing (one block, updated in place if earwig moved, and
the file rewritten only when this earwig would write something else, e.g.
after an upgrade; `--status` reports it as not current until then, and
klug does it after every install). 0.2.0's block, which ran `earwig
shell-init` at every shell start, is replaced in place the same way. The
rc file is written to a temporary file and renamed over the original,
keeping its permissions; a symlinked rc file (a dotfiles repository) is
edited at its target and stays a link. `--dry-run` prints each file, the
exact block and the code file's path; `--status` says where it is
installed (exit 1 when it is not, or not current). `earwig uninstall
--shell-only` (or **Remove** in the panel; `earwig uninstall` does it
too) takes out exactly that block and the newline before it, so the file
is byte-for-byte what it was, and removes the code file. Shells already
open pick the block up after `exec zsh` or in a new terminal.

**The toggle.** On, the shared proxy runs (in the window as a tab with a
Process column naming each client, e.g. `curl (4242)`; with `earwig proxy
on` in the background, logging to `shared-proxy.log` next to its state
file). At each prompt, every hooked shell reads the proxy's state file
with shell builtins (no process is started) and exports the proxy and CA
variables listed above plus `EARWIG_PROXY_ACTIVE=1` (for your prompt;
earwig does not change `PROMPT`). Off (untick, `earwig proxy off`,
quitting the window, or the proxy dying), the shells put their own values
back at the next prompt, exactly (a variable that was unset is unset
again, an empty one is empty, exported or not as before; your own
`HTTPS_PROXY` returns). A state file whose process is gone is ignored, so
shells never point at a dead proxy and the panel shows off. Either side
turns off the other: unticking in the window stops a proxy started by
`earwig proxy on`, and `earwig proxy off` stops the window's (by a stop
request file the running proxy checks a few times a second; nothing is
signalled). The window remembers the toggle and turns it on again at its
next start.

`earwig-proxy off` in one shell opts that shell out (`on` back in,
`status` explains); you do not need it otherwise. Without the block, `eval
"$(earwig shell-init zsh)"` in your rc file gives the same hook with
following off until `earwig-proxy on` (`shell-init bash` for bash; fish
is not supported).

Limits: only commands started from a hooked shell while the proxy runs.
Programs already running, and apps opened from the Finder or Dock, are
not affected (nothing system-wide changes).

Only one shared proxy runs at a time, per user. Its state is a small file,
`~/.klugutils/data/earwig/shared-proxy.state` (mode 0600 in a
0700 directory; `$EARWIG_STATE_DIR` moves it), written atomically and
removed when the proxy stops; one left by a crash is ignored (its pid is
gone or its port is closed) and replaced by the next start. Shells read it
with builtins at each prompt (and before each command in zsh) and never
`eval` or source it: the address must be a loopback `IP:port`, the CA
paths absolute existing files of plain characters, the owner pid alive,
else nothing is exported. `earwig proxy status [--json]` (also `--status`)
shows it and whether the shell integration is installed; `earwig proxy
off` (also `--stop`) turns off whichever runs it, falling back to SIGTERM
only for an `earwig proxy` command that did not answer the request.

**Security.** The proxy is a deliberate man-in-the-middle of your own
program, so:

- **Trust is your choice.** earwig never adds its CA to a keychain or trust
  store and never runs `security` or `sudo` for it; only the launched
  program trusts the CA, through its environment. `earwig proxy ca
  --trust-instructions` prints (does not run) the commands to trust it for
  your account and to undo that; while trusted, anyone who can read the
  key can impersonate any site to your account.
- **The CA** ("earwig local CA (host)", CA:TRUE, pathlen 0, 2 years) is
  created on first use in `~/.klugutils/data/earwig/ca`
  (`$EARWIG_CA_DIR` or `--ca-dir` to move it). The directory is mode 0700,
  the private key 0600. The key is never printed, logged, sent in events or
  written to exports; leaf certificates live in memory only.
  `earwig proxy ca --remove` deletes it (a new one is made on next use).
- **Local only.** The proxy listens on 127.0.0.1 and refuses to connect to
  itself. Other local users can reach a loopback port too; stop the proxy
  when you are done (it stops with the session).
- **Redaction by default.** `Authorization`, `Proxy-Authorization`,
  `Cookie`, `Set-Cookie`, `X-Amz-Security-Token`, `X-Api-Key` and similar
  headers, secret-looking query parameters and JSON/form fields are shown
  as their scheme and length (`Bearer [redacted, 43 chars]`) in events,
  the window and exports. An AWS SigV4 `Authorization` keeps its scope and
  signed headers and loses the key id and signature
  (`AWS4-HMAC-SHA256 Credential=[redacted, 20 chars]/20261218/us-east-1/sts/aws4_request,
  SignedHeaders=..., Signature=[redacted, 64 chars]`); a presigned URL's
  `X-Amz-Credential` likewise. Keys named like a session id (`session`,
  `sessionId`, `sid`, `PHPSESSID`) are redacted; keys that merely contain
  the word (`sessionUpdate`, `session_count`) are not. `--reveal-secrets`
  (`SessionOptions::reveal_secrets`) shows them. This applies to cleartext
  HTTP from packet capture and to in-process HTTP as well, and environment
  values are hidden unless revealed. Not redacted: log lines (the
  program's own output is shown as written), command lines (`argv`, in
  Overview, `earwig list` and exports: a `--password X` stays visible), the
  paths in access-log lines, the first bytes shown for undecoded
  (non-HTTP) flows, and gRPC message fields. Keep that in mind before
  sharing an export.
- Upstream TLS uses rustls with the *ring* provider (no post-quantum key
  exchange; rustls deprecates that provider for this reason, and the
  alternative needs a C/cmake build).

### Bodies

Body previews keep the first 16 KiB of each request and response (enough
for most API and agent payloads; the details say when a body was cut).
AWS event streams (`application/vnd.amazon.eventstream`: Bedrock
ConverseStream and InvokeModelWithResponseStream, Lambda's response
streams) are decoded into one line per event (`event contentBlockDelta
{...}`, `exception ThrottlingException {...}`), with Bedrock's padding
field dropped and base64 `bytes` payloads decoded; a frame the preview cut
is noted. In the details pane a body that is one JSON document on one line
is indented. The Traffic search also looks in the first 4 KiB of each body,
so rows that differ only in what they send (`POST /invocations`) can be
told apart. The **Summary** column (shown once a row has one; sortable,
filterable, searchable; `body_summary` in events and exports) reads the
request body: a JSON-RPC method (`tools/call get_weather` for MCP), a
GraphQL operation (`mutation CreateUser`), a top-level `action`, `type`,
`operation`, `name`-like key (`action=deploy`, also in forms), a model
call (`model=gpt-4o messages=3`), a prompt-like text
(`utterance="what is 2 + 3"`), else the first fields
(`input={x=2 y=3} context=false`); for gRPC the method. It is read from
the redacted preview and never shows credential-like keys or values.

### AWS calls

Every flow to AWS gets an `aws` reading (in the stream, exports and the
window), from the request and response earwig decoded:

- **What was called**: service, operation, region, protocol, SigV4 signing
  name. The operation comes from `X-Amz-Target` (JSON protocol: DynamoDB,
  SQS, Kinesis, Secrets Manager, CloudWatch Logs, ...), `Action=` (Query:
  STS, SNS, IAM, EC2), or the method and path (REST-JSON: Bedrock, Lambda,
  API Gateway; REST-XML: S3, virtual-hosted and path-style).
- **On what**: table and index, model, function, bucket and key, queue,
  topic, role, secret, stream, log group (redacted values are never shown).
- **How it went**: request id (header or XML body), error code and message
  (`x-amzn-ErrorType`, `__type`, XML `<Code>`), throttling
  (`ThrottlingException`, `ProvisionedThroughputExceededException`,
  `SlowDown`, 429, ...), the SDK's retry attempt (`amz-sdk-request:
  attempt=2; max=3`), the SDK (`Boto3/1.35.70`, `aws-cli/2.17.0`).
- **DynamoDB**: key condition, filter, condition and update expressions
  with `#names` and `:values` filled in, key, limit, scan segment,
  consistent read, consumed capacity, item and scanned counts, a next-page
  key, unprocessed items; batch and transaction item counts per table.
- **Bedrock**: model, max tokens, message and tool counts, input and output
  tokens, stop reason, AWS-side latency, for Converse, InvokeModel and both
  streaming forms (from the decoded event stream). Lambda: invocation type,
  function error, executed version.

AWS emulators on localhost (DynamoDB Local, LocalStack) are recognised by
the SigV4 signature or `X-Amz-Target`. Calls earwig only saw encrypted
(TLS without the proxy, or a polled connection) are listed with the service
and region from the host name and marked encrypted; start the app with
`earwig run --proxy` (or "Decrypt HTTPS") to see the rest.

The window's **AWS** tab (shown once a session has an AWS call) lists one
row per call: time, service, operation, status (`400 throttled`, `404
NoSuchKey`; hover for the full error code and message), duration,
resource, region, attempt, bytes and request id, sortable, filterable and searchable like the other tables, with a summary
per service and operation above it (calls, errors, throttled, retries,
total and slowest time, bytes, tokens) that follows the filters. The
details pane, here and in Traffic, starts with the AWS reading. `earwig
run` and `stream` print a second line under each AWS call. `earwig aws
FILE` prints the same summary and calls for an export (`--json`:
`{schema, file, summary, calls}`); older exports are read again, so they
get it too.

### Profile

**One call** (a Traffic row's **This call** pane): with `p` on, a Python
program earwig started (the Run box, `earwig run`) or node with its
inspector open gets a per-call profile. Summary first: your slowest
functions with where their time went ("mostly in boto3 (…)", "mostly
waiting in the standard library (SocketIO.readinto)"), the steps in the
order they ran, the outbound calls; then Call path, Busiest functions,
Flame graph and Memory & GC sub-tabs. Your code is the project folder
plus the path, editable and workspace dependencies its
`pyproject.toml`, `uv.lock` and `package.json` name; a function the call
ran several times with different `node_id` / `step` / `task` / `tool` /
`stage` / `node` values is a step per run, timed exactly from
the next call (Python 3.12+). No configuration needed; the
`profile_*` settings are optional overrides. See
[A request's This call pane](docs/USER_GUIDE.md#a-requests-this-call-pane).

**The whole program** (the **Whole program** tab): off until asked for (the Whole program tab's Capture / Poll heap buttons,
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
- **Python**: for a Python program earwig started, Capture and the heap
  buttons use earwig's agent (above): Python functions, your code marked,
  and `tracemalloc` memory by line with growth. A Python process earwig
  did not start is sampled natively (interpreter frames; py-spy would
  need root). Whole program says so and offers **Restart under earwig**; for a
  new program, `earwig run -- python app.py`.
- **Memory** (a group with one line on when to use each: memory growing,
  Poll heap and watch; then Check leaks; for where it was allocated,
  restart with `--malloc-stacks` and use Allocation sites). For a Python
  or Node program it measures native memory, the runtime's allocations,
  not your objects, and the group starts folded.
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
  packet capture through libpcap, and `proxy` (off by default) the HTTPS
  proxy (rustls, rcgen), so consumers can build without either. Each
  `Listener` from `list_listeners` carries an `app` (`AppInfo`: `category`
  `project`/`tool`/`app`/`system`, `title`, `label`, `runtime`, `project`
  (the folder's name), `package` (the manifest's name, when there is one),
  `project_root`, `cwd`, `exe`, `started_ms`; also in `earwig list --json`).
  `ProjectNaming` (`Folder`, `Package`) with `AppInfo::display_title` and
  `ProjectInfo::display_name` / `other_name` is the window's "Names" rule,
  so an embedding app names projects the same way; `overview::manifest_name`
  reads the manifest.
  `AppRuntime` is the Overview's `RuntimeKind`, and `process_overview`
  works out the project and runtime with the same code, so the two agree;
  `ListenerScanner` lists repeatedly and caches it per (pid, start time).
  The protocol parsers (`net::{packet, reasm, http, h2, hpack, grpc, protobuf,
  dns, tls}`), redaction (`redact`), body previews and AWS event streams
  (`body`), AWS call reading (`aws::{analyze, summarize, AwsCall, AwsRow}`),
  request body summaries (`summary::{body_summary, summarize_body}`,
  `Flow::body_summary`, `FlowColumn::Summary`),
  the proxy's options and helpers
  (`proxy::{ProxyOptions, env_vars, ca_dir, trust_instructions,
  remove_ca}`), the shared proxy's state (`proxy::shared`:
  `shared_status`, `is_running`, `SharedProxyState`, `stop` and
  `request_stop` to turn it off whoever runs it; started with
  `Session::shared_proxy`), the shell code (`proxy::shell::shell_init`),
  the rc-file block (`proxy::rc`: `block`, `install`, `remove`,
  `rc_status`, `plan_install`, `RcEnv`),
  the install plan (`install`) and the AWS ranges
  (`aws_ranges`) are public and do not need the features. Feature
  `interpose` (off by default in `earwig-core`, on in the `earwig` app;
  macOS only) builds the in-process interposer into the library (C,
  compiled with the system `clang`; `EARWIG_CLANG` overrides; without a
  clang the build warns and leaves it out, and `capabilities()` says so).
  `SessionOptions::in_process` (`InProcessOptions { traffic, python,
  helpers_dir }`) controls what a launch loads: **off by default**
  (`InProcessOptions::OFF`; nothing is loaded or written), opt in with
  `InProcessOptions::ON`, as the CLI and the window do.
  `Session::signal_launched(sig)` passes a signal on to a launched program
  the way `earwig run` does.
  `Event::InProcess(InProcessStatus)` says what works. `inproc` has the
  helper paths and code-signature checks (`dyld_policy`), the wire format
  (`inproc::proto`) and the agent's hello (`AgentHello`). New model fields
  are additive (`Flow::in_process`, `FunctionTime::origin`/`CodeOrigin`,
  `HeapSnapshot::python`/`PyHeap`, `ProfileSource::PythonAgent`).
- `earwig-ui`: egui 0.36 widgets drawing core types (`TableView`,
  `ListenerPicker`, `SessionView`, `ProfileView`, `FlameGraph`,
  `flows_table`, `functions_table`, `capture_banner`,
  `shell_proxy_panel`). `TableView::with_priorities`, `with_min_widths`
  and `with_hover` set which columns hide first when narrow, how narrow
  they get, and cell hover text.
- `earwig`: this app (eframe window + CLI); features `pcap` and `proxy` on
  by default.

```rust
use earwig_core::{list_listeners, Session, Event, Query, LogColumn, SortDir};

let listeners = list_listeners()?;                 // Vec<Listener>: port, pid, name, command, app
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
# earwig-core = { path = "...", features = ["proxy"] }                # + HTTPS proxy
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

// HTTPS of a launched program (feature `proxy`): only it gets the variables.
let s2 = Session::launch_with(&["node", "app.js"], SessionOptions {
    proxy: Some(proxy::ProxyOptions::default()),
    ..Default::default()
})?;
s2.proxy_status();                                 // Option<ProxyStatus>: address, CA path, counts, refused hosts
// Session::proxy(opts, reveal) runs the proxy alone (no process).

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
- `flow`, upserted by `data.id`: from packet capture (full mode), the
  HTTPS proxy, the inbound tap, the interposer inside a launched program
  (`[in-process]`) or the app's own access-log lines. `kind` is `http`,
  `http2`, `grpc`, `tls`, `tcp`, `udp`, `socket` or `access_log` (unknown
  kinds read as `unknown`). `connection_id` links the flow to its
  connection. An HTTP flow has `http` (the request) and later `response`,
  each with `headers`, `trailers`, `body_len`, `body_preview`, `complete`,
  `undecoded_headers` and `redacted`. HTTP/2 flows have `stream_id`; gRPC
  flows `grpc` (`service`, `method`, `status`, `message`, counts, sizes
  and `requests`/`responses` messages with schema-less `fields`). A TLS
  flow has `sni` and `alpn`. `proxied` and `decrypted` say the flow went
  through earwig's proxy. `note` explains a gap or a cut-off. `aws` (an
  AWS call, see "AWS calls"; absent otherwise): `service`, `signing_name`,
  `operation`, `region`, `protocol` (`json`, `rest_json`, `rest_xml`,
  `query`), `resource` and `resources` (`[label, value]` pairs),
  `request_id`, `error_code`, `error_message`, `throttled`, `attempt`,
  `max_attempts`, `sdk`, `input_tokens`, `output_tokens`,
  `consumed_capacity`, `item_count`, `details` (`[label, value]` pairs) and
  `encrypted`. `body_summary` (absent when there is none): a short reading
  of the request body (see "Bodies");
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
- `alloc_sites`: live memory by allocating function, with stacks;
- `proxy`: the HTTPS proxy's status (`running`, `address`, `ca_cert`,
  `ca_bundle`, `passthrough`, counts, `rejected_hosts`), sent when it
  starts, changes and stops; the latest is replayed to new subscribers;
- `overview`: the process overview (process, code, network, resources; see
  "Overview"), sent when the session starts and when it changes;
- `tap`: the inbound tap's status (`running`, `listen`, `upstream`,
  `connections`, `requests`, `error`);
- `in_process`: what earwig sees from inside a launched program (`traffic`
  and `python`, each saying whether that helper works and why not).

An export file (`earwig export`, the window's Export) is one object:
`{"format":"earwig-session","schema":1,"exported_ms",info,connections,
flows,logs,notices,profiles,heap,leaks,alloc_sites,exit,proxy,overview,
tap,resources,in_process}` using the same types. `exit` is null when the
process was still running at export; `proxy` (the HTTPS proxy's last
status), `overview`, `tap`, `resources` (about a sample a second for the
Overview's charts, the last two minutes) and `in_process` were added later,
may be absent, and older files without them still open.

`seq` counts a stream's lines from 0 with no gaps. Within one `schema`
version fields are only added; consumers should skip unknown `type`s (the
Rust types map them to `Event::Unknown`).

## Develop

```sh
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
cargo check -p earwig-core                  # SDK without libpcap or TLS
cargo check -p earwig-core --features pcap
cargo check -p earwig-core --features proxy
cargo check -p earwig-core --features pcap,proxy
RUSTDOCFLAGS="-D warnings" cargo doc -p earwig-core -p earwig-ui --no-deps
```

Screenshot tour: `cargo test -p earwig --test ui_tour -- --nocapture` drives the real window headlessly
(fixed data, clicks and typing checked) and writes PNGs of every screen to `target/ui-tour/`;
`cargo test -p earwig --test ux_tour -- --nocapture` does the same for the Overview, the
restart and enable-capture dialogs, the console, access-log rows and the tap
(`target/ux-tour/`, both themes, two window sizes), and clicks the card of a
throwaway Python server it starts: the session opens on the Overview, which
names the same project and runtime as the card, and the card is marked in
the colour of the tab's dot.
`cargo test -p earwig-core --test ux_real` starts a throwaway Python server in a
pseudo-terminal and attaches, taps, plans a restart and restarts it.
`cargo test -p earwig-core --test in_process` starts a Python HTTP server and
a plain Rust `std::net` server under earwig. It sends requests to their
real ports and checks the decoded flows, connection rows and log lines, and
for Python the profile (the app's function) and a `tracemalloc` site; a
third Python app calls a local stand-in model server over plain HTTP
(urllib and asyncio) and the calls must show as decoded outbound flows. It
prints why and passes when this build has no interposer, no Python 3.8+ is
found (`EARWIG_TEST_PYTHON` picks one; else `uv python find`, then
`python3`), or the interpreter is one macOS keeps the interposer from.

`cargo test -p earwig --test cli_signals` runs the real binary: `run` (a
shell that starts a child), `stream --export` and `export --tap` get
SIGTERM and SIGINT, and must exit cleanly, leave nothing of the program
running, write an export that parses, and leave a watched process alone.

Tests use no network and no privileges, and write only to temporary
directories (launches pass their helpers' folder; spawned earwig binaries
get `HOME`, `EARWIG_STATE_DIR` and `EARWIG_CA_DIR`). The proxy is tested end to end
in-process against local TLS servers with their own test CA; every CA a
test creates lives in a temporary directory that is removed. Capture is tested by writing pcap
files and replaying them through libpcap. Profiling parsers are tested
against real output of `sample`, `heap`, `vmmap`, `leaks`,
`malloc_history` and a V8 CPU profile captured on macOS
(`crates/earwig-core/tests/fixtures/profile/`), cut and garbled. To try
the profiler on a known program: `cargo run -p earwig-core --example
profile_target` (a slow function, a growing buffer and a small leak), or
`node crates/earwig-core/examples/profile_target.js`. Rust 1.97, edition 2024,
egui/eframe 0.36 (matching Pluck).
