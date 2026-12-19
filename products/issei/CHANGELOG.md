# Changelog

All notable changes to issei are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions
follow [SemVer](https://semver.org/spec/v2.0.0.html), and every change
ships as one (see CLAUDE.md).

## [Unreleased]

## [7.4.2] — 2026-12-19

### Fixed
- **Scrolling up the agent chat shows every turn once, in order.** Scrolling past the lines kept in memory could skip a turn or show it in the wrong place where the memory ended and the store began. This happened when the agent's text ran on while it changed files. The text was stored only when the turn ended, after the changes that came below it.
  - Agent text is now stored as soon as anything comes after it, so the store keeps the order the chat shows.
  - The chat also opens again in that order. Before, a story picked up again showed the changes above the text they came after.
  - The point where memory ends and the store begins is now exact. This holds while the agent is still writing, while you are scrolled up and the chat lets more lines go, after the day-idle trim and when the story is picked up again.
- **The chat says when there is more above it.** While older turns are still in the store, the chat's top line reads `↑ older turns in the store: ↑ or g reads the next page`. Each `g` or scroll past the top reads the next 200 turns. The line goes once the first turn is on screen, and it is never shown when nothing is left.

## [7.4.1] — 2026-12-19

### Changed
- **Nothing is held in memory for more than a day unused, and nothing grows without a bound.** Issei keeps some things in memory only to save time, and these could grow for as long as it ran. Each of them now has a size limit, and once a day nobody has used it, it is let go. A slow check every 10 minutes does this and costs nothing while issei is idle. Your content is never lost: what goes is only a copy, and it comes back from the store when you need it.
  - **The agent chat** keeps its last 500 lines (at most 1 MiB) in memory. The whole transcript stays in the story's store. Scroll up past the top, or press `g` again, and older turns come back from the store 200 at a time, up to the first. A session nobody used for a day keeps 50 chat lines and 200 activity lines. Picking a story up reads its last 500 turns, not all of them.
  - **The activity pane** keeps its last 2000 lines, as before. A single line (a long tool output, the agent's stderr, a thought) is cut at 4 KiB, and a long thought goes on in new lines.
  - **The local model's conversation** (the agent on Ollama / aalpaca) stays under 512 KiB. Older tool results become a one-line stub first; the system prompt and the last two turns are kept whole. If that is not enough, the oldest turns go whole, and a system line tells the model how many went. A conversation unused for a day keeps its prompts and replies, and its tool results become the stub. The model reads files again when it needs them.
  - **Your login shell's environment**, read for launches, is dropped after a day unused and read again on the next launch.
  - **The launch configurations and Makefile targets** read for the projects page and the run tab are dropped after a day undrawn and read again when shown.
  - The env chosen per project on the run tab, and per profile, goes when that project or profile is removed.

### Fixed
- **A long or fast app can no longer swell issei's memory.**
  - An app's output line is kept up to 64 KiB. The rest is replaced by `… [truncated: N more bytes]`, everywhere that line goes: the log, `output` events and the failure box. A secret cut in two by that limit is still masked, up to the marker.
  - Output that comes faster than it is read waits in a bounded queue: 4096 lines or 8 MiB. Examples are a stalled `launch --json` reader, a busy TUI, or a Pluck that stopped reading. Lines that do not fit are counted, and the app's output then says `issei: N lines dropped here (the output came faster than it was read)`.
  - Every event that is not an output line is never dropped and keeps its order: `spawned`, `up`, `ready`, `debug_ready`, `fail`, `exited`, `down` and the rest.
  - Measured with an app printing half a million lines to a `launch --json` whose reader had stopped: 175 MB before, 35 MB now.
- **A tool update after its activity line was trimmed** no longer writes over another line. A tool call's id is forgotten once it ends or its line goes.

## [7.4.0] — 2026-12-18

### Added
- **Debug the Rust inside a Python app.** A Python app that loads a pyo3 / maturin extension can now be debugged on both sides at once: debugpy for the Python and lldb attached to the same Python process for the Rust. Issei finds the extension from the files alone, without building or running anything: a package in the app's venv installed from a crate folder (`maturin develop`, `uv pip install -e`, `uv sync` of a workspace member) or a `.pth` that points into one, else the app's folder or the project root being the crate (a `Cargo.toml` with `pyo3` in its dependencies, or a `pyproject.toml` building with maturin). A debug run's `.vscode/launch.json` then keeps the app's debugpy entry and adds `issei: <app> native (<env>)`, an lldb attach to the Python process, and the compound `issei: <app> python + rust (<env>)` that starts both; `issei: all` includes it, and your own entries stay. The pid is the Python interpreter's own, found once its debugger listens (under `uv run` the group's leader is `uv`, which lldb cannot use), and the file is written again with it; until then the entry asks for the process.
- **The *native debug* setting per app**: `auto` (the default: when an extension is found), `on` (always: an lldb entry even with nothing found) or `off`. `issei app set <slug> <app> --native-debug auto|on|off`, the projects page's `native debug` field (Enter cycles it), or `[tool.issei] native_debug` in the app's pyproject. `issei app set <slug> <app>` prints a line for it (`native debug auto: pyo3 crate at …, symbols: yes`) and says when the extension was built without debug symbols (a release build: `maturin develop` without `--release`, or `[profile.release] debug = true`).
- For programs: `debug_ready` gains `native` for such an app, `{python_pid, crates, modules, symbols, by}` (`python_pid` null when not found; nothing else in the event changes); `list --json` and `app set --json` give each app `native_debug` and `native` (the same without `python_pid`, or null).
- Not done: issei does not build the extension, check that the built module is the one the venv imports, or start lldb itself: your editor (or Kludge) attaches from the entry. Symbols are read from the first module found (ELF sections, a Mach-O's dSYM or debug map); a `.pyd` is `unknown` unless its `.pdb` is beside it.

### Fixed
- **A Rust extension crate in a folder of the project is no longer an app.** A pyo3 / maturin crate below the root (`nativedemo/` beside `api/`, built into `api`'s venv by `maturin develop`) became a task app with no venv of its own, and launching the project refused it in pre-flight (`no venv found`), so nothing started. Onboarding now leaves it out with one note (`nativedemo: a Rust extension (pyo3 / maturin) built into an app's venv, not an app of its own`); with `[project.scripts]` or `[tool.issei]`, or at the project's root, it is still an app. A project onboarded before keeps the app: turn it off on the projects page (Space on its row), name the apps (`--apps`), or onboard the project again. Found by Kludge's real-binary check.

### Changed
- The store's schema moves to v17 (`apps.native_debug`); the store migrates itself on its first open, a copy from before kept as usual.

- **A scenario suite runs the real `issei` as you do.** `cargo test --test scenarios` (part of `cargo test` and `scripts/check.sh`) starts the debug build in a scratch home over a work-shaped project: two Python apps in their own folders with uv-style venvs, a `.env` with secrets, a gitops folder with `dit`, `xq1` and `prod`, onboarded through the CLI. Nothing reaches your store, Keychain, projects, kludge or the network, and nothing opens a window. 18 scenarios: a launch brings every app up, and SIGTERM, Ctrl-C at a terminal and its parent's death each stop every app's process group and put each `.env` back; `issei restore` undoes a launch that was killed; an app that fails is named last and stops the rest, and one that dies later does too; a task that keeps running is taken as a service; a launch with stdout on `/dev/null` keeps running; a secret is never in `ps`, issei's own output or the events (the app's own printed lines are carried as they are, as docs/security.md says), never drawn by the TUI, and masked in a failed start's lines; onboarding and reading write nothing into the project, and a debug launch leaves only `.vscode/launch.json`; `issei env diff` names each value's source; the TUI at 80x24, at 40 columns (F2 pages the status bar), wide and resized; `?` opens on the place it was pressed; quitting with apps running stops them and gives the terminal back. Each one that protects a reported fix fails on a build with that fix taken out. About 5 s; `docs/TESTING.md` says how to run one and add one. From now on every bug you report gets a scenario that fails before its fix. Tests only: nothing in the `issei` binary changed.

## [7.3.0] — 2026-12-14

### Changed
- **Apps start with your login shell's environment.** A launch reads what `$SHELL -l -i` exports (`.zprofile` and `.zshrc` alike: a CA bundle in `SSL_CERT_FILE` / `REQUESTS_CA_BUNDLE`, the proxy and `NO_PROXY`, PATH; the whole environment, not a list of names) and starts every app with it, the app's own values over it (the store's, its command's `KEY=value`, the venv, the *launch PATH* setting). Before, an app had issei's own environment: from Pluck (a launchd agent) or a Ply pane, launchd's, with none of the shell's exports, so an app that worked as `python server.py` in a terminal failed its TLS handshakes to internal services under issei. The shell is read once per issei process and again when a startup file changes, in its own session (no terminal), at most 5 s, its printed noise ignored; a shell that hangs, fails or prints no environment leaves the launch with issei's own and one pre-flight line. In memory only: never written, never logged. The TUI reads it at start on a thread and never waits; a CLI launch waits at most 7 s. A pre-flight info line says where the base came from.
- **`local`'s port key is a key with `PORT` as a word.** A gitops dev env with no usual port name made the first key *containing* the letters (`REPORT_SERVICE_URL`, `SUPPORT_…`, `TRANSPORT`, `IMPORT_…`) the app's port key, and `local` then had the app's port in place of that value. Such a key now keeps its value.

### Added
- **`issei env diff <slug> [--app] [--env] [--mode] [--all] [--json]`**: how the environment a launch gives each app differs from the shell it is typed in, key by key (`+` added, `~` changed, `-` removed, `=` with `--all`), with each value's source: `shell`, `imported: gitops` / `.env` / `edited` / `derived` / `issei env`, `app's env file`, `command`, `issei: venv` / `node_modules/.bin` / `launch PATH setting` / `port`, `yours`. Planned as `issei launch` plans; nothing starts or is written. Secrets (by name, value or mark) masked.
- **The *shell env* setting** (`shell-env`, Settings tab's *launch* group, default on): off = apps start with issei's own environment. `ISSEI_LOGIN_SHELL=<path>` reads another shell; set empty it turns the read off. The shell being read has `ISSEI_SHELL_ENV=1`, so a startup file can skip what only a terminal wants.

## [7.2.0] — 2026-12-11

The same drill-down key help as the other products: one table per place, read by the status bar, `?`, `issei keys` and docs/keys.md. *Upgrading:* nothing to run (no schema change).

### Added
- **`issei keys [--json|--tsv] [query]`**: every key, as the `?` overlay lists it. `--json` is one value, `{"schema": 1, "product": "issei", "keys": [{keys, what, topic, section}]}`; `--tsv` has a header line, then one row per key. A query keeps the matching rows; nothing matching is exit 1. No store is opened.
- **docs/keys.md**, generated from the same tables; a test fails when it is stale (`ISSEI_BLESS=1 cargo test --lib keys_md_is_current` rewrites it).
- **`F2`** shows the status bar's next page of keys. Nothing else takes it, so it works in every place, a popup and a text field included.

### Changed
- **The status bar** is one row at any width of 40 or more. It shows the keys of where the keyboard is, in the table's order, then `? keys` at its right end. When they do not fit, the row shows a page, `... 1/3`, then `F2 more  ? keys`. Every key is on some page and none is cut. Moving to another place starts on its first page.
- **`?`** opens every key by topic, on the place it was pressed in: `Here: run › apps` first, then every tab's places, *Type* (where you type) and *Shared*, each with its count. Left / Right / Tab change the topic, Up / Down the key. Each key is one line; the selected key's full text is under the list. Typing filters every topic at once, each hit with its topic; Esc clears the filter, then closes.
- The legend under the tab bar says only where the keyboard is; its keys, and the hand-written key lines at the foot of the projects list in tab 3, the stories list, the folder picker, the store env grid and the onboarding popup, are now the status bar's. The store env grid's foot, the onboarding popup's, its folder pick line and the agent's permission answers (`y allow   Y always   n reject`) are generated from their tables. The run profile's key lines under its apps are gone: the bar shows them, for the env row and an app row each.
- Short words on the bar: `C VS Code` (copy the attach config), `S across` (set across apps), `t gitops` (take gitops's value), `Space all` (a project's apps on or off), so that each fits a 40-column bar.

### Fixed
- Keys that worked but were in no help: `e` on a project's app (its fields), `i` in the env grids (edit, like Enter), Esc clearing a grid's filter, `A` / `s` in the store env grid (a line on why there is no all-envs file), Esc from a project's env back to its row, `d` on an app row of the env tab's list, `C` on the running set's bar, `Y` / `N` and the highlight keys in a confirm, `Y` (allow always) in the agent, `r` in the folder picker, `g` / Home in the log, `q` closing a store row.
- Right in the agent's chat with no plan is now taken (it did nothing and went to the shell).
- The help of a profile's apps says what Space and `b` do on its env row and on an app row separately.
- `1-7` in the help said "go to tab 1-9".
- CLI help: "the Apps tab" and "the Run tab" are now "the projects tab" and "the run tab".

## [7.1.0] — 2026-12-11

A project's root Makefile and its targets, for Pluck to run, and a count of them on the project's page. *Upgrading:* nothing to run (no schema change).

### Added
- **Make targets.** The user's words: "many use make files with commands; those make files should be in the root. maybe the move is to show make commands there and launch them through pluck". `issei list --json` gives each project `make`: `{"file", "cwd", "targets": [{"name", "desc", "phony"}]}` for the first of `GNUmakefile`, `makefile`, `Makefile` at the project's root (GNU make's order, by exact name), or `null` when there is none. The targets are read from the file's text; `make` is never run. A rule line starts at column 0. Recipes and indented lines are never targets, even when they hold `key: value` text. Skipped: comments, `define … endef` blocks, directives, variable assignments of every kind, names starting with `.`, pattern rules (`%`) and names holding a variable (`$(BUILD)/x`). A trailing `## text` is the description, and `.PHONY` names are marked. File order is kept and repeats are dropped, at most 200 targets. A name that is not safe as one argument after `make` is left out: only `[A-Za-z0-9._/+-]`, never a leading `-`. A file over 1 MiB, or one that is not UTF-8, gives an empty `targets`, never an error. Issei runs nothing for it and writes nothing into the project; Pluck runs `make <target>` in a Ply tab. Each app's `sync` is unchanged.
- **1 projects**: a project's page says `make: 12 targets (Makefile)` under its title when its root has one. The file is read with the launch configs, on their thread. Nothing runs from Issei's TUI.

## [7.0.0] — 2026-12-10

### Changed
- **One layout, seven tabs:** `1 projects  2 run  3 env  4 stories │ 5 settings  6 store  7 logs`. The classic and the project-first layouts are both gone. `issei --classic`, `issei --projects` and the *layout* setting are accepted and change nothing; one log line says so. Digits `1`-`7` reach a tab from anywhere and no view takes a digit; `[` `]` step. The tab bar shortens its titles when a terminal is too narrow for them; every digit stays. Each of the four work tabs has a one-line legend under the tab bar that says where the keyboard is and lists its main keys, ending in `? all keys`.
- **1 projects** shows the list (most recently used first, `/` filter, `a` add or onboard, `o` onboard, `e` alias, `d` remove, `r` rescan). The project's page has four sections:
  - **Apps**: the classic app editor in place, Enter or `e`. `Space` turns an app on or off, `v` makes it a service or a task.
  - **Debug setups**: each VS Code launch config and what it is folded into (`debug setup of web`, `imported as api`), or why it cannot run. Enter or `o` onboards again.
  - **Gitops**: Enter or `r` reads it again.
  - **Env**: a one-line summary. Enter opens the project in tab 3.
- **2 run** has three sections; `Tab` moves between them.
  - **Profiles**: `a` new, `e` rename, `d` delete; `Space` and `m` set and save the env and mode. The one-app profiles issei makes stay hidden.
  - **The apps of the selected project**: `Space` cycles the project's real envs. Enter runs the app, `b` debugs it, `B` debugs it waiting for the editor, `t` runs its test command, `p` shows another project's apps, `w` writes the attach entries.
  - **Running**: the running set.

  Starting takes one key: there is no picker and no second Enter. Issei's own warnings (an `.env.local` beside the `.env`) appear as a line under the apps, and the app starts anyway.
- **3 env** has two faces, switched with `m`:
  - **project**: the env grid of earlier versions.
  - **master**: every key × env across your onboarded projects, marked `common` / `differs` / `secret`, with the projects that use it. Enter lists each project's value; Enter on one opens that cell in the project face. `S` sets the key across apps.

  Secrets are masked in both faces until `*`. Lint is a count in the legend and a list on `!`; Enter on a finding opens its cell.
- **4 stories**: the stories list and a page with **Work** (the story) and **Agent** (the chat, plan and activity) panes; `Tab` switches between them.
- The lint and agent tabs are gone; their views live in tabs 3 and 4. The classic run tab's picker (check apps, then Enter) is gone; the run tab's apps and profiles cover what it did. The order apps were checked in no longer sets a new profile's start order: a new profile's apps keep the picker's list order, and apps added later go last.

### Added
- `issei master --json --detail`: each row also carries `"schema": 1` and `"values": [{"project", "value"}]`, each project's value of that key in that env. A secret row's values are masked exactly as its `value` is, and there is no reveal flag. Without `--detail` the JSON is unchanged. In text mode, `--detail` lists each project's value under its row.

### Fixed
- CLAUDE.md's `projenv` row still named `MISSING_SECRETS` and `follow_missing_secrets`, which 6.1.0 removed.

## [6.1.0] — 2026-12-10

### Changed
- **A launch no longer polices the app's values.** Your rule: "it should not police the app startup it should just copy over what it finds in env. the app will give the error." A key the app marks required that is blank in the env, and a secret with no value in a store env (`secrets missing for prod: …`, and the pre-5.0 line after it), used to stop a launch: the first as a pre-flight error, the second as a warning that needed `--force`. Both are gone, and nothing at launch looks at a value (a certificate path that does not exist goes to the app as it is). The values go to the app as stored: a blank one is unset, as a blank value always was; a secret with no value is not in its env. The app says what it misses. The *required* mark on a key is kept and still shown where you edit keys; nothing at launch reads it.
- **A pre-flight warning never stops a launch.** Only an error does: no run command, a service without a port, a port in use or claimed by two apps, a program not found, a folder that is not there, two apps running one program, a venv setting that is not a venv, a Python app with no venv, a debug launch with no debug command or no debugpy it can fetch. The warnings that are left are Issei's own (an `.env.local` beside the `.env` it writes, a tracked `.env`, a `uv run` that still syncs, no debug port): they are said, in the terminal and as `preflight` events, and the launch goes on. `--force` is accepted and changes nothing. The env tab and `issei refresh` still count the secrets with no value and name the pre-5.0 ones.

### Added
- `issei list --json`: each app's `sync`, the command that brings its dependencies up to date, from the files in its folder: `{"tool", "argv", "cwd", "by"}` (`by` the file that decided it, from the project's root), or null. `uv.lock` → `uv sync`; `poetry.lock` → `poetry install`; a `pyproject.toml` with uv (a uv root at or above it, `[tool.uv]`, or `uv` on the launch PATH) → `uv sync`, with `[tool.poetry]` → `poetry install`; `requirements.txt` with a venv → that venv's `pip install -r requirements.txt`; `pnpm-lock.yaml` / `yarn.lock` / `package-lock.json` → `pnpm install` / `yarn install` / `npm install`; a `package.json` alone → the workspace's lock above it (run there), else `npm install`; `Cargo.toml` → `cargo fetch`; `go.mod` → `go mod download`. Issei runs nothing and writes nothing for it; Pluck's *Sync dependencies* rows run it.

## [6.0.0] — 2026-12-09

One program is one app: a VS Code launch config that runs a detected app's program is that app's debug setup, not a second app; a store that already has such twins folds them once, keeping your settings; the classic run tab launches with a project's real envs; a debug launch that would fail at once (no debugpy, the same program or port twice) is refused before anything starts; and a failed CLI launch ends on why. *Upgrading:* nothing to run: the store migrates itself to schema v16 on the first open (one new column, `apps.debug_from`; a copy of the old store is kept beside it as `issei.db.pre-6.0.0`) and folds every launch.json twin into its app once, printing one line per fold. `issei app fold --all --dry-run` lists what a fold would do at any time; `issei app fold <slug> --from <app> --into <app>` folds one the rule does not see.

### Changed
- **One program is one app.** Onboarding marks a launch config whose program (its file, module or `-c "from x import f"`, named from the root or the config's folder, through a `-m debugpy` wrapper of its own, or a service on the same port in the app's folder or above) is a detected app's as `debug setup of <app>`: the app takes its debug command (re-rooted to run in the app's folder), its debug kind and program, its env (over the local values, as VS Code does) and keeps its own run command, port and name. `issei onboard --vscode` lists it `→ <app>'s debug setup`; `--json`'s `vscode` row has `debug_of`.
- A config that runs `-m debugpy --listen … --wait-for-client <program>` itself is read as `<program>`: issei's own debugpy is the only one (before, the debug command ran debugpy twice). `--pid` (attach to a process) says it cannot run.
- **Existing stores fold.** The v16 migration folds each app made from a launch config into the folder app that runs the same program: its debug setup moves to that app (`debug_from` names the config), a value the app has blank is filled from it, its role (a service wins), port key, port and required keys are kept, and every profile that named it names the app instead (its one-app default profile goes). The store is copied first. A store that cannot be folded opens anyway and says to run `issei app fold --all`.
- **Classic run tab (3):** `Space` on env cycles the checked projects' real envs (`local → dit → xq1 → prod` for a gitops project, in its *env order*), the hint names them, and the launch, its pre-flight and `w`'s `launch.json` use that env (a store env is the launch's `--db-env`, as the project page does). A profile saved there keeps the env by its name. The one-app profiles issei makes are not listed. The app column has a gap after it and a long id ends in `…` (also in the pre-flight findings); start-order numbers show only for a loaded profile, which really starts in order; a one-line legend says what each part is.
- **Pre-flight refuses** (an error, nothing starts): a debugged Python app whose venv has no debugpy and whose command cannot fetch it (a `uv run` gets `--with debugpy`); two selected apps that run the same program (the same entry file); two selected services on the same port (was a warning).
- `issei launch --env NAME` takes a project's real env name (`xq1`) as well as `local` / `dev` / `qa` / `prod`; an unknown name is a usage error that lists the project's envs. `issei profile save --env` the same; `profile list` shows the name.
- **A stopped debug run frees its debug port.** debugpy's adapter (which `python -m debugpy --listen` detaches from the app's process group) outlived the run while an editor stayed connected, so the next debug run moved to 5679, 5680 … and adapters piled up; teardown now stops the adapter left on a debugged app's own port (matched by its `--for-server … --port <port>` command line only) and says so in the app's output. The attach entries name the store env by its real name (`issei: api (xq1)`, was `(dev)`), and so does `debug_ready.config`.
- A failed `issei launch` prints, last, `issei: <app> failed, so the launch stopped: <reason>`; a pre-flight failure says `pre-flight failed: <app>: <reason>` (and how many more are above).
- **Editor is a terminal app** is decided from the editor until you set it. It used to be stored from the editor issei first started with (`code`: `false`), so an editor set later (`nvim`, `kludge`) was still treated as a GUI one and Pluck opened it detached. Now, unset, it follows the *editor command*: known GUI editors (`code`, `code-insiders`, `cursor`, `windsurf`, `codium`, `zed`, `subl`, the JetBrains launchers, `open -a …`) are not, everything else (`nvim`, `vim`, `hx`, `kak`, `nano`, `micro`, `kludge`, `emacs -nw`, `emacsclient -t`, an editor issei does not know) is. A `true` / `false` you set wins; `auto` unsets it. `issei settings get editor-is-a-terminal-app` prints the value in effect and its `--json` adds `"auto"` (true while it is decided from the command). The old stored value is not read (it was never a choice): if you had set it to `false` for an editor issei does not know, set it again.

### Added
- `issei list --json`: each project's `envs` (the names a launch takes, in the TUI's order) and each app's `debug_from`.
- `issei launch --json` / `--events`: `debug_ready` has `entry` when issei finds the file the debugged program starts from (its script, or its module's file, `src/` layouts too); absent otherwise.
- `issei app fold [<slug>|--all] [--dry-run] [--from <app> --into <app>] [--json]`.

## [5.0.0] — 2026-12-08

An opt-in project-first layout (`issei --projects`), a Python app with no venv refused before it starts, a failed start that shows the app's own last lines, a refused launch that always tells its events file why, a run profile that no longer waits forever on a "task" that keeps running, a `.env`-only key that is a secret only when its name says so (the owner flips any key either way), VS Code attach made a paste (or a copy) away, and a TUI that stops its apps and puts every `.env` back when its terminal closes or it is killed. *Upgrading:* nothing to run: the store migrates itself to schema v15 on the first open (one new table for the owner's secret / plain marks; a copy of the old store is kept beside it as `issei.db.pre-5.0.0`; no value or flag changes; nothing is to be run); plain `issei` opens the classic tabs as before. Keys an older issei stored as secrets only because the `.env` had them (`PORT`) stay secrets until you make them plain: `issei env relax --all --dry-run` lists them per project, `issei env relax --all` makes them plain in one step (or `R` in a project's env tab), `#` / `issei env mark <slug> PORT --plain` one at a time.

Includes everything listed under 4.1.0 below, which was never released on its own.

### Added
- **The project-first layout**, opt-in: `issei --projects` for one run, or `issei settings set layout projects` (the *layout* row at the end of Settings) to open with it; `issei --classic` forces the classic tabs; the default, `classic`, is the TUI exactly as it was. Three screens replace apps / env / run: **projects** (the list, most recently used first, `/` filters as you type, `▶` on a running one; the project's page with its env at the top and four sections: *Apps* — Enter runs, `b` debugs; *Env* — a one-line count, Enter opens the env view in place; *Gitops* — where its envs come from and when they were last read, Enter / `r` reads again; *Configs* — its VS Code launch configs, imported or `o` to import), **profiles** (the run profiles and their apps across projects; Enter launches all, Enter / `b` one app; `a` / `e` / `d` create, rename, delete; `a` / `d` on its apps add or remove one) and **running (N)** (every app of the run: app, project, env, mode, port, state, uptime; the classic dashboard's keys). Story, agent, lint, settings, store and logs are the same tabs at the same digits. The same plan, pre-flight, start, profiles and env view as the classic tabs; nothing new is stored but the *layout* setting, and no message, `--json` field or event is added for it.
- **One row per thing you run** on a project's page: an app found in the folder and an app imported from a launch config that run the same program (same folder; the same run command, or the config's program / module / `uvicorn` target named in the folder app's command) are one row, `folder + launch.json: <config>`, Enter running the folder's command and `b` debugging as the config does; anything that cannot be told apart is two rows labelled `from folder` / `from launch.json: <config>`. Presentation only: the stored apps are not changed (`runnables`).
- **A failed start shows why in the app's own words.** The last 20 lines an app printed are kept; when it fails while starting they are shown verbatim under issei's one-line reason (the classic Run tab and the running screen), with the app's own secret values masked (its env's secret keys; values of 4 characters or more). The TUI also masks those values in the log it keeps and shows (`y` / `w` included).
- **`launch --json` / `--events`: a `fail` gains `tail`** (the app's last lines, masked the same way) when the app printed anything; `type`, `app` and `reason` are unchanged, and a `fail` with nothing to show (a pre-flight refusal, a silent exit) is exactly as before.
- A start of the TUI removes the editor files a crash may have left in issei's `tmp` folder (`*.store.env` only); a failure is logged and never stops the start.
- **A launch that declines always says why in its events file.** With `--events`, every way `issei launch` refuses or fails to start — a pre-flight error, a pre-flight warning without `--force`, a port in use, an unknown profile / project / app, a store that does not open, a usage error, a spawn that fails — writes at least one existing `fail` event whose `reason` is the sentence the terminal shows (one per app for an app's pre-flight finding; otherwise `app` is the profile, else the slugs), and then `down` as the last line, so a program reading the file (Pluck's debug tab) sees an end. The file is opened first (before the store); only a refusal before it can be made is not in it. Exit codes, stdout and `preflight` lines are as before; no event type or field is new.
- **`issei app set <slug> <app> --role service|task`**, and `v` on an Apps row of the project-first layout (a task's row ends `[task]`); the classic Project view edits it as its `role` field as before. `list --json` shows it in the existing `role` field; `app set --json` is unchanged.
- **A run profile no longer waits forever on a task that keeps running.** A profile starts its apps in order and waits for a task to finish; a task that answers on its own port, that waits for its debugger (`--debug-wait`), or that is still running after the new *task settle* setting (`issei settings set task-settle-s`, default 15 s; 0 = always wait for its exit) is taken as a service: one output line says `<app>: still running after 15s; treating it as a service (set its role with issei app set <slug> <app> --role service)`, it is `up`, and the next app starts. It still fails the run if it then exits non-zero; a task that exits 0 within the settle time gates the next app as before; test mode always waits. Before, a long-running worker guessed a task stopped every app after it from starting, with nothing said.

- **`issei env mark <slug> <KEY> --secret|--plain [--json]`** and `#` in a gitops project's env tab flip a key between secret and plain, for every environment at once (the store keeps the flag per value; a key is a secret or it is not). The value never changes and is never read, printed or put in argv. A secret is masked everywhere, an environment with no value shows `- needs value` and refuses a launch there without `--force`; plain is shown and never missing. The choice is the owner's (schema v15, `project_key_marks`): onboarding again and a refresh never change it back, a value stored later for the key (a new environment in gitops, the env file read again) takes it, and a key marked secret stays a `- needs value` placeholder even after every value of it is removed. `--json`: `{"project","key","secret","values"}`. The mass edit (`E`) writes the key as the flag says at that moment (`********` / `KEY=` under `# missing secret`, or its value). The onboarding report adds `plain_added` (`--json`) and one line naming the env file's plain keys.
- **`issei env relax <slug> | --all [--dry-run] [--json]`** and **`R`** in a gitops project's env tab (both layouts): one step for the keys a store from before 5.0.0 made secret only because the `.env` had them. A key is one when a stored value of it is flagged secret, you have not marked it either way, no gitops environment has it, and neither its name nor any stored value of it (a URL with a password) says secret. Each is marked plain exactly as `issei env mark <slug> KEY --plain` does (your mark: a refresh keeps it; `--secret` puts one back). Names only, never a value: `acme: 3 keys were secret only by the old rule and are plain now: PORT, FEATURE_X, CACHE_URL (issei env mark acme KEY --secret puts one back)`, `acme: nothing to relax`; `--dry-run` changes nothing; `--json` `[{"project","keys","applied"}]`; an unknown project exits 1. `R` asks first, naming the keys. Nothing is ever made plain without one of the two. Where you will meet them: a refused launch adds one info line after `secrets missing for …` (`3 of these are secret only by the pre-5.0 rule (PORT, FEATURE_X, CACHE_URL): issei env relax acme makes them plain`; the `fail` event's `reason` is unchanged, the line is a `preflight` info like the venv one), in the terminal and the TUI's pre-flight alike; the env tab shows one notice line naming up to five and `R` while there are any; a refresh or onboarding report adds the same sentence (`--json`: `old_rule`).
- **Attaching VS Code to a debug run.** For each app whose debugger listens, the configuration VS Code needs, with absolute paths so it works wherever it is pasted (`.vscode/launch.json`'s `"configurations"`, your user settings' `"launch"`, a workspace file): debugpy by `connect` (`127.0.0.1:<port>`) with its folder mapped to itself and `justMyCode: false`, node by `address` / `port` / `cwd`, lldb by `pid`; named `Attach <app> (issei)`. Where: one log line per app at `debug_ready` on the running screen; **`C`** on the running screen copies all of them (as `y` copies the log); `issei launch --mode debug`'s text prints it under the `debugger listening` line; **`issei debug attach-config <slug> [app] [--json]`** prints it while a debug run of the project is up (exit 1 and one line when none is). When the project's own `.vscode/launch.json` (or the app folder's) already has an attach config on that port (`debugpy` / `python`, `node` / `pwa-node`), that one is named: `VS Code: run "Attach api" (your launch.json)` (read only; `--json` `vscode`). Nothing of it is written anywhere; no value of the app's env is in it. `--json`: `[{"app","adapter","port","pid","cwd","listening","config","vscode"}]`. The text output gains lines after `debug_ready`'s; no event or `--json` field changed.
- **`B` on an Apps row of the project-first layout** debugs the app waiting for its debugger before its first line (`--debug-wait`), for an editor you attach from: an early breakpoint is not run past before you attach. `b` is as before.
- `issei launch … > /dev/null` with no terminal keeps running: macOS's `poll` says `POLLNVAL` for `/dev/null`, which was taken for a reader that went away and stopped the launch at once as "stdout closed". `POLLNVAL` now counts only when fd 1 is really gone (`fstat` fails); a closed pipe still stops it.

### Changed
- **A key only the project's `.env` has is a secret only when its name says so.** At onboarding and refresh of a gitops project, a key the env file has and no gitops environment has is still stored for `local` and `dit` (origin `.env`), but flagged secret only by the name rule or a URL-with-password value; any other (`PORT`, `LOG_LEVEL`) is a plain value: shown unmasked, simply empty in `xq1` / `prod` / the rest, never a `- needs value` placeholder and never a reason to refuse a launch. Before, every such key was a secret, so `PORT` blocked launches in every higher environment (`secrets missing for xq1: PORT`). A store from before keeps what the old rule stored: nothing is unmasked on a guess; `issei env relax` (above) makes them plain when you say so. The onboarding / refresh note `N key(s) not in gitops (S secret, P plain)` counts by the flags the store holds (your marks, the stored values'), not by the name rule alone, so on such a store it no longer calls a key plain that is still a secret.
- **The secret name rule is wider** (`envfile::is_secret_key`, the one rule for the `.env` import, a new value's flag, the classic per-app import, the masking of an app's output and of a `fail` event's `tail`, and the masked `KEY=value` settings): besides `secret`, `password`, `passwd`, `token`, `api_key`, `conn_str`, `dsn`, `private_key`, now `credential`, a word holding `PWD` (`DB_PWD`; not the shell's `PWD` / `OLDPWD`), a word `AUTH` (`CLIENT_AUTH`, `AUTH_HEADER`; not `AUTHOR`, not `OAUTH_…`, not `AUTH_ENABLED` / `_MODE` / `_TYPE` / `_PROVIDER` / `_METHOD` / `_SCHEME` / `_REQUIRED` / `_DISABLED`), a last word `KEY` (`KEY`, `ENCRYPTION_KEY`, `SIGNING_KEY`) unless the word before names a lookup (`PORT`, `SORT`, `PARTITION`, `PRIMARY`, `FOREIGN`, `HASH`, `RANGE`, `ROUTING`, `LOOKUP`, `CACHE`, `GROUP`, `PUBLIC`, `MAP`, `INDEX`, `SHARD`, `QUEUE`, `TOPIC`, `BUCKET`), and `ACCESS_KEY` (`AWS_ACCESS_KEY_ID`). The exceptions stay: a name ending `_PATH`, `_URL`, `_HOST`, `_ENDPOINT`, `_NAME`, `_ORDER` is not a secret by name. One value marks its key a secret whatever the name: a URL with a password in it (`scheme://user:password@host…`, the password not empty: `DATABASE_URL=postgres://app:pw@db/app`); a URL without one is plain; nothing else about a value is looked at. The owner's mark wins over all of it.
- `local`'s port key is detected from the keys gitops gives the dev environment (`SVC_PORT`), and from every plain key only when gitops names none; a `PORT` only the env file has (plain now) never hides gitops's port key. Before, the secret flag kept it out.
- **A Python app with no venv is not started.** An app that runs Python (by kind or command), whose *venv* is `auto` or a path, with no venv found, is a pre-flight **error** (it was a warning): `python app: no venv found for <app> (looked in <folder> …); it is not started: run `uv sync` in <folder> first, or name one: issei app set …`. Nothing starts, in either layout or from the CLI, `--force` or not; the CLI also reports it as the existing `fail` event and exits 1. An app started through `uv run` is no exception: issei runs every `uv run` with `--no-sync`, and `uv run --no-sync` with no venv makes an empty `.venv` in the app's folder and dies on the first import (only a `uv run` that syncs would make the venv itself; `--frozen` / `--locked` still sync). `venv = off` is unchanged. Issei never runs `uv sync`.
- A newly found Python app with no `main.py` / `app.py` / `server.py` is guessed a service, not a task, when its run command serves (uvicorn, gunicorn, hypercorn, daphne, granian, `python -m http.server`, `manage.py runserver`, `flask … run`, or a `{port}` placeholder; a literal `--port N` becomes its default port) or `[tool.issei] port_key` is set; `[tool.issei] role` still wins. Stored apps keep their role.
- `issei env show --json` lists a gitops project's environments in the one env order (`local, dit, xq1, prod` by default), as the text output and the env tab do (4.1.0 kept the store's order there).
- **The TUI tears down on SIGHUP, SIGTERM, a lost terminal and a panic** as `x` and `q` do: every app it started is stopped (SIGTERM, the *term grace*, SIGKILL: the CLI's grace), every `.env` is put back byte for byte with no `.env.issei.bak` left, the run is journalled as ended, the terminal is handed back where there still is one, and issei exits 0 (a panic goes on as the panic after the teardown). The handlers only set a flag; the loop sees it within a tick. When the screen cannot come back to it (crossterm's reader spins on a terminal that hung up; an `E` editor is in the foreground) a watcher thread does the same teardown 1.5 s later and exits. Before, closing the terminal tab left every app running and every `.env` replaced until the next start's restore prompt. A terminal that is not issei's controlling one (no SIGHUP when it closes) counts too: stdin and the screen's terminal are polled for input readiness, since macOS reports a pty whose master closed only then (`POLLIN | POLLHUP`; asked for nothing it says nothing); a hang-up or an error is the loss, readable input is not, nothing is read.
- **Open editor on debug** opens the editor once per project, on the project's folder, when every debugged app of that project listens (`debug_ready`), not at spawn on the selected project: VS Code's default `--wait {files}` became `code <root>` run in the root (a detached GUI editor is not waited on, so `--wait` / `-w` is left out; `{root}` in the args is used as given). Two projects in one run open two windows, one each. A terminal editor is never started under the TUI on its own (one line: press `o`). `o` opens the debugged project's folder (the selected one with no run) the same way; with no editor at all (`o` or a debug run) one line says so instead of an IO error.
- **A folder + launch.json row says which port each key uses.** When the launch config's app is set to another port than the folder's app, the row shows both (`:8101 b:8103`) and a line under the Apps says `api: Enter runs :8101 (folder); b debugs :8103 via "api (vscode)"`; the running screen shows the port the run got. One row, as before; a config with no port of its own shows the folder's alone.
- After `E` (or anything that leaves a status line) the store view's right pane no longer ends one row above the list beside it: the pane beside a view that draws a status line in its own bottom row leaves that row too (both layouts; the project-first page drew the line twice under its env view).
- The classic env grid's `E` / `A` with no editor anywhere (the setting empty, no `$VISUAL` / `$EDITOR`) say so in the same one line as a gitops project's `E`, and open nothing.

## [4.1.0] — 2026-12-08

Mass edit of a gitops project's env, one environment at a time, and one order for its environments everywhere they are listed. *Upgrading:* nothing to run (no schema change).

### Added
- **`E` on a gitops project's env tab opens the environment under the cursor in your editor** — Issei's own *editor command* / *editor args* setting, the one a debug launch opens (`$VISUAL` / `$EDITOR` only when the setting is empty; with none at all, one line says so and nothing is opened). The file is `KEY=value` lines: every key with a value, then each secret with no value as an empty `KEY=` under `# missing secret`, so filling a higher environment's secrets is open, type, save. While the grid masks secrets a filled secret is written as `********` (left as it is, the value is kept); after `*`, or with *mask secrets* off, the file holds the values in plain text. Saving applies only what differs from what was handed out: a changed value is stored (origin `edited`), a new line is a new key, a line taken out (or emptied) removes its value — a secret's goes back to `- needs value`, a value gitops gave is kept blank and `edited` so a refresh does not bring it back (`t` does) — and one line says what happened: `saved xq1: 2 changed (2 secrets filled), 0 new, 0 removed; 1 of 3 secrets missing for xq1`. A file that does not parse (or a `********` where there was no value) changes nothing and names the line, never quoting it. An editor that exits non-zero (`kludge`'s `:cq`) changes nothing. The file is `0600` in issei's own `tmp` folder (never the project folder) and is removed when the editor returns, whatever happened.
- **`I` imports a file into the environment under the cursor** (merged: its values stored, its new keys added, nothing removed, a blank never clears a value), and **`S` sets one key in one environment across apps** (a gitops project's value once per project, any other app its own; an app the environment does not exist for is skipped and named).
- **`issei import <slug> <app> <file|-> --env <env>` works on a gitops project**: `--env` is any of its environments (or local / dev / qa / prod as a launch maps them); the same merge as `I`, one counts line, never a value; a file that does not parse exits 1 and changes nothing. A project without gitops imports exactly as before.
- **A setting for the order of a gitops project's environments**, *gitops: env order* (`issei settings set gitops-env-order`), default `local, dit, xq1, prod`: the names it lists come first in its order, any other environment goes before `prod` in name order. It orders the env tab's columns, the copy / set-across env hints, the Apps tab's line, onboarding and refresh reports, the error listing a project's environments and `issei env show`'s text. `issei env show --json` keeps the store's order (Pluck reads that array).

### Changed
- The text that turns edited `KEY=value` text into store changes (`storeenv::text`: parse, diff, apply, summary, refuse on a bad line) is separate from how the text is obtained, so the editor can be replaced without touching it. The classic env grid's `E` / `A` share the same editor launcher with it, unchanged.

## [4.0.0] — 2026-12-07

A gitops project's env lives in issei's store and is edited there: gitops is only imported, the project's `.env` fills the lower environments, and every other environment shows its secrets as `- needs value` until you fill them. Major, because the store moves: the `.env` secrets stored for every environment become values of `local` and `dit` only, so a launch against a higher environment no longer gets them on its own. *Upgrading:* nothing to run: the store migrates itself to schema v14 on the first open (a copy from before is kept as `issei.db.pre-4.0.0`), keeping every value. Fill the higher environments' secrets in the env tab or with `issei env set`.

### Changed
- **The store is the source of truth.** Gitops never holds a secret; it is read at onboarding and on refresh. Each stored value remembers where it came from (`gitops`, `.env`, `edited`) and what gitops last gave.
- **The `.env` is the template.** Its secret keys appear in every environment; its values fill `local` and `dit` only. Every other environment shows the key as `- needs value`; a secret is never copied upward on its own. A project with neither `local` nor `dit` keeps its secrets for every environment, and a secret gitops also has keeps its old place, so those launch exactly as before.
- **The env tab of a gitops project is editable**, with the env tab's keys: `Enter` / `i` edit a cell, `a` add a key to every environment, `d` delete one (asks), `#` secret, `c` copy a column into another's empty cells, `*` reveal (with *mask secrets* on), `/` filter. A line counts the missing secrets per environment (`3 of 9 secrets missing for xq1`); the last column is where the value under the cursor came from. The footer always shows the reveal and edit keys.
- **`r` never writes over an edit.** A refresh adds new keys, updates the values you never touched, and keeps a value you edited, marked `gitops differs`; `t` takes gitops's value for it. One line says `N added, N updated, N differs` (and `N removed` when gitops dropped untouched keys). `issei refresh` prints the same line.
- **Launches use what the grid shows**, and pre-flight names a secret with no value (`secrets missing for pac: API_KEY, …`) before anything starts; `--force` starts without them. `launch --json` / `--events` report it with the existing `fail` event, one per app, and exit 1; no new event type.
- `issei env set / unset / show` work on a gitops project's store env: the env is any of its environments, or `local` / `dev`; `--json` rows gain `origin` (and `needs_value`, `gitops_differs` on `show`); every existing field is kept.

### Added
- A contract test pins what Pluck, Ply and Kludge read from issei: the events file (0600, JSON lines; `planned`, `debug_ready`, `debug_fail`, `fail`, `down` and their fields, compared with Pluck's own fixtures when they are in the tree), the fields of `list --json` and `profile list --json` (read from Pluck's parser), and each app's own project folder as `debug_ready.cwd` in a profile spanning two projects.

## [3.8.0] — 2026-12-07

### Added
- **Onboarding reads the project's VS Code debug configs.** The apps step lists, under the detected apps, every `"request": "launch"` config in `.vscode/launch.json`, in each app folder's `.vscode/launch.json` and in a root `*.code-workspace` (`launch.configurations`), grouped by file: name, type, folder and the command issei would run (`python` / `debugpy` program or module, `node` / `pwa-node` program or runtime, `lldb` / `codelldb` program or `cargo` build; `${workspaceFolder}`, `${workspaceFolder:name}` and `${workspaceFolderBasename}` resolved). One that can run is checked unless a detected app already sits in its folder; a checked one is stored as an app of its own (id from its name, unique in the project), its `env` in the app's local env (dev / qa / prod get the keys blank), `envFile` as its env file, a `--port N` / `-p N` / `PORT` in env as its port. Attach entries, `${file}`, `${input:…}`, `${command:…}` and unknown types are listed dimmed with the reason and cannot be ticked; issei's own attach entries are not listed. A broken or huge file is one note. The files are only read, never written.
- `issei onboard --vscode all|none|'Name,Name'` chooses which configs become apps (default as in the TUI); the report lists them, and `--json` has a `vscode` array (`name`, `type`, `file`, `dir`, `command`, `app_id`, `onboarded`, `reason`, `env_keys`; never a value).
- `issei add` and the story pick-up, which ask nothing, list the configs and take none.

## [3.7.0] — 2026-12-07

Onboarding cannot dead-end any more (from the first use at work: the env file was not recognised, and the gitops repo's URL typed at the gitops step was taken for a folder, so nothing could be tested). *Upgrading:* nothing to run: the store migrates itself to schema v13 on the first open (a copy from before is kept as `issei.db.pre-<version>`); projects onboarded with a gitops folder keep working as they are.

### Added
- **The gitops step takes the repo's URL.** "Gitops for this project: a folder, or the repo's URL (empty: none)". Any of: a folder (absolute, `~`, relative), a checkout of the whole gitops repo (the project's folder is searched for in it), `https://github.com/<org>/<repo>` (with or without `.git` or a trailing `/`), the URL as the browser shows it (`…/tree/<branch>/<folder>`, `…/blob/<branch>/<file>`), `git@<host>:<org>/<repo>.git`, `ssh://…`, `#<folder>` after any of them, and `<org>/<repo>` (on the host of the project's own GitHub, else github.com) when no such folder exists.
- **A repo is read without cloning it.** First a clone already on disk is looked for (next to the project, or next to any project issei knows, or in the browse and clone folders; its git remote is compared by host, org and name, any case, any URL form) and read as it is. Otherwise the repo is read through your own `gh`: one call lists every path, then only the values files the project needs are fetched (a very large repo is listed folder by folder). Nothing is cloned and nothing is written to disk. `issei refresh` and `r` read it the same way again. GitHub and GitHub Enterprise only; for GitLab or anything else, clone it and give the folder.
- **Finding the project's folder in the repo.** The folder the URL names; else the top when it holds `values.yaml` (or `envs/`); else the one folder named like the project (its name, slug, folder or GitHub repo; any case, `-` and `_` the same); else a short list of the folders that hold `values.yaml` to pick from (type to filter). `issei onboard` lists them with the exact `--gitops '…'` to pass for each and exits 1 (at a terminal it asks for the number).
- **The env file step** (new, between *library?* and *GitHub*): every env file of the project, the likeliest first: `.env`, `.env.local`, other `.env.<name>` (`.env.development`, `.env.dev` first), `<name>.env`, `env`, at the root, in `env/` and `config/`, and in each app's folder. Samples (`.env.example`, `.sample`, `.template`, `.dist`), backups (`.bak`, issei's own `.env.issei.bak`) and vaults are never offered. Pick one (↑/↓, type to filter), type a path from the project's folder, or none. The choice is remembered with the project and is the file secrets are read from on every onboard and refresh. `issei onboard --env-file PATH|none`; at a terminal it is asked. A project onboarded before this (or with no answer) uses the first file found, then each app's own `.env`, as before.
- `docs/security.md`: `gh` is a new destination (what it is asked, when, and that no token passes through issei).

### Changed
- **No step strands you.** A wrong answer at the gitops step leaves you on the step with what you typed still in the field and one line under it saying what to do instead (`gh` not installed or not logged in to that host, not found or no access, not GitHub, no such folder, a folder with no `values.yaml` in it), and "leave it empty and press Enter to skip for now" (`o` on the project row asks again). Finding the gitops runs in the background with a "reading acme/gitops on github.com…" line; Esc stops waiting and keeps the field.
- Pasted or typed answers are tidied at every step: the first line only, surrounding quotes, a trailing `/`, shell-escaped spaces (`my\ folder`). A path to a file where a folder is asked (say `values.yaml`) uses its folder; a folder where the env file is asked names the file in it to type.
- Detection: an app with no env sample takes its keys (port key, default port) from its own env file whatever its name (`.env.local`, `.env.development`, …), not only from `.env`, and imports it as its local env; the note says which file. "no env sample found" now says that onboarding asks for the env file.
- Schema v13: `project_onboarding` gains `gitops_host`, `gitops_repo`, `gitops_ref`, `gitops_sub` (where the gitops came from when it was named by a URL) and `env_file`. Nothing else changes; a v12 row reads as before.

## [3.6.0] — 2026-12-06

Project onboarding with the env in the store (part 1). *Upgrading:* nothing to run: the store migrates itself to schema v12 on the first open (a copy from before is kept as `issei.db.pre-<version>`). A project that is never onboarded launches exactly as before.

### Added
- **Onboarding** (`issei onboard <path|slug>`, and in the TUI after a scan or with `o` on a project row): whether the project is a library (then nothing else is asked; a library has nothing to run and no env), its GitHub (read from the repo's git config; when there is none it asks, and "no" is fine), and its folder in the gitops repo (optional). At a terminal the CLI asks what its flags leave open (`--library`, `--github URL` / `--no-github`, `--gitops DIR` / `--no-gitops`). Running it again on a stored project changes the answers and keeps the secrets.
- **The env from gitops, per environment.** The gitops folder's `values.yaml` is the base and `envs/<env>/values.yaml` each environment's own values over it; the environments are whatever folders are there (`dit`, `pac`, `prod`, `xq1`, …). The values are the plain `KEY: value` pairs of a mapping named `environmentVars`, found at any depth (a Kubernetes-style `- name: / value:` list is read too; a key set to `null` in an environment is unset there). Region files, `Chart.yaml`, `terraform.tfvars` and `terragrunt.hcl` are not read. The YAML is read by a small reader of its own (`gitops::yaml`): the YAML crates available are unmaintained and `cargo audit` refuses them.
- **Nothing about the layout is fixed.** New settings (Settings tab, group *gitops*; `issei settings set gitops-…`): *values key* (`environmentVars`, any case), *values path* (a dotted path to the mapping, for when the name finds none or several), *envs folder* (`envs`), *values files* (`values.yaml, values.yml`), *dev env* (`dit`), *qa env* (empty), *prod env* (`prod`). A project can override each one, stored with it (`issei onboard … --values-key / --values-path / --envs-dir / --values-file / --dev-env / --qa-env / --prod-env`). When nothing is found the error says what was looked for, in which folder and file, and the setting that changes it; a folder that cannot be read stores nothing.
- **Secrets**: the keys the project's `.env` has (the root's, then each app's own) that no gitops environment has, with a value. They are stored encrypted in the store, flagged secret, once for every environment, and never printed: reports and `--json` name keys and counts only, `master` and `dbenv` mask them, the TUI always masks them.
- **`local` is derived, not stored**: the dev environment (`dit`) with the app's own host keys set to `localhost` and its port key(s) set to the app's port, worked out when asked, so a refreshed dev flows through.
- **Launches use the store's env** for an onboarded project with gitops environments: `--env local` (the default) → `local`, `dev` → the dev environment, `qa` / `prod` → the *qa env* / *prod env* settings, and `issei launch --db-env <name>` picks any (`pac`, `xq1`, …). The project's own `.env` is never read for it (a merge env policy is not applied, and pre-flight says so). Pre-flight shows which env each such app gets (`env: local = dit with SVC_PORT, SVC_HOST local + 2 secrets`), the Run tab's plan line and the running set's title show `local (store)`.
- **Refresh**: `issei refresh <slug>`, `r` on the Env tab of an onboarded project, and `r` on a project row (with the rescan) read the gitops folder again: environments and values replaced (what changed is listed by key), secrets kept even when the `.env` is gone, new `.env` keys added as secrets, a secret whose key gitops now has is kept and gitops wins at launch.
- **The master env list** (`issei master [--env E] [--json]`, the store tab's `master_env` table): every key of every onboarded project per environment (`*` = the secrets), the projects that have it, and whether their values are common or differ (with the common value, masked for a secret). Rebuilt on every onboard, refresh, project removal and rename; `master_env_projects` keeps each project's value, for filling env on the fly later.
- **Run / debug configs copied at onboarding** (`run_configs`): each app's run, debug and test commands as the launch would make them (a debug command derived from a Python run command, as at launch), with the debug kind, program and port key; refreshed with the env. Part 2 (run / debug profiles) builds on this table.
- `issei dbenv <slug> [--env local|dit|…] [--app ID] [--json]`: the env a launch would write, from the store, secrets masked.
- TUI: the onboarding steps (apps › library? › GitHub › gitops) on one overlay; a scan that finds no apps opens it too (a library, likely) instead of an error. The Env tab of an onboarded project shows its store env read-only (every key × `local` and each environment). The Apps tab says how the project was onboarded.

### Changed
- Schema v12: `project_onboarding`, `project_envs`, `project_env_vars`, `master_env`, `master_env_projects`, `run_configs`. Nothing existing is changed.

### Changed
- **`?` shows the keys in the layout every klugutils product shares** (`shared/klug-help`): **Type** first (what you can type into from the tab and the key that opens it: a story's key, the agent's chat, the env filter, a profile name, …), then **Shared keys** (`?`, `1-9`, `[, ]`, `q, ctrl+c`), then **Issei keys**: the tab's own (its status-bar hints, under the tab's name) and the ones every tab has (`h/j/k/l`, arrows, `g G J K`, Esc). It is built each time from the shell's key table (`tui::keys::SHELL_KEYS`, which the status bar reads too) and the tab's hints, so it cannot drift from the keys. Browse's own `?` uses the same layout.
- **The help filters as you type** (every word must match a row, its group or its section) and **scrolls** with the arrows, PgUp / PgDn and Home / End when it does not fit (it was cut off). Backspace edits the filter, Esc clears it and then closes the help, `?` and Enter close it while the filter is empty. `q` is now filter text inside the help (Ctrl-C still quits).

## [3.5.0] — 2026-12-05

### Changed
- **The store is always in `~/.klugutils/data/issei`.** It was used only once it existed, with `~/.config/issei` (or `$XDG_CONFIG_HOME/issei`) as the fallback, which left machines half in one folder and half in the other. Issei no longer looks in the old folder to find its store (`ISSEI_HOME` still wins); when the old one still holds the store and the new one does not exist, issei starts on the new, empty folder and says once on stderr `issei: your files are still in <old folder>; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.`. The recovery recipient is read only from `~/.klugutils/recovery.pub` (after `DHISHUMB_RECOVERY_PUB`).
- **`install.sh --migrate` has ended.** It refuses at once, changing nothing, and says `issei: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.` Every other mode refuses the same way, changing nothing, while `~/.config/issei` (or `$XDG_CONFIG_HOME/issei`) is a real folder and `~/.klugutils/data/issei` is missing (`ISSEI_HOME` unset): that folder was never moved, and this build would not read it. `tests/migrate.rs` now checks those refusals.

## [3.4.1] — 2026-11-25

*Upgrading:* nothing to run. macOS is unchanged.

### Fixed
- **Linux: issei never raises the keyring's unlock dialog by itself.** A locked login keyring made the Secret Service show its unlock dialog (gcr-prompter), which grabs the whole keyboard and pointer. Before this, a call without `--json` asked whether or not a person was there, and waited for an answer with no time limit (2026-11-25). Now every Secret Service request first reads the default collection's `Locked` property, which never prompts. While the keyring is locked, or there is no default keyring, nothing is asked: the call fails at once with `issei: the Secret Service is locked, so the store key cannot be read (account …); unlock the login keyring, or run in a terminal: issei store unlock`, or `issei: the Secret Service has no default keyring, …; to make one run in a terminal: issei store unlock`. `issei store unlock` run at a terminal is the one call that may ask. After one request that fails or runs out of time, the process asks nothing more.
- **Linux: a call with neither stdin nor stderr on a terminal is a program's call**, `--json` or not, so it waits at most 5 s. A call at a terminal waits up to 120 s, long enough to type the keyring's password.
- `scripts/keyring-locked.sh` (Linux) proves this on a D-Bus bus, gnome-keyring and Xvfb of its own. With no default keyring, and with a locked one (headless with or without `--json`, and at a terminal), calls refuse in milliseconds and no dialog appears. `store unlock` at a terminal raises the dialog, and the password typed into it unlocks the keyring. An unlocked keyring and no Secret Service behave as before.

## [3.4.0] — 2026-11-24

**3.4.0** (minor: issei runs on Linux). The store key lives in the
Secret Service there, `y` copies through the X11 clipboard, and the
installer has its Linux path. macOS is unchanged. *Upgrading:* nothing
to run on macOS. On Linux run `./scripts/install.sh` with a Secret
Service running (gnome-keyring, unlocked at login).

### Added
- **The store key on Linux** is kept in the Secret Service
  (gnome-keyring), through keyring 3 as Ply and Yoink, under the same
  service and account as the Keychain (`dev.dhishumb.issei` / `db-key`,
  a scratch folder's `db-key-<hash>`), as 64 hex digits. A program's
  `--json` call waits at most 5 s for it, then says `the Secret Service
  did not answer within 5s … run once in a terminal: issei store
  unlock`; a locked keyring says `the Secret Service is locked …`.
- **No Secret Service, no store:** issei says `no Secret Service (start
  gnome-keyring); the store stays closed` and exits non-zero. It makes no
  key it cannot keep and writes no key file. The recovery key
  (`db-key.age`) works unchanged.
- **`y` on the Run tab copies on Linux** through arboard (X11), with one
  clipboard handle kept for issei's life (an X11 copy lives only while
  its owner does). macOS keeps `pbcopy`.
- **`install.sh` on Linux:** `~/.local/bin` as before, no code signing
  (one line says so), the Secret Service named in its messages, and a
  warning when `lsof` (debug mode's port check) is missing. `lsof` is
  documented as a Linux dependency (INSTALL, README).

### Fixed
- **`install.sh --migrate` on Linux** saw every move as across volumes:
  `stat -f %d` is GNU stat's file-system status (free inodes), not the
  device. Linux now asks `stat -c %d`; macOS is unchanged.
- `url` 2.5.9 (RUSTSEC-2026-0592, a stack overflow in `Url::origin()`
  on nested `blob:` URLs), under reqwest.
- Messages about the key name the platform's store: "this Mac's
  Keychain" on macOS (the words Pluck matches), "this machine's Secret
  Service" on Linux.

## [3.3.0] — 2026-11-20

**3.3.0** (minor: reads the klugutils folder, and `install.sh
--migrate`). The store opens from `~/.klugutils/data/issei` once that
folder exists, with the same Keychain item. *Upgrading:* nothing to run;
`klug migrate` (or `./scripts/install.sh --migrate`) moves the store
when you choose to.

### Added
- **Kludge's store follows Kludge.** The repo-knowledge lookup opens `kludge.db` in Kludge's data folder (`~/.klugutils/data/kludge` once moved, else `~/.kludge`), so it keeps working after `klug migrate`.
- **The klugutils folder.** The store is `$ISSEI_HOME`, else
  `~/.klugutils/data/issei` (`$KLUG_HOME/data/issei`) once that folder
  exists, else `~/.config/issei` (`$XDG_CONFIG_HOME/issei`) as before.
  The rule comes from klugutils' `shared/klug-paths`, the one copy every
  product reads.
- **`./scripts/install.sh --migrate`** (what `klug migrate` runs in
  place of `--upgrade`, once per Mac): builds, renames `~/.config/issei`
  to `~/.klugutils/data/issei` (one rename on one volume, no copy),
  installs as `--upgrade` does, and checks that the installed issei
  reads the store from there and opens it with its key (`doctor
  --apply`, then `store unlock`). On any failure the folder is renamed
  back, the previous binary restored, and the exit is non-zero. It
  refuses, changing nothing, while `ISSEI_HOME` is set, when the store's
  key is not under the Keychain account `db-key` (a store under
  `$XDG_CONFIG_HOME`: after the move its key would be looked up under
  another account), when both folders hold a store, or when they are on
  different volumes. Run again, it moves nothing.
  `KLUG_MIGRATE_FAIL_AFTER=rename|install` injects a failure, for tests.
- **Signing:** `SIGN_IDENTITY` names the identity; with none named,
  `klugutils-codesign` when it exists (`klug identity create`), else
  `issei-codesign` as before. `ISSEI_CODESIGN_CERT` and
  `ISSEI_SKIP_CODESIGN` still win. `BIN_DIR` overrides `$PREFIX/bin`.
- **`KLUG_SCRATCH=1`:** an install into a scratch HOME signs ad-hoc and
  never looks up or makes a certificate; it is refused when HOME is your
  real home.
- `issei store where [--json]` (hidden, for the installer): the store's
  folder, the old and the new one, each with its Keychain account. Reads
  no key.
- `tests/migrate.rs`: `--migrate` in a scratch HOME on the test key: a
  story made in `~/.config/issei` is read from `data/issei` afterwards;
  a failure injected after the rename, after the install, or in the
  post-check leaves the old folder and binary in place; a hashed store
  is refused, and so is a scratch install into the real home.
  `ISSEI_MIGRATE_OLD_BIN` makes the old store with another build (it
  passes with a 3.2.1 debug build).

### Changed
- **The Keychain account** is `db-key` for the real folder, old
  (`~/.config/issei`) or new (`~/.klugutils/data/issei`), under the
  passwd database's home, and only while neither `ISSEI_HOME` nor
  `KLUG_HOME` is set. Any other folder keeps the hashed account it had
  (`db-key-<12 hex of sha256(canonical dir)>`, unchanged). An
  `ISSEI_HOME` that names `~/.config/issei` itself now gets the hashed
  account. `$XDG_CONFIG_HOME` still never makes a folder real.
- **The recovery recipient** is `$DHISHUMB_RECOVERY_PUB`, else
  `~/.klugutils/recovery.pub` when it exists, else
  `~/.config/dhishumb/recovery.pub`. `store seal` names the file it
  looked for.

### Removed
- `ring` as a direct dependency (it hashed the account; klug-paths
  does now). It stays in the tree under rustls, and the key tests use it
  to check that the hash has not changed.

## [3.2.1] — 2026-11-19

**3.2.1** (patch: hygiene, no behaviour change). Builds without a
warning on Rust 1.100. *Upgrading:* nothing to run.

### Removed
- The `tracing-appender` and `glob` dependencies: nothing used them
  (on any platform, or in a build script), and Cargo 1.100's
  `unused_dependencies` lint, on by default, warned about both.

## [3.2.0] — 2026-11-17

**3.2.0** (minor: the stories list gains your Jira). Land on the story
tab and see your open Jira stories. *Upgrading:* nothing to run.

### Added
- The stories list (tabs 4 and 5) shows *your Jira* under the stored
  stories: the issues assigned to you that are not done, the same
  search as `story find @me`, newest updated first, minus the stored
  ones, dim, each with its status. It is asked in the background the
  first time a stories tab shows (the stored stories never wait) and
  again on `f`. Enter or `a` on one adds it as `a` with its key does
  (fetched by the story API or Jira, selected); `s` then picks it up.
  The story pane shows a Jira row's summary and status. Only with
  *jira url* and *jira token* set: with the story API alone nothing is
  asked. A refused token or another failure is one dim line in the
  group, never a dialog. Setting or clearing the token in Settings is
  followed on the next render.
- New key `f` on the stories list: ask Jira again.

### Security
- chrono replaced by jiff: RUSTSEC-2026-0543 marks chrono unmaintained
  (no fix will come). Every stamp issei writes keeps its form (RFC 3339
  UTC to the second in the store, microseconds in the log, local
  `YYYYmmdd-HHMMSS` in saved logs and exports).

### Unchanged
- The CLI: `story find @me --json` is as in 3.1.0.

## [3.1.0] — 2026-11-12

**3.1.0** (minor: a new verb). Look Jira issues up by key or by
person; SQLCipher 4.20 for a SQLite advisory. *Upgrading:* nothing to
run (the store's form is unchanged; 3.0.0 still opens it).

### Added
- `issei story find <query> [--all] [--json]`: a key in any case
  (`proj-2134`), an issue URL, `@<userid>` (the assignee: the username
  on Server / Data Center; the email, a name or the account id on
  Cloud, looked up) or `@me`. A search lists open issues
  (`statusCategory != Done`; `--all` adds done ones), newest updated
  first, at most 50. `--json`: `[{key, summary, status, type, assignee,
  updated, url, stored}]` (`updated` RFC 3339 UTC, `stored` = the store
  has it). Nothing is stored. Exit 3 when there is no Jira URL / token
  or Jira refuses it (401 / 403), 1 when the issue or user is not
  found, 2 on a usage error. Cloud searches go to `/search/jql` (the
  old `/search` is gone there).
- `issei fake story --cloud`, and the fake Jira answers `serverInfo`,
  `user/search` and a search, for the tests.

### Security
- rusqlite 0.42: SQLCipher 4.20.0 on SQLite 3.54.1, for RUSTSEC-2026-0502
  (CVE-2026-119375 in C SQLite). Checked both ways: a store written by
  3.0.0 opens under 3.1.0 and 3.0.0 reads one 3.1.0 wrote.

### Changed
- A story key is documented as `[A-Za-z][A-Za-z0-9_]*-[0-9]+` in any
  case; `story add pay-12` stores `PAY-12` (it already did; now tested
  and said).

## [3.0.0] — 2026-11-11

**3.0.0** (major: the story flow, keys and the store change). The story
flow is four steps you move through, with no git: get the story (edit
it in place), select the repos (suggested from your stored projects
when a local model answers), answer four required questions, read and
edit the plan in the Agent tab, then `s` starts the agent; `b` opens
kludge's Git tab when the story is ready to test. Every app gets its
own run profile, profiles start in order (each app once the one before
it is up), and one launch can debug some apps and run the rest, with a
`debug_ready` event once each debugger listens. `uv run` never syncs.

### Upgrading

`git fetch --tags && git checkout v3.0.0 && ./scripts/install.sh
--upgrade`. Nothing to run: the store migrates itself (schema v11, kept
as `issei.db.pre-3.0.0` first) and every existing app gets its default
run profile once. `issei story prep` is gone (Pluck 3.25.0 stops
offering it); the *branch template* and *base branch* settings are gone
too (a stored value is ignored). launch.json entries are now named
`issei: …`; the next debug run replaces the old `pr: …` ones.

### Changed
- **The story flow has no git.** Pick-up no longer fetches,
  fast-forwards, checks out or cuts branches, refuses no dirty tree and
  needs no git repo at all; the agent works in the repos as they are.
  `issei story prep`, the story tab's old `b` (cut branches),
  `work::git::prepare` and the *branch template* / *base branch*
  settings are removed. The plan's rules say "work in the repos as they
  are; never switch branches, commit or push unless asked".
- **Four visible steps in the Agent tab.** Repos (a local model, when
  one answers, suggests stored projects: Enter accepts; without one the
  chat says so in one line), then the four planning questions, now all
  required (an empty answer asks again; `s` no longer skips them), then
  the plan written and shown in a plan pane, then `the agent has not
  started — press s to start`. `s` starts the agent on the file as it
  is on disk.
- **The plan and the story text are edited inside the TUI.** A new
  text area (`e`; Esc saves; no chords) replaces the jump to the
  external editor for the plan (`w`, which now writes it and shows it
  in the Agent tab) and for the story text (`e`, and `a` / `n` with
  nothing to fetch). `r` (fetch again) asks before it replaces text that
  differs from what is stored.
- **`b` on the story tab opens kludge's Git tab** (`kludge --tab g`,
  foreground, in the repo; a picker when the story has several). Without
  kludge on `PATH` it says so.
- **Every `uv run` issei spawns gets `--no-sync`** (run, test, debug,
  pre-steps), so a launch never syncs against an index first.
  `planned.argv` shows it; the stored command is unchanged.
- **Run profiles start in order.** A profile keeps its apps' order
  across projects, and a profile launch starts each app once the one
  before it is up (a service) or has exited 0 (a task). In the Run
  tab's picker the order apps are checked in is the set's order,
  numbered beside each check; `p` saves it.
- **launch.json entries are `issei: <app> (<env>)`** (was `pr: …`);
  old `pr: ` entries are replaced on the next write. A debug launch
  writes entries for its debugged apps only.
- **`A` in the env grid opens one file** with `[local]` / `[dev]` /
  `[qa]` / `[prod]` sections instead of four editor tabs. A section you
  delete leaves that env alone; an unknown or duplicate section imports
  nothing and says which line.
- `done` events are now sent (they were documented and never emitted).

### Added
- **A default run profile per app**, made when the app is stored (named
  after the app, or `<project>/<app>` when taken; local, run). Existing
  apps get theirs once with the v11 migration; a profile you delete is
  never made again, one you save over is yours. Removing an app or a
  project drops it from profiles; renaming a project follows in them.
  `issei profile list --json` gains `"default": true|false`.
- **Mixed debug and run in one launch:** `issei launch … --debug-apps
  api,web` (ids as `planned.apps[].app`; the others run). `--debug-wait`
  holds debugged apps before their first line until a debugger attaches
  (debugpy `--wait-for-client`, node `--inspect-brk`). `planned.apps[]`
  gains `mode` and `adapter`.
- **`debug_ready`** `{app, adapter, port, pid, root, cwd, launch_json,
  config}` once a debugged app's debugger is listening (debugpy: its
  LISTEN socket, never a connect, which would use up debugpy's one
  client; node: `/json/version`; lldb: at spawn, `port` null), and
  **`debug_fail`** `{app, adapter, port, reason}` when it never does,
  followed by the usual `fail` and teardown. `all_up` waits for every
  `debug_ready`. The Run tab shows a line for each.
- **`issei launch --events <path>`:** the JSON event lines to a file
  created `0600`, while the terminal gets text.
- **debugpy without the index:** when the app's venv has debugpy, the
  debug command runs the venv's python directly (no `uv run … --with
  debugpy`); otherwise pre-flight says uv will fetch it. Every debugpy
  command gets `-Xfrozen_modules=off` (no "frozen modules" warning).
- **A debug command for hand-set apps:** an empty debug command is
  derived from a Python run command (`python server.py`, `python -m
  pkg`, `uv run python …`, `streamlit run x.py`, `uvicorn …`); one
  that cannot be is a pre-flight error, never a run without the
  debugger. Detection also guesses `server.py`.
- **`issei app set <slug> <app> --run '<cmd>' --debug '<cmd>'`** (`--json`
  gains `run`, `debug`).
- **Run tab log: `y` copies** the shown log (`pbcopy`) and **`w` saves**
  it to `logs/saved/<slug>-<app>-<stamp>.log` (`0600`); both work from
  the app list, and the pane's title names them.
- **The TUI sees outside writes:** a story, project, profile or setting
  changed by the CLI or Pluck while the TUI is open shows within a
  second (`PRAGMA data_version` plus a fingerprint of what the views
  show), the selection kept.

### Fixed
- The plan file's `.issei/` is excluded in the git repo the root
  actually sits in (walking up; worktrees followed), not only a `.git`
  at the root; a root in no repo needs nothing.

## [2.2.1] — 2026-11-10

**2.2.1** (patch): a uv project's venv is found where uv puts it. When
nothing is found from the command's dir up to the project root, the
look goes on to the uv project the app belongs to (the nearest
directory up holding `uv.lock` or a `pyproject.toml` with
`[tool.uv.workspace]`, never past `$HOME`) and uses its `.venv`: a
uv workspace (an app plus custom packages, one lock and one `.venv` at
the workspace root) whose root sits above issei's project root now
runs in that venv. `UV_PROJECT_ENVIRONMENT`, when set in issei's
environment, names the venv as it does for uv (relative to that
directory, or absolute) and wins over the look.

### Upgrading

`git fetch --tags && git checkout v2.2.1 && ./scripts/install.sh
--upgrade`. Nothing to run: no store change (schema stays v10).

### Fixed
- **A uv workspace's venv above the project root.** `launch::venv::look`:
  the look up to the root first, as before, then `uv_root` (the nearest
  `uv.lock` or `[tool.uv.workspace]` from the command's dir up; bounded
  by `$HOME` when the dir is under it, else by the root) and its
  `.venv`. The nearest uv root decides: one with no `.venv` means none,
  not a venv further up. The plan line keeps its shape: `venv: <ws>/.venv
  (found in <ws>)`; `planned.venv` is `"source": "found"`, `"found_in":
  <ws>`.
- **`UV_PROJECT_ENVIRONMENT`.** With a uv root above the command's dir
  and the variable naming a venv (`bin/activate` or `bin/python`), that
  venv is used ahead of the look: `venv: <path> (found in <uv root>)`.
  Empty, or naming no venv yet (not synced), it is ignored. Under cargo
  it is set empty so the developer's shell never reaches a test.
- The no-venv pre-flight warning names the uv look too; it still starts
  `python app: no venv found`.

## [2.2.0] — 2026-11-09

**2.2.0** (minor): the work half's token and settings from the shell,
so a launcher can drive them: `issei token` (the story API's bearer
token, cached or fetched, never shown; `--refresh`, `--print` for a
pipe, `--json`), `issei token set --jira - | --client-secret -` (the
secret on stdin, never argv), `issei token clear`, `issei token test
[KEY]` (the token, then one story or Jira's `/myself`: the HTTP status
and what came back, no story text), and `issei settings get|set <key>`
for every field of the Settings tab, secrets masked and taken from
stdin only. Under cargo, tests seal a scratch store's key to a fixture
recipient, never to the user's recovery key.

### Upgrading

`git fetch --tags && git checkout v2.2.0 && ./scripts/install.sh
--upgrade`. Nothing to run: no store change (schema stays v10).

### Added
- **`issei token [--refresh] [--print] [--json]`.** The story API's
  bearer token the way a story fetch gets it: the store's while it is
  still good, else fetched from *token: url* and kept; `--refresh`
  always fetches. Prints its state only: `token: cached, expires in
  42m` / `token: fetched, expires in 1h 0m` / `token: fetched, no
  expiry given (reused for 60s)`. `--json` is
  `{"source":"cache"|"fetched","expires_at":<unix>|null,"expires_in":<secs>|null,"endpoint_host":"host[:port]"}`.
  `--print` writes the bare token to stdout for a pipe (the status
  line goes to stderr) and is refused at a terminal (exit 2); it is
  never logged. No endpoint: `issei: no token endpoint set (Settings ›
  token: url)`, exit 1; a failed fetch is one scrubbed stderr line,
  exit 1, as the Story tab shows it.
- **`issei token set --jira - | --client-secret -`.** The Jira token
  (Cloud API token or Data Center PAT) or the OAuth client secret,
  read from stdin (a terminal prompts without echo); `-` is the only
  value taken, anything else is exit 2. Prints `jira token: set (n
  chars)` / `client secret: set (n chars)`; `--json`
  `{"setting":"jira token"|"client secret","chars":n}`. A new client
  secret drops the cached bearer token.
- **`issei token clear [--jira] [--client-secret] [--cached] [--json]`.**
  No flag = all three. `jira token: cleared | was not set`, `client
  secret: …`, `cached tokens: n dropped`; `--json`
  `{"jira_token_cleared","client_secret_cleared","cached_dropped"}`.
- **`issei token test [KEY] [--json]`.** The settings tried the way a
  fetch uses them: the story API when *work: story api url* is set
  (the token first, then `KEY` through the configured method and
  body; without a KEY only the token), else Jira (`GET
  /rest/api/2/issue/KEY`, or `/rest/api/2/myself` without a KEY).
  Prints `source: …`, `token: cached|fetched, expires in …` (or `none
  needed`), `METHOD host/path → HTTP n`, and `found: KEY (summary n
  chars, status …, type …)` or `found: user <display name>`: never the
  story's text. A failed step is one stderr line and exit 1 (`--json`
  prints the object with `"ok":false,"error":"…"` and exits 1). JSON:
  `{"ok","source":"api"|"jira","site","token":{"source","expires_in"}|null,"call":{"method","host","path","status"}|null,"found":{…}|null,"error":null|"…"}`.
- **`issei settings get [KEY] [--json]` / `settings set KEY VALUE|-`.**
  Every field of the Settings tab by key: the label with its `work:`
  dropped and spaces as `-` (`jira-url`, `jira-user`, `jira-token`,
  `jira-auth`, `story-api-url`, `story-api-method`, `story-api-body`,
  `token-url`, `token-client-id`, `token-client-secret`, `token-scope`,
  `token-audience`, `token-payload`, `token-extra`, …; the tab's label
  is accepted too). `get` shows a secret as `********` and masks the
  secret values of a pairs field; `--json` is
  `{"key","label","kind":"text|bool|number|list|pairs|secret","secret":bool,"value"}`
  (an array without a KEY). `set` takes a secret from stdin only (`-`;
  a terminal prompts without echo), exit 2 for one on argv; the tab's
  own validation applies (`jira-auth: basic or bearer`, exit 1); an
  unknown key is exit 2 with the list of keys. Prints `KEY: value`
  (`KEY: set (n chars)` for a secret).
- **`issei fake story` is a Jira too:** `GET /rest/api/2/myself` and
  `/rest/api/2/issue/<KEY>` under basic `fake-user` / `fake-jira-token`
  or bearer `fake-pat`.

### Changed
- **Tests never read the user's recovery key.** `.cargo/config.toml`
  points `DHISHUMB_RECOVERY_PUB` at `tests/fixtures/recovery.pub`, a
  recipient nobody holds the private half of, so a scratch store made
  under cargo seals its test key to that and never to
  `~/.config/dhishumb/recovery.pub` (before, every CLI test that opened
  a fresh store did, public key only).
- Internals: `work::oauth::obtain` (the token with where it came from
  and its expiry; `token` wraps it), `work::jira::get` and
  `work::story_api::call` return the status instead of failing on it
  (`fetch` keeps its behaviour), one HTTP client builder
  (`story_api::client`), the Settings tab's field table is `pub` with
  `key_of` / `field` / `shown` for the CLI.

## [2.1.0] — 2026-11-09

**2.1.0** (minor): every app runs in the Python venv found from its
command's directory up to the project root, or the one its new *venv*
setting names; the venv is shown in the plan, the pre-flight and
`launch --json`; an exit on an import error names the venv and the fix.
SQLCipher 4.19 (rusqlite 0.41) for RUSTSEC-2026-0459.

### Upgrading

`git fetch --tags && git checkout v2.1.0 && ./scripts/install.sh
--upgrade`. Nothing to run: the store migrates itself (schema v10, two
columns on `apps`; `issei.db.pre-2.1.0` is kept first, the installer's
`store check` and `doctor --apply` gate it as before). New per-app
settings: *venv* and *venv activate* on the Apps tab, `issei app set
<project> <app> --venv <path|off|auto> --venv-activate on|off`, and in
`pyproject.toml` `[tool.issei] venv = "<path>"` (relative to that dir)
or `venv = false`, `venv_activate = true`.

### Added
- **The venv, for every app.** 2.0.7 applied a venv to apps detected as
  Python when `.venv` or `venv` sat in the app's dir or the project
  root. Now every app, whatever its kind (a hand-written `python …`
  command included), gets the venv found by looking from the directory
  its command runs in up through each parent to the project root: in
  each, `.venv`, then `venv`, then any directory holding `bin/activate`
  and `pyvenv.cfg`. Applied as `source bin/activate` would:
  `VIRTUAL_ENV`, the venv's `bin` first on `PATH` (so `python` is the
  venv's), `PYTHONHOME` taken out, for the run, test and debug commands
  and the debug pre-steps, `uv run …` included.
- **The *venv* setting** per app: a path (relative to the app's dir, or
  absolute) wins over the look; `off` turns it off (and the no-venv
  warning with it); `auto` (the default) looks. A path that is not a
  venv is a pre-flight error: `venv: <path> (set) is not a venv: no
  bin/activate or bin/python there; fix the app's venv setting …`.
- **Through `bin/activate` when that is what it takes.** A venv with a
  `bin/activate` but no `pyvenv.cfg` may set more than the standard
  three variables, so its commands run as `/bin/sh -c '. "$0/bin/activate"
  && exec "$@"' <venv> <argv…>`: the script runs, then `exec` replaces
  the shell, so the pid issei journals is the program's own. The *venv
  activate* setting forces that form for any venv; otherwise a venv with
  `pyvenv.cfg` gets the variables and no shell.
- **Visible.** Pre-flight has a new level, `info`, with one line per
  app that has a venv: `venv: <path> (found in <dir>)` or `venv: <path>
  (set)`, `, via bin/activate` appended when the script runs. It is
  printed by `launch` (`info  <app>  venv: …`), shown in the TUI's
  launch confirm, and in `launch --json` as `{"type":"preflight",
  "level":"info","app":…,"text":…}`; an info line never needs `--force`.
  The `planned` event's apps gain `venv`: `{"path", "source":
  "found"|"set", "found_in": <dir>|null, "via": "env"|"activate"}` or
  `null`. `list --json` apps and `app set --json` gain `venv` (`auto`,
  `off` or the path) and `venv_activate`.
- **An import error is explained.** When an app exits after printing
  `ModuleNotFoundError` / `No module named`, the fail reason goes on:
  `; python could not import a package (<that line>): venv <path>
  (found in <dir>|set[, via bin/activate]) | no venv; python resolves to
  <path>|nothing on PATH; install into that venv (uv sync, or pip
  install into it) or name the right one: issei app set <project> <app>
  --venv <path> (pyproject: [tool.issei] venv = "<path>")`. For that,
  an exit now waits up to 500 ms for the app's last output lines before
  it is reported.
- Fixtures `py-sub-venv` (the app in `svc/`, `venv/` one level up at
  the root) and `py-activate-venv` (a `venv/` with `bin/activate` and no
  `pyvenv.cfg`, whose script sets a variable of its own that the
  stand-in interpreter reports).

### Changed
- The no-venv warning is for apps that run Python (kind `python`, or a
  command whose program is `python`, `python3`, `uv`, `uvicorn`,
  `gunicorn`, `pytest`, `flask`, … or names a `.py` file), never for one
  whose *venv* is `off`, and reads `python app: no venv found (.venv,
  venv, or a dir with bin/activate and pyvenv.cfg, from the command's
  dir up to the project root), so its packages will not be found; run
  \`uv sync\` or create one there, or name it: issei app set <project>
  <app> --venv <path>` (2.0.7's text began `python app: no .venv (or
  venv) found`).

### Security
- rusqlite 0.38 → 0.41 (`libsqlite3-sys` 0.36 → 0.39.1, SQLCipher
  4.14.0 → 4.19.0, SQLite 3.51.3 → 3.53.4) for RUSTSEC-2026-0459 /
  CVE-2026-119375 (uninitialized page-cache memory read when a database
  is opened with a crafted sibling `-wal`; local, needs write access to
  the victim's files). `cargo audit` is clean again; the SQLCipher
  bundle is still on SQLite 3.53.4, which the advisory's own text marks
  affected, so `docs/security.md` records issei's exposure (its own
  0600 files only) and that the next SQLCipher bump is wanted.


## [2.0.7] — 2026-11-06

**2.0.7** (patch): a Python app runs in its venv, and a `.env` backup
already beside the file is never written over.

### Upgrading

`git fetch --tags && git checkout v2.0.7 && ./scripts/install.sh
--upgrade`. Nothing to run. A Python app with no venv now gets a
pre-flight warning (a headless `launch` needs `--force` past it, as for
every warning); `uv sync` makes one.

### Fixed
- **Python apps see their venv.** issei never activated one, so a
  `python` / `uvicorn` / `pytest` command found no packages. Now every
  command of a Python app (run, test, debug and its pre-steps, `uv run
  …` too) runs the way `source bin/activate` would: `VIRTUAL_ENV` set
  to the venv, its `bin` first on `PATH` (so `python` is the venv's),
  `PYTHONHOME` taken out of the environment. The venv is `.venv` or
  `venv` holding `bin/python`, in the app's directory first, then the
  project root (a uv workspace's members share the root's); uv takes a
  `VIRTUAL_ENV` that is its project's environment without a word. With
  none, pre-flight warns `python app: no .venv (or venv) found in the
  app's dir or the project root, so its packages will not be found; run
  \`uv sync\` (or create one)` instead of the import error later.
  Fixtures `py-uv-venv` (`.venv`) and `py-pip-venv` (`venv`) carry a
  stand-in `bin/python` that prints what it sees.
- **A `.env.issei.bak` already there is never written over.** A launch
  that found a backup beside `.env` (a second launch of the same app
  while the first ran, or a crash nobody restored) renamed the live
  `.env`, by then issei's text, over the original, which was lost. Now
  `write_with_backup` refuses when both files are there, and the
  launcher asks the journal first: the run that made the backup
  crashed → its original is put back and the launch goes on (`launch
  --json`'s `env` event gains `restored_run`: that run's id, else
  `null`; the text line ends `, the backup run N left was put back
  first`); the run is still going → the app fails with `<.env>: a
  launch of <slug> (run N, issei pid M) still holds it and <.env.issei.bak>
  is its original; stop that launch first`; no open run claims it → `<bak>
  already exists and no open run in issei's journal claims it, so which
  file is the original is not known; keep the original as <.env>, remove
  the other, and launch again`. Nothing is touched on a refusal. A
  backup there with no `.env` beside it is kept as the run's backup and
  goes back at the end. Ten launches in a row still leave one backup,
  put back after each.


## [2.0.6] — 2026-11-05

**2.0.6** (patch): kludge's store is read through kludge's CLI; issei
never opens the encrypted `kludge.db` (kludge 7.x) and never holds its
key.

### Upgrading

`git fetch --tags && git checkout v2.0.6 && ./scripts/install.sh
--upgrade`. Nothing to run. A new setting, *work: kludge command*
(default `kludge`), names the CLI.

### Changed
- **kludge through its CLI.** The indexed roots (`kludge kg roots
  --json`), the related code for a brief (`kludge kg search - --repo
  <root> --k n --json`, the query on stdin) and the `[[agents]]` for the
  one-time import (`kludge config export config`, of which only the
  agent fields are taken) come from the `kludge` binary on `PATH`,
  bounded at 10 s. A plaintext `kludge.db` of a kludge older than 7 is
  still read in place when there is no `kludge` to ask; an encrypted
  one is never opened.
- **doctor says what it found**: `kludge  <binary> (N repo(s) indexed;
  store <path>)`, or kludge's own line when it did not answer (its
  Keychain refusal, `kludge db unlock`), or `kludge store <path> is
  encrypted (kludge 7.x); read through kludge, which is not on PATH`
  instead of 2.0.5's `0 repo(s) indexed`. `doctor --json`'s `kludge`
  keeps `path` and `repos` (now null when it did not answer) and gains
  `via` (`cli` | `file` | `encrypted`), `command` and `error`.
- The pick-up's "kludge's index covers it" comes from the roots the
  engine asked kludge for once at start (`WorkEvent::KludgeRoots`), so
  no view spawns a process.

### Added
- *work: kludge command* setting; `ISSEI_KLUDGE_COMMAND` overrides it
  (tests); the `issei fake kludge` stand-in.

## [2.0.5] — 2026-11-05

**2.0.5** (patch): `doctor --json` is a status query and never deletes
the rollback copy.

### Upgrading

`git fetch --tags && git checkout v2.0.5 && ./scripts/install.sh
--upgrade`. Nothing to run.

### Changed
- **The rollback copy is deleted only by `doctor --apply`** (what
  `install.sh` runs as its post-check) **or by `doctor` at a
  terminal.** A plain `issei doctor --json` (Pluck's recovery status, in
  the background) deletes nothing and reports `store.rollback: <path>`
  while the copy is there, so an interrupted install's plaintext is
  still in place when the user wants it back. 2.0.4 had every doctor
  run delete it.

## [2.0.4] — 2026-11-05

**2.0.4** (patch): the 2.0 migration keeps the plaintext as
`issei.db.rollback-1x` until `issei doctor` has passed, and the
installer puts it back (with the previous binary) when its check fails
after the migration, so the user is where they started.

### Upgrading

`git fetch --tags && git checkout v2.0.4 && ./scripts/install.sh
--upgrade`. Nothing to run: the installer's last step, `issei doctor
--apply`, deletes the rollback copy once it has opened the store.

### Changed
- **The plaintext is no longer deleted by the migrating open.** It is
  renamed to `issei.db.rollback-1x` (0600, its WAL with it) beside the
  encrypted store, and `issei doctor` (the installer's post-check)
  deletes it once this issei has opened the store, saying so: `store:
  the plaintext copy from before the migration (…) is deleted`
  (`doctor --json`: `store.rollback_deleted`). A copy left by an
  interrupted install is named by `store check` (`rollback copy: …`,
  JSON `rollback`), by `doctor` and `doctor --json` (`store.rollback`),
  and by a log line on every open; nothing deletes it silently.
- **The installer's rollback restores the store too.** When the
  post-check fails and the rollback copy is there, the previous binary
  goes back, the encrypted store is set aside as
  `issei.db.failed-<version>` and the plaintext goes back in its place.
  Before, the previous issei (1.x) was left with a store it could not
  read.

## [2.0.3] — 2026-11-05

**2.0.3** (patch): an upgrade never leaves the issei you have worse off:
a copy of the store before a migration, no migration under a running
issei, `store check` as the installer's dry run, and an installer that
proves the new build before it swaps and rolls back if the first open
fails.

### Upgrading

`git fetch --tags && git checkout v2.0.3 && ./scripts/install.sh
--upgrade`. Nothing to run. Quit a running issei TUI (or let a launch
finish) first, or the installer stops before changing anything and
says so.

### Added
- **`issei.db.pre-<version>`**: before a release first changes the
  store (encrypting a pre-2.0 one, bumping the schema) the store as it
  was is kept beside it, encrypted under the same key, `0600`,
  integrity and counts checked; the newest two stay. Announced on
  stderr (`store: a copy from before the migration is kept at …`).
- **`issei store check [--json]`**: the dry run of the next open. The
  store as it is (form, schema, tables, rows), whether this build reads
  its key (read or made here, in the foreground, so a rebuilt binary's
  Keychain prompt comes now), who has the store open, and what the open
  would do (encrypt: tried on a scratch copy and deleted; migrate the
  schema; keep the copy first). Changes nothing else. Exit 1 with
  `not ok: <reason>` when something stands in the way. JSON fields:
  `path`, `exists`, `encrypted`, `schema`, `schema_wanted`, `tables`,
  `rows`, `key_account`, `key_readable`, `key_error`, `holders`
  (`[{pid, what}]`), `dry_run`, `would_encrypt`, `would_migrate_schema`,
  `backup`, `ok`, `reason`.

### Changed
- **No store migration under a running issei.** While the TUI holds the
  lock or an open run's issei is alive, an open that would encrypt the
  store fails with `issei: the store is in use by the issei TUI (pid N)
  and a launch of <project> (pid M); it is left as it is until they are
  gone (quit the TUI, let the launch finish), then run issei again`,
  exit 1, and nothing is touched: their journal keeps going into the
  file they have open.
- **The installer** stages the binary as `issei.new`, signs it, runs
  `issei.new store check` in the foreground and stops (nothing
  installed) if it is not ok; swaps by rename (a running issei keeps its
  own file) keeping the previous binary as `issei.prev`; opens the store
  once with `doctor --apply`, and if that fails puts the previous binary
  back and says why.

## [2.0.2] — 2026-11-05

**2.0.2** (patch): a `--json` call never waits on a Keychain dialog, and
`store unlock` takes the one prompt a rebuilt issei gets.

### Upgrading

`git fetch --tags && git checkout v2.0.2 && ./scripts/install.sh
--upgrade`. Nothing to run: the installer opens the store once in the
foreground at the end, which is where the new build's one Keychain
prompt comes (answer *Always Allow*).

### Added
- **`issei store unlock`**: opens the store once with the Keychain
  allowed to ask. Every rebuild is a new binary to the Keychain (a
  self-signed identity has no team ID, so the item goes by cdhash;
  found by Ply), and this is the by-hand way to take its one prompt.
  Prints `unlocked: this build of issei reads the store key (account
  …)`; a refusal is the line below, exit 1.

### Changed
- **A call made with `--json` reads the key with interaction off**
  (Pluck's calls, a headless `launch --json`). A build the Keychain
  does not yet allow fails at once, exit 1, with one line on stderr:
  `issei: this build of issei is not yet allowed to read the store key
  from the Keychain (account <account>); run once in a terminal: issei
  store unlock`. A locked keychain says `issei: the login keychain is
  locked, so the store key cannot be read (account <account>); unlock
  it and run issei again`. Before, such a call raised the Keychain's
  dialog and waited for it.

## [2.0.1] — 2026-11-05

**2.0.1** (patch): a panic reaches the log as a dated record, and the
log trim keeps whole records.

### Upgrading

`git fetch --tags && git checkout v2.0.1 && ./scripts/install.sh
--upgrade`. Nothing to run.

### Fixed
- **A panic's message was dropped by the next log trim**: Rust's own
  panic line has no timestamp, so it counted as older than an hour. A
  panic hook now writes a stamped `ERROR … panic: <message> at
  <file:line>` record first.
- **The trim works by record**: a stamped line with the unstamped lines
  after it (a backtrace) stays or goes together. A record is kept a day
  when its level is `ERROR` or it contains `panicked at `; an `INFO`
  line that merely mentions ERROR is not.

## [2.0.0] — 2026-11-05

**2.0.0** (major): the store is encrypted at rest (SQLCipher, key in the
macOS Keychain), with an export for another Mac and a recovery key; the
dependency audit is a release gate; `docs/security.md` lists every way
data leaves issei.

### Upgrading

`git fetch --tags && git checkout v2.0.0 && ./scripts/install.sh
--upgrade`. The installer creates the `issei-codesign` signing identity
once (macOS asks for your password to trust it) and signs the binary;
the first `issei` after that makes the store key (one Keychain prompt,
*Always Allow*) and **migrates your store in place**: the plaintext
`issei.db` is copied into a SQLCipher file, checked (integrity, row
counts, and that the key read back from the Keychain opens it), swapped
in, and the plaintext deleted with its `-wal`/`-shm`. Nothing else to
run. Over SSH or with the login keychain locked, issei says so and does
not open the store. **Back up the key**: `pluck recovery create` once,
then `issei store seal` (or just start issei) writes `db-key.age`.

### Added
- **Encrypted store.** `issei.db` is SQLCipher 4 (raw 32-byte key,
  `cipher_memory_security`), the key a generic password in the login
  keychain (`dev.dhishumb.issei` / `db-key`), made once and never on
  disk. No Keychain, no store: there is no plaintext fallback. A scratch
  data directory gets its own Keychain account, so tests and scratch
  runs cannot touch the real key; under cargo they use `ISSEI_TEST_KEY`
  (debug builds, scratch directories only).
- **`issei store export <file>` / `issei store import <file>
  [--replace] [--rewrite OLD=NEW]`**: move the store to another Mac. The
  export is the store re-encrypted with a passphrase (12+ characters,
  asked twice on a terminal, one line on stdin otherwise; never argv or
  env), `0600`, without the raw key. The import checks the passphrase,
  the file's integrity and row counts, then re-encrypts under this Mac's
  key; it refuses a store with data unless `--replace` (the old one is
  kept aside, encrypted); `--rewrite` moves project roots that changed
  and the report lists projects whose directory is missing here.
- **Recovery key**: `issei store seal [--check]` seals the store key to
  the recipient in `~/.config/dhishumb/recovery.pub` as `db-key.age`
  (done on every store open too, when missing or stale);
  `issei store recover` reads the age secret (terminal or stdin) and
  puts the key back into this Mac's Keychain. `--json` on both, in the
  shape every dhishumb tool prints; `doctor --json` gains `store`
  (encrypted, key service/account, recovery state).
- **`scripts/audit.sh`** (`cargo audit --deny warnings`) runs in
  `scripts/check.sh`; `scripts/codesign-lib.sh` (pluck's pattern) signs
  the installed binary with the stable `issei-codesign` identity.
- **`docs/security.md`**: what is kept where and how, and the table of
  everything that leaves the process (apps, `.env` files, git, Jira,
  the story API, model servers, the ACP agent, the editor).
- `umask 077` from the first line of `main`.
- **Log retention**: `logs/issei.log` keeps one hour of lines and a day
  of `ERROR` / panic lines, trimmed from the front in place on every
  start and every five minutes while the TUI runs; any other file in
  `logs/` goes after a day. App output was never written there.

### Changed
- rusqlite 0.37 → 0.38 (`bundled-sqlcipher`: SQLCipher 4.14.0 on SQLite
  3.51.3, CommonCrypto on macOS); `cargo update` (rustls-webpki 0.103.16
  closes RUSTSEC-2026-0382). `cargo audit`: 0 vulnerabilities, 0
  warnings; two advisories reached only through `age` (P-256 code issei
  never runs; a compile-time toml reader) are kept with their reasons in
  `.cargo/audit.toml` and `docs/security.md`.

## [1.8.0] — 2026-11-05

**1.8.0** (minor): an env policy says what a launch does with an app's
own `.env`: replace it (as before), or merge with issei's keys or the
project's keys winning.

### Upgrading

`git fetch --tags && git checkout v1.8.0 && ./scripts/install.sh
--upgrade`. **Nothing to run**: the store migrates itself (v9 adds
`env_policy` to `apps`); every app keeps today's behaviour (`replace`)
until a policy is set.

### Added
- **Env policy.** Until now a launch replaced an app's `.env` wholesale
  with the store's values (backed up and put back after), and the
  project's own file was never read, so none of its values were seen
  during a run. Three policies now: `replace` (the default, as before),
  `issei-wins` (the project's file kept line for line, comments and
  all; the store's keys written over matching keys and added when
  missing) and `project-wins` (the project's non-blank keys stay as
  they are; the store fills the missing and blank ones). The merged
  file is still written over a backup of the original and the original
  comes back on exit. Under a merge policy the process env is the
  merged file's pairs, so the app sees the same values whether it reads
  the file or the environment; PATH and the command's leading
  `KEY=value` tokens are set by issei on top as before. Set per app
  (the Apps tab's *env policy* field; `issei app set <slug> <app>
  --env-policy replace|issei-wins|project-wins|inherit`), for every app
  without one as the *env policy* setting (launch group), and for one
  launch with `issei launch --env-policy <p>`; the flag wins over the
  app's, the app's over the setting.
- **`issei app set … --json`** prints `{"project","app","env_policy"
  (the stored one, `null` = inherits),"env_policy_effective"}`;
  `list --json` apps carry the same two fields; the `launch --json`
  `env` event gains `"policy"` and `"kept"` (keys of the project's file
  kept with their own value; 0 under `replace`).

## [1.7.1] — 2026-11-04

**1.7.1** (patch): a file put back by hand no longer keeps the reason
its restore once failed.

### Upgrading

`git fetch --tags && git checkout v1.7.1 && ./scripts/install.sh
--upgrade`. Nothing to run.

### Fixed
- **`last_error` outlived the fix.** A lost file the user rewrote by
  hand was `state: resolved` in the next dry run but still carried its
  `last_error`, and the plain dry run still printed `last restore
  failed: …` under the run. Planning a restore (the dry run, the TUI's
  prompt at start, a real restore) now clears the stored reason of a
  file it finds back already; a file still waiting keeps its reason.

## [1.7.0] — 2026-11-04

**1.7.0** (minor): `restore` says per file what it did and remembers why
a file could not go back; the dry run's summary counts every file.

### Upgrading

`git fetch --tags && git checkout v1.7.0 && ./scripts/install.sh
--upgrade`. **Nothing to run**: the store migrates itself (v8 adds a
`last_error` column to `run_backups`).

### Added
- **`restore --json`: `files[].outcome`** in a real restore: `put_back`,
  `deleted`, `resolved`, `lost` or `error`, with **`files[].error`**
  holding the message for the last two (`null` otherwise, and in a dry
  run or for a skipped run, where nothing was tried). A program no
  longer has to match `errors[]` text to paths.
- **`files[].last_error`**: why the last restore could not put that
  file back (a permission error, a lost original), kept in the store
  (v8) so a later `--dry-run` can still say it, in JSON and as an
  indented `…/.env: last restore failed: …` line under the run's line.
  Cleared when the file goes back.
- **The plain dry run's last line** (`would restore N file(s), stop M
  app(s), skip K run(s)`) now ends with `, N file(s) back already` and
  `, N LOST (backup gone)` like the run lines above it; the restore
  line gains the `LOST` count too.

### Fixed
- **A real restore's `lost` counted every file error**, a permission
  error included. It counts only files whose original is lost
  (`state: lost`) now; other failures are in `errors` and `outcome:
  error` alone.

## [1.6.3] — 2026-11-04

**1.6.3** (patch): `restore` says per file what it will do, and tells a
file put back by hand from one it put back.

### Upgrading

`git fetch --tags && git checkout v1.6.3 && ./scripts/install.sh
--upgrade`. Nothing to run.

### Added
- **`restore --json`: `files[].state`** on every file, in the dry run
  too: `backup` (the backup goes back over it), `delete` (no original;
  issei's file is deleted), `resolved` (back already: put back by hand
  or changed since, nothing to do) or `lost` (the backup is gone and
  the file still holds what issei wrote: an error in a real restore).
  Two new counts next to `restored`: **`resolved`** and **`lost`**.
  `restored` is now only files actually put back or deleted; a file
  found back already was counted in it before. A dry run never fills
  `errors` and exits 0; `lost` is how it warns. The plain dry run says
  `…, 1 LOST (backup gone)` and the restore line `…, 1 file(s) back
  already` when either applies.

## [1.6.2] — 2026-11-04

**1.6.2** (patch): `restore` sees an app behind its interpreter, reports
what is running in a live run too, and no longer calls a lost original
a success.

### Upgrading

`git fetch --tags && git checkout v1.6.2 && ./scripts/install.sh
--upgrade`. **Nothing to run**: the store migrates itself (v7 adds a
fingerprint column to `run_backups`).

### Fixed
- **A journaled app spawned as a script was never "running"**: `ps`
  shows the interpreter first (`node /opt/homebrew/bin/npm run start`
  for `npm run start`, `/bin/sh ./run.sh`), and the check compared only
  that first token with the journaled program. It now matches the
  program against the first few tokens, by file name, with a script
  extension ignored, so `restore` stops an orphaned npm app and
  `--dry-run --json` says `running: true` for it.
- **`restore --dry-run --json` said `running: false` for every app of a
  run whose issei is alive**, because the liveness check was skipped
  with the run. It is reported for every run now; a skipped run is
  still left alone.
- **A restore whose backup was gone counted the file as put back.**
  Each backup row now carries a fingerprint of the `.env` issei wrote
  (v7), and a missing backup is "already restored" only when the target
  no longer holds that text; otherwise it is an error: *backup … is
  gone and the file still holds what issei wrote; the original is
  lost*. A run with such a file **stays open with just that file** (its
  stopped groups and the files that did go back are dropped), so the
  next `restore` and the TUI's prompt show it again until it is fixed by
  hand. **`issei restore` exits 1 when `errors` is not empty**, plain or
  `--json`; it exited 0 before.


## [1.6.1] — 2026-11-04

**1.6.1** (patch): `issei restore --run <id>` restores one run.

### Upgrading

`git fetch --tags && git checkout v1.6.1 && ./scripts/install.sh
--upgrade`. Nothing to run.

### Added
- **`issei restore --run <id>`** (repeatable, with `--dry-run` and
  `--json` as before) acts on, and reports, only the runs named: ids
  from `--dry-run`. An id that is not an open run is an error (exit 1)
  before anything is touched. Naming a run never overrides the owner
  rule: one whose issei is alive is still skipped. For a launcher that
  restores the runs it chooses (Pluck leaves runs with no recorded
  owner to a manual step).

### Fixed
- **The owner check fails safe**: when `ps` answers nothing for a
  recorded owner pid that the kernel still knows, the run counts as
  alive and is skipped, rather than restored under a running issei.
- **The gate's flaky launch test** (pre-flight: "port N is already in
  use", for a port nobody held) was the test's own port probe: macOS
  has no `SOCK_CLOEXEC`, so the probe's listening socket is briefly
  inheritable, and a process another test thread spawned in that moment
  kept the port until it exited. Tests now take ports from a run
  outside the ephemeral range and check them with a connect, never a
  listener; sixty runs in a row pass where one in ten failed.

## [1.6.0] — 2026-11-04

**1.6.0** (minor): `issei restore` is safe to run unattended, a
headless launch tears down when whoever started it goes away, a
*launch PATH* setting, and `--json` on `env set` / `env unset`. What
Pluck's Issei tab asked for after driving 1.5.0.

### Upgrading

`git fetch --tags && git checkout v1.6.0 && ./scripts/install.sh
--upgrade`. **Nothing to run**: the store migrates itself (v6 adds the
owner columns to `runs`).

### Added
- **A run knows its issei.** The supervisor records the pid of the issei
  that started a run and that process's start stamp (what `ps -o
  lstart` prints) in `runs`. **`issei restore`** and the TUI's prompt at
  start now act only on runs whose issei is gone: a launch still going
  in a TUI or another terminal is skipped, stays open, and is reported
  (`…, skipped 1 run(s) still running` on the line, which is otherwise
  as before). A run from before this version has no owner and counts as
  crashed, as it did.
- **`issei restore --dry-run`** says what would be done, run by run,
  and changes nothing. **`issei restore --json`** (with or without
  `--dry-run`) prints one object: `dry_run`, `restored`, `stopped`,
  `skipped`, `errors`, and `runs`, each with `run`, `project`,
  `started_at`, `owner` (`{pid, alive}` or null), `action` (`restore`
  or `skip`), `files` (`target`, `backup`) and `apps` (`app`, `pid`,
  `program`, `running`). Exit 0 either way; nothing open is an empty
  `runs` (plain: `nothing to restore`, as before).
- **A headless `launch` notices its launcher dying.** Twice a second it
  checks that its parent is the one that started it and, when stdout is
  a pipe, that someone still reads it; a change tears the run down like
  SIGHUP (every group stopped, every `.env` restored) with a `stopping`
  event whose `signal` is `parent exited` or `stdout closed`. A write to
  a closed stdout is handled the same way instead of panicking past the
  restore, which is what left `.env` replaced when an orphaned launch
  was sent SIGINT.
- **A *launch PATH* setting** (Settings tab, *launch* group; `~`
  expands): the PATH apps are started with and pre-flight looks their
  programs up on. Empty, issei's own PATH is used as before. For an
  issei that a daemon runs outside a login shell, where PATH is the
  system's and `npm` is not on it. A node app still gets its
  `node_modules/.bin` dirs in front.
- **`env set --json`** prints `{project, app, env, key, action
  (created|set), secret}` and **`env unset --json`** `{project, app,
  env, removed: [keys]}`.


## [1.5.0] — 2026-11-04

**1.5.0** (minor): `issei restore` stops the apps a killed issei left
running, not only puts the `.env` files back.

### Upgrading

`git fetch --tags && git checkout v1.5.0 && ./scripts/install.sh
--upgrade`. **Nothing to run**: the store migrates itself (v5 adds the
`run_pids` table).

### Added
- **The supervisor journals every app's process group** (`run_pids`:
  run, app, pid, program) when it spawns it, next to the `.env`
  backups. **`issei restore`**, and the TUI's prompt at start, now stop
  those groups first (SIGTERM, the *term grace* setting, SIGKILL) and
  then put the files back, so an issei that was SIGKILLed, or whose
  launcher died with it, leaves nothing running once `restore` has
  run. A journaled pid is signalled only while it still leads a
  process group of its own and runs the same program (checked with
  `ps`), so a pid the system reused since is left alone. `restore`
  prints `restored N file(s), stopped M app(s)`; its exit code is
  unchanged (0; restore errors go to stderr). A run that started
  processes but touched no `.env` counts as open too.

### Changed
- The gate prints the fresh clone's whole test log when a test fails
  there (it showed the last five lines, which hid the panic).
- The headless-launch test drains issei's stderr and shows it on
  failure, and waits up to a minute for the apps to come up.

## [1.4.0] — 2026-11-04

**1.4.0** (minor): a CLI a program can drive. Pluck's launcher gets an
issei entry the way it has a kludge one: `--json` on the listing
verbs, `env show | set | unset`, and a headless `launch` that streams
events and stops cleanly on SIGTERM.

### Upgrading

`git fetch --tags && git checkout v1.4.0 && ./scripts/install.sh
--upgrade`. **Nothing to run.** Nothing in the TUI or the store moved.

### Added
- **`--json`** on `list` (projects, apps, each app's port per env and
  its run / test / debug commands), `profile list`, `story list`,
  `story show` (with the text and the notes), `lint`
  (`{"findings": [...], "errors": n}`, still exit 1 on errors) and
  `doctor` (servers, ACP command, kludge store, agent, verdict). One
  pretty-printed value with stable field names; see `cli_out`.
- **`issei env show <project> [--app <id>] [--env <env>] [--reveal]
  [--json]`**: `[{"app","env","key","value","secret","masked"}]`;
  secrets are the mask unless `--reveal`.
- **`issei env set <project> <app> <env> <KEY> [--secret|--plain]`**:
  the value on stdin (one trailing newline dropped), never on the
  command line; a terminal stdin is refused with exit 2. A new key is
  created and flagged secret by its name; `--secret` / `--plain` set
  the flag in every env of the app.
- **`issei env unset <project> <app> <env> <KEY>...`**: all or nothing;
  the missing keys are named and nothing is removed.
- **`issei launch --json`**: one event per line (`preflight`, `planned`,
  `env`, `pre`, `spawned`, `output`, `up`, `done`, `exited`, `fail`,
  `all_up`, `teardown`, `stopping`, `down`).
- Exit codes a program can rely on: 1 when the thing failed (an unknown
  project / app / story, lint errors, an app that died), 2 for a usage
  error (clap's `unrecognized …` on stderr for an unknown verb or flag).

### Fixed
- **A headless `launch` ignored SIGTERM**: only Ctrl-C (SIGINT) stopped
  it, so a launcher or `kill` that sent SIGTERM left the apps running
  and the `.env` files replaced. SIGTERM and SIGHUP now tear down like
  Ctrl-C and put every `.env` back before exit (tested end to end:
  `issei launch` under SIGTERM restores the file and leaves no open
  run).
- Its progress lines are the same words for every event (no `Debug`
  dumps), and plain ASCII when stdout is not a terminal.

## [1.3.1] — 2026-10-30

**1.3.1** (patch): the story API's bearer token is fetched once and
reused until it expires.

### Upgrading

`git fetch --tags && git checkout v1.3.1 && ./scripts/install.sh
--upgrade`. **Nothing to run**: the store migrates itself (v4 adds the
`tokens` table).

### Fixed
- **The token endpoint was asked on every call.** The token was only
  held in memory, so each `issei story add`, and each start of the
  TUI, took a new one. It now lives in the store's `tokens` table
  (keyed by endpoint, client, scope and audience, masked in the store
  tab like every secret) and is reused by every call, in this process
  and the next, until 30 s before its `expires_in`; a token without
  one is reused for a minute. A 401 from the API drops it, and an
  expired row is deleted the moment it is found. The shape is kludge's
  HTTP-tab token table. Two fetches at once are serialised, so the
  second finds the first one's token.

## [1.3.0] — 2026-10-27

**1.3.0** (minor): the install knows a machine without aalpaca or
Ollama. `issei doctor` looks at what is there and `--apply`, which the
install script runs, pins *work: agent* to `acp` on a work machine
with Copilot and no local server.

### Upgrading

`git fetch --tags && git checkout v1.3.0 && ./scripts/install.sh
--upgrade`. **Nothing to run**: the upgrade itself runs `issei doctor
--apply`. It changes *work: agent* only when it is still `auto`.

### Added
- **`issei doctor [--apply]`**: the local model servers asked for their
  models, the ACP command looked up on `PATH`, kludge's store looked
  for (and how many repos it has indexed), *work: agent* as set, and a
  verdict. With `--apply`, `auto` becomes `acp` when no server answers
  and the ACP binary is there, or `local` when a server answers and
  the binary is not; an explicit `acp` or `local` is only checked
  (`set to acp but copilot is not on PATH`). The install script runs
  it at the end of both a first install and an upgrade.

## [1.2.0] — 2026-10-27

**1.2.0** (minor): issei asks the planning questions before the agent
starts.

### Upgrading

`git fetch --tags && git checkout v1.2.0 && ./scripts/install.sh
--upgrade`. **Nothing to run.**

### Added
- **Planning questions in the chat.** After the repos, an empty line
  moves on to four questions, one at a time: what should be true when
  it is done, where the change goes, what must stay untouched, how it
  is verified. An answer is kept with the story (`done when: …` lines
  in its notes) and heads the plan file's Plan section, so the agent
  proposes the steps under your outline instead of from nothing; the
  story tab shows the outline. An empty answer skips a question, `s`
  skips the rest and starts the agent. The handover tells the agent to
  wait for a yes when the steps are not filled in.

### Changed
- An empty line in the intake no longer starts the agent at once; `s`
  does.

## [1.1.0] — 2026-10-27

**1.1.0** (minor): the story is picked up in the chat. A story that
has its text opens the Agent tab asking for repos and instructions, a
directory you name becomes a project, the branches are cut and the
agent starts, with its changes as lines in the chat. Run profiles start
a working set with one pick. kludge's index is asked by vectors.

### Upgrading

`git fetch --tags && git checkout v1.1.0 && ./scripts/install.sh
--upgrade`. **Nothing to run.** The store adds the story notes column
and the profiles table itself (schema v3). The build now compiles the
vendored sqlite-vec extension from C, next to SQLite as before, so a C
compiler is still all it needs.

### Added
- **Picking a story up.** Once a story has its text (fetched from the
  story API or Jira, or saved from your editor) the Agent tab opens
  with the chat ready to type: issei asks which repos the story touches
  and whether you have anything to add. A line is a stored project's
  name, a directory, a git URL, or an instruction for the agent. A
  directory issei does not know is scanned off the UI thread and
  added to your projects; a URL is cloned under *clone dir* and the
  same; instructions are kept with the story (the story tab shows
  them, the brief carries them under *Instructions from the
  developer*). An empty line or `s` puts every repo on its feature
  branch and starts the configured agent on the plan file; `s` on the
  story tab and `i` on the agent tab with nothing running do the same.
  The whole exchange is in the story's transcript. Repos kludge has
  indexed are said so as they are added.
- **Changes in the chat.** Every diff the agent lands and every file
  it writes is a line in the conversation (`± src/pay.rs (+12 −3)`,
  `wrote src/new.rs`), stored with the transcript; the activity feed
  keeps the detail.
- **Run profiles.** `p` on the Run tab saves the checked apps with the
  env and mode under a name; profiles are rows at the top of the
  picker (Space or Enter loads one, `d` deletes it). `issei launch
  --profile <name>` (with `--env` / `--mode` to override) starts one
  from the shell; `issei profile list | save <name> <slugs…> | rm
  <name>` manage them.
- **kludge's index by vectors.** When the brief is built (`s`, `w`,
  `issei story plan`), the story, its description and your
  instructions are embedded with the embedder kludge's config names
  (Ollama `nomic-embed-text` by default, or its OpenAI-compatible
  endpoint with its key) and kludge's `vec0` table answers the nearest
  chunks of each repo, through the same sqlite-vec extension kludge
  uses (vendored from it, `vendor/sqlite-vec`). A `bundled` or
  `disabled` embedder, or one that does not answer within a few
  seconds, falls back to the term ranking, and the chat says which
  was used. The brief is built by the engine, so the UI never waits on
  it.
- Store schema v3: `stories.notes`, `profiles`.

### Changed
- `s` on the story tab means "whatever is next": ask for repos in the
  chat, cut the branches, start the agent. `b` and `p` still do one
  step on their own. The hint texts that named `r` for the repo
  picker say `p`.
- The agent tab's transcript shows tool turns (the change lines)
  instead of hiding them.

## [1.0.0] — 2026-10-26

**1.0.0** (major): the first versioned release. Everything since 0.1.0
lands here: the work half (stories, feature branches, a coding agent
driven from the TUI, the plan file it is handed), the store tab, launches
across projects, and the keys and layout settled into one vocabulary.
From here every change ships as a version bump and a `vX.Y.Z` tag.

### Upgrading

`git fetch --tags && git checkout v1.0.0 && ./scripts/install.sh
--upgrade`. **Nothing to run.** The store upgrades itself when it is
opened (schema v2 adds the story tables); settings a 0.1.0 store does
not have take their defaults.

### Added
- **The work tabs** (*story* `4` and *agent* `5`): stories, feature
  branches and a coding agent, next to the env store.
  - *Stories*: `a` adds one by Jira key or issue URL and fetches it (the
    story API below, else Jira's v2 REST API with a Cloud API token or
    Data Center PAT, else your editor opens to paste the text). `n`
    writes one from scratch, `e` edits, `r` fetches again, `d` removes.
    `issei story add|list|show|prep|plan|remove` for scripts.
  - *Repos and branches*: `p` picks the repos a story touches among the
    stored projects or clones one by URL (then onboards it); `b` puts
    each on a feature branch (`feature/{key}-{slug}` by default, base =
    the remote's default branch) after a fetch and fast-forward, refusing
    dirty trees.
  - *Agent*: `s` starts the agent in the story's first repo with the plan
    file (below). The agent tab shows the chat on the left and the
    activity on the right: plan, tool calls with status, diffs with line
    counts, files written, stderr. Permission requests are answered with
    `y` / `Y` / `n` or by *auto approve*; `c` cancels mid-turn; `i`
    types. The transcript is stored with the story.
  - *Settings*: Jira URL / user / token / auth, the story API and its
    token endpoint, agent and agent env, clone dir, branch template,
    base branch, coding standards, auto approve, kludge db, index
    chunks. Tokens and secrets are masked.
  - The ACP client is written to the protocol: newline-delimited
    JSON-RPC, the agent's own requests (permission, file read / write)
    answered, `session/cancel` while a turn runs. `issei fake acp` is a
    scripted agent for tests.
- **The plan file**: the handover to the agent is `.issei/<KEY>.md` at
  the root of the story's first repo (the story, repos and branches,
  rules, coding standards, related code from kludge's index when there
  is one, and a Plan section). `w` on the story tab writes it and opens
  it in the editor; `s` writes it when missing and sends the agent the
  file as it is on disk, asking it to propose a plan there and wait for
  a yes when the section is empty. A second `w` asks before rewriting.
  `.issei/` goes into the repo's `.git/info/exclude`, never its
  `.gitignore`. `issei story plan <KEY>` does the same from the shell.
- **Agents**: *work: agent* is `auto` (the local model servers first:
  `aalpaca=http://127.0.0.1:11435`, then `ollama=http://127.0.0.1:11434`;
  else the ACP command, `copilot --acp`), `local` or `acp`. On aalpaca
  or Ollama issei runs the coding loop itself over the chat-with-tools
  wire: `read_file`, `list_files`, `search`, `write_file`, `run`,
  confined to the story's repos, writes and commands asking first like
  an ACP agent (or *auto approve*), thoughts and text streamed, cancel
  mid-turn. *work: local model* picks the model; empty takes the best
  the server lists. Claude is not offered: a `claude…` agent command is
  refused in Settings. `issei fake ollama` plays the server in tests.
- **kludge's agents, once**: the first start on a machine with kludge
  copies its `ollama`-kind agents into *work: local servers* (aalpaca
  first) and its `copilot` ACP agent into *work: agent command*; claude
  is never copied. `issei kludge` shows what it would do, `--apply`
  does it again. kludge's code index is read lexically for the plan
  file; nothing in issei needs kludge to exist.
- **Story API**: a work service that answers with the Jira issue for a
  key, called with a bearer token from an OAuth endpoint (client
  credentials; the plumbing is copied from kludge's `kludge-oauth`).
  Settings: *work: story api url / method / body* (`{key}` is the story
  key) and *token: url / client id / client secret / scope / audience /
  payload / extra* (`extra` can rename `grant_type` for an odd
  endpoint). The token is cached until it expires; the reply is read as
  a Jira issue wherever the document sits, else kept as text. `issei
  fake story` plays the API and its token endpoint in tests.
- **Store tab** (`8`): a read-only look at issei's own SQLite store.
  Every table with its row count on the left; the selected table's rows
  on the right (first 500, one line each); Enter shows one row in full.
  Secret values are masked: env vars marked secret, and settings whose
  key names a token, secret or password. A setting that holds
  `KEY=value` pairs (*work: agent env*, *token: extra*) keeps its keys
  and hides a secret key's value, on the Settings tab too, since
  kludge's agent env can carry a token. `r` reloads.
- **Launch across projects**: the Run tab lists every project's apps;
  Space checks an app or a whole project, and the checked apps of
  several projects start as one set (ids `project/app`), share the
  port checks and the debug-port pool, and go down together. Each
  repo gets its own `launch.json` entries. `issei launch a b c` does
  the same headlessly.
- **Alias**: `e` on a project in the tree (or `issei alias <slug>
  <name>`) renames it; the new name is what the list, stories and the
  CLI use.
- **Import**: onboarding takes a filled-in `.env` in the app directory
  as the local env, and supplies the keys (port key, default port) when
  the app has no sample: the review says `.env is used instead`, local
  gets its values and dev / qa / prod get the keys blank, and the
  notice after storing names the apps whose `.env` was imported. `I` in
  the env grid merges any `.env`-style file into the current column
  through the file browser (or a typed path); `issei import <project>
  <app> --env <env> <file|->` does the same for scripts. A merge adds
  keys, overwrites differing values, never removes a key or blanks a
  value.
- **Env grid**: `#` marks the current key secret (or not) in every env,
  for names the secret rule misses; a secret stays masked while editing
  until `*` reveals it.
- **Project browser**: `a` in the projects tree opens a directory
  browser instead of a path prompt. It starts where issei was launched
  (or where you left it last time; *browser start dir* in Settings),
  tags each directory with what issei sees (`git node py rust locust`)
  and whether it is stored already, `s` lists every repo under the
  current tree, `/` filters, Enter picks the selected repo, `.` the
  current one, `p` still takes a typed path. A `..` row goes up (`h`
  and `~` as well) and `?` lists the keys. An empty store opens the
  browser at start.
- **The gate**: `scripts/check.sh` (fmt, clippy, tests, an ignore
  audit, then a fresh clone of HEAD built and tested) is the pre-push
  hook; there is no CI, the repo is private and teammates clone and
  build it.
- Store schema v2: `stories`, `story_repos`, `story_turns`.

### Changed
- **Layout**: nine flat tabs, `1`-`9`, visible and reachable from
  anywhere: *1 apps 2 env 3 run │ 4 story 5 agent │ 6 lint 7 settings
  8 store 9 logs*. The projects list is a sidebar on every project tab
  (a tree of projects and their apps) and the stories list on the two
  work tabs; moving the cursor selects, `Tab` swaps focus with the
  content. The old Projects, Project, Launch, Run and Debug tabs are
  folded into these: the Apps tab is the selected app's fields (the
  debugger fields are its last group), the Run tab is the launch
  picker until a run starts and the dashboard after (`n` on a finished
  run returns to the picker; `w` writes the `launch.json` attach
  entries before any run, and a debug run rewrites them with live
  pids).
- **Keys: one vocabulary everywhere.** `hjkl` and the arrows move in
  every list, grid and pane; `l` / Right / Enter go in, `h` / Left go
  back and finally to the projects or stories list; `g` `G` Home End
  and `J` `K` PgUp PgDn work in every list; Esc closes a popup, cancels
  an edit, and otherwise goes back to the list on the left. No view
  takes a digit, `[` `]` `?` or `q`. Letters mean the same thing on
  every tab: `a` add, `e` edit, `d` delete (asks), `r` refresh, Space
  toggle, `w` write a file. Values you cycle (the Run picker's env and
  mode, an app's role) are rows Enter or Space flips, not letters. `?`
  on any tab lists what applies there.
- **One level inside a tab, one cursor on screen.** The tree on the left
  is the only selector of project, app or story; a tab is one list or
  grid under it (no second cursor over what the tree lists). Only the
  pane with the keyboard shows a selection bar, and the bar is a slate
  blue that can be seen on a dark terminal. The tree is folded: `j` /
  `k` go project to project, `l` opens a project's apps, `h` folds
  them, Enter goes into the tab; the count after a folded project says
  how many apps. Letters act on the row under the cursor: on an app row
  Space turns the app on or off and `e` goes to its fields; on a project
  row Space turns every app on or off, `e` aliases, `d` removes. The
  footer under the tree says which.
- **Settings in groups.** The table is headed: editor, debug ports,
  timeouts, env store, jira, story API, token endpoint, agent, branches
  and handover, kludge. The cursor skips the headings.
- **Token endpoint: client credentials only.** A client id and secret
  are what the story API's endpoint takes; there is no password grant.
- No CI: the GitHub Actions workflow is gone and the check loop runs
  locally (see *The gate* above).

### Fixed
- `src/debug/` was never committed: the `debug` ignore rule meant for
  Cargo output matched the module, so a fresh clone failed to build.
  Build-output rules are anchored now, and the gate audits ignored
  files and builds a fresh clone of HEAD.
- Digit keys never reached a view: the shell switched tabs first. The
  active view now sees a key before the shell's own bindings (and no
  view takes a digit any more).
- The store directory stayed 0755 when the log directory was created
  first (a first TUI start); every store directory is now created or
  tightened to 0700 and the log file is 0600.
- Coming back from the external editor no longer asks the terminal for
  the cursor position (ratatui's clear does since 0.30), which killed
  the TUI under a terminal that does not answer.

## [0.1.0] — 2026-10-13

First usable version.

### Added
- **Store**: one SQLite file (`~/.config/issei/issei.db`, `ISSEI_HOME`
  override) holding settings, projects, apps, env values for
  local/dev/qa/prod, the run journal and a single-instance lock. 0600 in
  a 0700 directory.
- **Onboarding** (`issei add <path>`, `a` in the TUI): detects Node
  (npm/pnpm/yarn/bun, workspace containers skipped), Python/uv (console
  scripts, FastAPI, Flask, Django, `main.py`, `[tool.issei]` overrides),
  Rust (one app per binary, workspace target dir) and Locust apps; finds
  env samples; picks the port key and default port; seeds four env
  skeletons (secrets and placeholders blanked).
- **Env grid**: keys × envs, in-place editing, new/delete key, copy
  column, yank/paste, secret masking, filter, external editor round trip
  (one env or all four), set one key across many apps, re-sync from the
  sample.
- **Lint** (`issei lint`, view 6): blanks (required = error), keys
  missing in some envs, drift against the sample, duplicate ports per
  env across projects, unparsable samples.
- **Launch** (view 4, `issei launch`): plan with placeholder expansion,
  pre-flight (ports distinct and free, required values, commands on
  PATH, `.env.local` overrides, git-tracked `.env`), `.env` written with
  backup and restored on stop, process-group children, readiness by TCP
  probe or exit 0, all-or-nothing teardown with SIGTERM → SIGKILL,
  crash-recovery journal (`issei restore`, offered on next start).
- **Run view**: per-app status, output tails (per app or merged),
  stop/relaunch, attach hints; quitting while apps run asks first and
  always restores `.env` files.
- **Debug mode**: `--inspect` / debugpy listeners with allocated ports,
  Rust built then attached by pid, `.vscode/launch.json` attach entries
  (`pr: …`) merged JSONC-tolerantly and copied to the store, optional
  editor open.
- **Settings view**: editor command/args, debug port bases, timeouts,
  sample names, masking, rust launch fallback.
- Vendored ratatui shell from sono-tui with `Suspend`, `Goto`,
  `take_overlay` and `quit_guard` additions; `scripts/install.sh` /
  `scripts/release.sh` in the kludge style.
