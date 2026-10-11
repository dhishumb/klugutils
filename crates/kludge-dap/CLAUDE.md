# kludge-dap — DAP integration (editor debugger)

Hand-rolled DAP client. Same `Content-Length:` framing as LSP, but
JSON-RPC-style messages with a `type:` discriminator. No upstream
DAP crate dependency. Manager + per-session actor mirror the shape
of `kludge-lsp`.

The editor opens a DAP session via `DapManager::start(launch)` and
holds the returned `DapSession` plus an mpsc receiver for adapter
events.

## Adapter discovery

`manager::adapter_program` maps the user-facing `adapter` string
from `[[launch]]` entries to the binary spawn invocation. Bundled
adapters:

- `lldb-dap` → `lldb-dap` (Rust / C / C++) — resolved via
  `find_macos_dev_tool` which tries `which` → `xcrun -f` →
  `/Library/Developer/CommandLineTools/usr/bin/` →
  `/Applications/Xcode.app/...` so it works without manual `$PATH`
  surgery.
- `codelldb` → `codelldb --port 0` (Rust / C / C++; vsix install,
  rust-friendly formatters)
- `delve` → `dlv dap` (Go, TCP transport)
- `debugpy` → `<global-py> -m debugpy.adapter` (Python; resolved
  via `find_debugpy_python` — kludge-managed venv → pipx → uv-tool —
  to avoid per-project pyenv friction)
- `js-debug` → `node <vscode-js-debug>/src/dapDebugServer.js 0`
  (JS / TS / Node; TCP transport, auto-installed via `curl + tar`
  from Microsoft's GitHub releases on first launch)

## Config

The `debug` config document (`kludge config edit debug`; was
`~/.kludge/debug.toml` before v3.8). `DebugConfig::parse(text)` parses
it; `DEFAULT_DEBUG_TOML` is the built-in, all-comments default;
`DebugConfig::override_path()` is `$KLUDGE_DEBUG_CONFIG` (tests /
isolated daemons). A reload swaps a live manager's launches via
`DapManager::set_config`; `config()` returns a snapshot, so a running
session is unaffected. `[[launch]]` entries with `name` /
`adapter` / `program` / `args` / `cwd` / `env` / `pre_launch`, plus
a nested `[launch.extra]` table whose keys flow through verbatim
to the DAP launch request's arguments (e.g. codelldb's `sourceMap`,
debugpy's `stopOnEntry`).

`pre_launch` is a shell command run via `sh -c` in the launch's
`cwd` before the adapter spawns — e.g. `cargo build --package
${cargoPackageName}` for Rust templates. Non-zero exit aborts the
launch with the command's stdout/stderr surfaced as Output events.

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

**Skipped**, each with a reason the picker's `?` shows: `request:
"attach"` (the actor sends `launch` only), any other type (`chrome`,
`msedge`, ...: "has no kludge adapter"), every `compounds` entry, and a
name a document entry already has.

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
stays on `find_debugpy_python`), set when the config has none or has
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
merge, variables, the file read), `config::tests::relative_file_and_ext_variables`,
`launch_env_tests::launch_args_omits_an_empty_program`.

## Lifecycle

initialize → launch → wait for `initialized` event → flush every
persisted breakpoint via `setBreakpoints` → send
`configurationDone` → program runs. The editor reacts to `Stopped`
events by capturing `thread_id` for step ops and (when the adapter
doesn't embed source/line in the event) requesting a `stackTrace`
to find where to seek the active buffer.

## vscode-js-debug parent / child sessions

vscode-js-debug uses a multi-session model: the initial TCP
connection is a "parent" that bootstraps, then sends a
`startDebugging` reverse-request asking us to open a *second* DAP
connection per actual debuggee (the Node process). kludge handles
this by:

1. Responding `{success: true}` on the parent writer.
2. Opening a fresh TCP connection to the same listen address.
3. Spawning a reader for the child feeding the existing inbox.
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
