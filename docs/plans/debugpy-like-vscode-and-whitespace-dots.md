# debugpy the way VS Code finds it; whitespace dots count like VS Code's

Owner, 2026-10-13, from the work machine: "space d c pulls up options but
didn't launch as it couldn't find debugpy. experience should be similar
to what vscode does." And: "my vscode shows 2 dots for spaces and kludge
shows one ... I get confused if I start doing changes to formatting."

## 1. debugpy

Today (`kludge-dap/src/manager.rs`): `adapter_program("debugpy")` =
`find_debugpy_python()`, which probes `$KLUDGE_DEBUGPY_PYTHON`,
`~/.kludge/dap/python`, pipx's and uv's tool venvs with `python -c
"import debugpy"`, and on no hit returns `Err` with the install hint.
That `Err` leaves `DapManager::start` before the actor exists, so the
`AdapterMissing` -> `SuspendAndRun` -> retry flow (which js-debug and
delve get on a spawn ENOENT) never runs for Python. VS Code needs no
install because its Python Debugger extension ships debugpy at
`~/.vscode/extensions/ms-python.debugpy-<ver>-<platform>/bundled/libs`.

Design:

- `adapter_program(name)` / `adapter_args(name)` become one
  `adapter_spawn(launch: &LaunchConfig) -> Result<AdapterSpawn, String>`
  with `AdapterSpawn { program, args, env: Vec<(String, String)>,
  note: Option<String> }`; `server::spawn_adapter` gets `env` appended
  to the session's child env (a value overrides). `note` goes to the
  trace log (`session start | ... debugpy=<where>`).
- `find_debugpy(home, env_override, launch_python, path_python) ->
  Option<Debugpy { python, pythonpath: Option<PathBuf>, note }>`, pure
  over its inputs so a test can hand it a temp home. Order, first hit
  wins, each probed with `import debugpy` (with `PYTHONPATH` set when
  the candidate carries one):
  1. `$KLUDGE_DEBUGPY_PYTHON`;
  2. `~/.kludge/dap/python/bin/python`;
  3. `~/.local/pipx/venvs/debugpy/bin/python`;
  4. `~/.local/share/uv/tools/debugpy/bin/python`;
  5. the launch's own interpreter (`extra["python"]`, which the
     launch.json import sets to the project venv) - a venv that has
     debugpy as a dev dependency;
  6. VS Code's bundled copy: the highest version among
     `<ext>/ms-python.debugpy-*/bundled/libs` for `<ext>` in
     `~/.vscode/extensions`, `~/.vscode-insiders/extensions`,
     `~/.vscode-server/extensions`, `~/.cursor/extensions`,
     `~/.vscode-oss/extensions`; run with the launch's interpreter if
     set and present, else `python3` from `$PATH`; `PYTHONPATH=<libs>`
     (prepended to an existing value) on the adapter process.
- Nothing found: `adapter_spawn` returns the sentinel program
  `debugpy` (ENOENT on spawn, as js-debug's sentinel does), so the
  actor's missing-adapter branch posts the Output hint and
  `AdapterMissing`; `install_command("debugpy")` picks what the
  machine has: `uv tool install debugpy` when `uv` is on `$PATH`,
  else `pipx install debugpy` when `pipx` is, else `sh -c "python3 -m
  venv ~/.kludge/dap/python && ~/.kludge/dap/python/bin/python -m pip
  install debugpy"`. The editor's existing retry relaunches after the
  install. The Output hint names the VS Code extension as the other
  way (`ms-python.debugpy`).
- `kludge debug vscode` prints one more comment line: `# debugpy:
  <note>` or `# debugpy: not found - F5 installs it with uv`.

Tests (`manager.rs`): a temp home with two fake extension versions
(`2024.8.0` and `2026.6.0`, each `bundled/libs/debugpy/__init__.py`
empty) picks the higher; the kludge venv beats the extension; a
launch python that imports debugpy is used (a stub venv: a `python`
script is not enough for the probe - use the real `python3` and a
`PYTHONPATH` stub, skipping the test when no `python3` is on `$PATH`);
nothing found -> the sentinel and `install_command` picks `uv` when a
fake `uv` is first on a `PATH` the test controls (pass `path` in, do
not mutate the process env). `install_command_prefers_what_exists`.

## 2. Whitespace dots and indent guides

Today (`kludge-buffer/src/decorations.rs`, `paint_glyphs`): at an
indent-guide column the `|` replaces the `.` of the space, so with the
default config (`render_whitespace = "boundary"`, `indent_guides =
true`) a two-space indent is `|.` and a four-space one `|...`; the
owner counts dots to see the indentation and gets one fewer per level.

Design: the dot wins. At a guide column that would carry a whitespace
glyph, draw the whitespace glyph (`.`, or `·` with `unicode_glyphs`)
and give it the guide colour (`ACTIVE_GUIDE_FG` on the active guide,
`GLYPH_FG` otherwise - today's guide colours), so every space is a dot
and the indent levels still read by colour. The `|` is drawn only
where no whitespace glyph applies: whitespace mode `none` / `trailing`
/ `selection` outside the selection, a blank line's guides past the
end of the line, and tab-indented rows keep their `>`. No new config
key: `indent_guides = true` keeps meaning "mark the indent columns",
and `:set list` / `ig` are unchanged.

Tests (`decorations` tests): `"  x"` with Boundary + guides -> cells 0
and 1 are `.`, cell 0 carries the guide fg; the active guide's dot has
`ACTIVE_GUIDE_FG`; with `None` + guides cell 0 is `|`; a blank line
between indented lines still gets `|`. Existing tests that assert `|`
at a glyph column change to the dot (list them).

Docs: `docs/guides/editor.md` (the decorations part: "a guide column's
dot takes the guide colour; count dots as in VS Code"),
`crates/kludge-tab-editor/CLAUDE.md` row for `list` / `ig` if it
describes the replacement, `crates/kludge-buffer/CLAUDE.md`
decorations section; `crates/kludge-dap/CLAUDE.md` adapter discovery
(the order above) and `docs/guides/editor.md` debugger section
("Python: kludge looks for debugpy in ... and installs it with uv when
none is there").

## Gate

The usual four plus zero warnings; the glyph guard (the dot is ASCII).
`CHANGELOG.md` `[Unreleased]`: `### Fixed` for both (the session
writes the version header).

## What shipped (v4.5.0)

Two deviations from section 1, both right: VS Code's bundled copy runs
**by path** (`<py> <libs>/debugpy/adapter`, as VS Code runs it) with no
`PYTHONPATH` on the adapter, because debugpy's launcher copies its env
into the debuggee and the extension's bundled `packaging` would shadow
the project's; and the not-found placeholder is `debugpy (not
installed)`, since debugpy 1.8 installs a `debugpy` console script a
bare name would spawn. Step 6 tries the launch interpreter and then
`python3`, whichever imports first. `AdapterSpawn` has no `env`.
