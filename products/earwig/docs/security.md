# Security

What earwig reads, what it changes on the machine, what it keeps, every
way data leaves it, and what it never does. Update this page in the same
commit as any change that adds a row.

earwig is 0.1.0 and unreleased. It has had no outside review. The
sections [Not verified](#not-verified) and [Known gaps](#known-gaps) say
where the guarantees below stop.

## Threat model

earwig is a tool you point at **your own processes on your own Mac**. It
is built on these assumptions:

- You are entitled to see everything the watched process does. earwig
  does not try to hide a process's data from the person running earwig.
- Other local users, and other programs running as you, are not trusted
  with what earwig collects: credentials in traffic, the CA key, exports.
- Bytes from the network, from log files and from tool output are
  hostile input. Every parser is bounded and returns an error instead of
  panicking.
- The proxy is a deliberate man-in-the-middle of a program you chose. It
  must never weaken TLS for anything else, and never weaken the
  verification of the real server.

Out of scope: defending against root, against a compromised account
(anything running as you can already read what earwig can), and against
someone you hand an export to.

## Dependencies

There is no `cargo audit` gate yet and no advisory allow-list. Adding one
is open work before a release.

Dependencies of note:

| Crate | Why | Notes |
| --- | --- | --- |
| `pcap` (feature `pcap`) | packet capture | links the system libpcap, the one C library |
| `rustls` 0.23 (feature `proxy`) | TLS both sides of the proxy | *ring* provider. No post-quantum key exchange; the alternative provider needs a C and cmake build |
| `rcgen` (feature `proxy`) | the local CA and leaf certificates | *ring* |
| `rustls-native-certs`, `webpki-roots` (feature `proxy`) | upstream trust roots | |
| `httparse` | HTTP/1.x heads | |
| `libproc`, `netstat2`, `libc` | process and socket information | |
| `flate2` | gzip gRPC messages | pure Rust backend, output capped at 64 KiB |
| `eframe`, `egui` 0.36 | the window | |

HTTP/2, HPACK, gRPC framing, protobuf, DNS, TLS ClientHello parsing, TCP
reassembly and the WebSocket client are written in this repository, not
taken from crates. That keeps the dependency tree small and puts the
burden of correctness on the tests here.

`earwig-core` with default features links neither libpcap nor any TLS
code, and builds no C. Its feature `interpose`, off by default in
`earwig-core` and on in the `earwig` crate, compiles a C file from this
repository with the system `clang`; with no clang the build warns and
leaves the interposer out.

## What earwig reads

All without privileges, and only for a process you picked.

| Reads | How | When |
| --- | --- | --- |
| which processes listen on TCP ports | netstat2 / libproc, `lsof` as fallback | the left panel, `earwig list` |
| a process's command line, **environment**, working directory, parent, children, open files, resource figures | libproc, `sysctl(KERN_PROCARGS2)` | Overview, `earwig info`, restart |
| its sockets and byte counts | `/usr/bin/nettop`, libproc | every poll |
| log files it has open, and stdout/stderr redirected to files | `open(2)`, read-only | Logs |
| the macOS unified log for the process | `/usr/bin/log stream --process` | only when turned on or when nothing else exists |
| its stacks and heap | `/usr/bin/sample`, `heap`, `vmmap`, `leaks`, `malloc_history` | only on request |
| its project: marker files, `.git` | the file system; `git status` | Overview |
| its project's `pyproject.toml`, `uv.lock` and `package.json` (and its workspace members'): the names of packages built from a folder | the file system, each a regular file under 512 KB, at most 64 members and 200 names; for a Python path source, the entries of its folder and its `src/` (names only, nothing in them read); nothing else in the folder, never `.env` | a Traffic row's This call pane |
| packets on `lo0` and the default interface | libpcap | full mode only |

Things to know about that list:

