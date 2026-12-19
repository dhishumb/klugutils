# kludge-dap — DAP integration (editor debugger)

Hand-rolled DAP client. Same `Content-Length:` framing as LSP, but
JSON-RPC-style messages with a `type:` discriminator. No upstream
DAP crate dependency. Manager + per-session actor mirror the shape
of `kludge-lsp`.

The editor opens a DAP session via `DapManager::start(launch)` and
holds the returned `DapSession` plus an mpsc receiver for adapter
events.

**A session lives exactly as long as its holders (8.15).** The
manager's `current()` slot is a weak sender: dropping the last
`DapSession` closes the actor's command channel, and the actor then
sends `disconnect` (`terminateDebuggee` only for a launch) and ends.
Whatever ends the actor (`terminate()`, a dropped handle, the
adapter's EOF), its epilogue shuts the write half of every connection
(500 ms caps), aborts their reader tasks (they own the read halves)
and kills a spawned adapter: no socket outlives it. debugpy's
`--listen` adapter holds the program's port while a client is
connected, so a socket left open kept the port (rehearsal D1). Tests:
`direct_attach_tests::{dropping_an_attached_session_disconnects_and_closes_the_socket,
terminated_then_terminate_closes_the_socket}` (a real listening peer
that never closes its side and reports EOF).

## Adapter discovery

`manager::adapter_spawn(&LaunchConfig)` maps the user-facing
`adapter` string from `[[launch]]` entries to the spawn invocation
(`AdapterSpawn { program, args, note }`; a launch's own
`adapter_command` / `adapter_args` win). `note` (where debugpy was
found) goes to the trace log's `session start | ... debugpy=<note>`
line. Bundled adapters:

- `lldb-dap` → `lldb-dap` (Rust / C / C++) — resolved via
  `find_macos_dev_tool` which tries `which` → `xcrun -f` →
  `/Library/Developer/CommandLineTools/usr/bin/` →
  `/Applications/Xcode.app/...` so it works without manual `$PATH`
  surgery.
- `codelldb` → `codelldb --port 0` (Rust / C / C++; vsix install,
  rust-friendly formatters)
- `delve` → `dlv dap` (Go, TCP transport)
- `debugpy` → `<py> -m debugpy.adapter`, or `<py>
  <libs>/debugpy/adapter` for VS Code's bundled copy (Python).
  `find_debugpy(home, env_override, launch_python, path_python)` is
  pure over its inputs; first hit wins, each probed with `python -c
  "import debugpy"`: 1. `$KLUDGE_DEBUGPY_PYTHON`; 2.
  `~/.kludge/dap/python/bin/python`; 3.
  `~/.local/pipx/venvs/debugpy/bin/python`; 4.
  `~/.local/share/uv/tools/debugpy/bin/python`; 5. the launch's own
  interpreter (`[launch.extra] python`, the launch.json import's
  project venv); 6. the newest `ms-python.debugpy-*/bundled/libs`
  (versions compared numerically; a `-pre-release` or extra segment is
  fine) under `~/.vscode`, `~/.vscode-insiders`, `~/.vscode-server`,
  `~/.cursor`, `~/.vscode-oss` (`/extensions`), run with the launch's
  interpreter, else `python3` from `$PATH` (probed with
  `PYTHONPATH=<libs>`). The extension's copy runs **by path**, as VS
  Code runs it - no `PYTHONPATH` on the adapter, since debugpy's
  launcher copies its env into the debuggee and the bundled `packaging`
  would shadow the project's. `$PATH` / `$KLUDGE_DEBUGPY_PYTHON` are the
  session's (`extra_env` over the process env). None found: the
  sentinel program `debugpy (not installed)` ENOENTs on spawn (not a
  bare `debugpy`: debugpy 1.8 installs a `debugpy` console script, its
  server CLI), so the actor's missing-adapter branch posts the install
  hint (uv / pipx / venv lines plus the VS Code extension) and
  `AdapterMissing`; `install_command("debugpy", path)` picks `uv tool
  install debugpy` when `uv` is on `path`, else `pipx install debugpy`,
  else `sh -c "python3 -m venv ~/.kludge/dap/python && ... -m pip
  install debugpy"` - each lands where steps 2-4 look, so the editor's
  retry finds it. `debugpy_note(launch)` is the line `kludge debug
  vscode` prints (`# debugpy: <where>` / `not found - F5 installs it
  with uv`). Tests: `debugpy_tests`.
- `js-debug` → `node <vscode-js-debug>/src/dapDebugServer.js 0`
  (JS / TS / Node; TCP transport, auto-installed via `curl + tar`
  from Microsoft's GitHub releases on first launch)

## Config

The `debug` config document (`kludge config edit debug`; was
`~/.kludge/debug.toml` before v3.8). `DebugConfig::parse(text)` parses
it; `DEFAULT_DEBUG_TOML` is the built-in, all-comments default;
`DebugConfig::override_path()` is `$KLUDGE_DEBUG_CONFIG` (tests /
isolated daemons). The trace file is the document's `trace_path`, else
the path the binary's `main` installed (`set_default_trace_path`:
`~/.kludge/dap.log`); a test binary installs none, so a `DapManager` on
the default document keeps its trace in memory only (8.2: App and editor
tests used to append `kludge-dap manager init` to the real `dap.log`;
guard `config::default_trace_tests`). A reload swaps a live manager's launches via
`DapManager::set_config`; `config()` returns a snapshot, so a running
session is unaffected. `[[launch]]` entries with `name` /
`adapter` / `request` / `program` / `args` / `cwd` / `env` /
`pre_launch`, plus a nested `[launch.extra]` table whose keys flow
through verbatim to the DAP launch request's arguments (e.g. codelldb's
`sourceMap`, debugpy's `stopOnEntry`, an attach's `connect`).

