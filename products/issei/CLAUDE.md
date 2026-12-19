# issei — agent instructions

issei (一斉, "all at once") is a single-binary ratatui tool with two
halves: **env**, one SQLite store for every project's local/dev/qa/prod
env values plus a launcher that brings a selected set of apps up
together or not at all; **work**, a story (Jira, the story API or
pasted) → its repos → a plan the user reads and edits in the TUI → a
coding agent (local model or ACP) driven from a chat + activity view,
transcript stored with the story. No git in that flow: branches are
made at the end, in kludge's Git tab.

This file is the short contract for anyone editing the code. The README
says what it does for users; the CHANGELOG says what changed.

## Check loop

```sh
./scripts/check.sh          # fmt, clippy, test, cargo audit, ignore audit, fresh-clone build + test
./scripts/check.sh --quick  # the same without the fresh clone
```

Every change leaves this green. There is no CI: the repo is private and
teammates clone and build it, so the script is the gate. It also clones
HEAD into a temp dir and builds and tests *that*, because only a clone
proves every needed file is committed (`src/debug/` once vanished behind
a `debug` ignore rule meant for build output). Enable it as the push
gate once per clone:

```sh
git config core.hooksPath scripts/hooks
```

`cargo test` spawns real processes (the hidden `issei fake …`
subcommand) for the orchestrator tests (loopback TCP) and the ACP
client tests (`issei fake acp`, a scripted agent on stdio); the story
flow tests (`tests/story_flow.rs`) run on plain fixture copies with no
git at all.
`.gitignore` rules for build output are anchored (`/target/`, `/debug/`);
never add a bare name that could match a module or a fixture.

## Layout

