# The launch picker reads `.vscode/launch.json`

Owner report (2026-10-11): "When launching debug we offer some default
options. Can we build something that looks at the `.vscode` folder and
appends that to the current options, so the transition is fluid and
seamless. Keep in mind for Python how it accounts for venv, similar
with Node and other languages we support."

## Today

`F5` (`dap_launch_or_continue`, `crates/kludge-tab-editor/src/lib.rs:5485`)
lists the `[[launch]]` entries of the `debug` config document
(`DapManager::config().launch`) in `DapPickerState`; with none it
errors "no [[launch]] entries". A VS Code user arriving with a project
that already has `.vscode/launch.json` gets nothing from it.

## Design

### `kludge_dap::vscode` - a pure converter plus one file read

New module `crates/kludge-dap/src/vscode.rs`:

```rust
pub struct Imported {
    pub configs: Vec<LaunchConfig>,
    /// `(name, why)` for every configuration left out.
    pub skipped: Vec<(String, String)>,
}
/// `<root>/.vscode/launch.json` converted to kludge launch configs.
/// `Ok(None)` when there is no such file; `Err` names a parse error
/// with its line.
pub fn import_launch_json(root: &Path) -> Result<Option<Imported>, String>;
/// The pure half: the file's text (JSONC) + the root + the `settings.json`
/// text, if any.
pub fn convert(text: &str, root: &Path, settings: Option<&str>, env: &dyn Fn(&str) -> Option<String>) -> Result<Imported, String>;
```

- **JSONC.** `launch.json` allows `//` and `/* */` comments and trailing
  commas. A small string-aware stripper in the module (`fn jsonc_to_json`)
  feeds `serde_json`; no new dependency. A parse error reports the
  line.
- **Shape.** `{ "version", "configurations": [...], "compounds": [...] ,
  "inputs": [...] }`. `compounds` are skipped (one entry in `skipped`:
  "compound: start its parts one by one"). `inputs` are not resolved:
  a `${input:x}` stays verbatim (kludge shows it as an unresolved
  placeholder at launch).
- **Only `request: "launch"`.** kludge's actor sends `launch` only
  (`manager.rs:1229`), so an `attach` configuration goes to `skipped`
  with "attach is not supported yet; use a launch configuration".
- **Type -> adapter** (`fn adapter_for(type) -> Option<&str>`):
  `debugpy` / `python` -> `debugpy`; `node` / `pwa-node` / `node-terminal`
  -> `js-debug`; `go` -> `delve`; `lldb` (CodeLLDB) -> `codelldb`;
  `lldb-dap` / `lldb-vscode` -> `lldb-dap`; `cppdbg` / `cppvsdbg` ->
  `lldb-dap`. `chrome` / `msedge` / `pwa-chrome` / `pwa-msedge` and
  anything else: skipped, "type `x` has no kludge adapter" (list the
  five in the message).
- **Common keys**: `name`, `program`, `args` (array of strings; a
  single string is split on whitespace), `cwd`, `env` (object of
  strings; non-string values stringified), `envFile` (read relative to
  the root with `kludge_profiles`' `.env` parser - `EnvProfile`'s
  `parse` of the file's text, lines `KEY=value`, quotes and `export `
  prefixes handled - merged **under** `env`, so `env` wins),
  `preLaunchTask` -> `skipped`-style note on the config itself? No:
  tasks live in `tasks.json`; set nothing and add the name to a
  `notes` string the picker does not show; `console` -> kludge answers
  `runInTerminal` with `success: false` (`manager.rs:1591`), so
  `integratedTerminal` / `externalTerminal` become `internalConsole`
  (debugpy and js-debug both honour the key under `extra`). Every
  other key the type does not map goes into `extra` verbatim
  (JSON -> `toml::Value`; `null` dropped), which is what reaches the
  DAP `launch` request - that is exactly what VS Code sends, so
  `stopOnEntry`, `justMyCode`, `sourceMaps`, `outFiles`,
  `resolveSourceMapLocations`, `skipFiles`, `mode`, `buildFlags`,
  `sourceLanguages`, `initCommands` all survive.
- **Python** (`debugpy`): the interpreter that runs the program is the
  launch request's `python` key (debugpy accepts a string or an array);
  the adapter process itself stays on `find_debugpy_python`. Resolve it
  in this order and set `extra.python` when the config has none or has
  `${command:python.interpreterPath}`: `python` / `pythonPath` in the
  config (expanded); `.vscode/settings.json` `python.defaultInterpreterPath`
  (JSONC too; `${workspaceFolder}` expanded); `$VIRTUAL_ENV/bin/python`;
  `<root>/.venv/bin/python`; `<root>/venv/bin/python`; `<root>/.python-version`
  -> a pyenv `~/.pyenv/versions/<v>/bin/python` if that file exists;
  else leave `python` unset (debugpy uses the adapter's interpreter,
  as today). `module` (`-m`): keep in `extra`, `program` empty -
  `launch_args` (`manager.rs:2124`) must then **omit** `program` when
  it is empty (today it sends `"program": ""`; debugpy rejects a
  program and a module together). `program` for debugpy keeps the
  VS Code `${file}` default when missing (`"program": "${file}"`).