- **Packet capture sees every process's packets**, not only the watched
  one's. earwig attributes each connection to a process and discards
  what is not the watched process tree's before reassembly. The packets
  still pass through earwig's memory. In full mode earwig could read any
  plaintext traffic on the machine; it is written to keep only the
  watched process's.
- **The profiling tools pause the target** briefly while they read it.
- **The environment is read, but only its variable names are kept.**
  Values are read again on request ("Show values", `earwig info --env`)
  and never stored in an event or an export.
- **earwig runs two things on the watched program's behalf**, to fill in
  the Overview: the interpreter's own executable with `--version` (Python
  when the virtualenv does not record it, Node, Ruby, Deno, Bun; 2 s
  limit), and `git --no-optional-locks status --porcelain
  --untracked-files=no` in the project directory with
  `GIT_OPTIONAL_LOCKS=0` and `GIT_TERMINAL_PROMPT=0`. Both run as you.
  Attaching to a process whose executable or repository you do not trust
  therefore runs that executable's `--version` and git in that
  repository.
- Other users' processes are listed when macOS shows them, without their
  arguments or environment. earwig does not try to get around that.

## What earwig changes

| Change | When | Undo |
| --- | --- | --- |
| stops and restarts a process | "Restart under earwig", `earwig restart`, after confirmation | start it again where it was |
| starts a program | `earwig run`, "Run a command", `:run` (in the folder shown; nothing is written there) | it stops with the session |
| runs your login shell once, to read its environment | "Run a command" when earwig was not started from a terminal (`$SHELL -l -i -c 'env -0'`, its own session, stdin `/dev/null`, at most 3 s, then its process group is killed); `EARWIG_LOGIN_SHELL=` turns it off | nothing kept: the values stay in memory (let go after a day unused), never written or logged |
| sets environment variables **of a program it starts** | in-process helpers (`DYLD_INSERT_LIBRARIES`, `PYTHONPATH`, `PYTHONUNBUFFERED`, `EARWIG_*`), proxy, `--malloc-stacks`, `--node-inspect` | per process; nothing to undo |
| loads a library and a Python module **into a program it starts** | `earwig run`, `earwig restart`, "Run a command" and the restart dialog; `--no-in-process` turns it off. The SDK's default is off | restart the program without earwig |
| files under `~/.klugutils/data/earwig` | proxy, shared proxy (state, lock, stop request, background log), window | delete the directory |
| a marked block in `${ZDOTDIR:-$HOME}/.zshrc` (and `~/.bashrc` if it exists) | `earwig install`, `earwig install --shell-only`, the window's **Install shell integration** | `earwig uninstall --shell-only`, **Remove** in the window |
| a background `earwig proxy` process | `earwig proxy on`, the window's toggle | `earwig proxy off`, untick, quit the window |
| the BPF group, a boot script, a launchd job | `earwig install` only | `earwig uninstall` |