| Module | Role |
|---|---|
| `envfile` | `.env` text: line-preserving `EnvDoc`, value grammar, the secret rule: `is_secret_key` by name (the old words plus `credential`, a `PWD` word, an `AUTH` word unless `AUTH_SETTING_SUFFIX`, a last `KEY` word unless `LOOKUP_KEY_WORDS` names the one before, `ACCESS`+`KEY`; the `_PATH` / `_URL` / `_HOST` / `_ENDPOINT` / `_NAME` / `_ORDER` exceptions first), `is_secret_value` (only a URL with a password), `is_secret_pair` (either: what a new value's flag and output masking use). Import/export only. |
| `db/` | the SQLite store: `user_version` migrations, projects/apps/env_vars/runs, settings, lock, stories, `profiles` (run profiles: an ordered `(slug, app)` list; `is_default` marks the one made per app on insert, `save_profile` always clears it; removing an app or project drops it from profiles and deletes one left empty), `watch` (`data_version` + a fingerprint of what the views show: the TUI reloads on outside writes, once a second at most); `browse` reads any table for the store tab with secrets masked. **SQLCipher** since 2.0: `key` (the 32-byte key in the login keychain, or since 3.4.0 on Linux in the Secret Service through keyring 3 as 64 hex (no Secret Service: `NO_SECRET_SERVICE`, the store stays closed, no key made; every request through `secret_gate` (the default collection's `Locked` property read first, never prompting: locked is `Refused::SecretServiceLocked`, no default keyring `Refused::NoKeyring`, nothing asked; only `store unlock` at a terminal, `allow_unlock_prompt`, asks one; after one failed or unanswered request nothing more; `scripts/keyring-locked.sh`); a program's call - `--json`, or on Linux neither stdin nor stderr a terminal (`interactive_for`) - bounded by `BACKGROUND_TIMEOUT`, a terminal's by `INTERACTIVE_TIMEOUT`; `HERE` / `KEYSTORE` word the messages per platform, and macOS's words are Pluck's contract), service `dev.dhishumb.issei`, account `db-key` for the real dir only (`~/.config/issei` or `~/.klugutils/data/issei` under the passwd home, no `ISSEI_HOME` / `KLUG_HOME`: klug-paths' `key_account`), `db-key-<hash>` for any other; `ISSEI_TEST_KEY` for scratch dirs in debug builds, set by `.cargo/config.toml` for cargo; every rebuild is a new binary to the Keychain, so a `--json` call reads with interaction off and a refused read is the `Refused` line naming `store unlock`, which takes the one prompt by hand as `install.sh`'s foreground `doctor --apply` does), the one-time plaintext migration in `mod.rs`, `recovery` (the key sealed with age to `$DHISHUMB_RECOVERY_PUB`, else klug-paths' `recovery_pub`: `~/.klugutils/recovery.pub`, `store seal` / `store recover`), `transfer` (`store export` / `store import` under a passphrase), `upgrade` (`holders`: the TUI's lock and live run owners, no migration under them; `issei.db.pre-<version>` kept before a form or schema migration, the last two; `check` = `store check`, the installer's dry run; `ROLLBACK` = `issei.db.rollback-1x`, the plaintext kept by the 2.0 migration until `doctor --apply`, or `doctor` on a TTY, clears it; `doctor --json` alone never deletes) |
| `detect/` | repo path → `Draft` (apps, commands, port key, sample; 7.4.0: a pyo3 / maturin crate below the root with no `[project.scripts]` and no `[tool.issei]` is not an app - `extension_crate`, through `launch::native::crate_of`, one note - since it is built into another app's venv and has none of its own, and pre-flight refused the whole launch over it); `env_files` (a project's own env files, likeliest first: `.env`, `.env.local`, `.env.<name>`, `<name>.env`, `env`; samples / backups / vaults never, `env_file_rank`) and `own_env_file` (an app's, when it has no sample); `browse` lists directories and repos for the TUI's picker; `deps` (6.1.0: an app's sync command, `list --json`'s `sync`) and `make` (7.1.0: the project root's `GNUmakefile` / `makefile` / `Makefile` by exact name and its targets read statically, never by running make: column-0 rules only, no recipes / assignments / `define` / directives / `.`-names / `%` / `$`, `##` the description, `.PHONY` marked, argv-safe names only, at most 200, a file over 1 MiB or not UTF-8 a Makefile with no targets; `list --json`'s per-project `make`, the projects page's `make:` line read on `projects::Configs`' thread); `vscode` (the project's `.vscode/launch.json`, each app folder's, a root `*.code-workspace`: each launch config → a `Candidate` with the command, or the reason it cannot run; JSONC through `debug::launch_json::parse_jsonc`, issei's own entries skipped (`launch_json::ours`), a broken or huge file one note; `${workspaceFolder}` → `{root}`; checked ones become apps in `onboard::onboard`, their `env` the local values; a `-m debugpy` target is unwrapped to the program it starts (`unwrap_debugpy`, the 5.0 form kept as `Candidate::legacy` so `origins` still knows old apps); `mark_debug_setups` (6.0.0): a config running a detected app's program (`runnables::same_program`) is `debugs: <app>`, never an app of its own, and `onboard` gives that app its debug setup (`fold::apply_debug_setup`)). Pure filesystem, read only: nothing is ever written next to those files. |
| `envops`, `onboard`, `lint` | skeletons, re-sync, editor import/export; storing a draft; hygiene checks |
| `fold` | one program is one app (6.0.0): `plan` (a stored app made from a launch config whose program a folder app runs, by `runnables::origins` + `same_program`), `apply` (one transaction: the first config's debug setup to the app, `debug_from` its name, then `keep_settings` and `Db::fold_app`: blank values filled, profiles rewritten, the twin's default profile and the twin deleted), `run` (the v16 migration's one automatic pass and `issei app fold`), `by_hand` (`--from` / `--into`); the CLI keeps `issei.db.pre-<version>` before applying |
| `gitops` | a project's gitops folder → env values per environment (`read`): `values.yaml` the base, `<envs dir>/<env>/<values file>` over it, the env folders as found; the mapping by name at any depth (any case) or by dotted path; `Layout` = the *gitops* settings with the project's `LayoutOverride` over them; every "found nothing" error names what, where and the setting. `yaml`: a small YAML reader of its own (block / flow, quotes, block scalars, anchors and merges); the YAML crates in reach are unmaintained and `cargo audit` refuses them. `read_files` reads through `files::Files` (a folder on disk, `Local`, or `remote::RemoteFiles`), and `files::find_folder` finds a project's folder in a repo (the top, the one named like the project, else `Choose`). `input`: what was typed at the gitops question (pure: `clean`, `parse_url`, `parse` → folder / `RepoRef` / empty; `org/repo` only when no such folder). `locate::resolve`: typed text → `Located` (a folder; a clone found on disk by its remote; the repo through `gh`; a pick list); every error is one line that says what to type instead. `remote`: the user's `gh` (`gh api --hostname`: repo, `git/trees/<ref>?recursive=1`, `contents/` per values file, folder listings when truncated; stdin null, `GH_PROMPT_DISABLED=1`, 30 s, `GhError::line`), behind the `Gh` trait (`remote::fake::FakeGh` for tests; `ISSEI_GH_COMMAND` under cargo names a command that is not there). Nothing is cloned or written. Pure filesystem except `remote` |
| `projenv` | onboarding (`onboard`: library → nothing else; GitHub from the git config, no `git` run; the gitops folder read *before* anything is stored, a repo's values already read by `locate::resolve` in `Answers::gitops_read`; `EnvFile` = the env file chosen: auto / none / a file, `env_file_answer` for a typed one, `dotenv_files` what secrets are read from), `locate_ctx` / `layout_with` (what `resolve` needs), `refresh` (= `refresh_source` + `read_gitops` + `refresh_read`; the TUI reads a repo on a thread, `Msg::GitopsRead`), the store is the source of truth and gitops only an import: each value has an `Origin` (`gitops` / `.env` / `edited`, `derived` for local's) and the last `gitops_value`; `db::projenv::store_gitops` merges a read (new keys added, untouched values updated, an edited one kept and marked `gitops_differs`: `RefreshCounts`); `.env` keys no gitops env has (`env_file_keys`) are values of the lower envs only (`lower_envs`: `local` when the dev env is stored, `dit`; `db::projenv::add_env_file_values`), flagged secret only by `envfile::is_secret_pair` or the owner's mark (5.0.0; a plain one is simply empty above), a secret a placeholder (`Resolved::missing`, `known_secrets`: rows flagged secret, plus keys marked secret, minus keys marked plain) everywhere else, never copied upward; the owner's per-key mark (`project_key_marks`, `mark_project_key` / `key_flags`) wins over the rule on every refresh and re-onboard; a store from before 5.0.0 keeps its flags, and `old_rule_secrets` names the keys secret only by that old rule (a stored value flagged secret, no owner's mark, no stored value from gitops or with a gitops value, `is_secret_pair` plain for the name and every value): `Resolved::old_rule` (the missing ones; since 6.1.0 nothing at launch reads it), `Report::old_rule` and its line, the env tab's notice; the report's `not in gitops (S secret, P plain)` note counts by `key_flags` (`env_file_keys_flagged`); nothing relaxes them but `storeenv::relax`; env `*` is only the legacy place (a project with neither, or a secret gitops also has), `local` derived from the dev env at read time (`derive_local`: `own_host_keys` → `localhost`, `own_port_keys` → the app's default port, detected from the plain keys gitops gives the dev env, else every plain key) with its own stored rows over it, `resolve` / `for_launch` (the store env a launch uses, exactly as the grid shows it; a secret with no value is simply not in the app's env: since 6.1.0 nothing at launch checks a value, the env tab and `refresh` count them; `None` = the old per-app values), the master list rebuild (`db::projenv`), `run_configs`. Reports and notes carry keys and counts, never values |
| `storeenv` | a gitops project's store env as one grid (`grid`: keys × `local` and each env, `Cell` with origin and `needs_value`, `Missing` counts) and every edit of it (`set`, `unset`, `take_gitops`, `add_key`, `delete_key`, `toggle_secret` / `mark` (per key, every env: `issei env mark`, `#`), `old_rule` / `relax` (`projenv::old_rule_secrets` of a store project, each made plain through `mark`: `issei env relax <slug>|--all [--dry-run]`, `R` with a confirm naming them; `Grid::old_rule` the notice), `copy_column`, `rows` for `env show`, in `projenv::order_envs`' order like every list; `set_across`: one key in one env across apps, a store project's value once per project, any other app its own), `text` (one env as `KEY=value` text and back: `export`, `parse` → `changes` → `apply`, the summary line, a bad line refused by number, never quoted: the editor's `E`, `I` and `issei import` share it and only obtain the text): one place for the Env tab and `issei env` |
| `runnables` | what the run tab's Apps section lists for a project: `origins` (which stored app was made from which launch config, by name, folder and command, from `detect::vscode::read`), `rows` (a folder app and the launch config running the same program as one row: Enter runs the folder's command, `b` debugs through the config; `same_program`: same folder and the same run command, or the config's program / module / launcher target (`entry_token`, through a `-m debugpy` wrapper) named in the folder app's run or debug command, both rooted at the project root (a root config naming `app/server.py` is the `app` folder's `server.py`), or the same port of the same kind in a folder and one inside it; `entry_file` (the file a command starts from: a script, or a module's file plain or under `src/`) is `debug_ready.entry` and pre-flight's same-program check; anything else two rows labelled `from folder` / `from launch.json: <name>`; a merged row whose config has another port shows `:<run> b:<debug>` and a line naming each key's port, never a port the key will not use). Presentation only: the store is untouched |
| `launch/` | `plan` (`build_many_opts`: one plan may span projects, app ids then `slug/app`, each `AppLaunch` carries its project and root and its own `mode` (`--debug-apps` mixes run and debug in one launch); a profile's order is kept and makes the plan `ordered`; `debugcmd` rewrites argv at plan time, never the stored command: `uv run` gets `--no-sync`, debugpy gets `-Xfrozen_modules=off`, the venv's own debugpy drops `uv run … --with debugpy`, an empty debug command is derived from a Python run command or is a pre-flight error, `--debug-wait` adds `--wait-for-client` / `--inspect-brk`) → `venv` (the Python venv of every app, whatever its kind: the app's *venv* setting, else `look`: `UV_PROJECT_ENVIRONMENT`'s venv when a `uv_root` is above, else `find` from the command's dir up to the root: `.venv`, `venv`, a dir with `bin/activate` + `pyvenv.cfg`, else the `uv_root`'s `.venv` (nearest `uv.lock` / `[tool.uv.workspace]`, never past `$HOME`); `apply` = `VIRTUAL_ENV` + `bin` first on PATH + `env_unset` PYTHONHOME; `wrap` = through `bin/activate` with `exec` when there is no `pyvenv.cfg` or *venv activate* is on, so the journaled pid is the program's; `no_venv` the warning only for a `uv run` that still syncs (`debugcmd::uv_syncs`; Issei's own `--no-sync` rewrite runs before the check, so in practice none does), `no_venv_error` the pre-flight error (5.0.0: nothing starts; the CLI also emits it as a `fail`) for every other app that runs Python, `venv = off` never either; the orchestrator's `import_hint` explains an exit after `is_import_error`) → `preflight` (levels `Info` for the venv line, `Warn`, `Error`) → `orchestrator` (tokio supervisor; an `ordered` plan spawns each app once the one before it is `up` / `done`; a task it waits on that keeps running is taken as a service (`promote`: its port answers, or it is still up after the *task settle* setting, default 15 s, 0 = wait for its exit, or its debugger listens under `--debug-wait`; one info line, then `up`; never in test mode); a debugged app's `DebugReady` comes when its debugger listens, found by `ports::debugpy_listening` (lsof on the LISTEN socket, never a connect: a bare connect uses up debugpy's one client) or `inspector_answers` (node `/json/version`), lldb at spawn; `DebugFailed` otherwise; `all_up` waits for every `DebugReady`; `native` (7.4.0): a debugpy app's Rust extension read from the files at plan time (`AppLaunch::native`, under the app's *native debug* setting, `with_setting`): its venv's site-packages (`direct_url.json` naming a pyo3 crate folder, `RECORD`'s modules; a `.pth` pointing into one), else the app folder or root being the crate; symbols by ELF section headers / Mach-O `__DWARF`, dSYM or the debug map's `.rcgu.o` (no tool run); `python_pid` (pure, over `ps -A -o pid=,ppid=,command=` text: the shallowest Python under the group leader, debugpy's adapter skipped) found by `find_python_pid` in the debugpy probe right before `Internal::DebugReady`, kept in `Running::native_pids`, `debug_ready`'s `native`; launch.json written again just before that `debug_ready`; teardown's `stop_debugpy_adapters` then stops debugpy's detached `--for-server` adapter still listening on a debugged app's own port, `ports::debugpy_adapters`, so a client that stays connected cannot keep the port) with `envwrite` (`write_with_backup` never writes over a backup that is there; `held_by` asks the journal: a crashed run's original goes back first, a live or unclaimed one refuses), `child` (`read_lines` keeps a line up to `LINE_CAP`, 64 KiB, then `truncated`'s marker), `lane` (the bounded queue every run event and the supervisor's internal events go through: `LINES` / `BYTES`; an output line that does not fit is counted per app and stream and said as one `dropped_text` line before the next item; anything that is not a line is never dropped or reordered; the TUI's forwarder also waits while the UI bus holds `engine::BUS_HIGH`), `ports`; `state` is the UI mirror (each app's last `TAIL_LINES` output lines, `failure` = the reason and that tail with `mask_secrets` applied: the TUI's failure box and the CLI `fail` event's added `tail`) |
| `debug/` | `launch.json` attach entries (JSONC-tolerant merge, one file per repo in the plan; a debugpy app with `native` also gets `issei: <app> native (<env>)`, lldb attach to the Python pid (`${command:pickProcess}` until known), and the compound `issei: <app> python + rust (<env>)`; `attach::targets_from_copy` skips the native entry), editor hook (`open_detached_in`: run in the project folder), `attach` (an editor-you-attach-from's view of a debug run: `vscode` = the paste-ready configuration of one `Target`, absolute paths, never a value; `snippet` for `C`; `matching_config` names the project's own attach config on that port, read only; `targets_from_copy` reads the store's `launch/<slug>.json` back for `issei debug attach-config`). *Open editor on debug* opens once per project when all its debugged apps are `DebugReady` (`views::open_on_debug_ready`, `RunState::editor_opened`, `config::editor_open_argv`: `{files}` → the root, `--wait` dropped for a GUI editor). GUI or terminal is `Config::editor_is_terminal` (6.0.0): the *editor is a terminal app* setting when set (`EditorConfig::terminal: Option<bool>`, stored as `terminal_app`; the old `terminal` bool is not read), else `config::terminal_by_name` - the one rule, known GUI editors false, everything else true; `settings get editor-is-a-terminal-app --json` gives that value and `auto`, which is what Pluck reads |
| `work/` | the work half, all standalone: `jira` (ref parsing: a key is `[A-Za-z][A-Za-z0-9_]*-[0-9]+`, any case, kept upper case; v2 REST fetch, wiki/ADF → text), `find` (`story find`: a key / URL, `@userid` or `@me` → rows, nothing stored; Cloud vs Server from `serverInfo` else the host: `/search/jql` vs `/search`, an account id vs a username; `FindError::code` 3 = no Jira / refused, 1 = not found), `git` (clone, `dirs` = the git dir a root sits in; the `git` binary; nothing else: the flow never fetches, checks out or branches), `story_api` (a work API that answers with the issue; `source` decides API vs Jira vs paste), `oauth` (the bearer token for it: client credentials grant, kept in the store's `tokens` table until it expires like kludge's HTTP-tab token table, copied from kludge-oauth without its profile presets or password grant; never logs a secret), `acp` (the ACP client: newline JSON-RPC child, answers permission / fs requests, cancel), `local` (the agent on a local model server: Ollama chat wire with tools, aalpaca → Ollama, five tools confined to the story's repos, the same `AgentEvent`s / `AgentHandle`), `AgentBackend` + `spawn_agent` (auto = local servers, else ACP), `session` (the agent state the UI shows: chat, activity, plan, pending permission; writes turns to the store; the chat in memory is `CHAT_CAP` lines / `CHAT_BYTES`, `earlier` the turn id the store holds everything before, and the agent view reads older pages with `Db::turns_before` on scroll-back; an activity line is `ACTIVITY_LINE_CAP`; a tool id goes when its status is terminal or its line is trimmed), `prompt` (the brief and the first message), `plan` (the brief as `.issei/<KEY>.md` in the story's first repo, kept out of git via the `info/exclude` of the repo the root sits in (none needed outside git); `document` is sync and by terms, `document_rich` adds kludge's vectors and is what the engine builds), `intake` (what a line typed while picking a story up means: project, path, URL, note; the planning `QUESTIONS`, all four required (`first_missing`), whose answers live in the story's notes as `key: answer` lines and head the plan file's Plan section; pure), `suggest` (the repos a story touches, asked once of the first local model server that answers: the story and the stored projects' slugs, names, root dir names, app ids and kinds; only stored slugs kept; it suggests, never drafts), `kludge_cli` (the one place that spawns `kludge` (also `git_tab` / `run_git_tab`: `kludge --tab g` in the repo, foreground, for `b`): kludge 7.x encrypts its store under its own key, which issei never holds, so the indexed roots, the related code and the config come from `kg roots --json`, `kg search - … --json` (query on stdin) and `config export config`; `Source` = CLI on PATH, else a plaintext `kludge.db` of kludge < 7 read in place, else "encrypted, read through kludge"; `ISSEI_KLUDGE_COMMAND` overrides the setting, set under cargo to a name that is not there so no test reaches the user's kludge, tests that want one set it to `<issei> fake kludge`), `knowledge` (`Index` over that source: `roots`, `search`, `search_rich`; the file path's `search` by terms and vectors through the vendored sqlite-vec stays for kludge < 7), `kludge` (its `[[agents]]`: `agents_via` the source, copied into the settings once at start, `issei kludge`; the config text may hold secrets, only the agent fields are taken), `doctor` (what the machine has for the agent: servers asked, ACP command on PATH, kludge; `issei doctor --apply` pins `auto` to the one kind present, run by `install.sh`) |
| `tui/` | the shell (vendored), `engine` (tokio runtime + supervisor + the work jobs: fetch, clone, suggest, brief, agent), `workspace` (shared state; `jump` = `(key, env)` a view asks the env tab to land on), `msg`, `views/`: **one layout** (`host::push_tabs`; `--projects` / `--classic` / the *layout* setting accepted and ignored, `host::ignored_layout` the one log line), seven tabs `PROJECTS RUN ENV STORIES │ SETTINGS STORE LOGS` (`views::TABS`), each of the four work areas a host that re-hosts the existing views, not a rewrite, and draws a `views::legend` line (where the keyboard is, its main keys, `? all keys`): `area_projects` (`ProjectsArea`: the list, MRU by `Db::last_launched`, `/` filter, `a o e d r` through the embedded primary `ProjectTab` (empty inner view: the project bookkeeping); the page: Apps (the classic `ProjectDetailView` editor in place; `v` role), Debug setups (`detect::vscode` read on a thread, `runnables::origins`; Enter / `o` = `DraftReview::stored`; the root Makefile's `make: N targets` line under the title, read on the same thread), Gitops (Enter = `r`), Env (one line, Enter → `ENV` with `ws.jump`)), `area_run` (`RunArea`, sections `Profiles` (`ProfilesView`: create / rename (save new + delete old) / delete, add / remove apps, `Space` env / `m` mode saved; its dialogs answer through a view-owned cell read in `poll`), `Apps` (the selected project's, `runnables::rows`; Space cycles `projects::env_choice`, Enter / `b` / `B` / `t` start at once: no picker, warnings a line (`projects::findings_line`), errors the notice and nothing starts; `p` a project `Picker`, `w` attach entries), `Running` (`RunningView` wraps the one `DashboardView`, which alone folds run events into `ws.run`)); every start is `projects::start_run` after `projects::check` (`build_many_opts` + `preflight::check`)), `area_env` (`EnvArea`, faces `Project` (the `sidebar`-wrapped `EnvGridView`; a gitops project's through `store_env`, the store env editable in place over `storeenv`, the `StoreSetAcross*` chain), `Master` (`master::MasterView` over `Db::master_env` + `master_env_values`: key × env, `common` / `differs` / `secret`, Enter the per-project values, Enter there sets `ws.jump` and lands on the cell; `*` the only reveal) and `Lint` (`LintView`, `!`; its count on the legend; Enter sets `ws.jump`)), `area_stories` (`StoriesArea`, panes `Work` (the `stories`-wrapped `story` view, the primary `StoryTab`) and `Agent` (the agent view, which alone folds agent events into `Workspace::agent`); Tab switches, the story's `s` / `w` show the Agent pane). The stories list: the stored stories, then *your Jira*: `Workspace::mine`, your open issues by `work::find`'s `@me` search on the engine (`Engine::find_mine` → `WorkEvent::Mine`), asked on the first render of the stories tab and on `f`, only when `find::jira_ready`; `sel_story` runs over both, `story()` is `None` on a Jira row, `mine_selected()` is that row; Enter / `a` on one is `add_ref` with its key; a failure is one dim line, never a dialog. `pickup` is the flow between the panes, four visible steps (repos, suggested when a model answers → the four questions → the plan written and shown in the Agent pane's plan pane, edited there with `widgets::text_area` → `the agent has not started — press s to start`), shared by `s`, `i` and a fetch that just landed; the story text is edited in place too (`e`), `r` asks before replacing changed text, `b` opens kludge's Git tab. `settings`, `store` (the SQLite tables, read-only, secrets masked via `db::browse`) and the log view are tabs 5-7; `clipboard` is `y`'s copy (pbcopy on macOS, on Linux arboard with one handle kept for the process's life, since an X11 selection dies with its owner) |
| `cli`, `cli_out`, `fake` | subcommands; what they print for a program (kludge's contract: data on stdout, `--json` one value with stable fields, `launch --json` one event per line, exit 1 failed / 2 usage, secrets masked unless `--reveal`; Pluck's launcher drives issei through it; `launch` opens the `--events` file before the store, and every refusal or failure after that ends the file with a `fail` carrying the terminal's sentence, then one `down`); `token` (the story API's bearer token: state only, `--print` to a pipe; `set --jira - \| --client-secret -` from stdin; `clear`; `test [KEY]` = `cli_out::token_test`, status and fields, no story text) and `settings get\|set <key>` over the Settings tab's own `FIELDS` (`tui::views::settings::{key_of, field, shown}`: one table for the tab and the CLI, a secret taken from stdin only); stand-in apps for tests (`fake story` is the story API, its token endpoint and a Jira) |
| `vendor/sqlite-vec` | the `vec0` extension, copied from kludge's vendored copy (the crates.io package does not compile); built with `cc`, registered once via `sqlite3_auto_extension` in `work::knowledge` |
| `scripts/` | `install.sh` (stages `issei.new`, signs with `issei-codesign` via `codesign-lib.sh`, pluck's pattern, has the new build run `store check` in the foreground, swaps by rename keeping `issei.prev`, opens via `doctor --apply` and rolls the binary back if that fails; `--migrate` has ended (klugutils tag `last-migrate`): it refuses at once, and every mode refuses, changing nothing, while `~/.config/issei` is a real folder and `~/.klugutils/data/issei` is missing (`KLUG_GUARD_ONLY=1` stops right after that check); `SIGN_IDENTITY` / `klugutils-codesign`; `KLUG_SCRATCH=1` signs ad-hoc for scratch HOMEs, `tests/migrate.rs` drives the refusals; on Linux no signing (one line) and a warning without `lsof`), `release.sh`, `check.sh` (the gate), `audit.sh` (`cargo audit --deny warnings`), `hooks/pre-push` |

## Architecture rules

- `src/tui/{app,event,overlay,text,theme,widgets/{confirm,help,kv_table,
  list_detail,log_tail,spinner,status_bar}}` are **vendored from
  sono-tui** (`~/source/rust/audio/crates/sono-tui`, MIT). Local edits are
  marked `issei addition` (`Suspend`, `Goto`, `take_overlay`,
  `quit_guard`, `push_overlay`, `try_recv`, `take_suspend`,
  `take_goto`, `set_tab_dividers`, `UiSender::waiting`); keep them small so upstream fixes
  can be re-copied.
- The UI loop is sync and single-threaded. Engines (the launch
  supervisor, detection threads) reach the UI **only** through
  `UiSender<Msg>`; views share `Rc<RefCell<Workspace>>` and never hand it
  to a background task.
- A view draws the notice in its own bottom row (`views::with_notice`);
  a pane beside it (a sidebar, the projects list) ends above that row
  (`views::above_notice`) so both bottom borders share a row, and a
  host never draws it a second time over a hosted view.
- Nothing may write to stdout/stderr while the alternate screen is up.
  Log through `tracing`; `TuiLogLayer` routes it to the Logs view and
  `logs/issei.log` gets WARN+ (`ISSEI_LOG` overrides).
- The projects sidebar (`views::sidebar::ProjectTab`) is the only place
  that adds, removes or rescans projects, and only the *primary* wrapper
  (the one inside the projects tab) acts on those messages, since every tab sees every
  message. The stories sidebar (`views::stories::StoryTab`, primary = the
  stories tab's Work pane) is the same for stories; the Agent view alone folds agent
  events into `Workspace::agent`. Selection and focus live in
  `Workspace` (`sel_project`, `sel_app`, `side`, `sel_story`, `wside`),
  never in a view.
- Views never block: disk, network and child processes belong in an
  engine that posts a `Msg` back (the brief, which may call kludge's
  embedder, is `Engine::brief` → `WorkEvent::Brief`; a directory typed
  in the chat is scanned on a thread → `WorkEvent::Scanned`). Dialogs
  opened from a message handler go through `take_overlay`, a tab
  switch through `take_goto`. Without an engine (tests, headless) the
  pick-up builds the brief inline, by terms.
- Keys: plain keys and function keys only. No Alt/Ctrl chords except
  Ctrl-C (zellij and AeroSpace own them). `?` lists a view's keys. The
  active view sees a key before the shell (`q ? [ ] 1-9 Esc` take what
  it passes), so return `Pass` for anything you do not handle.
  Navigation is one vocabulary (`views::nav` / `Nav` / `step`): `hjkl`
  + arrows, `g G` Home End, `J K` PgUp PgDn; every list and pane uses
  it instead of its own bindings. Right / `l` goes in, Left / `h` goes
  back; a view that has nothing to the left returns `Pass` on Left
  (and on Esc) and the sidebar wrapper takes the focus back. The seven
  tabs are flat and `1`-`7` always reach them (`8` `9` do nothing): **no view consumes a
  digit**, `[` `]` `?` `q` or Esc-with-nothing-open (the one exception:
  a text area or prompt being typed into takes every printable key,
  and Esc leaves it; a text area saves on that Esc). Letters are the
  same on every tab: `a` add, `e` edit (in place: the story text and
  the plan never leave the TUI; only env values go to the external
  editor), `d` delete (always a Confirm), `r` refresh, Space toggle
  (or cycle: the run tab's env),
  `w` write a file (the run tab's `launch.json` or the shown log, the
  story's plan file), `y` copy (the run tab's log), `b` kludge's
  Git tab (the stories tab) and debug (the run tab's apps and
  profiles: *break*, the app starts under its
  debugger; said so in `?`; `B` the same waiting for the debugger to attach, `--debug-wait`), `C` copy the VS Code attach config (the running section, beside `c`), `R` make plain every key secret only by the pre-5.0 rule (the store env view, beside `#`, which flips one; asks first), `/` filter as you type (the
  projects list, the master face), `f` ask Jira again for your open stories
  (the stories list), `Tab` the next section of a tab (run: profiles,
  apps, running; stories: Work, Agent), `m` the env tab's face (project
  / master) and a profile's mode, `!` the env tab's lint list, `v` an
  app's role (the projects page); a new key must fit that or go in `?` with
  a reason. A tab starts no run behind a second key: Enter / `b` start at
  once, Issei's own warnings are a line, and nothing checks an app's
  values (6.1.0). Inside a tab there is **one level**: the list on the
  left is the only selector of project / story, and a tab is one list,
  grid or page beside it (the run tab's three sections and the running
  log pane are the exceptions).
  Do not add a second cursor over the same things the left list lists,
  and only the pane with the keyboard shows a selection bar (the wrappers
  call `dim_cursor` on the other). A letter acts on the row under the
  cursor (a project row: `e` alias, `d` remove; an app row of the
  projects page: Space on / off, `e` its fields), never on something
  the cursor is not on.
- The store is encrypted and its key is the Keychain's: `Db::open` is
  the only way in, it never falls back to plaintext, never makes a
  fresh key over an encrypted store, and a test or scratch run never
  touches the real Keychain item (the account rule in `db::key`). A
  secret never goes on a command line issei builds (stdin, env or a
  0600 file). `docs/security.md` is the inventory of everything that
  leaves the process; a new destination goes in that table. A migration
  of the store (its form or its schema) keeps `issei.db.pre-<version>`
  first and never runs while another issei holds it (`db::upgrade`);
  `store check` must stay a dry run that changes nothing but the key.
- The store is the only persistent state. `.env` text is produced only
  at launch and for the editor round trip; blank values are never
  exported (blank = unset, lint flags them). At launch the app's own
  file is read only under a merge env policy (`plan::merge`:
  `issei-wins` / `project-wins`; the flag > the app's > the setting);
  the default `replace` never reads it, and the process env is always
  the user's login shell's (`launch::shellenv`: `$SHELL -l -i`, read
  whole once per process and again when a startup file changes, 5 s at
  most, in memory only, never logged; `AppLaunch::base`, never in
  `launch.json`; off by the *shell env* setting or an empty
  `ISSEI_LOGIN_SHELL`, which `.cargo/config.toml` sets for every test)
  with the written file's pairs plus PATH and the command's `KEY=value`
  tokens over it (the app's venv on top, `launch::venv`: `VIRTUAL_ENV`, its
  `bin` first on PATH, `PYTHONHOME` removed, or the command through its
  `bin/activate`; a Node app's `node_modules/.bin`). A broken or slow
  shell never stops a launch: issei's own env and one pre-flight line.
  The TUI never waits for the read (started at TUI start); the CLI waits
  `shellenv::WAIT`. `issei env diff` shows the result per key with its
  source (`AppLaunch::origins`).
- The TUI tears down on every way out (`host::run_tui`): `q`, SIGHUP /
  SIGTERM (a handler that only sets `STOP_SIGNAL`; `RunOpts::stop` ends
  the loop), a terminal that hung up (`hung_up`: stdin and stdout, when
  terminals, polled for `POLLIN | POLLOUT` with no wait and nothing read
  (macOS says nothing of a pty whose master closed unless input is
  asked for, and a terminal that is not the controlling one gets no
  SIGHUP); POLLHUP / POLLERR, or POLLNVAL with `fstat` failing
  (`cli::closed_by`), is the loss; readable input is not), a panic on the UI thread
  (`run_then_teardown`). When the UI thread cannot come back (crossterm
  spins on a hung-up tty; an editor in the foreground) the
  `issei-stop-watch` thread does the same supervisor shutdown after
  `UI_GRACE` and exits; `TEARDOWN` makes it one or the other.
- The supervisor owns every child: `setsid` per app, `killpg` on
  teardown (SIGTERM, grace, SIGKILL), backups journaled *before* a file
  is touched (and a backup already beside the file never written over:
  `envwrite::held_by`) and every spawned group's pid journaled at spawn
  (`run_pids`), restore on every exit path including `q` and crashes,
  and in a headless launch also when the parent dies (ppid changes) or
  stdout's reader goes away (`poll`, or EPIPE on a write: never
  `println!` in the event loop). A run records its issei's pid and
  start stamp (`child::start_stamp`, `ps -o lstart`); `issei restore`
  (and the TUI's prompt at start) acts only on runs whose issei is
  gone (`envwrite::restore_plan`), and stops a journaled group only
  while it still leads a group running the same program
  (`child::looks_like`), so a reused pid is never signalled.
- Nothing kept in memory for convenience lives past a day unused or
  grows without a bound (`sweep`: `Stamp` = last use, `Pace` = one
  check per `EVERY`, the caller's `now` so tests move the clock; the
  TUI's `Workspace::sweep` from the stories tab's tick, a headless
  launch from its watch tick). Each such structure gets a size bound
  and an age rule in the same change; dropping is only for what comes
  back from the store or a fresh read, never the user's content.
- Secrets: env files 0600; masked in the grid; never logged; never in
  `launch.json` unless `rust_launch_fallback` is on. A setting that
  holds `KEY=value` pairs (agent env, the token endpoint's extra
  fields) is rendered through `db::browse::mask_pairs`, which hides the
  value of a key `envfile::is_secret_key` matches and keeps the keys
  readable; a setting that is one secret is masked whole, never split
  on `=` (a token may be base64).
- issei is standalone: borrow code from kludge/sono by **copying**, never
  by path dependency. The one exception is klugutils'
  `shared/klug-paths` (where the store folder is, the Keychain account
  rule, where recovery.pub is): one copy of those rules for every
  product (docs/plans/klug-migrate.md). Nothing in the work half may require kludge, a
  particular agent, a model server, or Jira access to exist: read what
  is there, say what is missing.
- ACP: the agent is a child on stdio, one JSON-RPC message per line (no
  `Content-Length` framing: kludge and flowsmith got that wrong). Every
  request the agent sends gets an answer (`session/request_permission`,
  `fs/read_text_file`, `fs/write_text_file`; the rest `-32601`), and
  `session/cancel` is a notification sent while the prompt is in flight.
  Keep `work::acp` and `work::local` free of UI types; the UI sees
  `AgentEvent`s only. Agents: the default is `auto` = the local servers
  (aalpaca on 11435, then Ollama on 11434) and `copilot --acp` as the
  fallback; **claude is never offered or defaulted to** (the user's
  rule), and the work half tests against `issei fake ollama` / `fake
  acp`, never a real model.

## Conventions

- Edition 2024, `rustfmt.toml` style edition 2024, MSRV 1.91.
- **Every change ships as a version bump** (kludge's rule). Size it:
  fix → patch (`1.0.0 → 1.0.1`), feature → minor (`1.0 → 1.1`), a
  change that moves what the user has (keys, layout, settings, the
  store) → major. Work lands as `wip:` commits; the release is one
  commit: bump `[package] version` in `Cargo.toml` (+ `cargo update
  -w`), turn the CHANGELOG's `[Unreleased]` into `## [X.Y.Z] — date`
  with a one-line summary and an *Upgrading* line (what to run after
  it; "Nothing to run" when the store migrates itself), update the
  `git checkout vX.Y.Z` / `--version` pins in README and INSTALL,
  commit `release: vX.Y.Z — …` (body: the size, what to run, the
  gate's result), annotated-tag `vX.Y.Z`, push `main` and the tag.
  `scripts/check.sh` fails when `Cargo.toml`, the CHANGELOG's latest
  dated entry and the pins disagree. No tarball upload: teammates
  clone and build.
- `main.rs` stays thin; modules by concern (see `src/lib.rs`).
- Add dependencies only when needed; prefer what is already in the tree.
- Schema changes: append a migration to `db::MIGRATIONS`, bump
  `SCHEMA_VERSION`, never edit an applied script (v2 added the story
  tables, v3 the story notes and the profiles, v4 the tokens, v5 the
  run pids, v6 the run owner, v7 the backup fingerprint, v8 the last restore
  error, v9 the app env policy, v10 the app venv setting, v11 the
  default run profiles: `profiles.is_default`, one seeded per existing
  app, v12 onboarding: `project_onboarding`, `project_envs`,
  `project_env_vars`, `master_env`, `master_env_projects`,
  `run_configs`, v13 `project_onboarding.gitops_host / gitops_repo /
  gitops_ref / gitops_sub / env_file`, v14 `project_env_vars.gitops_value /
  gitops_differs`, the `*` secrets moved to `local` / `dit`, v15
  `project_key_marks`: the owner's secret / plain choice per key, v16
  `apps.debug_from`, and the one-time `fold::run` after it, v17
  `apps.native_debug`). A test
  that winds a store back to an older schema runs `db::tests::UNDO_V17`, `UNDO_V16`, `UNDO_V15`,
  `UNDO_V14`, `UNDO_V13`, `UNDO_V12` in that order, as far as it goes.
- Tests: fixtures under `tests/fixtures/`; `.cargo/config.toml` gives
  cargo the scratch store key, a kludge command that is not there, and
  `DHISHUMB_RECOVERY_PUB` = `tests/fixtures/recovery.pub` (a recipient
  nobody holds), so no test touches the Keychain, the user's kludge or
  their recovery key; views are tested headlessly
  with `TestBackend` (`tests/views.rs`); the orchestrator against
  `issei fake` (`tests/orchestrator.rs`). A test that writes into a
  repo (the plan file, `launch.json`, branches) works on a temp copy of
  a fixture, never the fixture itself: a story repo's root is its
  project's root, whatever `StoryRepo::root` was passed in.
- **Every user-reported bug gets a scenario** (`tests/scenarios/`,
  `docs/TESTING.md`: the real debug `issei` over a work-shaped project
  in a scratch home) that fails on the build before the fix and passes
  after, in the same change; quote the before-failure in the report.
