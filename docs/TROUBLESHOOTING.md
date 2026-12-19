# Troubleshooting

"Why don't I see X?" Each answer is a real limit of earwig 0.1.0, with
the way around it. The [user guide](USER_GUIDE.md) has the features;
this page has what goes wrong.

## Where to look first

| Where | What |
| --- | --- |
| `earwig caps` | full or reduced mode, each feature, and the fix for what is missing |
| `earwig info <pid>` | what the process is and where its stdout and stderr go |
| `earwig install --status` | each piece of the capture setup and the next step |
| `earwig proxy status` | whether the shared proxy runs, where, and whether the shell integration is installed |
| `earwig install --shell-only --status` | which rc files hold the shell block |
| the notices | the coloured line in a session's header in the window (the latest notice; hover it for all of them); `notice` events in `earwig stream` |

earwig explains gaps as notices rather than failing: a log source it
could not open, a fallback it took, a host that refused its certificate.
Read them before anything else.

## My request shows as a `socket` row, not as a request

You attached to a running app in reduced mode and sent it a request, say
`curl http://127.0.0.1:8000/health`. Traffic shows a row of kind
`socket` with byte counts and no method, path or response.

That row is a polled connection. Without packet capture earwig sees that
a socket exists and how many bytes crossed it, never the bytes
themselves. Three ways to get the request:

| Do | Get | Cost |
| --- | --- | --- |
| "Tap incoming requests", then send the request to the tap's address instead of the app's port | full request and response, headers and body preview | you must change the URL you call |
| "Restart under earwig" | every request in full, read inside the program and marked `[in-process]`; where macOS keeps earwig's library out of the program, one row per request from its access log instead | the app restarts and leaves its terminal |
| `earwig install`, log out and in | every plaintext request to and from the app, in full | one sudo step |