**`request`** (`LaunchConfig::request: LaunchRequest`, `launch` |
`attach`, lowercase; `#[serde(default, skip_serializing_if =
"LaunchRequest::is_launch")]`, so a launch entry serializes as before)
is the DAP request the session starts with: `launch_args` writes it in
`"request"`, the actor's bootstrap (`next_after_initialize`) and
`DapCommand::Launch` send `request.command()`. The rest of the body is
built as for a launch (adapters ignore what does not apply). `program`
is `#[serde(default)]` (an attach has none; empty is left out of the
request). **Stopping an attach must not kill the program**: `run_actor`
keeps `attach` (the bootstrap config's kind, not a js-debug child's
reverse-request) and passes it to `handle_command`, whose
`DapCommand::Terminate` sends `disconnect { terminateDebuggee: !attach
}` - `false` for an attach (VS Code's default), `true` for a launch.
`pre_launch` runs for both. `DEFAULT_DEBUG_TOML` carries a commented
debugpy attach example (`connect = { host, port }`). Tests:
`config::tests::the_attach_example_parses_and_launch_is_not_written`,
`launch_env_tests::attach_request_is_sent_as_attach`.

**A debugpy attach connects directly (8.0).** `python -m debugpy --listen
<port>` runs debugpy's adapter inside the program, listening for the
client - the port is a DAP server (VS Code connects to it; debugpy's
`clients.py`: "If connect is specified, this is attach-by-socket in which
the server has spawned the adapter via debugpy.listen()"). Spawning a
second `debugpy.adapter` and passing it `connect` would wait for a server
connection that never comes. So `direct_connect_addr(launch)` - a
`debugpy` attach, no `adapter_command`, `[launch.extra] connect` with a
`port` (`host` default `127.0.0.1`) - makes `DapManager::start` connect
to that address and run the actor over the socket with no adapter process
(`AdapterIo::child` is `Option<Child>`). Nothing listening:
`DapEvent::ConnectFailed("dap: connect <addr>: <err>")` (a protocol-view
line only; the editor's own launch puts it on the status line and the
console) then `Terminated`. `LaunchConfig::attach_to_port(name, node,
port, cwd)` builds a debug set's attach: debugpy as above, node a
js-debug `pwa-node` attach on `127.0.0.1:<port>`. Tests:
`direct_attach_tests` (the address rule, a fake listener answering
`initialize` / `attach`, a closed port, `attach_to_port`).

**The program's output on an attach.** `attach_to_port`'s debugpy attach
carries `redirectOutput: true`. Observed with debugpy 1.8.22: without it
debugpy sends only `telemetry` `output` events, none of the program's.
With it, pydevd wraps `sys.stdout` / `sys.stderr` in an `IORedirector`,
which writes to the original stream and also sends `output` events
(`stdout` / `stderr`), so the launcher's pipe loses nothing. A
reattach doubles nothing: the wrapper stays installed across a
`disconnect` and is not added twice. A logging handler built before the
attach holds the original stream object and is not redirected. A
handler built after it is, so an attach made before the program sets up
logging gets its logs too. js-debug's `pwa-node` attach needs no
setting: `console.log` arrives as `stdout`, `console.error` as
`stderr`; `process.stdout.write` does not arrive, since js-debug sees
the inspector, not the pipe. **Never probe a `debugpy --listen` port
with a bare connect:** a connect-and-close before the real client
leaves debugpy unable to answer the next attach (observed: no events at
all). Issei checks the port with `lsof` for that reason. Live tests
(`live_attach_tests`, `#[ignore]`d; `KLUDGE_LIVE_PYTHON=<python with
debugpy>`, `KLUG_HOME=<root holding data/kludge/dap/js-debug>`; without
them they print `skipped`):
`live_debugpy_attach_streams_the_programs_output`,
`live_node_attach_streams_console_calls`.

**The connection closing is an event (8.0).** The reader sends `(id,
None)` after its last message (same channel, so it comes after them);
the bootstrap connection's (id 0) ends the actor with
`DapEvent::Disconnected` (its last event, `terminated` or not) - an
adapter that died, or an attached program that restarted. The editor
treats it as `Terminated` while its session is live; a debug set waits
and reattaches. A refused `initialize` / `launch` / `attach` also sends
`DapEvent::StartFailed(line)` after its console line (debugpy refuses a
second client: `Server[pid=..] is already being debugged.`); the session
stays up as before, a debug set marks the app `failed`.
`DapManager::sibling()` is a second manager on the same
runtime and config with its own trace ring and session slot (one per
debug-set app).

`pre_launch` is a shell command run via `sh -c` in the launch's
`cwd` before the adapter spawns — e.g. `cargo build --package
${cargoPackageName}` for Rust templates. Non-zero exit aborts the
launch with the command's stdout/stderr surfaced as Output events.
A variable whose value holds a shell character (`` ` $ ; | & < > ( ) \
" ' `` or a newline: a crafted file or package name) makes `expand`
replace the command with one that prints `pre_launch refused: ${name}
expands to a value with a shell character` and fails (7.0;
`substitute_for_shell`, test `launch_vars_expand_substitutes_pre_launch`).

**The trace masks env values (7.0).** `log_outbound` / `log_inbound`
write every `env` object of a message (the `launch` request's child
env, js-debug's `startDebugging` configuration) with its values as
`********`, keys kept (`logged_body`), so the profile's `[env]` part
never reaches `dap.log` or the protocol view; the file is created
`0600` (`env_values_never_reach_the_trace`).

**The session's child env.** `LaunchConfig::extra_env` (`#[serde(skip)]`
- never read from the `debug` document) is the launching session's
`SessionCtx::child_env` (its active profile's `env` part); the editor
sets it on the resolved config before `DapManager::start`, so the
install-and-retry path (`dap_last_launch`) keeps it. The adapter process
(`server::spawn_adapter(.., env)`) and `pre_launch` get it through
`server::apply_env` (a value overrides, an empty value unsets); the
`launch` request's `env` (`launch_args`) gets its non-empty values with
the launch config's own `env` on top (more specific, wins a conflict).
Tests: `launch_env_tests`.

Available variables for substitution:
`${file}` `${fileDirname}` `${fileBasename}`
`${fileBasenameNoExtension}` `${fileExtname}` (with the dot)
`${relativeFile}` `${relativeFileDirname}` (against
`workspaceFolder`; `.` for a file at the root) `${workspaceFolder}`
`${workspaceFolderBasename}` `${cargoPackageName}`
`${cargoPackageDir}`. The cargo ones walk up from the file's dir
looking for the closest `Cargo.toml` with `[package].name`. Any other
`${..}` (`${lineNumber}`, `${selectedText}`, `${input:x}`) stays
verbatim. An empty `program` is left out of the `launch` request
(debugpy's `module`, js-debug's `runtimeExecutable` launches).

## launch.json import (`vscode`)

`vscode::import_launch_json(root)` reads `<root>/.vscode/launch.json`
(JSONC: comments and trailing commas stripped in-crate, string-aware;
a parse error names its line) and `convert`s each configuration to a
`LaunchConfig` with `source = LaunchSource::VsCode` (`#[serde(skip)]`;
only the picker reads it). `Ok(None)` without the file. `merge(document,
imported)` is the picker's list: the `debug` document's entries, then
the imported ones whose name no entry has (a duplicate goes to
`skipped`: "same name as a [[launch]] entry"). The editor's `F5` and
`kludge debug vscode [dir]` (kludge-core `debug_cmd`) both run it.

| VS Code `type` | adapter |
| --- | --- |
| `debugpy`, `python` | `debugpy` |
| `node`, `pwa-node`, `node-terminal` | `js-debug` (the request's `type` set to `pwa-node` / `node-terminal`: js-debug picks its launcher by it) |
| `go` | `delve` |
| `lldb` (CodeLLDB) | `codelldb` |
| `lldb-dap`, `lldb-vscode`, `cppdbg`, `cppvsdbg` | `lldb-dap` |

**Attach** configurations convert with `request = Attach` (the same
type table); debugpy gets no `program` default (`${file}` is launch
only), nor delve (`${fileDirname}`); `connect`, `listen`, `processId`,
`port`, `pathMappings`, `justMyCode` pass through `extra`. `kludge
debug vscode` prints `request = "attach"` on them (and no `program`).

**Skipped**, each with a reason the picker's `?` shows: an attach whose
`processId` / `pid` is a `${command:...pick...}` (`${command:pickProcess}`,
`PickProcess`, ...: "pickProcess is not supported; set processId to a
pid" - kludge has no process list), a `request` other than `launch` /
`attach`, any other type (`chrome`, `msedge`, ...: "has no kludge
adapter"), every `compounds` entry, and a name a document entry already
has.

**Mapped**: `name`, `program`, `args` (a string is split on
whitespace), `cwd`, `env` (values stringified, `null` dropped),
`envFile` (`kludge_profiles::parse_dotenv`, relative to the root,
merged *under* `env`; a missing file is silent), `console:
integratedTerminal | externalTerminal` -> `internalConsole` (kludge
answers `runInTerminal` with `success: false`; CodeLLDB's `terminal:
integrated | external` -> `console` likewise), this platform's
`osx` / `linux` / `windows` block over the base. `preLaunchTask` /
`postDebugTask` are not run (tasks.json); `presentation` /
`internalConsoleOptions` dropped. Every other key passes through
`extra` verbatim (JSON -> TOML, `null` dropped) - what VS Code sends.
Per type: debugpy `program` defaults to `${file}` unless `module` /
`code`; js-debug `cwd` defaults to the root; delve `mode: auto` ->
`debug`, `program` defaults to `${fileDirname}`, `dlvFlags` dropped;
CodeLLDB `cargo.args` -> `pre_launch = "cargo <args>"` and, with
`build` / `test` and no `program`,
`${cargoPackageDir}/target/debug/${cargoPackageName}`; `cppdbg`
`environment: [{name, value}]` -> `env`, `stopAtEntry` ->
`stopOnEntry`, `MIMode` / `miDebuggerPath` / `miDebuggerArgs` /
`setupCommands` / `externalConsole` dropped. What a conversion lost is
in `Imported::notes` (printed by `kludge debug vscode`, not shown by
the picker).

**Python interpreter** (the request's `python`; the adapter process
is `find_debugpy`'s, above), set when the config has none or has
`${command:python.interpreterPath}`, first found wins: `python` /
`pythonPath` in the config; `.vscode/settings.json`
`python.defaultInterpreterPath` (JSONC, `${workspaceFolder}`
expanded, relative paths under the root); `$VIRTUAL_ENV/bin/python`;
`<root>/.venv/bin/python`; `<root>/venv/bin/python`;
`<root>/.python-version` -> `$PYENV_ROOT` (or `~/.pyenv`)
`/versions/<v>/bin/python`; else unset (debugpy's own interpreter).

**Import-time variables**: `${workspaceFolder}` (and
`${workspaceFolder:x}`) / `${cwd}` -> the root (not the session cwd),
`${workspaceFolderBasename}`, `${userHome}`, `${env:NAME}` (the
editor reads the session's child env over the process env; unset ->
empty), `${pathSeparator}` / `${/}` -> `/`,
`${command:python.interpreterPath}`. The per-file ones stay for
`LaunchVars` at launch; `${input:x}` is never resolved.

Tests: `vscode::tests` (JSONC, the venv order, each type, skips,
merge, variables, the file read, `attach_configs_convert`), `config::tests::relative_file_and_ext_variables`,
`launch_env_tests::launch_args_omits_an_empty_program`.

## Lifecycle

initialize → launch (or attach: the config's `request`) → wait for
`initialized` event → flush every persisted breakpoint via
`setBreakpoints` → send `configurationDone` → program runs. The editor reacts to `Stopped`
events by capturing `thread_id` for step ops and (when the adapter
doesn't embed source/line in the event) requesting a `stackTrace`
to find where to seek the active buffer.

**`Stopped` fields and `exceptionInfo`.** `DapEvent::Stopped` carries
the `stopped` event's `description` / `text` (empty strings are
`None`); the editor shows an exception stop's text in the panel title
and the Output. The actor keeps the `initialize` response's
`supportsExceptionInfoRequest` in `ActorState::supports_exception_info`
(per connection, so a js-debug child has its own); on an exception
`stopped` event it sends `exceptionInfo { threadId }` once
(`request_exception_info`, after the `Stopped` went out; awaited on a
spawned task like every request) and forwards the answer as
`DapEvent::ExceptionInfo { id, description, stack }` (`stack` is
`details.stackTrace` verbatim; no event when the request fails).
`DapSession::pause()` sends `pause` (threadId 1, as `continue` does).
`DapTrace::log_error` writes `!! error  ` lines - errors kludge shows
the user (a failed evaluation, an exception's text). Tests:
`exception_info_tests`.

**The program's output in the trace (5.0.1).** Every `DapEvent::Output`
goes out through `emit_output` (kludge's own messages: pre_launch,
spawn / initialize / connect failures, rejected reverse requests, the
install hint - a whole line) or `emit_output_as(.., whole: false)` (the
adapter's `output` event), which also call `DapTrace::log_output(category,
text)`: one `.. <category>` line per output line, the prefix padded /
cut to `TRACE_PREFIX_COLS` (10: `.. stdout `, `.. stderr `, `..
console`, `.. importa`). Adapters forward the program's pipe in chunks
that cut lines anywhere, and Python's `print` writes the text and its
`\n` apart, so a piece without a newline waits per category for the
rest of its line; output of another category logs it first, `terminated`
/ `exited` log everything (`flush_partial_output(ZERO)`), and the editor
logs what waited 150 ms before each read (a prompt). `log_value` writes
`!! value  ` (a REPL answer). The in-memory ring is 4000 lines
(`IN_MEMORY_RING_CAPACITY`). The editor's console view reads these lines
(`kludge-tab-editor/src/dap_console.rs`). Tests:
`trace::tests::output_lines_are_whole_and_prefixed`,
`a_partial_line_waits_then_flushes`,
`exception_info_tests::output_events_are_logged_to_the_trace`.

**Trace prefixes.** `>>` sent, `<<` received, `!! stderr` the adapter
process's stderr, `!! note` a run note the editor's console shows
(`log_note`: launched, stopped, `> expr`, `= expr -> value`, exited,
terminated - all from the editor), `!! debug` housekeeping only the
protocol view shows (`log_debug`: every line the manager writes -
`kludge-dap manager init`, `session start | ...`, `initialize sent`,
`tcp: ...`, handshake failures - and the editor's breakpoint flush),
`!! error`, `!! value`, `.. <category>`. Every prefix is 10 columns.

**The `\r` progress line (5.1).** The trace stays append-only; the
console replaces. A piece logged before its newline came (by
`flush_partial_output`, or because another category's output arrived)
gets the prefix's tenth column `+` (`.. stdout+`, `.. consol+`:
`output_prefix(category, mark)`); `Pending::open` remembers the
categories whose last line was such an open line. Output of the
category that next begins with `\r` (not a CRLF) gets `<` on its first
line instead (`.. stdout<`): "replaces the previous line of this
category" - the rest of it, if any, is ordinary lines. `open` is kept
across a session's end (the run notes sit between two sessions'
console rows, so the console's same-kind check never replaces across
them). Tests: `trace::tests::a_carriage_return_after_an_open_line_replaces_it`
and the 5.0.x tests with `+` on their partial lines.

A start that fails without an `output` event still reaches the console:
the two silent TCP failures and a refused `initialize` / `launch` /
`attach` (`start_failure_line`: `dap: launch failed: <message>`) go out
through `emit_output` as stderr lines as well.

**Colours (5.0.2, `ansi.rs`).** `clean_output(text)` keeps **SGR
sequences only** (`ESC [ <digits ; :> m`) and drops every other CSI /
OSC / two-byte sequence and control character (`\n` / `\t` stay); `\r`
not before a newline starts the line over, and the colour in force there
is put back (`ESC[0m` + the style). `AnsiStyle { fg, bg, bold, dim,
italic, underline, reverse }` / `AnsiColor::{Named(0..15), Index,
Rgb}`; `apply(params)` (`0` / empty reset, `1 2 3 4 7`, `22 23 24 27`,
`30-37 90-97 40-47 100-107 39 49`, `38;5;n` / `48;5;n`, `38;2;r;g;b` /
`48;2;r;g;b`, unknown ignored), `to_sgr()` (compact, empty for the
default). `sgr_segments(line) -> (plain, Vec<(start, end, AnsiStyle)>)`
(non-default styles, adjacent equal ones merged; every escape removed)
is what the editor paints from; `plain_output` is the status line's
(no colours). `DapTrace::log_output` cleans the whole text and
`carry_lines` prepends the style a line inherits (from the line before,
or the category's last output: `Pending::styles`, next to the waiting
pieces under one lock; forgotten at `flush_partial_output(ZERO)`, i.e.
when the session ends), so every trace line stands alone. The ring
keeps the SGR bytes; since 7.1 the file is plain text (escapes
stripped), each line stamped with the full UTC date and time
(`[<kludge_log::stamp>] <prefix> <body>`) and written under the log
writers' lock, so the server's retention trim keeps the last hour of
`dap.log` (`!! error` records a day; test
`trace::tests::the_file_is_stamped_and_plain`). No ratatui here: the editor
maps `AnsiStyle`. Tests: `ansi::tests`, `trace::tests::
escapes_and_carriage_returns_are_cleaned`, `a_colour_carries_across_lines`,
`a_colour_carries_across_events_of_one_category`,
`exception_info_tests::a_refused_start_gets_a_console_line`.

**Capabilities, `setVariable`, `evaluateName`.** Right after
`DapEvent::ExceptionFilters` the actor sends `DapEvent::Capabilities {
set_variable }` - the `initialize` response's `supportsSetVariable`
(per connection, like the filters: a js-debug child sends its own).
`DapSession::set_variable(container, name, value)` ->
`DapCommand::SetVariable` -> `setVariable { variablesReference, name,
value }`, answered as a `Variable` (`parse_set_variable`: the response's
`value` / `type` / `variablesReference`, the name kept) or the
adapter's message. `Variable::evaluate_name` is the `variables`
answer's `evaluateName` (empty is `None`) - what the editor's `a`
watches.

**A request may give up (8.21).** `DapSession::set_request_timeout(Some(d))`
(a shared `Arc<AtomicU64>`, read by `bridge` for every request; the
manager's own slot carries it too) answers a request with no reply in
`d` with `Err(NO_ANSWER)` ("dap: no answer in time (the program is
frozen by the other debugger)") - the session stays up. `None` waits
for ever, as before. The editor sets 3 s on an app's debugpy while
lldb-dap has the process stopped (debugpy gets requests and answers
none - no disconnect - until the process runs again; seen in the
container proof) and clears it on continue or detach. **More events**:
`DapEvent::Process { pid }` (debugpy's `process` event:
`systemProcessId`, the interpreter), `BreakpointChanged` (a `breakpoint`
event: a pending `.rs` breakpoint verified once the extension loads)
and `Module { name, path, symbols }` (`symbolStatus`). **`connect://host:port`**
as any adapter's program connects to an adapter already listening
(`direct_connect_addr`; `lldb-dap --connection listen://...`). Test:
`direct_attach_tests::connect_scheme_native_events_and_a_request_timeout`.

**`EndGate`** (8.21): two sessions of one program end in order. A
process lldb-dap holds stopped cannot read debugpy's `disconnect`, so the
native session `signals_end(gate)` and the Python one `waits_for(gate)`:
the gate goes live -> ending (the native session's `terminate`, or its
last handle dropped) -> ended (lldb-dap answered its `disconnect`, which
resumes and detaches the process, and exited or was killed). An ending
Python session waits for it (at most `GOODBYE_WAIT` + 1 s) before its
own goodbye; a gate nobody is ending holds nothing up. `is_ended()` is
public: the editor's project stop sends Issei's SIGTERM only once every
native gate has ended (or after `NATIVE_LET_GO`, kludge-tab-editor).

## Native: the Rust inside a Python app (`native.rs`, 8.21)

Pure but for `NativeHost` (the machine: `RealHost` runs `/usr/bin` /
`/usr/sbin` tools by full path, stdin null, and reads `/proc`; tests
inject their own). `NativeConfig` is the `debug` document's `[native]`
(`mode` auto|off, `install` auto|ask|off, `adapter`; serde defaults,
commented in `DEFAULT_DEBUG_TOML`). `find_adapter`: the configured one
(a path, a name on `PATH` or `connect://`; missing -> `Err` line) ->
`lldb-dap` on `PATH` -> `xcrun -f lldb-dap` only when
`developer_dir()` (`xcode-select -p`) is `Some` (without the CLT
`/usr/bin/xcrun` offers them in a window) -> Homebrew `opt/lldb/bin`,
`bin`, `opt/llvm/bin` under brew's own prefix, `/opt/homebrew`,
`/usr/local`, `/home/linuxbrew/.linuxbrew`, `~/.linuxbrew` (the CLT /
Xcode files `usr/bin/lldb-dap` are looked at before `xcrun`) ->
`lldb-vscode` ->
`lldb-dap-N` / `lldb-vscode-N` on `PATH`, highest first. **Homebrew's
formula is `lldb`** (`BREW_FORMULA`): llvm 23's bottle no longer holds
lldb-dap (keg-only `opt/lldb/bin` on macOS, linked on Linux); there is
no lldb-dap crate. `permission(host, pid) -> Result<(), Blocked>`:
macOS `DevToolsSecurity -status` (no answer is `DeveloperModeUnknown`,
refused), groups `admin` / `_developer`, a protected interpreter
(`/usr/bin`, `/bin`, `/sbin`, `/usr/sbin`, `/usr/libexec`, `/System`,
`/Library/Developer/CommandLineTools`, Xcode's `Contents/Developer`); Linux `ptrace_scope` 0 (or no Yama), 1 / 2 only with `CAP_SYS_PTRACE`, 3
never; any other OS `Unsupported`. Each
`Blocked` has one `line()` naming the fix and a `word()` for JSON.
`check(cfg, host, pid, failed) -> Verdict` - permission first, then the
adapter, then `install_plan` (brew found -> `WillInstall` /
`AskInstall` / remembered `InstallFailed`; none -> `NotInstalled` with
the by-hand line). `InstallRun::start` runs `brew_install_argv`
(`install lldb`, `HOMEBREW_NO_AUTO_UPDATE=1`,
`HOMEBREW_NO_INSTALL_CLEANUP=1`, `NONINTERACTIVE=1`, stdin null,
`process_group(0)`), streams lines (`InstallMsg::Line`) and ends with
`Done(Result)`; `cancel` is SIGTERM to the group, then SIGKILL.
`attach_config(name, adapter, pid, cwd)` is the `attach` `LaunchConfig`
(`pid`; codelldb also `sourceLanguages = ["rust"]`). rustc's LLDB
formatters go in lldb-dap's `initCommands` (CodeLLDB loads its own and
gets none): `Host::rustc_sysroot(cwd)` runs `rustc --print sysroot` in
the app's folder (so a `rust-toolchain.toml` picks the toolchain;
`SYSROOT_WAIT` 5 s, stdin null, `RUSTUP_AUTO_INSTALL=0` so a missing
toolchain downloads nothing; `None` when rustc is absent or fails -
nothing added, nothing said), then `rust_formatter_commands`: `command script import
"<sysroot>/lib/rustlib/etc/lldb_lookup.py"` and `command source -s 0
".../lldb_commands"` when both files are there, the way `rust-lldb`
does. Proven in the container (lldb 23, rustc 1.100): a `String` local
reads `"tick-3"`, a `Vec<i64>` its items; lldb still logs `no plugin
for the language rust`, which changes nothing. `is_native_source` (`.rs .c .cc .cpp .cxx .h .hh
.hpp .m .mm`), `no_symbols_line`, `module_has_symbols`. Tests:
`native_tests.rs` (17: the order, no xcrun without a developer dir, the
brew prefixes, each `Blocked`, the verdicts, the install's argv / env, a
stand-in brew streaming / failing / cancelled - its group killed).

## Run without the debugger (`run.rs`)

The editor's picker `r` (VS Code's "Run Without Debugging").
`run_command(&LaunchConfig) -> Result<RunSpec, String>` (pure but for
debugpy's interpreter probe; `run_command_with` takes that lookup for
tests) maps an entry to `RunSpec { program, args, cwd, env, pre_launch
}`; `cwd` and `pre_launch` pass through. `env` = `extra_env` (the
session's child env) then the entry's `env` sorted by key (later wins;
an empty value unsets, `server::apply_env`).

| adapter | command |
| --- | --- |
| request `attach` | `Err("an attach has nothing to run")` |
| `debugpy` | `<python> <program> args` / `-m <module> args` / `-c <code>`; `<python>` = `[launch.extra] python` (a relative path with `/` joined onto `cwd`, `launch_python_in_cwd`, as `find_debugpy_for`), else debugpy's adapter interpreter (`debugpy_python_for`), else `python3` on the session `PATH`, else `python3`. `PYTHONUNBUFFERED=1` unless the entry or the session env names it. Nothing -> `Err("nothing to run: no program, module or code")` |
| `js-debug` | `extra.command` (node-terminal) -> `sh -c <command>`; else `runtimeExecutable` (or `node`) with `runtimeArgs + [program] + args`; none of program / runtimeExecutable / runtimeArgs -> Err |
| `delve` | `mode = "exec"`: `<program> args`; `"test"`: `go test <program> [-args args]`; else `go run <program> args`; no program -> Err |
| `lldb-dap`, `lldb-vscode`, `codelldb`, anything else (an `adapter_command` too) | `<program> args`; no program -> `Err("nothing to run: no program")` |

`DapManager::run(launch) -> Result<(RunHandle, Receiver<DapEvent>),
String>` (`run_command`'s Err as is) spawns a task on the manager's
runtime and never touches the session slot (`start` / `current` are
unaffected). The task: `pre_launch` through `run_pre_launch` (the helper
the actor's launch uses too: `sh -c`, in cwd, the spec's env, output as
Output events; a failure -> `pre_launch failed (exit N); aborting run`
on stderr, then `Terminated`); `run: $ <command>` (`RunSpec::display`:
an argument with whitespace or a quote, or an empty one, single-quoted)
and `run: in <cwd>` on stdout; the program spawned with stdin
`/dev/null`, piped stdout / stderr, `kill_on_drop`, in a session of its
own (`setsid`, as the adapters); a spawn error -> `run: spawn <program>:
<err>` on stderr, then `Terminated`. Both pipes are read concurrently,
line by line (`read_until`, lossy UTF-8, a last line without its newline
too, a trailing `\r` dropped), each line `Output { category: "stdout" |
"stderr", text: line + "\n" }` through `emit_output` (so the trace, and
the editor's console, have it). On exit (pipes drained, at most 2 s
after it for a grandchild that kept them): `run: exited <code> in
<N.N>s` (`run: killed in <N.N>s` without a code) on stdout, then
`Exited(code)` (`-1` when killed). Only `Output`, `Terminated` and
`Exited` are sent. `RunHandle::kill()` (Send + Clone; dropping the last
handle does the same) SIGKILLs the process group and `start_kill`s the
child; `Exited` still arrives. Tests: `run::tests` (every arm, the
interpreter order, `PYTHONUNBUFFERED`, the env order, a script on both
pipes exiting 3, a failed `pre_launch`, a missing program, a killed
`sleep 30`).

## vscode-js-debug parent / child sessions

vscode-js-debug uses a multi-session model: the initial TCP
connection is a "parent" that bootstraps, then sends a
`startDebugging` reverse-request asking us to open a *second* DAP
connection per actual debuggee (the Node process). kludge handles
this by:

1. Responding `{success: true}` on the parent writer.
2. Opening a fresh TCP connection to the same listen address.
3. Spawning a reader for the child feeding the existing inbox.
A child whose connection closes is let go at once (the memory rule):
parked, it is removed and its write half shut; active, it is let go
when it would be parked (the next child, or another session's stop).
Before, each closed child's writer and state stayed parked for the
session's life. Test: `direct_attach_tests::
a_closed_child_connection_is_let_go_while_the_session_runs`.

4. Swapping the actor's writer to the child (parent writer is
   RETAINED in `retained_writers`, not dropped — dropping it
   half-closes the parent socket which vscode-js-debug treats as a
   disconnect, evicting the pending-target entry before the child's
   `launch` can find it).
5. Resetting seq / pending / handshake; sending initialize → then
   the request type from the reverse-request (`launch` or `attach`)
   with the supplied `configuration` (carrying `__pendingTargetId`).

The editor's existing Initialized → setBreakpoints →
configurationDone flow then runs against the child.

v1 supports a single active child. Multi-target Node flows
(worker threads, multiple browser sessions) would need
per-session state in the actor.

## Reverse-requests

`runInTerminal` and other unknown reverse-requests respond
`{success: false}` instead of silently dropping, so adapters
don't hang waiting for an answer they'll never get.

## Breakpoint persistence

KV table `editor/breakpoints`, one JSON-encoded `Vec<u32>`
(1-based line numbers) per file path key. Loaded once on
`EditorTab::new`; rewritten on every toggle.

## Known gaps (Phase 5c)

- Visual gutter dots / execution-line marker (edtui owns the
  line-number area — needs overlay surgery).
- Stack / variables / watch sidebar.
- Mid-debug auto-open of files not yet in the buffer list.
- Modeline state indicator.

## Example config

```toml
# the `debug` document
[[launch]]
name       = "rust: current file"
adapter    = "lldb-dap"
pre_launch = "cargo build --package ${cargoPackageName} 2>&1"
program    = "${cargoPackageDir}/target/debug/${cargoPackageName}"
cwd        = "${cargoPackageDir}"

[launch.extra]
stopOnEntry = false
```
