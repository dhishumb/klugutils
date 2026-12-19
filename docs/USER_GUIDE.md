# earwig user guide

How to watch a local app with earwig: its connections, the HTTP it serves
and sends, its logs, where its time goes and how its memory grows. This is
the task reference. The [README](../README.md) is the short entry point;
[TROUBLESHOOTING.md](TROUBLESHOOTING.md) answers "why don't I see X?";
[security.md](security.md) says what earwig reads and changes.

Everything here describes earwig 0.1.0 on macOS, the only supported
platform. On other systems the code compiles against a stub that reports
nothing.

## Contents

- [What earwig is for](#what-earwig-is-for)
- [Five-minute first run](#five-minute-first-run)
- [What you can see, and why](#what-you-can-see-and-why)
- [The window](#the-window)
- [Run or restart an app under earwig](#run-or-restart-an-app-under-earwig)
- [The request tap](#the-request-tap)
- [Full capture: `earwig install`](#full-capture-earwig-install)
- [HTTPS: the proxy](#https-the-proxy)
- [HTTPS for your shells](#https-for-your-shells)
- [AWS calls](#aws-calls)
- [Profiling and heap](#profiling-and-heap)
- [Export, open and `earwig aws`](#export-open-and-earwig-aws)
- [Redaction and `--reveal-secrets`](#redaction-and---reveal-secrets)
- [Command reference](#command-reference)
- [Where earwig keeps files](#where-earwig-keeps-files)
- [Programs earwig starts: seen from inside](#programs-earwig-starts-seen-from-inside)

## What earwig is for

You have a server or a tool running on your Mac and you want to know what
it is doing without adding code to it: which hosts it talks to, which
requests reach it and what it answers, what it logs, which function burns
the CPU, whether its heap grows. earwig attaches to a process that listens
on a local TCP port (or starts a command for you) and shows all of that in
sortable, filterable tables, in a window or as JSON on the command line.

It is for your own processes on your own machine. It is not a system-wide
sniffer: every view is about one process (and its children).

## Five-minute first run

There is no installer yet. Build and run from a checkout (Rust 1.100 or
newer):

```sh
cargo build --release
./target/release/earwig            # the window
```

The examples below write `earwig`; use `./target/release/earwig` or put
the binary on your `PATH`.

1. **See what earwig can observe here.**

   ```console
   $ earwig caps
   reduced mode: no packet capture, TLS SNI / DNS hostnames, HTTP decode; to enable: run `earwig install` (asks for your password once)
     yes connections                  per-process socket polling via nettop
     yes bytes in/out                 per-socket counters from nettop
     yes log files                    log-like files the process has open are tailed
     no  packet capture               /dev/bpf* is not readable by you and `earwig install` has not been run
     ...
   ```

   A fresh machine is in reduced mode. That is enough for this
   walkthrough.

2. **Find your app.**

   ```console
   $ earwig list
   PORT   PID     NAME                 COMMAND
   8000   75435   python3.13           /Users/you/src/apiserver/.venv/bin/python3 server.py
   11434  1266    ollama               /opt/homebrew/opt/ollama/bin/ollama serve
   ```

3. **Ask what it is.** `earwig info` reads the process without touching
   it:

   ```console
   $ earwig info 75435
   Process
     python3.13 (pid 75435), user you
     parent  uv (75434)
     argv    /Users/you/src/apiserver/.venv/bin/python3 server.py
     cwd     /Users/you/src/apiserver
     stdout  terminal /dev/ttys012
     note    prints to its terminal; macOS lets no other program read that. `earwig restart 75435` runs it under earwig to see its output.
   Network
     listening 127.0.0.1:8000
   Code
     runtime Python 3.13.5 (venv /Users/you/src/apiserver/.venv)
     frameworks uvicorn, fastapi
     project apiserver (/Users/you/src/apiserver) [pyproject.toml]
   ```

   The `note` line matters: this app prints to a terminal, so earwig
   cannot read its logs while it runs there.

4. **Run it under earwig instead**, so its output is captured:

   ```console
   $ earwig restart 75435 --dry-run      # shows the plan, changes nothing
   earwig restart: python3.13 (75435) was started by uv (75434); restarting uv (75434) so the whole chain (uv > python3.13) starts again
     stop     uv (75434) with SIGTERM (SIGKILL after 8s)
     then run uv run server.py
     in       /Users/you/src/apiserver
     env      46 variables as before, plus PYTHONUNBUFFERED=1
     ports    waits for 8000 to be free
   $ earwig restart 75435                # asks, then does it and streams
   ```

   Or start it yourself: `earwig run -- uv run server.py`.

5. **Open the window** (`earwig`), click the app under "Your projects" on
   the left, and look at the Overview, Traffic and Logs tabs.

## What you can see, and why

earwig has two modes, and separately from the mode, two ways of being
connected to an app. Both decide what shows up.

**Reduced mode** needs no privileges and is what you get until you run
`earwig install`. **Full mode** adds packet capture.

**Attached** means the app was already running when you picked it.
**Launched** means earwig started it (`earwig run`, "Run a command",
restart under earwig).

| You want | Attached, reduced | Launched, reduced | Full mode adds |
| --- | --- | --- | --- |
| Connections (remote host, port, bytes) | yes, polled every 500 ms | yes | connections shorter than the poll interval; names from DNS, TLS SNI and `Host` |
| Requests the app **serves** | only from its access log, if earwig can read its output; or through the [tap](#the-request-tap) | in full, read [inside the program](#programs-earwig-starts-seen-from-inside) (unless macOS keeps earwig's library out of it; then from its access log, or the tap) | every plaintext HTTP/1.x and h2c exchange with headers and a body preview |
| Requests the app **sends** | no (connections only) | plain HTTP in full, read inside the program; HTTPS in full with `--proxy` | plaintext HTTP in full; TLS as server name and sizes only |
| Logs | log files it has open; stdout/stderr only when redirected to a file | stdout and stderr | nothing |
| HTTPS contents | no | with `--proxy` | no: capture cannot decrypt |
| CPU profile, heap | yes, on request | yes, on request | nothing |

Why the gaps exist:

- **Packet capture needs `earwig install`.** Capture reads `/dev/bpf*`,
  which macOS makes root-only. earwig never runs as root to watch an app.
  The one-time install gives a group you are in read access to those
  devices. Until then there is no packet-level view of anything.
- **Terminal output can only be read for apps earwig started.** macOS
  gives one program no way to read another program's terminal or pipe.
  If your server prints its logs to the terminal it was started in,
  earwig can see that it does (the Overview says where stdout goes) but
  not what it prints. Starting or restarting it under earwig makes earwig
  the reader of its stdout and stderr.
- **A running process cannot be redirected to a proxy.** HTTPS contents
  come from a proxy the app is started with. Attaching never decrypts.
- **Connections are polled.** One that opens and closes between two
  polls (500 ms by default, `--poll-ms`) is not seen in reduced mode.

So a `curl http://127.0.0.1:8000/health` against an attached app in
reduced mode appears in Traffic as a `socket` row (a connection with byte
counts), not as a request with a path and a response. To get the request
itself, use the tap, restart the app under earwig, or enable full
capture. The Traffic tab's banner offers those three.

## The window

`earwig` with no command opens it.

### Left panel

What is listening, by app rather than by process:

- **Your projects** first. An app is named after its project directory:
  `.venv/bin/python3 server.py` in `~/src/apiserver` is `apiserver`, and
  a binary under `target/` belongs to its project. Each card has the
  ports, the runtime and a short label (`server.py`, `vite`,
  `uvicorn app:app`).
- **Developer tools** (databases, podman, ollama, AI CLIs), **Apps** and
  **System**, folded with a count. Folding is remembered.

Identical processes fold into one row (`claude ×4`). Click an app to open
its session, or to show it if it is already open. ⌘-click or shift-click
selects several; "Open N" opens them. Hover a card for the full command
line, directory and executable. The filter box matches project, name,
port, pid, command and directory.

Folded at the bottom: **Run a command** (with "Decrypt HTTPS (launch
through proxy)"), **Open an exported session**, and **Shell proxy**.

### Session tabs

Each open session is a tab. Its dot is green while the process runs, grey
once it has ended (red if it failed) and blue for a recorded session. The
app's card on the left carries a dot of the same colour while its session
is open. The `x` closes a tab; closing the tab of a program earwig
started stops that program.

Inside a session:

| Tab | Shows |
| --- | --- |
| **Overview** | What the process is: command line, folder, parent, where stdin/stdout/stderr go; CPU and memory with two minutes of history; listening ports and busiest remotes; runtime, frameworks, project and git state; environment variable names. An attached app opens here. A shell-proxy session has no Overview. |
| **Traffic** | One row per request or flow. In reduced mode: access-log rows, tap rows, or polled connections as `socket` rows, with a banner saying what is missing. |
| **Connections** | One row per socket: host, port, protocol, service, state, bytes in and out, duration. |
| **Logs** | Parsed log lines. A launched program's logs are a console (newest at the bottom, Follow, Raw, and a Table button). A launched command opens here. |
| **AWS (N)** | Appears once the session has an AWS call. See [AWS calls](#aws-calls). |
| **Profile** | Empty until you press Capture or Poll heap. See [Profiling and heap](#profiling-and-heap). |

### Tables

Every table works the same way:

- click a header to sort, again to reverse;
- type in the box under a header to filter that column: `text`
  (contains), `!text` (does not contain), `>N`, `>=N`, `<N`, `<=N`, `=N`
  (numeric, against bytes, port, duration in ms, status or level);
- the search box matches across all columns, every word must appear; in
  Traffic it also looks in the first 4 KiB of each body;
- pause stops new rows arriving in the view; Clear hides the rows so far
  and "Show cleared" brings them back;
- click a row for details. Tables wider than the window scroll sideways.

### The Overview's environment

Only variable **names** are shown. "Show values" reads the values on
request.
Values that look like secrets (tokens, keys, passwords, passwords inside
URLs) stay redacted unless the session reveals secrets. Values are never
put in events or exports.

### Logs

Sources, in order of usefulness:

1. stdout and stderr of a program earwig launched;
2. log-like files the process has open for writing (`.log`, `.out`,
   `.err`, `.jsonl`, `.ndjson`, `name.log.1`, or anything under a `log/`
   or `logs/` directory), and stdout/stderr when they are redirected to a
   file;
3. the macOS unified log (`log stream --process`), a labelled checkbox.
   It carries what the app sends to os_log, which is rarely its output.
   It starts on its own only when the app has no log files and its output
   goes nowhere earwig could name.

Lines are parsed as JSON, logfmt, or text with a level word (`INFO msg`,
tracing, env_logger, Python logging). Anything else keeps its raw text.
Trailing `key=value` pairs become fields. Indented lines continue the
line before them (stack traces). Access-log lines (uvicorn, hypercorn,
gunicorn, common/combined log format, werkzeug, morgan, tower_http,
actix) are also read as requests: client, method, path, status.

## Run or restart an app under earwig

### Run

```sh
earwig run -- uv run server.py
earwig run --proxy -- node app.js              # and decrypt its HTTPS
earwig run --export run.json -- cargo test     # write everything when it ends
```

stdout and stderr become log lines. `earwig run` exits with the command's
exit code. Ctrl-C goes to the command and earwig exits after it. SIGTERM
and SIGHUP sent to earwig are passed on; earwig waits up to 10 s for the
command to exit, writes `--export` if asked, and exits.

In the window: "Run a command" at the bottom left. The command goes
through `/bin/sh -c`, so quoting, pipes and `VAR=value cmd` work.

### Restart

When an app is already running and prints to its terminal, the Logs tab
says so and offers **Restart under earwig**. On the command line:

```sh
earwig restart 75435 --dry-run     # the plan only
earwig restart 75435               # asks y/N first
earwig restart 75435 --yes --proxy # no question; decrypt HTTPS too
```

What it does:

- It shows exactly what will run: the command, executable, folder, the
  same environment (plus `PYTHONUNBUFFERED=1` for Python so lines arrive
  as printed), which processes stop and which ports it waits for. Nothing
  happens until you confirm.
- For wrappers it restarts the whole chain. With `uv run server.py`,
  `npm run dev` or a `--reload` reloader it restarts the top-most program
  started from your shell (`uv`, `npm`), not the Python or Node process
  under it.
- It sends SIGTERM, then SIGKILL after 8 s if the process is still
  there, waits up to 10 s for the ports to be free, starts the program
  again under earwig and replaces the tab.
- It never stops a shell, a terminal multiplexer, a supervisor in another
  process group, another user's process, a system program or earwig
  itself.

Afterwards the terminal the app ran in shows that it ended. The app now
belongs to earwig: it stops when you close its tab or quit earwig. To get
it back in your terminal, start it there again.

## The request tap

The tap is the no-privilege way to see full requests to an app that is
already running. It listens on `127.0.0.1` on a free port and relays
every connection to the app's port, decoding the HTTP/1.x and cleartext
HTTP/2 in between.

```sh
earwig stream 75435 --tap              # prints the address to use
earwig stream 75435 --tap 9000         # fixed port
curl http://127.0.0.1:9000/health      # this request shows in full
```

In the window: "Tap incoming requests" on the Traffic banner or the
Overview. The address is shown with a Copy button.

Things to know:

- **Only requests sent to the tap's address are seen.** earwig does not
  swap ports or redirect anything. Clients that keep using the app's own
  port go around the tap.
- The tap relays to the app's lowest listening port. `--tap-to PORT`
  picks another and implies `--tap`. This is for a process that listens
  on several ports, such as podman's `gvproxy`:
  `earwig stream <gvproxy pid> --tap 64081 --tap-to 8081`.
- Plain TCP only. It does not terminate TLS, so an HTTPS server's
  requests pass through undecoded.
- Non-HTTP connections are relayed without decoding. At most 256
  connections at once.
- The relay stops with the session.

## Full capture: `earwig install`

Run once:

```sh
earwig install --dry-run     # read the script first
earwig install               # runs it through sudo
earwig install --status      # each piece, and the next step
```

It does what Wireshark's ChmodBPF does:

1. creates the `access_bpf` group (or reuses it) and adds you to it;
2. installs `/Library/Application Support/earwig/ChmodBPF` and the
   launchd job `/Library/LaunchDaemons/local.earwig.ChmodBPF.plist`,
   which at every boot gives that group **read** access to `/dev/bpf*`;
3. runs the job now.

Log out and back in afterwards so your login session has the group.
`earwig caps` then says `full mode`.

Without admin rights, an administrator can run
`earwig install --dry-run --user <you> | sudo sh`.

In the window, "Enable full capture" runs the same script through macOS's
own administrator prompt. The dialog shows the script first. macOS asks
for the password; earwig never sees it. Cancel changes nothing.

`earwig uninstall` removes the job and files and takes back the group
memberships it added. [security.md](security.md#the-privileged-install)
has the detail.

With capture, on `lo0` and the default network interface:

- **Traffic** gets one row per plaintext HTTP/1.x exchange (method, path,
  status, headers, sizes, timing, a body preview), one per cleartext
  HTTP/2 stream and gRPC call, one per TLS connection (server name and
  ALPN from the ClientHello), and one per other TCP or UDP flow (bytes
  each way, duration, first bytes).
- **Connections** shorter than the poll interval show up, with byte
  counts and a close time.
- **Names** come from DNS answers on the wire, TLS SNI and HTTP `Host`.

HTTPS contents stay encrypted (a lock in the Kind column). Capture shows
the server name and sizes; the proxy shows the rest.

## HTTPS: the proxy

```sh
earwig run --proxy -- python app.py
earwig run --proxy --proxy-passthrough .pinned.example -- node app.js
```

or tick "Decrypt HTTPS (launch through proxy)" in the window's run box or
the restart dialog.

earwig starts a forward proxy on `127.0.0.1` and starts your command with
variables that only that process (and its children) get:

- `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` and their lowercase forms
  point at the proxy; `NO_PROXY` keeps `localhost,127.0.0.1,::1` direct;
- `SSL_CERT_FILE`, `CURL_CA_BUNDLE`, `REQUESTS_CA_BUNDLE`,
  `AWS_CA_BUNDLE`, `GIT_SSL_CAINFO`, `PIP_CERT`, `CARGO_HTTP_CAINFO`,
  `GRPC_DEFAULT_SSL_ROOTS_FILE_PATH` and `DENO_CERT` point at a bundle of
  the system roots plus earwig's CA;
- `NODE_EXTRA_CA_CERTS` points at the CA; `NODE_USE_ENV_PROXY=1` makes
  Node 24+ use the proxy.

Decrypted flows are marked with an open lock in the window and
`[decrypted]` on the command line. Plain `http://` requests through the
proxy are decoded too. WebSocket and other upgrades are relayed as they
are.

Limits:

- A program that ignores these variables is not decrypted.
- A program that pins certificates refuses earwig's certificate. A notice
  names the host; `--proxy-passthrough HOST` tunnels it untouched
  (`.example.com` covers subdomains; repeatable).
- The proxy always verifies the real server against the system roots. A
  failure is a 502 to your app and a notice, never a bypass.
- Requests to `localhost` do not go through the proxy (`NO_PROXY`).

Checked by hand with a temporary CA: curl (HTTP/1.1 and HTTP/2), Node 24
`fetch` and `https.get`, Python `urllib` and `requests`, and the AWS CLI.
Other clients are not verified.

`earwig proxy ca --path` prints where the CA certificate is,
`--trust-instructions` prints (does not run) the commands to trust it for
your account, `--remove` deletes it. See
[security.md](security.md#the-local-ca).

## HTTPS for your shells

A shell can follow a running earwig proxy, so commands you type there are
decrypted without `earwig run`.

**Set up once.** Add this line to `~/.zshrc` yourself (earwig does not
edit your dotfiles):

```sh
eval "$(earwig shell-init zsh)"
```

Use `earwig shell-init bash` for `~/.bashrc`. fish is not supported. If
`earwig` is not on your `PATH`, the code that `shell-init` prints shows
the line with the full path.

**Then, each time:**

1. Start the shared proxy: tick **HTTPS proxy for my shells** under
   "Shell proxy" at the bottom of the window's side panel, or run
   `earwig proxy` in a terminal. The window opens a tab with the traffic
   and a Process column naming each client (`curl (4242)`).
2. In the shell you want decrypted, run `earwig-proxy on`.

Commands started from that shell while the proxy runs get the variables
listed above. When the proxy stops (untick, quit earwig, Ctrl-C, or a
crash) the shell puts its own values back at the next prompt: a variable
that was unset is unset again, an empty one is empty, exported or not as
before.

| In the shell | Does |
| --- | --- |
| `earwig-proxy on` | this shell follows the shared proxy |
| `earwig-proxy off` | stops following and restores the variables |
| `earwig-proxy status` | says what is going on |

`EARWIG_PROXY_ACTIVE=1` is exported while the variables are set, for your
prompt. earwig does not change `PROMPT`. Shells started from a following
shell follow too.

`earwig shell-init zsh --default-on` makes every new shell follow without
`earwig-proxy on`. Every command in every shell is then decrypted
whenever the shared proxy runs; avoid it unless you mean it.

Limits: only commands started from an opted-in shell, after the proxy is
up. Programs already running, and apps opened from the Finder or Dock,
are not affected. Only one shared proxy runs at a time per user.

```console
$ earwig proxy --status
no shared earwig proxy is running
$ earwig proxy --stop        # stops one started by `earwig proxy`
```

`--stop` refuses to touch a proxy the window runs; untick it there.

## AWS calls

Every flow to AWS that earwig decoded gets an AWS reading:

- **what was called**: service, operation, region, protocol;
- **on what**: table and index, model, function, bucket and key, queue,
  topic, role, secret, stream, log group;
- **how it went**: request id, error code and message, throttling, the
  SDK's retry attempt (`attempt=2; max=3`), the SDK name and version;
- **DynamoDB**: key condition, filter and update expressions with their
  `#names` and `:values` filled in, consumed capacity, item counts;
- **Bedrock**: model, token counts, stop reason, for Converse,
  InvokeModel and both streaming forms.

AWS SDKs use HTTPS, so in practice this needs the proxy: start the app
with `earwig run --proxy` or restart it with "Decrypt HTTPS". Calls
earwig only saw encrypted are still listed with the service and region
from the host name, marked encrypted. Emulators on localhost (DynamoDB
Local, LocalStack) speak plain HTTP and are recognised by the SigV4
signature or `X-Amz-Target`; they need the tap or full capture.

The **AWS** tab lists one row per call (time, service, operation, status
such as `400 throttled` or `404 NoSuchKey`, duration, resource, region,
attempt, bytes, request id) with a summary per service and operation
above it that follows the filters. `earwig run` and `earwig stream` print
a second line under each AWS call. `earwig aws FILE` prints the same
summary for an export.

## Profiling and heap

Nothing here runs until you ask: the tools pause the target briefly.
Everything works on your own processes without sudo.

In the window, the Profile tab has **Capture** (one sampling window, or
repeated with "Repeat"), **Poll heap**, **Snapshot** and **Check leaks**.
On the command line:

```sh
earwig profile 75435                          # 3 s of samples, top functions
earwig profile 75435 --for 10 --heap --leaks  # plus heap growth and leaks
earwig stream 75435 --profile --heap          # continuous, as events
earwig run --malloc-stacks -- ./target/debug/myapp   # allocation sites later
```

- **Functions.** `/usr/bin/sample` snapshots every thread's stack every
  1 ms. This is sampling, not tracing: *self* counts samples with the
  function on top of the stack, *total* counts samples with it anywhere.
  Times are samples × the effective interval. Frames blocked in the
  kernel (sleep, accept, read, locks) are marked *waiting* and can be
  hidden. Views: function table, module rollup, call tree, flame graph
  (click to zoom).
- **Symbols.** Rust names are demangled. Code without symbols shows as
  `??? +offset`; build with debug info and keep the `.dSYM`.
- **Node.** With the inspector open (`node --inspect`, or
  `earwig run --node-inspect`), functions are JavaScript, from V8's CPU
  profiler. Without it, node is sampled natively and you see V8/C++
  frames.
- **Python.** A Python program earwig started is profiled by earwig's
  agent: Python functions, and `tracemalloc` memory by line. A Python
  process earwig did not start is sampled natively: you see interpreter
  frames such as `_PyEval_EvalFrameDefault`, not your functions (py-spy
  would need root on macOS and earwig never runs sudo). See
  [Programs earwig starts](#programs-earwig-starts-seen-from-inside).
- **Heap.** `heap` and `vmmap --summary` on an interval: footprint, live
  malloc bytes and blocks, a growth chart and trend, live memory by type,
  size classes, zones and regions.
- **Leaks.** `leaks` on demand. With allocation stacks recorded, each
  leak group has its stack.
- **Allocation sites.** Only for a program started with
  `earwig run --malloc-stacks` (it sets `MallocStackLogging=1`, which
  slows the program): live memory by allocating function and line.

These tools do not work on hardened or system binaries.

## Export, open and `earwig aws`

```sh
earwig export 75435 --for 30 -o session.json   # record 30 s, write one file
earwig run --export run.json -- ./myapp        # write when the command ends
earwig open session.json                       # the window, recorded session
earwig aws session.json --top 20               # AWS summary and calls
```

In the window: **Export** at the top right of a session, and "Open an
exported session" at the bottom left. A reopened session is labelled
recorded, with the time it was exported and how the process had ended.
Sorting, filtering and the Profile tab work on it; actions on the process
do not.

Without `-o`, `earwig export` writes `earwig-<name>-<pid>-<time>.json` in
the current directory. `earwig export` without `--for` records until the
process exits or you press Ctrl-C; it still writes the file.

An export is one JSON object, described in
[ARCHITECTURE.md](ARCHITECTURE.md#export-format). Read
[security.md](security.md#what-an-export-can-contain) before sharing one.

## Redaction and `--reveal-secrets`

By default earwig replaces credentials in decoded HTTP before anything is
shown, streamed or exported, keeping the scheme and the length:

```text
authorization: Bearer [redacted, 143 chars]
cookie: sid=[redacted, 32 chars]; theme=[redacted, 4 chars]
```

Covered: `Authorization`, `Proxy-Authorization`, `Cookie`, `Set-Cookie`,
`X-Amz-Security-Token`, `X-Api-Key` and similar headers; any header,
query parameter, JSON key, XML element or form field whose name contains
`token`, `secret`, `password`, `passwd`, `apikey`, `credential` or
`signature`; session ids (`session`, `sessionId`, `sid`, `PHPSESSID`). An
AWS SigV4 `Authorization` keeps its scope and signed header names and
loses the key id and signature.

`--reveal-secrets` on `stream`, `run`, `export`, `restart` and `proxy`
keeps everything as sent. `earwig info <pid> --env --reveal-secrets`
shows secret environment values. There is no switch for it in the window.

Redaction applies to decoded HTTP. Log lines, command lines and the first
bytes of non-HTTP flows are shown as they are. See
[security.md](security.md#redaction).

## Command reference

Every command takes `--json`. One-shot commands then print one JSON
object; `stream` and `run` print one event per line. A failure exits 1
with `earwig: <message>` on stderr, or `{"error": "<message>"}` with
`--json`.

| Command | Does |
| --- | --- |
| `earwig` or `earwig gui` | open the window |
| `earwig list` | processes listening on local TCP ports |
| `earwig caps` | full or reduced mode, what is missing, how to fix it |
| `earwig info <pid>` | what a process is |
| `earwig stream <pid>` | follow a running process as events |
| `earwig run -- <cmd...>` | start a command under earwig |
| `earwig restart <pid>` | stop a program and start it again under earwig |
| `earwig profile <pid>` | CPU profile, heap, leaks |
| `earwig export <pid>` | record, then write one JSON file |
| `earwig open <file>` | open an export in the window |
| `earwig aws <file>` | the AWS calls in an export |
| `earwig proxy` | run the shared HTTPS proxy |
| `earwig proxy ca` | the local CA: path, trust instructions, removal |
| `earwig shell-init zsh\|bash` | print the shell integration |
| `earwig install` / `uninstall` | set up or remove packet-capture access |

### `earwig list`

```sh
earwig list
earwig list --json | jq '.listeners[] | select(.app.category == "project")'
```

`--json` prints `{"listeners": [...]}`; each entry has `port`, `pid`,
`name`, `command`, `addresses` and `app` (`category`, `title`, `label`,
`runtime`, `project`, `project_root`, `cwd`, `exe`, `started_ms`).

### `earwig caps`

```sh
earwig caps
earwig caps --json
```

### `earwig info <pid>`

```sh
earwig info 75435
earwig info 75435 --env            # environment values, secrets redacted
earwig info 75435 --json           # the ProcessOverview object
```

### `earwig stream <pid>` and `earwig run -- <cmd>`

```sh
earwig stream 75435 --for 60
earwig stream 75435 --tap --no-logs
earwig stream 75435 --profile --profile-secs 10 --heap --heap-every 5
earwig run --proxy --export out.json -- python app.py
earwig run --json -- npm start | your-consumer
```

`stream` prints JSON whenever stdout is not a terminal. Human output is
one line per event:

```console
$ earwig run -- sh -c 'echo "INFO starting"; echo "ERROR boom code=7" >&2; exit 3'
earwig: watching sh (pid 54804) · reduced mode: no packet capture, ...
11:11:22.928 ERROR  stderr               boom code=7
11:11:22.928 INFO   stdout               starting
earwig: process exited with code 3
```

Options for `stream`, `run`, `export` and `restart`:

| Option | Default | Does |
| --- | --- | --- |
| `--for SECS` | until the process exits | stop after this long |
| `--no-connections` | | do not poll sockets (also turns off capture) |
| `--no-capture` | | no packet capture even when available |
| `--no-logs` | | do not read logs |
| `--unified-log auto\|always\|never` | `auto` | when to follow the macOS unified log |
| `--no-children` | | watch only the process, not its children |
| `--poll-ms MS` | `500` | socket poll interval (at least 100) |
| `--reveal-secrets` | | show credentials instead of redacting |
| `--tap [PORT]` | a free port | relay and decode incoming requests |
| `--tap-to PORT` | lowest listening port | the app port the tap relays to; implies `--tap` |
| `--proxy` | | `run` and `restart` only: decrypt the command's HTTPS |
| `--proxy-port PORT` | a free port | needs `--proxy` |
| `--proxy-passthrough HOST` | | tunnel without decrypting; repeatable; needs `--proxy` |
| `--ca-dir DIR` | `$EARWIG_CA_DIR`, else the data directory's `ca` | where the local CA lives |
| `--profile` | | sample continuously, one event per window |
| `--profile-secs SECS` | `5` | window length; needs `--profile` |
| `--runtime auto\|native\|node` | `auto` | which profiler |
| `--heap` | | poll the heap |
| `--heap-every SECS` | `10` | at least 1; needs `--heap` |
| `--export FILE` | | write the session when done |

`run` and `restart` only: `--malloc-stacks` (record allocation stacks;
slower), `--node-inspect` (open node's inspector on a free port) and
`--no-in-process` (do not load earwig's
[helpers](#programs-earwig-starts-seen-from-inside) into the program).

`--proxy` is accepted by `stream` and `export` too, but an attached
process cannot be redirected: it only adds a notice saying so.

### `earwig restart <pid>`

```sh
earwig restart 75435 --dry-run
earwig restart 75435 --yes --proxy --export after.json
```

`--yes` skips the question, `--dry-run` only shows the plan. Then it
streams like `run`.

### `earwig profile <pid>`

```sh
earwig profile 75435 --for 5 --top 25
earwig profile 75435 --no-sample --heap --heap-every 2 --leaks
earwig profile 75435 --json --no-tree > profile.json
```

| Option | Default | Does |
| --- | --- | --- |
| `--for SECS` | `3` | sampling window |
| `--interval-ms MS` | `1` | time between samples |
| `--runtime auto\|native\|node` | `auto` | which profiler |
| `--no-sample` | | skip sampling (with `--heap`, `--leaks`, `--alloc-sites`) |
| `--heap` | | heap snapshots during the window, and growth |
| `--heap-every SECS` | `1` | time between snapshots |
| `--leaks` | | run `leaks` afterwards |
| `--alloc-sites` | | allocation sites; the process must have MallocStackLogging |
| `--top N` | `15` | functions to list |
| `--no-tree` | | leave the call tree out of the JSON |

`--json` prints one object: `{schema, pid, profile, heap, heap_growth,
leaks, alloc_sites, notices}`.

### `earwig export <pid>`

```sh
earwig export 75435 --for 30 -o session.json
earwig export 75435 --tap 9000 --profile -o with-requests.json
```

Takes the `stream` options plus `-o, --output FILE`.

### `earwig open <file>`

```sh
earwig open session.json
```

### `earwig aws <file>`

```sh
earwig aws session.json
earwig aws session.json --top 0          # the summary only
earwig aws session.json --json           # {schema, file, summary, calls}
```

`--top N` (default 50) is how many calls to list after the summary.
`aws-summary` is an alias.

### `earwig proxy`

```sh
earwig proxy                       # run the shared proxy, stream its traffic
earwig proxy --port 8899 --for 600
earwig proxy --passthrough .apple.com
earwig proxy --status [--json]     # exit 0 if one runs, 1 if not
earwig proxy --stop
earwig proxy ca --path
earwig proxy ca --trust-instructions
earwig proxy ca --remove
```

`earwig proxy` prints the variables to set for programs you start
yourself. Options: `--port`, `--passthrough` (repeatable), `--for`,
`--reveal-secrets`, `--ca-dir`.

### `earwig shell-init zsh|bash`

```sh
eval "$(earwig shell-init zsh)"        # in ~/.zshrc
earwig shell-init bash --default-on    # every new shell follows
```

### `earwig install` and `earwig uninstall`

```sh
earwig install --status
earwig install --dry-run
earwig install
earwig install --dry-run --user alice | sudo sh
earwig uninstall --dry-run
earwig uninstall
```

`install` and `uninstall` are the only commands that use `sudo`.

## Where earwig keeps files

earwig's data directory is `~/Library/Application Support/earwig`.

| Path | Holds |
| --- | --- |
| `ca/earwig-ca.pem` | the local CA certificate (public) |
| `ca/earwig-ca-key.pem` | the CA private key, mode 0600 |
| `ca/earwig-ca-bundle.pem` | system roots plus the CA |
| `ca/earwig-ca.json` | the CA's name and expiry |
| `shared-proxy.state` | where the running shared proxy is; removed when it stops |
| `shared-proxy.lock` | held while a shared proxy runs |
| `window.json` | which groups and side-panel tool are folded |

`$EARWIG_CA_DIR` (or `--ca-dir`) moves the `ca` directory.
`$EARWIG_STATE_DIR` moves the state file, the lock and `window.json`.

`earwig install` adds, as root: `/Library/Application Support/earwig/`
(the boot script and two bookkeeping files) and
`/Library/LaunchDaemons/local.earwig.ChmodBPF.plist`.

Exports go where you say. earwig keeps no history of sessions: closing a
tab or quitting discards what was not exported.

## Programs earwig starts: seen from inside

These docs were first written against commit `55bd8ac`. Commit `6a67d1d`
added this while they were being written; this section was checked
against that commit by reading the source and by one real
run (below). Claims taken from the README and not re-measured are marked.

When earwig starts a program (`earwig run`, "Run a command", "Restart
under earwig"), it loads two helpers into it through the program's
environment. No sudo, no setup. `--no-in-process` on `run` and `restart`
starts the program without them.

```console
$ earwig run -- python3 app.py
earwig: watching python3.13 (pid 72193) · reduced mode: no packet capture, TLS SNI / DNS hostnames, HTTP decode; to enable: run `earwig install` (asks for your password once)
earwig: python3.13 (pid 72193) · Python 3.13.5 · project - · cwd /Users/you/src/demo · stdout pipe to earwig (72190)
earwig: requests captured in-process: earwig's interposer runs in python3.13 (pid 72193)
earwig: Python 3.13.5 (pid 72193): Profile shows its functions and, on request, its memory (tracemalloc)
11:25:37.720 CONN   established  TCP 127.0.0.1:57216 inbound :18473 in=- out=-
11:25:37.721 -      stdout               handled /health
11:25:37.721 HTTP   <- 127.0.0.1:57216 GET /health -> 200  (0ms, in 84 B, out 160 B) [in-process]
11:25:37.721 CONN   closed       TCP 127.0.0.1:57216 inbound :18473 in=84 B out=160 B
```

That is reduced mode, with a `curl http://127.0.0.1:18473/health` sent to
the app's own port from another terminal.

### Requests: the interposer

A small library loaded with `DYLD_INSERT_LIBRARIES` copies the bytes the
program reads and writes on its TCP connections to earwig over a unix
socket. earwig decodes them like captured packets. A request to the
app's real port becomes a Traffic row with method, path, status, headers,
body preview and timing, marked `[in-process]`, and a Connections row
with byte counts. Plain-HTTP calls the app makes show the same way.
Redaction applies as on every other path.

Limits:

- **macOS ignores it for some programs**: those under `/usr/bin`, `/bin`
  and `/System` (so `/usr/bin/python3`), setuid programs, and
  hardened-runtime programs without the
  `allow-dyld-environment-variables` entitlement. Programs started
  through `/bin/sh` or `/usr/bin/env` lose the variable too. earwig reads
  the program's code signature, predicts this, and says so in one line.
  A Python started through a shell or `env` gets it back: earwig's
  `sitecustomize` starts the interpreter again once with the library.
- **HTTPS stays encrypted.** The library sees TLS records. Only the
  server name shows. Use [the proxy](#https-the-proxy)
  for contents.
- **It drops instead of blocking.** When earwig cannot keep up, messages
  are dropped and counted, and the Traffic line says how many.
- The README reports a cost of 5 to 8% fewer requests per second for a
  FastAPI app under `ab -c 8`. Not re-measured for this guide.

### Python: the agent

For a Python program (3.8 or newer), earwig puts a directory with its own
`sitecustomize.py` first on `PYTHONPATH`. An existing `sitecustomize`
still runs. The agent uses only the standard library and is one blocked
thread until asked.

- **Capture** in the Profile tab samples every thread's Python stack
  about every 5 ms. Functions are Python functions with `file:line`. Your
  code (under the project folder) is marked apart from libraries and the
  standard library.
- **Snapshot** and **Poll heap** use `tracemalloc`: memory by allocating
  line, and what grew since the last snapshot. Tracing starts with the
  first snapshot, so earlier allocations are not counted, and it slows
  allocation while on.
- The sampler runs inside the program and needs the GIL to look. Short
  request handlers and C code that holds the GIL are caught rarely.
  CPU-heavy Python shows plainly.

A Python process earwig did **not** start has no agent and is sampled
natively. The Profile tab says so and offers **Restart under earwig**.

### When earwig did not start the app

Traffic, Logs and Profile each say in one line why something is missing
and offer the fix, usually **Restart under earwig**. Traffic also offers
Enable full capture and the tap. The Overview leads with the same lines.

### What `earwig caps` says

```text
  yes requests in-process          for programs started or restarted under earwig: ...
  yes Python profiling             Python functions (sampled Python stacks) and memory (tracemalloc) for Python programs started or restarted under earwig, ...
```

A session reports what works as an `in_process` event: traffic and Python
each `waiting`, `active`, `unavailable` or `off`, with the reason.

### Not verified for this guide

The window's new empty-state lines and the Python Profile views were not
looked at by hand; they are covered by the `ux_tour` screenshot test.
Node, Go and Rust servers under the interposer were not run by hand (the
`in_process` test runs a Rust one).