- **Node** (`js-debug`): `runtimeExecutable` (`node` default, `npm`,
  `nodemon`, `tsx`, a path), `runtimeArgs`, `program`, `args`, `cwd`,
  `env`, `envFile`, `outFiles`, `sourceMaps`, `skipFiles`,
  `resolveSourceMapLocations`, `restart`, `autoAttachChildProcesses`
  all flow through (`extra`) - js-debug reads the same request VS Code
  sends. `cwd` defaults to `${workspaceFolder}`. The debuggee's `node`
  / `npm` come from the session's child env `PATH` (the active
  profile's `[env]`), so an `.nvmrc` project sets `PATH` in its
  profile; note that in the guide, nothing to resolve here.
- **Go** (`delve`): `mode` (`debug` / `test` / `exec` / `auto` -> `debug`),
  `program` (a package directory or a file; `${fileDirname}` default),
  `args`, `env`, `buildFlags`, `dlvFlags` dropped (kludge spawns `dlv
  dap` itself; note in `skipped`-style `notes`). `dlv dap` takes the
  same launch request as the Go extension sends.
- **Rust / C / C++** (`codelldb`, `lldb-dap`): `program`, `args`, `cwd`,
  `env` (`cppdbg` uses `environment: [{name, value}]` - convert),
  `stopAtEntry` -> `stopOnEntry`, `MIMode` / `miDebuggerPath` /
  `setupCommands` dropped (gdb-isms), `sourceMap`, `initCommands`,
  `preRunCommands`, `expressions` pass through. CodeLLDB's `cargo`
  key is handled by its VS Code extension, not the adapter: convert
  `cargo.args` to `pre_launch = "cargo <args...>"` and, when
  `cargo.args` contains `build` / `test` and `program` is missing,
  leave `program` as `${cargoPackageDir}/target/debug/${cargoPackageName}`
  (kludge's own variable); say so in `notes`. `preLaunchTask`
  likewise: nothing to run, noted.
- **Variables.** Resolve at import time what only the import can know:
  `${workspaceFolder}` and `${workspaceFolderBasename}` -> the root
  (not the session cwd: `LaunchVars.workspace_folder` is the cwd),
  `${userHome}` -> `dirs::home_dir()`, `${env:NAME}` -> the `env`
  closure (the session's child env over the process env; tests inject
  a map), `${pathSeparator}` -> `/`, `${cwd}` -> the root,
  `${command:python.interpreterPath}` -> the resolved interpreter.
  Leave `${file}` `${fileDirname}` `${fileBasename}`
  `${fileBasenameNoExtension}` `${relativeFile}` `${relativeFileDirname}`
  `${fileExtname}` `${lineNumber}` `${selectedText}` to launch time:
  extend `LaunchVars::resolve` with `relativeFile` / `relativeFileDirname`
  (against `workspace_folder`), `fileExtname` (with the dot) and
  `workspaceFolderBasename`; `lineNumber` / `selectedText` stay
  unresolved (verbatim), as today for unknown names.
- **Names.** The picker shows the VS Code name; a second configuration
  with the same name as a document entry is dropped (`skipped`: "same
  name as a [[launch]] entry"). `LaunchConfig` gains
  `#[serde(skip)] pub source: LaunchSource` (`Document` default |
  `VsCode`) so the picker can tag it; nothing else reads it.

### The picker (kludge-tab-editor)

- `dap_launch_or_continue`: after the document's entries, call
  `kludge_dap::vscode::import_launch_json(root)` with `root` =
  `current_project_root`, else the active buffer's nearest ancestor
  that has a `.vscode` directory (walk up at most 8 levels), else
  `ctx.cwd_buf()`. Append `configs`; keep `skipped` on the picker
  state. A read / parse error is one status line
  (`.vscode/launch.json: <error>`) and the document entries still show.
  The file is small and read on the key press, like a config read; not
  in `render`.
- With nothing at all: the status line says "dap: no [[launch]] entries
  in the `debug` document and no .vscode/launch.json under <root>".
- `render_dap_picker`: the imported rows carry ` .vscode` in the adapter
  column's colour after the name (ASCII), and the footer's last line
  reads `N from .vscode/launch.json, M skipped (? why)` when any were;
  `?` in the picker toggles a list of the skipped names and reasons
  (one row each) in place of the list, `?` / `Esc` back. The header
  stays.
- The Here table / help for the picker gains the `?` row.

### `kludge debug vscode [dir]` (kludge-core)

Prints the converted configurations as `[[launch]]` TOML (the
`LaunchConfig` serializer; `extra` as `[launch.extra]`), one comment
line per skipped configuration, so a user can paste them into the
`debug` document and edit (`kludge config edit debug`). `dir` defaults
to the current directory. Exit 1 when the file is missing or does not
parse. Routed from `main.rs` like `kludge notes import`; the text
function is pure (`debug_cmd::vscode_text(dir) -> Result<String, String>`)
and tested.

### Docs

- `crates/kludge-dap/CLAUDE.md`: a "launch.json import" section (the
  type table, the venv order, what is skipped, the new variables).
- `crates/kludge-tab-editor/CLAUDE.md` (debugger section) and
  `docs/guides/editor.md` (the debugger part): "`F5` lists the `debug`
  document's entries and then `.vscode/launch.json`'s"; the venv
  paragraph; the `PATH` note for Node; `kludge debug vscode`.
- `README.md` CLI table row for `kludge debug vscode`; root `CLAUDE.md`
  client/server table row.
- `CHANGELOG.md` `[Unreleased]` `### Added` (the session makes the
  4.2.0 header).

## Tests

`kludge-dap` (`vscode::tests`, pure, fixtures as string literals, the
root a temp dir where files are needed):

- `jsonc_strips_comments_and_trailing_commas_but_not_inside_strings`
  (a `//` inside a string, a `/*` inside a string, a trailing comma in
  an array and an object; a bad file reports the line).
- `python_config_gets_the_venv_interpreter`: a `debugpy` config with
  no `python`, a `.venv/bin/python` file under the temp root ->
  `extra.python` is that path; with `settings.json` naming an
  interpreter that wins; with `python` in the config, the config wins;
  with nothing, no `python` key. `module` -> `program` empty and
  `extra.module`; `console: integratedTerminal` -> `internalConsole`;
  `envFile` merged under `env`; `justMyCode` passes through.
- `node_config_maps_to_js_debug`: `pwa-node`, `runtimeExecutable:
  "npm"`, `runtimeArgs`, `skipFiles`, `cwd: "${workspaceFolder}/api"`
  -> `js-debug`, `cwd` resolved to the root's `api`, extras intact.
- `go_lldb_and_cppdbg_configs`: `go` `mode: test` -> `delve` with
  `extra.mode`; `lldb` with `cargo.args: ["build", "--bin", "x"]` ->
  `codelldb`, `pre_launch = "cargo build --bin x"`, kludge's program
  default; `cppdbg` with `environment: [{name, value}]` and
  `stopAtEntry: true` -> `lldb-dap`, `env` map, `extra.stopOnEntry`.
- `attach_compounds_and_unknown_types_are_skipped_with_a_reason`;
  `a_duplicate_name_defers_to_the_document` (the editor-side rule, test
  the helper that merges: `vscode::merge(document, imported) ->
  (Vec<LaunchConfig>, skipped)`).
- `import_variables_resolve_at_import_and_file_ones_at_launch`:
  `${workspaceFolder}`, `${workspaceFolderBasename}`, `${env:FOO}`
  (injected), `${userHome}` resolved; `${file}` and `${relativeFile}`
  left for `LaunchVars`, which now resolves them
  (`config::tests`: `relative_file_and_ext_variables`).
- `launch_args_omits_an_empty_program` (manager tests).
- `import_launch_json_reads_the_file_or_says_none`: no `.vscode` ->
  `Ok(None)`; a file -> configs; a broken file -> `Err` with the line.

`kludge-tab-editor`: `f5_lists_the_document_entries_then_launch_json`
(an `EditorTab` with a `DapManager` over a `debug` document with one
entry and a temp project with `.vscode/launch.json` holding a python
and an attach config; `F5` -> two rows, the second tagged `.vscode`,
the footer says `1 skipped`; `?` shows the reason; the glyph guard's
`editor:picker` screen stays ASCII), `f5_with_only_launch_json_opens_the_picker`
(no document entries, no error).

`kludge-core`: `debug_cmd::tests::vscode_text_prints_launch_toml`
(round trip: the printed TOML parses with `DebugConfig::parse` to the
same configs; the skipped line is a `#` comment).

The gate: `cargo test --workspace --no-fail-fast` (exit code), `cargo
build -p kludge-core`, `cargo check --no-default-features -p kludge-core
--tests`. Every glyph drawn is ASCII (`.vscode`, `?`). No new
dependencies: JSONC stripping is in-crate, `.env` parsing is
`kludge-profiles` (add it as a dependency of `kludge-dap` only if it is
not one already; it is pure).

## Builder brief

Implement the design above in the main tree; do not commit. Read
`crates/kludge-dap/src/manager.rs` (`launch_args`, `adapter_program`,
`adapter_args`, the `runInTerminal` answer), `config.rs` (`LaunchConfig`,
`LaunchVars`), the editor's `dap_launch_or_continue` /
`dap_launch_picked` / `render_dap_picker` / the picker's key handling,
and `crates/kludge-profiles` for the `.env` parser before writing.
Report: the files touched, the new tests by name, the gate's three
exit codes, the type -> adapter table as implemented, and anything in
the design that did not survive contact with the code (and what was
done instead).
