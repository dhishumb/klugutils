# earwig user guide

How to watch a local app with earwig: its connections, the HTTP it serves
and sends, its logs, where its time goes and how its memory grows. This is
the task reference. The [README](../README.md) is the short entry point;
[TROUBLESHOOTING.md](TROUBLESHOOTING.md) answers "why don't I see X?";
[security.md](security.md) says what earwig reads and changes.

Everything here describes earwig on macOS. It runs on Linux too, with
less: [On Linux](#on-linux) says what differs. On other systems the code
compiles against a stub that reports nothing.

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
- [On Linux](#on-linux)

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

There is no installer yet. Build and run from a checkout (Rust 1.97 or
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

A launched program is often a launcher (`uv run`, `poetry run`,
`npm run`, `npx`, `sh -c`, `make`, `cargo run`) whose child is the real
server. earwig follows the child: the tab, its title and the Overview are
about the process that listens, and the list shows that process marked
open. Clicking it (or `:attach` with its pid) shows the tab that started
it rather than opening a second one, and its Overview never says "earwig
did not start" it. That is decided from facts (the process is in the
tree earwig started, or earwig's helpers are inside it), not from its pid
differing from the launcher's.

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

`earwig` with no command opens it (so do `earwig gui` and `earwig open
FILE`).

Typed in a terminal, `earwig` gives the prompt back as soon as the window
is up, as Ermine does: the window runs on its own, in its own session, so
Ctrl-C or closing the terminal leaves it open. The terminal shows one
line:

```console
$ earwig
earwig: the window runs on its own (pid 4242; log ~/.klugutils/data/earwig/window.log); --foreground keeps it in this terminal
```

What the window writes goes to `window.log` in earwig's folder (see
[Where earwig keeps files](#where-earwig-keeps-files)). A window that
cannot open still says why in the terminal, with what it wrote and a
non-zero exit:

```console
$ earwig
earwig: window failed: ...
earwig: the window did not open (exit status: 1); its output is in ~/.klugutils/data/earwig/window.log
```

`earwig --foreground` (`-f`, or `EARWIG_FOREGROUND=1`) keeps today's
terminal-bound window: its output in the terminal, the prompt back when
it closes. A start with no terminal on stderr (a script, a launcher that
reads the output) stays in the foreground too. If the window cannot be
started on its own (earwig's folder cannot be written, say), earwig says
so in one line (`earwig: could not start the window on its own (...);
running it in this terminal`) and opens it in the foreground. Every
other command (`stream`, `run`, `export`, `proxy`, ...) runs in the
terminal as before. A second `earwig` opens a second window.

### Keys, help and Settings

The top strip holds the session tabs and, at its right end, two buttons:
a gear for **Settings** (`⌘,`; `ctrl+,` on Linux) and `?` for **Help**
(`?`). Their tooltips name the keys. There is no menu bar.

The bottom row is a one-line hint of the keys, Ermine's way:

```text
j/k move  Enter/o open  h/l pane  / filter  n/N match  g +go  y +copy  x +window  : command  ⌘, settings  ? keys
```

On Linux the same row says `ctrl+, settings`:

```text
j/k move  Enter/o open  h/l pane  / filter  n/N match  g +go  y +copy  x +window  : command  ctrl+, settings  ? keys
```

`g`, `y` and `x` start two-key commands; after one, the row shows what
follows it (`g first row  t next view  T previous view  Esc cancel`).
When the row does not fit it ends in `... 1/2` and Tab turns the page.
Messages (`copied the URL`, `Z is not a key (? lists them)`) show at its
left for a few seconds.

| Keys | Does |
| --- | --- |
| `j` / `k` | down / up a row |
| `gg` / `G` | first / last row |
| `ctrl+d` / `ctrl+u` | half a page down / up |
| `Enter` / `o` | open the row's details |
| `h` / `l` | a Traffic row's details: the pane to the left / right (Headers, Payload, Preview, Response, Timing, Profile) |
| `Esc` | close the details, then clear the filter, then drop the selection: one per press, the newest first |
| `/` | filter the table (its search box; Enter keeps the filter) |
| `n` / `N` | next / previous row that matches the filter |
| `yy` | copy the row (an HTTP request as a curl command; credentials stay redacted) |
| `yu` | copy the row's URL |
| `yr` | copy a Traffic row's response body as earwig kept it (credentials stay redacted) |
| `gt` / `gT` | next / previous view (Overview, Traffic, Connections, Logs, ...) |
| `1`-`9` | view 1-9, as the strip lists them |
| `J` / `K` | next / previous session |
| `dd` / `dD` | Traffic and AWS: remove the selected row / every row for good (their data is let go; an export has what is left). Clear only hides rows |
| `[` / `]` | a Traffic row's This call pane: previous / next sub-tab |
| `xx` | show / hide the title bar and the tab strips (hidden at first; remembered; on Linux the title bar is the window manager's, so the tab strips only) |
| `p` | profile the next calls, or stop (as the This call pane's button and `:profile on`, `:profile off`); where no call can be profiled it says why and what would make it work |
| `q` | quit earwig, as closing the window does: Settings or an open row's details close first; while a program started here runs (it stops with earwig) a second `q` is needed |
| `⌘,` (Linux: `ctrl+,`) | Settings |
| `?` | the help |
| `:` | the command line |

Keys never fire while a text box has the keyboard (a filter, the search
box, the run box): there they are text. `Esc` leaves the box.

**The command line.** `:` opens it at the bottom; Tab completes, Enter
runs, Esc leaves.

| Command | Does |
| --- | --- |
| `:settings`, `:help` | open Settings, the help |
| `:run COMMAND` | start a command in this session's project folder (else the run box's folder), as **Run** does |
| `:run` | show the last command run in that folder in the command line; Enter runs it |
| `:attach PID` or `:attach NAME` | watch a running app: its pid, or a name the list shows (part of it will do; when several match, earwig lists them); a program started here, or its launcher's child, shows its tab |
| `:restart` | restart the program under earwig in this tab (shows the plan and asks first) |
| `:restart decrypt` | the same, with HTTPS decryption |
| `:restart inspect` | the same, with Node's inspector open in every node process (`--inspect=127.0.0.1:0` in `NODE_OPTIONS`, for this program only), so its JavaScript can be profiled per call |
| `:proxy on`, `:proxy off` | "HTTPS proxy for my shells" |
| `:profile on`, `:profile off` | profile the next calls (`p`, the This call pane's button): sample window after window until off |
| `:close` | close this session's tab, as its × (a program started here stops with it) |
| `:export [FILE]` | write the session to one JSON file |

The "earwig did not start this app" lines name the command beside their
button (`Restart under earwig  or :restart`).

**The help** (`?`, the `?` button, `:help`) is laid out by task: read a
table, switch views, find an app, restart and capture, profile, window,
and **About earwig** (the user guide, what earwig can see on this
machine, the version). It opens on the topic of where the keyboard is.
Typing filters it, Left / Right change topic, Esc clears the filter and
then closes it. `earwig keys` prints the same table in a terminal.

**The window starts with the bars hidden** (since 0.12): no title bar
(as Ermine does: the window keeps its size and stays a normal window), no
top strip and no session or view tabs. The hint row starts with the
program the window shows and the view (`orders-api (81189) · started
here · Traffic`, with `· 2/3` when there are several sessions; `started
here`, `ended` or `recorded` when so; the pid is the server's, not its
launcher's) and ends with
`x +window` and `? keys`. **`xx`** shows the bars, and again hides them;
the choice is the `hide_bars` setting, and a value you set is kept.
With the bars hidden everything is still a key or a command away:
`J` / `K` change session, `:close` closes one, `gt` / `gT` or `1`-`9`
change view, `:export` writes the session, `:restart` restarts it,
`⌘,` / `:settings` open Settings and `?` / `:help` the help.

**Settings** (the gear, `⌘,`, `:settings`) are kept in `config.toml` in
earwig's folder, beside `window.json`:

| Option | Default | Does |
| --- | --- | --- |
| `hide_bars` | `true` | hide the title bar and the tab strips (`xx`; `false` shows them) |
| `theme` | `"system"` | `system`, `dark` or `light` |
| `time_format` | `"clock"` | the tables' Time column: `clock` (14:03:07.120) or `relative` (12s ago) |
| `project_names` | `"folder"` | `folder` or `package` (the left panel's Names toggle) |
| `redact_secrets` | `true` | credentials show as `[redacted, N chars]`; `false` keeps them (sessions opened after the change) |
| `poll_interval_ms` | `500` | how often sockets are polled, 100-10000 (sessions opened after the change) |
| `profile_seconds` | `3` | the Whole program tab's "Sample for", 1-300 |
| `shell_proxy_at_start` | `"last"` | `last`: "HTTPS proxy for my shells" comes back on if it was on when earwig quit; `off`: never at start |

The window writes the file at its first start, every option a commented
line at its default:

```toml
# --- Window ---
# hide_bars = true               # hide the title bar and the tab strips (xx in the window toggles it)
# theme = "system"               # system | dark | light
...
```

To change an option by hand, delete the `# ` in front of it and edit the
value; the window reads the file again within a few seconds. A change in
Settings (or `xx`, or the Names toggle) rewrites only that option's
value: your comments, spacing and order stay. A line earwig cannot read
is ignored, the option keeps its default, and the hint row says which
line:

```text
config.toml line 2 ignored (theme: "purple" is not system, dark, or light); that option keeps its default.
```

`earwig config` prints the file's path, the values in effect and the
lines ignored (`--json` for scripts, `--template` for the file earwig
writes).

### Left panel

What is listening, by app rather than by process:

- **Your projects** first. An app is named after its project directory:
  `.venv/bin/python3 server.py` in `~/src/apiserver` is `apiserver`, and
  a binary under `target/` belongs to its project. Each card has the
  ports, the runtime and a short label (`server.py`, `vite`,
  `uvicorn app:app`).

  **Names: Folder | Package**, the second row of the panel header,
  switches what a project is called. *Folder* is the directory name.
  *Package* is the name the project's manifest gives: `package.json`'s
  `name`, `pyproject.toml`'s `[project]` or `[tool.poetry]` name,
  `Cargo.toml`'s `[package] name`, or `go.mod`'s module. In a virtual
  Cargo workspace (a root with no `[package]`) it is the `[package] name`
  of the member that builds the running binary. With no manifest name,
  the folder name is used. The list, the tab titles and the Overview
  heading (`project NAME`) follow the choice, the filter matches both
  names, and the choice is remembered (`project_names` in
  `config.toml`; until 0.3.1 `name_projects_by` in `window.json`, read
  once when `config.toml` is first written). The Overview's Code section shows the other name as a
  second row: "Package name" when naming by folder, "Folder" when naming
  by package.
- **Developer tools** (databases, podman, ollama, AI CLIs), **Apps** and
  **System**, folded with a count. Folding is remembered.

Identical processes fold into one row (`claude ×4`). Click an app to open
its session, or to show it if it is already open. ⌘-click or shift-click
selects several; "Open N" opens them. Hover a card for the full command
line, directory and executable. The filter box matches project (both
names), name, port, pid, command and directory.

Folded at the bottom: **Run a command** (a project folder, its command,
and "Decrypt HTTPS (launch through proxy)"; see [Run](#run)), **Open an
exported session**, and **Shell proxy**.

### Session tabs

Each open session is a tab. Its dot is green while the process runs, grey
once it has ended (red if it failed) and blue for a recorded session. The
app's card on the left carries a dot of the same colour while its session
is open. The `x` closes a tab; closing the tab of a program earwig
started stops that program.

Inside a session:

| Tab | Shows |
| --- | --- |
| **Overview** | What the process is: command line, folder, parent, where stdin/stdout/stderr go; CPU and memory with two minutes of history; listening ports and busiest remotes; runtime, frameworks, project and git state; environment variable names. An attached app opens here. A shell-proxy session has no Overview, and shows only Traffic (and AWS once there is an AWS call). |
| **Traffic** | One row per request or flow. In reduced mode: access-log rows, tap rows, or polled connections as `socket` rows, with a banner saying what is missing. A **Summary** column after Request says what the request asked for ([below](#the-summary-column)). |
| **Connections** | One row per socket: host, port, protocol, service, state, bytes in and out, duration. |
| **Logs** | Parsed log lines. A launched program's logs are a console (newest at the bottom, Follow, Raw, and a Table button). A launched command opens here. |
| **AWS (N)** | Appears once the session has an AWS call. See [AWS calls](#aws-calls). |
| **Whole program** | The whole process's profile and memory: empty until you press Capture or Poll heap. See [Profiling and heap](#profiling-and-heap). |

### Tables

Every table works the same way:

- click a header to sort, again to reverse;
- type in the box under a header to filter that column: `text`
  (contains), `!text` (does not contain), `>N`, `>=N`, `<N`, `<=N`, `=N`
  (numeric, against bytes, port, duration in ms, status or level);
- the search box matches across all columns, every word must appear; in
  Traffic it also looks in the first 4 KiB of each body;
- pause stops new rows arriving in the view; Clear hides the rows so far
  and "Show cleared" brings them back. In Traffic and AWS, `dd` removes
  the selected row for good and `dD` every row: their bodies and profile
  data are let go, a late update to a removed call does not bring it
  back, and an export has what is left;
- click a row for details. Selecting a row turns Follow off, so the row
  stays in view above the details pane; deselecting turns Follow back on.
  A Traffic row's details are panes ([below](#a-requests-details)).
  A recorded session (reopened, or one that ended) has no Pause and no
  Follow; Clear stays.
- Tables wider than the window scroll sideways, and their vertical
  scrollbar stays at the visible right edge.

**Narrow windows.** Each column has a priority, and low-priority columns
hide to fit. A **Columns** menu in the toolbar (**Columns (N hidden)**
when some are hidden) lists them as "<Title> (hidden to fit)" and turns
any back on; the table then scrolls sideways. At 900 px, Traffic keeps
Time, Request, Summary and Status; Connections hides Proto, Service and
Duration; AWS keeps Service, Operation, Status and Resource. The AWS
summary grid scrolls in its own box.

**Hover.** A Status cell shows more on hover: the full AWS error code and
message, or the gRPC status.

#### A request's details

A Traffic row's details are laid out as the browser's developer tools
lay out a request, in six panes; `h` / `l` (or a click) moves between
them, and the pane stays chosen as you move from row to row.

| Pane | Shows |
| --- | --- |
| **Headers** | **General** (request URL, method, status code, the remote address, or for a request to the app its client and its own address, the process, protocol, TLS server name, where earwig saw it), then **Response Headers**, **Response Trailers** (gRPC's status) and **Request Headers**, each as a table |
| **Payload** | **Query String Parameters** (decoded), then the request body: **Form Data** as a table, JSON as a tree, other text as it is; **view source** shows the text as sent. A gRPC call's request messages, decoded without the `.proto` |
| **Preview** | The response rendered: JSON as a tree (an arrow folds or unfolds a value; the first two levels start open), HTML and text as text (never run, nothing it links to is loaded). An image is named with its type and size: earwig keeps a body's start as text, not its bytes, so it cannot draw it |
| **Response** | The response body as earwig kept it, its size, whether it was chunked and whether it was cut at the capture size (16 KB). A gRPC call's response messages |
| **Timing** | The times earwig really has: when it started, waiting for the response (request head seen to response head seen), content download, total; `<1ms` when two times fell in the same millisecond. DNS, connecting and the TLS handshake happen before earwig sees a request and are not shown as numbers |
| **This call** | What each process of the app was doing while the call was in flight: a summary, the call path, the busiest functions, a flame graph, memory (below) |

A part earwig does not have says why in words: bodies let go by the
memory budget (an old row of a busy session), a TLS connection it could
not decrypt (and `:restart decrypt`), a row from the app's access log, a
response not yet come, a request sent before earwig began watching.
Credentials show as `[redacted, N chars]` in every pane and in every copy
(`yy`, `yu`, `yr`) unless Settings turns redaction off.

What the panes hold is built for the open row only and let go when it
closes. Each body is read up to 64 KB and a JSON tree up to 5,000
values, 64 levels deep; past that the pane says so.

#### A request's This call pane

The This call pane answers "where did this call's time go?" for an app
made of one process or several. On top, always: the call, one sentence
of what it did (its time, the steps that took most, its outbound calls,
the process's memory change), the call that made it when the app made
it, and the profiling state with its button.

**A call made while profiling was off** stops there: one line says so,
**Profile the next calls** beside it, then the calls it sent out (they
need no profile). Hover a process's line for what earwig can see of its
runtime.

**A profiled call** has sub-tabs; the one you choose stays for every call
(`[` and `]` move between them, a click chooses one), and `?` beside them
opens two or three lines on reading the one shown (closed at first,
remembered):

| Sub-tab | Shows |
| --- | --- |
| **Summary** (first) | **Slowest in your code**: your functions by the time each holds itself and in the libraries it called (your other functions have rows of their own), with `file:line`, who called it, its share of the call and where the time went ("mostly in boto3 (SSLContext.load_default_certs, ssl.py:534)", "mostly waiting in the standard library (SocketIO.readinto)", "its own lines"). A click on a name shows it in Call path, the way to it open. Then the **Steps** in the order they ran and the **Outbound** calls |
| **Call path** | who called whom, busiest first (total = with what it called, self = its own code); framework frames fold into one dim line (`f` shows them, `e` opens every line); other threads start folded |
| **Busiest functions** | the functions with the most own time in the process during the call, any thread |
| **Flame graph** | the call's samples, a box per function as wide as its share; click a box to zoom |
| **Memory & GC** | the whole process's memory and CPU around the call (read about once a second), the heap when snapshots bracket it, garbage collections |

**Your code** is the project folder, and the packages the project names
as built from a folder: path, editable and workspace dependencies in
`pyproject.toml` (`[tool.uv.sources]`, the uv workspace, Poetry `path`,
`name @ file:`), `uv.lock` (`editable`, `path`, `directory`, `virtual`
sources) and `package.json` (`file:`, `link:`, `workspace:`, `portal:`,
the `workspaces` folders). A Python package built from a folder counts
under the names it imports as too (`node-agent-executor` installs
`agent_executor`; earwig lists the folder's `src/` and top level for
packages, reading nothing in them); a path to a built wheel does not
count. earwig reads only those files, each under 512 KB, and keeps at
most 200 names; never `.env`. `profile_own_packages`
(optional) adds more; **mine** on a folded call-path line adds one.

**Steps** are your own functions under the handler, in the order they
ran, from samples. When one function ran more than once in the call with
a different value each time of an argument named `node_id`, `step`,
`task`, `tool`, `stage` or `node`, each run is a step named by
that value (`run_step(step="pack")` is `pack`): found from samples, then
timed exactly from the next call on (Python 3.12+), with busy and
waiting, outbound calls, memory change, garbage collection and whether
it raised. A function called once, or always with the same value, is not
a step. `profile_step_labels` and `profile_step_functions` (optional)
name others.

A process has numbers only when earwig really sampled it while the call
was in flight with a profiler that stamps each sample with its time.
Today that is **earwig's Python agent, in Python programs earwig
started** (the Run box, `earwig run`, `:run`, `:restart`), and **Node's
inspector**, when node was started with `--inspect` or the program with
`earwig run --node-inspect`. earwig never opens a closed inspector. A
Node process also says how closely its times sit on earwig's clock
("within ±1.2ms"): V8 times samples on its own clock, which earwig
matches to its own when each window starts and stops. When it cannot
match them closely (the computer slept, the inspector answered slowly),
it says so and places none of that window's samples on calls. A
function V8 optimized into its caller can show as the caller.

Sampling is off until asked: `p`, **Profile the next calls** in the
pane, or `:profile on`, samples window after window (the Whole program
tab's "Sample for" length, a sample every 5 ms) until `p` again, **Stop
profiling** or `:profile off`. Then make the call again: the first
window starts within a second. A program started from the Run box has
the agent and the interposer in it already, so `p` needs no restart.

**An app earwig did not start** (attached, the usual case for a service
started in a terminal): earwig cannot add a profiler to a running
process, so its calls cannot be profiled one by one. The pane says so in
one line, and `p` says the same instead of starting anything. Its button
**Restart under earwig** (`:restart`; **Restart under earwig with
Node's inspector**, `:restart inspect`, when the app runs node) shows
the plan, asks, and starts the app again the same way under earwig, in
the same tab (no ended tab is left behind; the bottom row says
"... restarted under earwig in this tab"); then `p`. Through a launcher
(`uv run server.py`) the tab follows the server, and `p` profiles the
server's calls with no further restart. A sample is a code location (function, module, `file:line`): never
an argument or a value, so a secret in a request does not reach a
profile. The one exception is a step's label, above: a string or number
from an argument with one of those names, in your own code, cut at 80
characters; a name that looks like a secret's is never read.

A process without samples in the call says why in one sentence; hover it
for what earwig can and cannot see for its runtime:

| Runtime | What it says |
| --- | --- |
| Python without the agent (attached, not started by earwig) | its Python functions cannot be sampled per call; `:restart` starts it again with the agent |
| Python started by earwig whose agent did not connect | the agent needs Python 3.8 or later, and a Python that lets earwig load its helper |
| Node.js, inspector closed, attached | its JavaScript cannot be sampled, and earwig does not open the inspector in a running process; `:restart inspect`, or start node with `--inspect` |
| Node.js, inspector closed, started by earwig | start the program again with `earwig run --node-inspect`, or node with `--inspect` |
| Rust, Go, native | macOS `sample` reports totals for a whole window and no time per sample, so earwig cannot cut it to one call |

A launcher (a shell, `uv`, `npm`) that only started the others is named in
a note instead. With fewer than 10 busy samples a process says there are
too few to say where the time went. When the profiler's per-sample times
were let go (below), it says so and the Whole program tab keeps the
window's totals.

**Memory.** Per-sample times are about 8 bytes a sample. The window and
each session keep at most 16 MB of them (about two million samples): the
oldest windows let theirs go first, and the Whole program tab says so
once. Times nobody has read for a day go too; reading a call's pane keeps
its windows' times another day.

#### The Summary column

The Traffic **Summary** column (`body_summary` in events and exports) is
shown once some row has one. It is searchable, filterable and sortable.
It reads the request body: a JSON-RPC or MCP method (`initialize`,
`tools/call get_weather`), a GraphQL operation (`mutation CreateOrder`),
a top-level `action`, `type`, `operation` or `name`-like key
(`action=approve`), a model call or prompt-like text
(`utterance="..."`), or else the first few fields. A gRPC flow shows its
method. It is read from the redacted preview and never shows
credential-like keys or values. It is filled in for every flow, including
those in exports from older versions.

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
command to exit, writes `--export` if asked, and exits. When a signal is
passed on, whatever the command started that outlives it (a shell's
children, say) is stopped too: SIGTERM, then SIGKILL after 2 s. The
command always starts with the default SIGINT and SIGQUIT handling, even
when earwig itself runs as a script's background job (which ignores
SIGINT).

The session is named after the app, not the launcher. With
`earwig run -- uv run server.py` (or `npm start`, or `sh -c ...`) the
Overview, the tab title and the summary line `run` prints describe the
process in the launched tree that listens on a port, not `uv`:

```console
earwig: python3.13 (pid 75435) · Python 3.13.5 · project apiserver-copy (package apiserver) · cwd /Users/you/src/apiserver-copy
```

The first Overview waits up to 6 s for a listener (checking every
300 ms); if none appears it describes the launched command. The command
line prints the line once per app pid.

In the window: **Run a command** at the bottom left, or `earwig open
FOLDER` from a terminal. It starts a program in a project folder with the
foundation **Restart under earwig** gives one, so profiling (`p`) and
reading requests inside the app never need a restart later:

- **The folder** shows the project selected in the list or open in the
  tab, else the last one used, else the folder earwig was started in.
  Type one (`~` works) or pick one with ⏷ (recent folders, your running
  projects). A folder that does not exist is refused; nothing is created.
- **The command** that folder last ran is filled in (the last five are
  under ⏷ beside it), so opening the project again and pressing Enter
  runs it again. `earwig open ~/src/apiserver` opens the window with that
  folder, its last command filled in and the keyboard in the box; nothing
  starts until Enter. `:run COMMAND` in a session tab starts in that
  session's folder; `:run` alone shows its last command first.
- **The environment** is what a terminal in that folder would give it:
  earwig's own when earwig was started from a terminal, else your login
  shell's (`$SHELL -l -i`, read once in the background, at most 3 s, laid
  over earwig's own; `EARWIG_LOGIN_SHELL` names another shell, empty turns
  it off). When it cannot be read, the program gets earwig's own and the
  session's first line says why. The shell gets `EARWIG_SHELL_ENV=1`.
- **`NAME=value` in front**
  (`AWS_ENDPOINT_URL=http://127.0.0.1:5005 uv run server.py`) is set for
  that run, and remembered with the command, so Enter next time sets it
  again. A key is a secret only by its name, by the rule earwig redacts
  with (TOKEN, SECRET, PASSWORD, CREDENTIAL, `*_KEY`, AUTH, …): such a
  value (`OPENAI_API_KEY=…`) is never shown, logged, put in a title or
  kept. The run box remembers the line without it and says "last time also
  OPENAI_API_KEY=…" so you type it again. A line whose arguments look like
  a secret (`--token=…`) is not remembered at all.
- **What it loads**: the same as a restart: earwig's interposer and Python
  agent, `PYTHONUNBUFFERED=1`, and Node's inspector on 127.0.0.1 in every
  node process (`--inspect=127.0.0.1:0` in `NODE_OPTIONS`, as `:restart
  inspect`). "Decrypt HTTPS" adds the proxy, as before.
- **How it starts**: the line is split as a shell splits words (quotes,
  `\`, `~/`) and the program is started directly, so the interposer
  reaches it (macOS drops it at `/bin/sh`). A line with a pipe, `&&`, a
  redirection, `$VAR` or a pattern goes through `/bin/sh -c`, and the
  session's first line says so; Python still gets the interposer back
  through earwig's agent.
- Closing its tab, or quitting, stops it (`q` asks again first).

Folders and commands are kept in `projects.json` in earwig's folder
(state, not a setting): 20 folders, five commands each, a folder unused
for 90 days forgotten. Nothing is ever written into the project folder,
and no `.env` file is read.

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
Overview. The address is shown with a Copy button. On an app that
listens on several ports, it first opens a picker: "Tap incoming
requests: this app listens on N ports. Relay the tap to", a `:PORT`
choice (the first is preselected), **Start tap** and **Cancel**.

Things to know:

- **Only requests sent to the tap's address are seen.** earwig does not
  swap ports or redirect anything. Clients that keep using the app's own
  port go around the tap.
- The tap relays to the app's lowest listening port. `--tap-to PORT`
  picks another and implies `--tap` (the window asks instead). This is for a process that listens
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

On Linux the script is different (no group, no boot job, no re-login):
it copies earwig to `/usr/local/lib/earwig/earwig-capture`, owned by
root and runnable by your group only, and gives that copy the one
capability `cap_net_raw`; `earwig caps` says `full mode` at once. The
window cannot ask for a password there: "Enable full capture" names the
command to run in a terminal (`earwig install`, or `./klug admin earwig`)
with a button that copies it. [On Linux](#on-linux) has the rest.

The same command first adds the [shell integration](#https-for-your-shells)
(no sudo); `earwig install --shell-only` does only that.

`earwig uninstall` removes the shell block, then the job and files, and
takes back the group memberships it added. [security.md](security.md#the-privileged-install)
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

Commands you type in a terminal can go through earwig's proxy too, so
their HTTPS is decrypted without `earwig run`. Install once, then it is a
toggle: **HTTPS proxy for my shells** under "Shell proxy" at the bottom
of the window's side panel, or `earwig proxy on` / `earwig proxy off`
without the window. Every shell with earwig's integration follows the
toggle at its next prompt. You never type anything in the shell.

**Install once** (no sudo). Any of these:

- `earwig install` adds the shell integration first, then does the
  privileged packet-capture step ([Full capture](#full-capture-earwig-install)).
- `earwig install --shell-only` does only the shell step. It needs no
  sudo, asks nothing and exits 0 on success, so an installer script can
  call it.
- The window's panel shows **Install shell integration** when the block
  is missing.

It adds one marked block to `${ZDOTDIR:-$HOME}/.zshrc`, and to
`~/.bashrc` when that file exists. `--shell zsh|bash` (repeatable)
chooses the shells; the default is zsh always, bash only if `~/.bashrc`
exists. The block, after an empty line:

```sh
# >>> earwig shell integration >>>
# Follows earwig's "HTTPS proxy for my shells" toggle (the window, or
# `earwig proxy on|off`) at each prompt. Added by `earwig install`;
# `earwig uninstall --shell-only` removes this block. Starts no process.
if command -v earwig >/dev/null 2>&1 && [ -f '/Users/you/.klugutils/data/earwig/shell-init.zsh' ] && [ -r '/Users/you/.klugutils/data/earwig/shell-init.zsh' ]; then IFS= read -r _earwig_l < '/Users/you/.klugutils/data/earwig/shell-init.zsh'; case "$_earwig_l" in '# earwig shell integration'*) . '/Users/you/.klugutils/data/earwig/shell-init.zsh' ;; esac; unset _earwig_l; fi
# <<< earwig shell integration <<<
```

The install also writes the code the block loads, `earwig shell-init zsh
--default-on`'s output, to `shell-init.zsh` (and `shell-init.bash`) in
earwig's folder (`$EARWIG_STATE_DIR` moves it), mode 0600. So a new shell
starts no process for earwig: every test in the block is a shell builtin,
and a hung or broken `earwig` binary cannot hold up a new terminal.
When `earwig` is not on your `PATH`, the line holds its absolute path,
quoted, checked with `[ -x '/path/earwig' ]`. A shell never breaks on
earwig's account: with earwig missing (uninstalled) the block does
nothing; when the file is missing, is not a regular readable file, or its
first line does not start with earwig's own header (`# earwig shell
integration`), nothing is loaded and nothing is shown. After an upgrade,
`earwig install --status` reports the block as not current until
`earwig install --shell-only` rewrites the file (klug does that after
every install). Blocks from 0.1.0 (a plain `eval`) and 0.2.0 (which ran
`earwig shell-init` at every shell start) are not current either;
`earwig install --shell-only` replaces them in place.

- Installing again changes nothing: there is one block, updated in place
  if earwig moved.
- The file is written to a temporary file in the same directory and
  renamed over the original. Its permissions are kept. If it did not
  exist it is created with mode 0644.
- A symlinked rc file (a dotfiles repository) is edited at its target and
  stays a link. A dangling symlink is an error.
- Broken markers (a begin line without an end, say) are an error, and the
  file is left untouched. Fix it by hand.
- `--dry-run` prints each file and the exact block. With plain
  `earwig install --dry-run`, stdout stays the root script and the shell
  step is described on stderr.
- `--status` lists where the block is installed. `earwig install
  --shell-only --status` exits 1 when it is not. `earwig install --status
  --json` has a `shell` key.
- `--user` cannot be combined with `--shell-only`; the shell step is per
  user.

Remove it with `earwig uninstall --shell-only`, or **Remove** in the
panel. `earwig uninstall` removes the block first, then the rest. Removal
takes out exactly the block and the newline before it, so the file is
byte for byte what it was; a file earwig created is left empty. The code
file in earwig's folder goes too. Shells
that are already open pick the block up after `exec zsh`, or in a new
terminal.

**The toggle.** On, the shared proxy runs. In the window it is a tab
whose Process column names each client (`curl (4242)`). With `earwig proxy
on` it runs in the background and logs to `shared-proxy.log` next to its
state file.

At each prompt (zsh: `precmd` and `preexec`; bash: `PROMPT_COMMAND`) a
hooked shell reads the proxy's state file with shell builtins, so no
process is started. It checks that the owner pid is alive and, once per
new proxy, that the port answers. Then it exports the proxy and CA
variables [listed above](#https-the-proxy) and `EARWIG_PROXY_ACTIVE=1`,
for your prompt. earwig does not change `PROMPT`.

When the proxy goes away (untick, `earwig proxy off`, quitting the
window, a crash) the shell puts its own values back at its next prompt,
exactly: a variable that was unset is unset again, an empty one is empty,
and an exported one stays exported. Your own `HTTPS_PROXY` returns. A
state file whose process is gone is ignored, so shells never point at a
dead proxy.

`earwig-proxy on|off|status` still exists in each hooked shell as an
override for that shell only: `earwig-proxy off` opts it out, `on` brings
it back, `status` says what is going on. You do not need it otherwise.
Without the block, `eval "$(earwig shell-init zsh)"` in your rc file
gives the same hook with following off until `earwig-proxy on`
(`shell-init bash` for bash). fish is not supported.

Limits: only commands started from a hooked shell while the proxy runs.
Programs already running, and apps opened from the Finder or Dock, are
not affected. Nothing system-wide changes. Only one shared proxy runs at
a time per user.

**In the window.** The panel says what is true:

| State | The panel shows |
| --- | --- |
| Off | "Off: shells connect directly, with their own settings." |
| On, installed | "Shells follow it: set up in ~/.zshrc" and **Remove** |
| On, not installed (orange) | "Shells are not set up: the toggle reaches only shells with earwig's integration." and **Install shell integration** ("adds a block to ~/.zshrc"). The status line warns "on · no shell is set up to follow it". |
| After install | "Added the earwig block to ~/.zshrc. New terminals follow the toggle; in one already open, run `exec zsh`." |
| After remove | "Removed the earwig block from ...; nothing else changed." |
| Another process runs it | "Running in another process (OWNER, pid N) on ADDR." and "Shells follow it; its traffic shows there. Untick to turn it off." Unticking asks that process to stop. |

A collapsed **Details** holds notes, "Without the window: `earwig proxy
on` / `earwig proxy off`. One shell only: `earwig-proxy off` (or `on`).",
and the by-hand line `eval "$(earwig shell-init zsh --default-on)"` with a
Copy button. The window remembers the toggle (`shell_proxy` in
`window.json`) and turns it back on at its next start if nothing else
runs a shared proxy, unless the setting `shell_proxy_at_start` is `off`
(see [Keys, help and Settings](#keys-help-and-settings)). Quitting the window stops its proxy; shells let go
at their next prompt.

**Without the window.**

```console
$ earwig proxy on
earwig: HTTPS proxy for shells on: 127.0.0.1:50321 (pid 4711, in the background; log ~/.klugutils/data/earwig/shared-proxy.log).
shell integration: installed (/Users/you/.zshrc)
$ earwig proxy status
$ earwig proxy off
earwig: off: stopped the shared proxy on 127.0.0.1:50321 (pid 4711, earwig proxy); shells let go at their next prompt
```

`proxy on` starts `earwig proxy --background` detached, waits up to 20 s
for it, and says whether the shell integration is installed. A second
`on` says it is already on. `proxy off` stops whichever process runs the
shared proxy, the window's or the background one, and says "already off"
when none runs. `proxy status` exits 0 when a proxy runs and 1 when not,
and prints "shell integration: installed (FILES)" or "shell integration:
not installed (`earwig install --shell-only`, no sudo)". `--json` has a
`shell` key. `earwig proxy --status` and `--stop` are the same as
`status` and `off`.

`proxy off` writes a stop request file, `shared-proxy.stop`, next to the
state file; the running proxy checks for it every 200 ms. Nothing is
signalled. Only when the process is verified to be an `earwig proxy`
command and has not answered within 5 s does `off` fall back to SIGTERM.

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
attempt, bytes, request id; the Status column is 200 px wide and shows the full error on hover) with a summary per service and operation
above it that follows the filters. `earwig run` and `earwig stream` print
a second line under each AWS call. `earwig aws FILE` prints the same
summary for an export.

## Profiling and heap

Nothing here runs until you ask: the tools pause the target briefly.
Everything works on your own processes without sudo.

In the window, the Whole program tab has **Capture** (one sampling window, or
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
Sorting, filtering and the Whole program tab work on it; actions on the process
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

Redaction applies to header values, query parameters, the previews of
JSON, XML and form bodies, in-process HTTP and environment values. It does
not apply to log lines, command lines (`argv`, in the Overview, `earwig
list` and exports: a `--password X` stays visible), the paths in
access-log lines, the first bytes shown for undecoded flows, or gRPC
message fields. See
[security.md](security.md#redaction).

## Command reference

Every command takes `--json`. One-shot commands then print one JSON
object; `stream` and `run` print one event per line. A failure exits 1
with `earwig: <message>` on stderr, or `{"error": "<message>"}` with
`--json`.

| Command | Does |
| --- | --- |
| `earwig` or `earwig gui` | open the window (on its own from a terminal; `--foreground` keeps it there) |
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
| `earwig proxy on` / `off` / `status` | the "HTTPS proxy for my shells" toggle |
| `earwig proxy` | run the shared HTTPS proxy in the foreground |
| `earwig proxy ca` | the local CA: path, trust instructions, removal |
| `earwig shell-init zsh\|bash` | print the shell hook (what the rc block runs) |
| `earwig keys [query]` | the window's keys and commands, by task (`--json`, `--tsv`) |
| `earwig config` | the window's settings: `config.toml`'s path, the values in effect, the lines ignored (`--template`) |
| `earwig install` / `uninstall` | set up or remove the shell integration and packet-capture access |

### `earwig list`

```sh
earwig list
earwig list --json | jq '.listeners[] | select(.app.category == "project")'
```

`--json` prints `{"listeners": [...]}`; each entry has `port`, `pid`,
`name`, `command`, `addresses` and `app` (`category`, `title`, `label`,
`runtime`, `project` (the folder name), `package` (the manifest's name,
when there is one), `project_root`, `cwd`, `exe`, `started_ms`).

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

In `--json`, `code.project` has `name` (the folder name) and `package`
(the manifest's name, present only when it differs).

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

Like `earwig`, the window runs on its own when started from a terminal;
`earwig open --foreground session.json` keeps it there.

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
earwig proxy on                    # the toggle: start it in the background
earwig proxy off                   # turn it off, whoever runs it
earwig proxy status [--json]       # exit 0 if on, 1 if off
earwig proxy                       # run the shared proxy in the foreground, stream its traffic
earwig proxy --port 8899 --for 600
earwig proxy --passthrough .apple.com
earwig proxy --status [--json]     # the same as `proxy status`
earwig proxy --stop                # the same as `proxy off`
earwig proxy ca --path
earwig proxy ca --trust-instructions
earwig proxy ca --remove
```

See [HTTPS for your shells](#https-for-your-shells) for what `on`, `off`
and `status` print. Plain `earwig proxy` prints the variables to set for
programs you start yourself. Options: `--port`, `--passthrough`
(repeatable), `--for`, `--reveal-secrets`, `--ca-dir`.

### `earwig shell-init zsh|bash`

```sh
eval "$(earwig shell-init zsh --default-on)"   # what the installed block runs
eval "$(earwig shell-init zsh)"                # by hand: follow only after `earwig-proxy on`
```

Prints the shell code; it changes no file. It defines the prompt hook and
`earwig-proxy on|off|status`. `--default-on` makes a shell follow the
shared proxy without `earwig-proxy on`. That is what the block from
`earwig install` uses; then every command in that shell is decrypted
whenever the proxy runs, which is why it is a toggle you turn on on
purpose.

### `earwig install` and `earwig uninstall`

```sh
earwig install --status
earwig install --dry-run
earwig install                      # shell integration, then packet capture (sudo)
earwig install --shell-only         # only the shell integration: no sudo
earwig install --shell zsh --shell bash
earwig install --dry-run --user alice | sudo sh
earwig uninstall --dry-run
earwig uninstall                    # the shell block first, then the rest
earwig uninstall --shell-only       # only the shell block
```

`install` adds the shell integration first, which needs no sudo, then
runs the privileged packet-capture step. `--shell-only` does only the
first and cannot be combined with `--user`. See
[HTTPS for your shells](#https-for-your-shells) for the block and the
`--dry-run` and `--status` output. The packet-capture step and
`uninstall`'s are the only parts that use `sudo`.

## Where earwig keeps files

earwig's data directory is `~/.klugutils/data/earwig` (`$KLUG_HOME/data/earwig`
when `KLUG_HOME` is set), where every klugutils product keeps its files.
Earwig 0.1.0 used `~/Library/Application Support/earwig`; the first 0.2
earwig that starts moves what is there into the new folder, once, the CA
included (a CA you trusted stays trusted). Anything the new folder already
has stays in the old one untouched, and earwig says so once; the marker
`.moved-from-0.1` in the new folder lists what moved.

| Path | Holds |
| --- | --- |
| `ca/earwig-ca.pem` | the local CA certificate (public) |
| `ca/earwig-ca-key.pem` | the CA private key, mode 0600 |
| `ca/earwig-ca-bundle.pem` | system roots plus the CA |
| `ca/earwig-ca.json` | the CA's name and expiry |
| `shared-proxy.state` | where the running shared proxy is; removed when it stops |
| `shared-proxy.lock` | held while a shared proxy runs |
| `shared-proxy.stop` | a request to stop the shared proxy; read and removed by it, every 200 ms |
| `shared-proxy.log` | the log of the background proxy that `earwig proxy on` starts, mode 0600 |
| `window.log` | what a window started from a terminal writes (it runs on its own), mode 0600; trimmed to its last 256 KiB of whole lines once it passes 1 MiB, at each start and every 5 minutes while the window runs |
| `window.json` | which groups and side-panel tool are folded, the shell proxy toggle (`shell_proxy`) |
| `config.toml` | the window's settings ([Keys, help and Settings](#keys-help-and-settings)), every option a commented line at its default; written at the window's first start |

`$EARWIG_CA_DIR` (or `--ca-dir`) moves the `ca` directory.
`$EARWIG_STATE_DIR` moves the state file, the lock, `window.json`,
`config.toml` and `window.log`.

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
starts the program without them. The window's "Run a command" and
"Restart under earwig" turn them on as the command line does. (The SDK's
default is the opposite: see
[DEVELOPER.md](DEVELOPER.md#in-process-helpers).)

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
with byte counts. Plain-HTTP calls the app makes (Python `urllib`, an
asyncio or `httpx` client) show the same way, as `->` rows. Redaction
applies as on every other path.

Limits:

- **macOS ignores it for some programs**: those under `/usr/bin`, `/bin`
  and `/System` (so `/usr/bin/python3`), setuid programs, and
  hardened-runtime programs without the
  `allow-dyld-environment-variables` entitlement. Programs started
  through `/bin/sh` or `/usr/bin/env` lose the variable too. earwig reads
  the program's code signature, predicts this, and says so in one line.
  A Python started through a shell or `env` gets it back: earwig's
  `sitecustomize` starts the interpreter again once with the library.
- **A build without the interposer shows nothing here.** The library is
  compiled with `clang` when earwig is built. If none was found,
  `earwig caps` says "no requests in-process  this build has no
  interposer: no clang was found when it was built", and the Python agent
  still works.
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

- **Capture** in the Whole program tab samples every thread's Python stack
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
natively. The Whole program tab says so and offers **Restart under earwig**.

### When earwig did not start the app

Traffic, Logs and Profile each say in one line why something is missing
and offer the fix, usually **Restart under earwig**. Traffic also offers
Enable full capture and the tap. The Overview leads with the same lines.
A process another earwig started with its helpers inside (one window's
server opened from a second window, say) is never told "earwig did not
start it": the lines say which earwig did, and that its data shows in
that earwig's session, with no restart offered.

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

## On Linux

earwig builds and runs on Linux (X11; x86_64 and aarch64; the build needs
libpcap: `sudo pacman -S libpcap`, `sudo apt install libpcap-dev`).
`./klug setup earwig` installs it and, at a terminal, sets up packet
capture once with your password (`--no-admin` leaves that out). What
differs from a Mac:

- **Apps and connections** come from `/proc`: each process's command
  line, folder, environment (your own processes only), open files and
  sockets, read in the process's own network namespace. There are no
  byte counts per connection without packet capture (`nettop` is
  macOS's).
- **Packet capture** reads a raw socket. Running as root, earwig opens
  it itself; otherwise it starts the capture helper `earwig install` set
  up (`/usr/local/lib/earwig/earwig-capture`, `cap_net_raw` only, never
  promiscuous), which drops every capability once the interface is open
  and streams packets to earwig over a pipe until earwig goes. The
  loopback interface is `lo`. Updates replace `~/.local/bin/earwig` but
  not the helper, so they never ask for the password again. Without the
  helper, `earwig caps`, the header and the Traffic tab say what is
  missing, in one line, and the rest works.
- **Logs**: files a program has open and the output of programs earwig
  starts. The unified log is macOS's: not available on Linux. Another
  program's terminal is not readable on Linux either: `:restart` runs it
  under earwig.
- **Profiling**: Python (earwig's agent, in programs earwig starts) and
  Node (its inspector). Native sampling, heap snapshots, leaks and
  allocation sites use macOS tools: not available on Linux.
- **In-process capture** (the interposer) is a macOS library: not
  available on Linux. Programs earwig starts are seen through packet
  capture, the tap and the HTTPS proxy.
- **HTTPS proxy**: the same as on a Mac, through environment variables
  for the processes earwig starts and the shells that opted in. earwig
  never changes system trust (`earwig proxy ca --trust-instructions` says
  so, and gives no command on Linux).
- **The window**: `ctrl+,` opens Settings (the gear's tooltip, the help
  and the hint row say so). The title bar is the window manager's, so
  `xx` hides earwig's tab strips only.