earwig does not attach a debugger to, inject code into, or load a
library into a process that is **already running**. It does load two
helpers into programs it **starts**, when `earwig run`, `restart` or the
window ask for it (the SDK does so only if the embedder opts in); see
[In-process helpers](#in-process-helpers).

Restart only acts on processes you own that earwig did not start. It
refuses a shell, a terminal multiplexer, a supervisor in another process
group, another user's process, a system program and earwig itself. It
sends SIGTERM, then SIGKILL after 8 s.

## The privileged install

`earwig install` is the only path that runs anything as root. Read the
script first: `earwig install --dry-run` prints exactly what will run.

What it changes:

| Change | Detail |
| --- | --- |
| group `access_bpf` | created if missing (the same group Wireshark's ChmodBPF uses); a marker file records that earwig created it |
| your membership of that group | added; recorded in a bookkeeping file |
| `/Library/Application Support/earwig/` | `root:wheel`, 0755 |
| `/Library/Application Support/earwig/ChmodBPF` | a boot script, `root:wheel`, 0755 |
| `/Library/LaunchDaemons/local.earwig.ChmodBPF.plist` | `root:wheel`, 0644, `RunAtLoad` |
| `/dev/bpf*` | group `access_bpf`, group **read** (`chmod g+r`), now and at every boot |

Consequences you should weigh:

- **Any process running as a member of `access_bpf` can capture packets
  on this machine**, not only earwig. That is the same trade Wireshark's
  ChmodBPF makes.
- The group gets read access only. Sending raw packets still needs root.
  Wireshark's default is read-write; earwig's is narrower.
- The boot script runs as root at every boot. It contains no input from
  the network or from the user except the fixed group name. The user
  name passed to `--user` is validated before it reaches the script.
- If Wireshark's ChmodBPF is already installed, earwig reuses the group
  and its own job is redundant but harmless.

How it runs:

- `earwig install` runs `/usr/bin/sudo -- /bin/sh -c <script>`. sudo asks
  for your password; earwig never sees it.
- "Enable full capture" in the window runs the same script through
  macOS's own prompt (`/usr/bin/osascript`, `do shell script ... with
  administrator privileges`). The script is passed as an argument to the
  AppleScript handler, not spliced into AppleScript source. The dialog
  shows the script before you confirm. Cancel changes nothing.
- An administrator can run it for you:
  `earwig install --dry-run --user <you> | sudo sh`.

How to undo it: `earwig uninstall` (`--dry-run` prints the script). It
boots out and removes the launchd job, removes the memberships earwig
added, and deletes `/Library/Application Support/earwig`. Unless
Wireshark's ChmodBPF is installed, it also deletes the group if earwig
created it and puts `/dev/bpf*` back to group `wheel` without group
access. With Wireshark's ChmodBPF present it leaves the group and the
devices alone.

`earwig install --status` reports each piece without privileges.

## The local CA

The proxy needs a certificate authority that the launched program trusts.

| | |
| --- | --- |
| Where | `~/.klugutils/data/earwig/ca/` (`$EARWIG_CA_DIR` or `--ca-dir` moves it) |
| Directory mode | 0700 |
| `earwig-ca-key.pem` | the private key, 0600, created with `O_EXCL`; tightened to 0600 on load if found looser |
| `earwig-ca.pem` | the certificate, 0644 (public) |
| `earwig-ca-bundle.pem` | system roots plus the CA |
| `earwig-ca.json` | name and expiry |
| Created | on first use of the proxy, never before |
| Validity | 2 years; replaced when fewer than 30 days remain |
| Constraints | `CA:TRUE`, path length 0; key usage certificate signing, CRL signing, digital signature |
| Leaf certificates | one per host, 30 days, server authentication only, **in memory only**, at most 1 024 cached |

Guarantees:

- **earwig never adds the CA to a keychain or a trust store.** It never
  runs `security` and never runs `sudo` for the CA. Only a program that
  earwig starts with the CA variables, or a shell you opted in, trusts
  it.
- **The private key is never printed, logged, put in an event or written
  to an export.** Events and exports carry the certificate's and the
  bundle's paths.
- `earwig proxy ca --trust-instructions` **prints** the commands to trust
  the CA for your account and to remove that trust. It does not run them.
  If you do trust it: while it is trusted, anything that can read the key
  can impersonate any site to your account. Remove the trust when done.
- `earwig proxy ca --remove` deletes the four files. A new CA is created
  on next use. It does not touch a trust store: if you trusted the CA
  yourself, remove that trust yourself.

The key is protected by file permissions only. It is not in the
Keychain and not encrypted at rest. Anything running as you can read it.
That matters only for programs that trust the CA, which by default is
only what you start through the proxy.

## Proxy scope

- **Loopback only.** The proxy binds `127.0.0.1`. It drops a connection
  whose peer is not loopback, and refuses to connect to itself.
- **Other local users can reach a loopback port.** The proxy has no
  authentication. Another user on the machine who finds the port can send
  requests through it, and those requests appear in your session. Stop
  the proxy when you are done; it stops with its session.
- **Upstream is always verified.** The proxy opens its own TLS connection
  to the real server and validates it against the system roots (plus any
  `ProxyOptions::extra_roots`). There is no flag to skip this. A failure
  is a 502 to the app and a notice.
- **Per-process environment only.** `earwig run --proxy` sets the proxy
  and CA variables in the launched program's environment. Nothing
  system-wide changes: no network proxy setting, no `launchctl setenv`,
  no dotfile (the proxy itself edits none; the optional shell block is
  described under [The shared proxy and shells](#the-shared-proxy-and-shells)).
- **A running process cannot be redirected.** Attaching never decrypts.
- **Pinned hosts are not broken.** A client that refuses the certificate
  is reported; `--proxy-passthrough` tunnels the host without decrypting.
- At most 256 client connections at once.

### The shared proxy and shells

- **The one dotfile edit.** `earwig install` (or `--shell-only`, or
  **Install shell integration** in the window) appends one marked block
  to `${ZDOTDIR:-$HOME}/.zshrc`, and to `~/.bashrc` when it exists. It
  needs no sudo. The block is an empty line, a begin marker, three comment
  lines, one line that sources `shell-init.zsh` (or `.bash`) from
  earwig's folder if earwig is found (the absolute path, quoted, when it
  is not on `PATH`), the file is a regular readable file and its first
  line is earwig's header, and an end marker. That file holds `earwig
  shell-init zsh --default-on`'s code, written by the same install (mode
  0600, in earwig's folder, made 0700); a shell start runs only
  builtins, never earwig. Nothing else in the file is read
  for any purpose but finding the markers, and nothing else is changed.
  The write goes to a temporary file in the same directory and is renamed
  over the original, so a crash leaves either file whole; the file's mode
  is kept (a new file is 0644). A symlinked rc file is edited at its
  target and stays a link. Broken markers and a dangling link are
  errors, and the file is left untouched. Removal takes out exactly the
  block and the newline before it, byte for byte.
- **Following is the default once installed.** The block uses
  `--default-on`: while the shared proxy runs, every command in every
  hooked shell is decrypted (git, aws, package managers). The toggle is
  how you control that: nothing is decrypted while it is off. The help
  text warns about `--default-on`. `earwig-proxy off` opts one shell out.
- **Turning it on starts a process.** `earwig proxy on` starts
  `earwig proxy --background`, detached, with its log in
  `shared-proxy.log` in the state directory, mode 0600. The log holds
  the proxy's own output and is overwritten at each start. The proxy stays up until it is
  turned off, the machine restarts or it is killed.
- **The stop request.** `earwig proxy off` writes `shared-proxy.stop`
  (`pid=` and `started_ms=` of the proxy it means) in the state
  directory, 0600 in the 0700 directory, and the running proxy checks it
  every 200 ms. A request that names another pid or start time is
  ignored. Anyone who can write in that directory can already stop the
  proxy by deleting the state file or killing it as the same user, so the
  file adds no new power.
- The state file `shared-proxy.state` is 0600 in a 0700 directory,
  written atomically, removed when the proxy stops. An exclusive `flock`
  on `shared-proxy.lock` keeps it to one per user.
- **The shell never sources or `eval`s the state file.** It reads it with
  builtins and validates every value before exporting anything: the
  address must be a loopback `IP:port`; the CA paths must be absolute,
  exist, and contain only plain characters; the file must be owned by you
  and not be a symlink; the owner pid must be alive; and once per new
  proxy the port must accept a connection. Otherwise nothing is exported.
- **The hook reads data only.** At each prompt it reads the state file
  with builtins (no process is started), and the same validation applies:
  it never evaluates or sources the file.
- When the proxy stops, the shell restores each variable exactly: unset,
  empty or set, exported or not. A variable you changed in the meantime
  is left as you set it.
- `earwig proxy off` (and `--stop`) signals nothing in the normal case.
  Only when the stop request was not honoured within 5 s, and the pid is
  verified to be an `earwig proxy` command, does it send SIGTERM.

## The tap

A plain TCP relay on `127.0.0.1` to the app's own port. No TLS, no
authentication, at most 256 connections. Like the proxy, another local
user can connect to it, which gives them nothing they could not get from
the app's own loopback port. It stops with the session.

## Redaction

On by default. Applied in the decoder, before a flow is stored, streamed,
shown or exported, for capture, the proxy, the tap and in-process
capture alike.

| Where | What is redacted |
| --- | --- |
| headers and trailers | `Authorization`, `Proxy-Authorization`, `Cookie`, `Set-Cookie`, `X-Amz-Security-Token`, `X-Api-Key`, `Api-Key`, `X-Auth-Token`, `X-Access-Token`, `X-Goog-Api-Key`, `X-Vault-Token`, `Private-Token`, `X-CSRF-Token`, `X-XSRF-Token`, `Ocp-Apim-Subscription-Key`, `X-Functions-Key`; any header whose name contains `token`, `secret`, `password`, `passwd`, `apikey`, `api-key`, `api_key`, `credential`, `signature` or `session` |
| query strings | parameters whose name contains one of those words, or is a session id |
| body previews | values of JSON keys, XML elements and form fields with such names |
| environment values (on request) | variables with such names; passwords inside URLs |

A redacted value keeps what helps debugging: the scheme and the length
(`Bearer [redacted, 143 chars]`), cookie names, a SigV4 credential scope
and signed header names. Session keys are matched exactly (`session`,
`sessionId`, `session_key`, `sid`, `PHPSESSID`); `sessionUpdate` or
`session_count` are data.

`--reveal-secrets` (`SessionOptions::reveal_secrets`) turns it off for a
session. It is fixed at start and there is no switch for it in the
window.

**Redaction is best-effort and name-based.** It does not cover:

- **log lines.** Whatever the app logs is shown and exported as logged;
- **command lines.** A secret passed as an argument appears in the
  Overview, in `started` and `overview` events, and in exports;
- **request paths taken from access logs**, which are log lines;
- **the first 256 bytes of a non-HTTP flow** (a database protocol's
  startup packet, for example);
- **gRPC message fields.** Metadata headers are redacted; protobuf field
  values are not;
- **body values under a key that does not look like a credential**, and
  bodies that are not JSON, XML or a form;
- **anything past the 16 KiB preview**, which is not kept at all.

## What an export can contain

An export is everything the session stored, in one unencrypted JSON
file, written wherever you say with your default file permissions. Treat
it like a log bundle from production.

It can hold:

- the process's full command line, working directory, user name, parent
  and project path;
- every stored log line, unredacted;
- request and response headers (credentials redacted by default) and up
  to 16 KiB of each body. Response bodies routinely contain data that is
  not a credential and is still sensitive: an AWS account id and ARN in
  an STS `GetCallerIdentity` response, user records, prompts and
  completions sent to a model;
- AWS request ids, resource names (tables, buckets and keys, queues,
  roles, secrets' names), regions;
- remote hosts and IP addresses, and the hostnames your machine resolved;
- function names and source paths from profiles;
- environment variable **names** (never values);
- the CA certificate's path (never the key).

With `--reveal-secrets`, credentials are in it too.

earwig keeps no session history of its own. Nothing is written unless
you export.

## Data at rest

| Path | Holds | Mode |
| --- | --- | --- |
| `~/.klugutils/data/earwig/ca/` | the local CA (above) | 0700; key 0600 |
| `.../shared-proxy.state` | proxy address, owner pid, CA paths, start time | 0600, removed on stop |
| `.../shared-proxy.lock` | empty; held while a shared proxy runs | 0600 |
| `.../shared-proxy.stop` | a request to stop the shared proxy (pid, start time); removed by it | 0600 |
| `.../shared-proxy.log` | the background proxy's output (`earwig proxy on`) | 0600 |
| `.../window.json` | which side-panel groups and tool are folded, whether the shell proxy toggle is on | |
| `.../projects.json` | the folders "Run a command" started programs in and their last five commands each, with leading `NAME=value` words, except a secret-named one's (TOKEN, SECRET, PASSWORD, `*_KEY`, …: its name only); a line with a secret-looking argument is not kept; 20 folders, unused for 90 days forgotten | 0600 |
| `.../config.toml` | the window's settings (bars, theme, time format, project names, redaction, poll interval, profile length, shell proxy at start); no secrets | the umask's |
| `${ZDOTDIR:-$HOME}/.zshrc`, `~/.bashrc` | the shell integration block, after install | the file's own mode |
| `.../helpers/<version>-<hash>/` | the interposer library and the Python agent, written on first launch | 0700 |
| `$TMPDIR/earwig-<pid>-.../` | one session's unix sockets | 0700, removed with the session |
| `/Library/Application Support/earwig/` | the boot script and install bookkeeping (after `earwig install`) | root-owned |
| exports | wherever you write them | your umask |

Sessions live in memory and are gone when the tab closes.

## Egress

earwig has no telemetry, no update check and no account. It fetches
nothing at runtime: the AWS IP ranges are compiled in.

Every connection earwig itself opens:

| To | Why | When |
| --- | --- | --- |
| your DNS resolver | **reverse DNS** of remote addresses the watched process talks to | every session with connections |
| the real server of a proxied request | relaying the launched program's own request | proxy only |
| `127.0.0.1`, the app's port | the tap's relay; checking whether a local port accepts connections | tap, restart |
| `127.0.0.1`, the Node inspector | CPU profile and JS heap; only ports the target process itself listens on | Node profiling |
| `127.0.0.1`, the shared proxy's port | checking that the proxy is up | shared proxy status |

Reverse DNS is the one that leaves the machine unprompted: watching a
process tells your resolver which addresses that process connects to.
There is no option to turn it off other than `--no-connections`.

Programs earwig runs, all by absolute path: `nettop`, `lsof`, `log`,
`sample`, `heap`, `vmmap`, `leaks`, `malloc_history`, `osascript`,
`sudo` (install only), `git`, and the watched interpreter's `--version`.

## What earwig never does

- runs as root to watch an app, or asks for a password itself;
- runs `sudo` outside the packet-capture step of `earwig install` and
  `earwig uninstall` (`--shell-only` never does);
- adds a certificate to a keychain or trust store, or runs `security`;
- changes a system-wide proxy or network setting;
- edits any dotfile other than the marked block in your zsh and bash rc
  files, and only when you install the shell integration;
- skips verification of an upstream TLS server;
- listens on anything but `127.0.0.1`;
- injects into, or attaches a debugger to, a process that is already
  running (programs it starts are different: see
  [In-process helpers](#in-process-helpers));
- stores or exports environment values or the CA private key;
- sends data anywhere on its own: no telemetry, no update check;
- stops a process it did not start without showing the plan and asking
  first (`--yes` on the command line is your answer in advance; the SDK's
  `restart` leaves the asking to the embedding app).

## Not verified

No one has run these for real and recorded it in this repository. The
statements above about them describe what the code and the generated
scripts say, checked by tests that do not execute them as root.

- `earwig install` and `earwig uninstall` executed as root, and the
  resulting permissions on `/dev/bpf*`;
- the "Enable full capture" administrator prompt;
- behaviour alongside Wireshark's ChmodBPF;
- that capture in full mode keeps only the watched process's traffic on
  a real interface. The attribution logic is tested with replayed
  capture files.

See [TESTING.md](TESTING.md#not-verified-on-a-real-machine).

## Known gaps

- No dependency audit gate.
- The CA key is protected by file mode only.
- The proxy and the tap have no authentication against other local
  users.
- Redaction is name-based and does not cover log lines, command lines
  (`argv`), access-log paths, the first bytes of undecoded flows or gRPC
  message fields.
- Exports are plaintext.
- Reverse DNS cannot be turned off on its own.
- The Overview runs the watched interpreter's `--version` and `git
  status` in its project.
- The binaries are not code-signed or notarised; there is no installer.
- In-process helpers are on for every program `earwig run`, `restart`
  and the window start. An embedding app gets them only by opting in
  (`InProcessOptions::ON`); the SDK default is off.

## In-process helpers

These docs were first written against commit `55bd8ac`. Commit `6a67d1d`
added this while they were being written. This section was checked
against `6a67d1d` by reading the source and by one real run with the state
directory pointed at a scratch folder.

For a program **earwig starts** (`earwig run`, "Run a command", "Restart
under earwig"), earwig loads code into it. The command line and the
window do this by default; `--no-in-process` turns it off. For an
embedder, `SessionOptions::in_process` is off unless it sets
`InProcessOptions::ON`. Attached
processes are never touched.

| | The interposer | The Python agent |
| --- | --- | --- |
| What | a C library, `libearwig_interpose.dylib`, embedded in the earwig binary | `sitecustomize.py` and `earwig_agent.py`, embedded in the earwig binary |
| Loaded by | `DYLD_INSERT_LIBRARIES` in the program's environment | earwig's directory first on `PYTHONPATH` |
| Runs in | the program and every child that inherits the environment and that macOS lets load it | every Python (3.8+) process that inherits the environment |
| Reads | the bytes the program reads and writes on its TCP sockets | Python stacks of all threads (`sys._current_frames`); `tracemalloc` data on request |
| Sends to | earwig, over a unix datagram socket | earwig, over a unix stream socket |
| Keeps | HTTP-looking connections in full (decoded, redacted, previews capped as elsewhere); the first message each way of anything else | function names, file paths and line numbers; allocation sites and sizes; a step's label: a string or number from an argument named `node_id`, `step`, `task`, `tool`, `stage` or `node` (or the names `profile_step_labels` gives) in the app's own code, cut at 80 characters, never from a secret-looking name. No other variable values |

What to weigh:

- **It is code injection into your own program.** The library wraps
  `accept`, `connect`, `read`, `write`, `send`, `recv` and their
  variants, `close`, `dup2` and `sendfile`. A bug in it is a bug in your
  program while it runs under earwig. Do not run production traffic this
  way.
- **macOS decides where it loads.** It is ignored for programs under
  `/usr/bin`, `/bin` and `/System`, setuid programs, and hardened-runtime
  programs without the `allow-dyld-environment-variables` entitlement.
  earwig does not work around that, with one exception: for a Python
  started through a launcher that dropped the variable (`/bin/sh`,
  `/usr/bin/env`), earwig's `sitecustomize` re-executes the interpreter
  once with the variable restored, before the program's code runs.
- **Children inherit it.** Anything the program starts gets the same
  environment, so their sockets are copied too.
- **TLS is not broken.** The library sees TLS records, not plaintext.
- **Plaintext protocols are seen.** A non-HTTP connection's first message
  each way is kept (256 bytes): a database startup packet can carry a
  user name. This is the same gap as in [Redaction](#redaction).
- **The sockets are private.** They live in a fresh directory, mode 0700,
  under the temporary directory, one per session, removed when the
  session ends. The helper files live in
  `<state dir>/helpers/<version>-<hash>/`, directory mode 0700 (the files
  themselves are 0755 and 0644). Another local user cannot reach either.
  Anything running as you can.
- **The agent takes three requests** from earwig (`profile`, `heap`,
  `heap_stop`) as JSON. It does not evaluate code sent to it.
- **Both go inert when earwig is gone**, by the module's own
  documentation. Not tested here.
- Python writes `__pycache__` beside the agent files in the helpers
  directory.

Not verified: the claim that the interposer never blocks the program and
is fork- and re-entrancy-safe (stated in the README and the C source;
tested only through the `in_process` integration tests), and the
overhead figures in the README.