After a restart, the session says in one line whether in-process capture
works for this program. It does not for programs under `/usr/bin`, `/bin`
and `/System`, for hardened-runtime programs, and (except Python) for
programs started through `/bin/sh` or `/usr/bin/env`; see the
[user guide](USER_GUIDE.md#programs-earwig-starts-seen-from-inside). If
it does not and the app writes no access log either, use the tap or full
capture.

A very short connection may not show at all in reduced mode: sockets are
polled every 500 ms (`--poll-ms`, at least 100) and one that opens and
closes between two polls is missed.

## The Logs tab is empty

`earwig info <pid>` says where the output goes:

```console
  stdout  terminal /dev/ttys012
  note    prints to its terminal; macOS lets no other program read that. `earwig restart 75435` runs it under earwig to see its output.
```

| stdout / stderr go to | earwig can read them | Do |
| --- | --- | --- |
| a terminal | no | restart under earwig |
| a pipe to another program | no | restart under earwig |
| `/dev/null` | no | restart under earwig |
| a file | yes, the file is tailed | nothing |
| earwig (a launched program) | yes | nothing |

macOS gives one program no way to read another's terminal or pipe. This
is not a permission earwig could ask for.

Other causes:

- **The app logs to a file earwig does not recognise as a log.** Only
  files open for writing whose name ends in `.log`, `.out`, `.err`,
  `.jsonl` or `.ndjson`, contains `.log.`, or that sit under a `log/` or
  `logs/` directory are tailed. Databases, lock files and anything under
  `/dev/`, `/System/`, `/usr/lib/`, `/private/var/db/` and
  `/Library/Caches/` are skipped.
- **The lines are old.** A log file found at attach is read from 16 KiB
  before its end. Earlier lines are not loaded.
- **A Python app buffers its output.** earwig sets `PYTHONUNBUFFERED=1`
  on a restart, and on `earwig run` unless you pass `--no-in-process`.
  With that flag, pass `python -u` or set the variable yourself if lines
  arrive late.
- **The unified log is off.** It is followed on its own only when the app
  has no log files and its output goes nowhere earwig can name. Tick the
  checkbox in the Logs tab or pass `--unified-log always`. It carries
  os_log messages, which for most servers is not their output.

## After restart, my app is gone from my terminal

That is what restart does. The terminal shows the app ended; the app now
runs under earwig and stops when you close its tab or quit earwig. Start
it in the terminal again when you are done.

## `earwig restart` refuses

It only restarts your own processes that earwig did not start. It
refuses a shell, a terminal multiplexer, a supervisor in another process
group, another user's process, a system program and earwig itself.
`earwig restart <pid> --dry-run` prints the reason.

A program already running under earwig cannot be restarted this way
("this program already runs under earwig"). Close its tab and run it
again.

## The Profile tab is empty

Profiling is off until you ask, because the tools pause the target
briefly. Press **Capture** for a CPU profile and **Poll heap** for
memory, or run `earwig profile <pid>`.

## The profile shows `_PyEval_EvalFrameDefault`, not my Python functions

You attached to a Python process earwig did not start. It has no agent,
so it is sampled natively and the stacks are the interpreter's C frames.
py-spy would give Python names but needs root on macOS, and earwig never
runs sudo.

Press **Restart under earwig** in the Profile tab, or start the program
with `earwig run -- python app.py`. Then Capture shows Python functions.
If it still does not: the program was started with `--no-in-process`, the
Python is older than 3.8, or it runs with `-I` or `-E` (which ignore
`PYTHONPATH`). See the
[user guide](USER_GUIDE.md#programs-earwig-starts-seen-from-inside).

## `earwig caps` says "this build has no interposer"

```console
no requests in-process  this build has no interposer: no clang was found when it was built
```

The interposer is a C file that `build.rs` compiles with `clang`. When no
clang was found at build time, cargo printed a warning and the build went
ahead without it. Programs earwig starts then show no in-process
requests; the Python agent, the tap, the access log and full capture are
unaffected. Install the Xcode command line tools (`xcode-select
--install`) or point `EARWIG_CLANG` at a clang, and build again.
`EARWIG_CLANG` is checked again whenever it changes. See
[DEVELOPER.md](DEVELOPER.md#in-process-helpers).

## The profile shows V8 and C++ frames for Node

The inspector is not open. Start node with `--inspect`, or run it with
`earwig run --node-inspect -- node app.js`. A note on the profile says
so.

## The profile shows `??? +offset`

The binary has no symbols. Build with debug info and keep the `.dSYM`
next to it. The Overview's Code section says whether symbols and debug
info were found.

## Profiling fails outright

`sample`, `heap`, `vmmap` and `leaks` work on processes you own. They do
not work on hardened or system binaries, or on another user's process.

## No allocation sites, or leaks without stacks

Both need the program to have been started with MallocStackLogging:
`earwig run --malloc-stacks -- <cmd>`, or "Record allocation stacks" in
the restart dialog. It cannot be turned on for a running process, and it
slows the program.

## HTTPS rows show a lock and no contents

Packet capture cannot decrypt TLS. It shows the server name and sizes.
Contents come only from the proxy, and only for a program started with
it: `earwig run --proxy`, "Decrypt HTTPS" in the run box, or the restart
dialog. Attaching never decrypts.

## I used `--proxy` and a host is still not decrypted

- **The program ignores the proxy variables.** Some clients read neither
  `HTTPS_PROXY` nor the CA variables. For Node, earwig sets
  `NODE_USE_ENV_PROXY=1`, which Node 24 and newer act on.
- **The program pins its certificate.** A notice names the host. Pass
  `--proxy-passthrough HOST` to tunnel it untouched.
- **The request went to localhost.** `NO_PROXY` keeps
  `localhost,127.0.0.1,::1` direct.
- **The upstream certificate failed verification.** The app gets a 502
  and a notice names the host. earwig never bypasses this.
- **You are on a corporate network with its own TLS inspection.** The
  CLI has no flag for extra upstream roots; the SDK has
  `ProxyOptions::extra_roots`.

## The toggle is on but my terminal has no proxy

The toggle only reaches shells that have earwig's integration. Check in
order:

1. `earwig proxy status`. It says whether a proxy runs and whether the
   shell integration is installed. If it says "not installed", run
   `earwig install --shell-only` (no sudo), or press **Install shell
   integration** in the window's panel.
2. The terminal was opened before the install. It does not have the
   block yet: run `exec zsh` in it, or open a new terminal.
3. `echo $EARWIG_PROXY_ACTIVE`. It is `1` while the shell follows. The
   shell follows at its next prompt, not in the middle of a command.
   Press Enter.
4. The command is not started from a hooked shell. A program that was
   already running, an app opened from the Finder or Dock, or a launcher
   that ignores your shell does not get the variables.
5. `ZDOTDIR` points somewhere else. The block goes to
   `${ZDOTDIR:-$HOME}/.zshrc`. If `ZDOTDIR` was different when you
   installed, `earwig install --shell-only --status` shows which file has
   the block; run the install again in a shell where `ZDOTDIR` is what
   your terminals use.
6. `earwig-proxy status` in that shell. `earwig-proxy off` opts one shell
   out; `earwig-proxy on` brings it back.
7. The shell is fish. It is not supported.

If the state file is left over from a crash, nothing is set: the shell
checks that the owner pid is alive and that the port answers. Turn the
toggle on again.

## `earwig proxy off` says it asked, but it has not stopped yet

```console
earwig: asked the shared proxy on 127.0.0.1:50321 (pid 4711, window) to stop; it has not yet
```

`off` does not signal anything. It writes a stop request file,
`shared-proxy.stop`, next to the state file, and the running proxy
checks for it every 200 ms. If the proxy has not acted after 5 s:

- It is busy or stuck, or it is an older earwig that does not read the
  file. If it is an `earwig proxy` command, `off` has already tried
  SIGTERM. Stop it yourself with Ctrl-C in its terminal.
- If the window runs it, untick **HTTPS proxy for my shells** there, or
  quit the window.
- Then run `earwig proxy status`. If it says off, a stale state file was
  the only thing left and it has been cleaned up.

## `earwig install` says the markers are broken

The rc file has `# >>> earwig shell integration >>>` without its
`# <<< earwig shell integration <<<` line, or the reverse, or a second
begin line. earwig will not guess which lines are yours, so it changes
nothing and reports the file. Open it, delete the leftover marker lines
and anything between them that earwig added, and run `earwig install
--shell-only` again.

## My `.zshrc` is a symlink

earwig edits the file the link points to and leaves the link in place.
That is the intended behaviour for a dotfiles repository, so the change
shows up in its working tree. If the link is dangling, `earwig install
--shell-only` reports an error and creates nothing; create the target
file first.

## `earwig proxy on` says it is already on

Only one shared proxy runs per user. `earwig proxy status` says who owns
it: the window, an `earwig proxy` command or the background proxy that
`earwig proxy on` started. `earwig proxy off` turns off whichever it is.
A state file left by a crash is ignored and replaced by the next start. If
`proxy on` fails to start the proxy, read `shared-proxy.log` in the state
directory (`~/Library/Application Support/earwig`, or `$EARWIG_STATE_DIR`).

## The tap shows nothing

- You are still calling the app's own port. Only requests sent to the
  tap's address are seen.
- The app serves HTTPS. The tap is plain TCP and does not terminate TLS.
- The app listens on several ports and the tap picked the lowest. Use
  `--tap-to PORT`.
- The session has ended. The tap stops with it.

## `earwig caps` still says reduced mode after `earwig install`

Log out and back in. Your login session picked up its groups before you
were added to `access_bpf`. `earwig install --status` shows which piece
is missing:

```console
$ earwig install --status
installed; alice is in access_bpf, but this login session does not have the group yet
  yes group access_bpf exists
  yes alice is a member
  no  this login session has the group
  ...
next: log out and back in (or restart), then check `earwig caps`
```

If the `earwig` binary was built without the `pcap` feature, it is
always in reduced mode. The default build has it.

## Connections have an IP and no name

In reduced mode names come from reverse DNS only, which often gives a
CDN or cloud hostname rather than the name your app asked for, or
nothing. Full mode names connections from the DNS answers, TLS SNI and
`Host` headers it sees. AWS addresses without a hostname are labelled
from a snapshot of AWS's published IP ranges built into the binary; the
snapshot ages until it is refreshed
([DEVELOPER.md](DEVELOPER.md#refreshing-the-aws-ip-ranges)).

## The AWS tab is missing, or calls say "encrypted"

The tab appears once the session has an AWS call. AWS SDKs use HTTPS, so
without the proxy earwig sees only the host name: the call is listed with
its service and region and marked encrypted. Start the app with
`earwig run --proxy` to get operations, resources and errors.

## An HTTP/2 row says headers were "not decodable"

Capture joined the connection after it started, so the HPACK compression
state is unknown. earwig counts the fields it cannot decode rather than
guessing, until the connection resets its table. Start the capture before
the connection opens to avoid it.

## A column is missing from a table

In a narrow window low-priority columns hide to fit (byte counts, service,
protocol; never Request and Status, or Operation and Status in AWS). The
toolbar says **Columns (N hidden)**. Open it to see the hidden ones,
listed as "<Title> (hidden to fit)", and turn any back on; the table then
scrolls sideways. Widening the window brings them back by itself. The
Traffic **Summary** column is also hidden until some row has a summary.

## There is no Pause or Follow button

A recorded session (reopened from an export, or one that ended) has no
Pause and no Follow; Clear works. Selecting a row in a live table turns
Follow off so the row stays in view; deselecting turns it back on.

## A body is cut off

Body previews keep the first 16 KiB of each request and response. The
details say when a body was cut. gRPC keeps the first 16 messages each
way, 16 KiB of each. There is no option to raise these.

## A gRPC message has field numbers and no names

earwig has no `.proto` files. It shows the wire format: field numbers,
wire types and values. Whether a length-delimited field is a string,
bytes or a nested message is a guess.

## A process is missing from the left panel

The panel lists processes that **listen on a TCP port**. A client-only
program is not there: start it with "Run a command" or `earwig run`.
Another user's processes are listed without a command line, and most of
their details cannot be read.

## Rows disappeared

Each session keeps at most 10 000 connections, 20 000 flows and 50 000
log lines; the oldest are dropped first. "Clear" only hides rows; "Show
cleared" brings them back.

## The window closed and my session is gone

earwig keeps no history. Export before closing (the Export button, or
`--export FILE` on the command line).

## Nothing works on Linux or Windows

macOS is the only supported platform. Elsewhere earwig builds against a
stub that reports no listeners and no process details.
