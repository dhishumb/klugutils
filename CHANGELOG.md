# Changelog

All notable changes to issei are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Changed
- **The cursor can be seen.** The selection bar was a near-black blue
  that vanished on most terminals; it is a slate blue now, on every
  list, grid and table (arrows and `hjkl` both move it, everywhere).
- **Settings in groups.** The table is headed: editor, debug ports,
  timeouts, env store, jira, story API, token endpoint, agent, branches
  and handover, kludge. The cursor skips the headings.
- **Token endpoint: client credentials only.** The password grant and
  its *token: grant / username / password* settings are gone: a client
  id and secret are what the story API's endpoint takes. An endpoint
  that wants another `grant_type` gets it from *token: extra*.
- **Keys**: one vocabulary everywhere. `hjkl` and the arrows move in
  every list, grid and pane; `l` / Right / Enter go in (the list into
  the tab, the apps table into its fields pane, the run's app list into
  its log), `h` / Left go back and finally to the projects or stories
  list (`Tab` still toggles); `g` `G` Home End and `J` `K` PgUp PgDn
  work in every list. Letters mean the same thing on every tab: `a`
  add, `e` edit, `d` delete (asks), `r` refresh, Space toggle. Hence:
  apps tab `Space` enables (was `x`), `r` re-syncs (was `s`), `l` is
  the fields pane (`J`/`K` were) and the `l` = run shortcut is gone
  (`4` is the Run tab); env grid `a` adds a key (was `n`), `d` deletes
  (was `D`), `r` re-syncs (was `s`); run `r` relaunches (was `R`) and
  `l` scrolls the log (`J`/`K` were); the launch picker's `J`/`K`
  project switch is gone (the list on the left does that); stories `r`
  fetches again (was `f`) and the story tab's `p` picks repos (was `r`).
  `?` on any tab lists what applies there.
- **Tabs are flat**: nine tabs, `1`-`9`, visible and reachable from
  anywhere (the env / work halves behind a backtick are gone; *story*
  and *agent* are tabs 5 and 6). No view takes a digit any more: the
  env grid's `1`-`4` column jump is gone (`h` / `l` move columns), the
  Run tab's env is `e` and the Debug tab's env is a row Enter cycles.
  Esc is "back" everywhere: it closes a popup, cancels an edit, and
  otherwise returns to the projects or stories list.
- **One level inside a tab.** The Apps tab is the selected app's fields
  and nothing else (the tree on the left already lists the apps): Enter
  edits a field or flips role / enabled, Space enables or disables, no
  fields pane to step into, no Enter that jumps to the Env tab (`2` is
  that), `v` is gone. The Debug tab shows the app's debugger fields and
  the `launch.json` section only; the editor and port settings live in
  Settings. The Run picker's env and mode are its first two rows and
  Space cycles them like any toggle (`e` / `m` are gone).
- **No Debug tab.** Its debugger fields are the last group of the Apps
  tab's field list, and the `launch.json` attach entries are written
  from the Run tab: pick the apps, set mode to debug, `w` writes them
  (a debug run still rewrites them with live pids). Tabs are now
  *1 apps 2 env 3 run │ 4 story 5 agent │ 6 lint 7 settings 8 store
  9 logs*.
- **The projects tree is folded.** `j` / `k` go project to project
  (they used to walk through every app of the open project first); `l`
  on a project opens its apps and `h` folds them, Enter goes straight
  into the tab. The count after a folded project says how many apps.
- **One cursor, letters follow the row.** Only the pane with the
  keyboard shows a selection bar (the fields on the right had one even
  while `j`/`k` moved the tree, so it was not clear which list a key
  would move). In the projects tree the letters act on the row under
  the cursor: on an app row Space turns the app on or off and `e` goes
  to its fields (they used to alias the project, and `d` there offered
  to remove the whole project); on a project row Space turns every app
  on or off. The footer under the tree says which.
- **Agents**: the default is `auto`: the local model servers first
  (`aalpaca=http://127.0.0.1:11435`, then `ollama=http://127.0.0.1:11434`),
  else the ACP command, now `copilot --acp`. Claude is not offered: a
  `claude…` agent command is refused in Settings. The one-time import
  of kludge's agent settings is gone (the index is still read).

### Added
- **The plan file**: the handover to the agent is `.issei/<KEY>.md` at
  the root of the story's first repo (the story, repos and branches,
  rules, coding standards, related code, and a Plan section). `w` on the
  story tab writes it and opens it in the editor; `s` writes it when
  missing and sends the agent the file as it is on disk, asking it to
  propose a plan there and wait for a yes when the section is empty. A
  second `w` asks before rewriting. `.issei/` goes into the repo's
  `.git/info/exclude`, never its `.gitignore`. `issei story plan <KEY>`
  does the same from the shell.
- **Story API**: a work service that answers with the Jira issue for a
  key, called with a bearer token from an OAuth endpoint (client
  credentials; the request and response plumbing is copied from
  kludge's `kludge-oauth`). Settings: *work: story api url / method /
  body* (`{key}` is the story key) and *token: url / client id / client
  secret / scope / audience / payload / extra*. The token is cached until it expires; the reply is
  read as a Jira issue wherever the document sits, else kept as text.
  `issei fake story` plays the API and its token endpoint in tests.
- **Store tab** (`8`): a read-only look at issei's own SQLite store.
  Every table with its row count on the left; the selected table's rows
  on the right (first 500, one line each); Enter shows one row in full.
  Secret values are masked: env vars marked secret, and settings whose
  key names a token, secret or password. A setting that holds
  `KEY=value` pairs (*work: agent env*, *token: extra*) keeps its keys
  and hides a secret key's value, on the Settings tab too, since
  kludge's agent env can carry a token. `r` reloads.
- **kludge's agents, once**: the first start on a machine with kludge
  copies its `ollama`-kind agents into *work: local servers* (aalpaca
  first) and its `copilot` ACP agent into *work: agent command*; claude
  is never copied. `issei kludge` shows what it would do, `--apply`
  does it again.
- **Local model agent**: on aalpaca or Ollama issei runs the coding
  loop itself over the chat-with-tools wire: `read_file`,
  `list_files`, `search`, `write_file`, `run`, confined to the story's
  repos, writes and commands asking first like an ACP agent (or *auto
  approve*), thoughts and text streamed, cancel mid-turn. *work: local
  model* picks the model; empty takes the best the server lists.
  Settings: *work: agent* (auto / local / acp), *work: local servers*,
  *work: local model*. `issei fake ollama` plays the server in tests.
- **Launch across projects**: the Run tab lists every project's apps;
  Space checks an app or a whole project, and the checked apps of
  several projects start as one set (ids `project/app`), share the
  port checks and the debug-port pool, and go down together. Each
  repo gets its own `launch.json` entries. `issei launch a b c` does
  the same headlessly.
- **Alias**: `e` in the projects list (or `issei alias <slug> <name>`)
  renames a project; the new name is what the list, stories and the
  CLI use.
- **Onboarding without a sample**: a filled-in `.env` supplies the
  keys (port key, default port) when the app has no sample; the review
  says `.env is used instead`, local gets its values and dev / qa /
  prod get the keys blank. The notice after storing names the apps
  whose `.env` was imported (it used to say "no env sample found" and
  import quietly).
- **The work tabs** (*story* and *agent*): stories, feature branches
  and a coding agent, next to the env store.
  - *Stories*: `a` adds one by Jira key or issue URL and fetches it over
    the v2 REST API (Cloud API token or Data Center PAT in Settings); with
    no token the key and URL are stored and your editor opens to paste
    the text. `n` writes one from scratch, `e` edits, `f` fetches again,
    `d` removes. `issei story add|list|show|prep|remove` for scripts.
  - *Repos and branches*: `r` picks the repos a story touches among the
    stored projects or clones one by URL (then onboards it); `b` puts
    each on a feature branch (`feature/{key}-{slug}` by default, base =
    the remote's default branch) after a fetch and fast-forward, refusing
    dirty trees.
  - *Agent*: `s` starts an ACP agent (`gemini --acp`, `codex-acp`, …)
    in the first repo with the story, the repo list, the rules, the
    team's coding standards and matching chunks from kludge's repo index
    when there is one. The agent tab shows the chat on the left and the
    activity on the right: plan, tool calls with status, diffs with line
    counts, files written, stderr. Permission requests are answered with
    `y` / `Y` / `n` or by *auto approve*; `c` cancels mid-turn; `i`
    types. The transcript is stored with the story.
  - *Settings*: Jira URL / user / token / auth, agent command and env,
    clone dir, branch template, base branch, coding standards, auto
    approve, kludge db, index chunks. The token is masked.
  - *kludge*: read-only; the code index is searched lexically.
  - The ACP client is written to the protocol: newline-delimited
    JSON-RPC, the agent's own requests (permission, file read / write)
    answered, `session/cancel` while a turn runs. `issei fake acp` is a
    scripted agent for tests.
- Store schema v2: `stories`, `story_repos`, `story_turns`.

### Changed
- **Layout**: the projects list is a sidebar on every project tab (a
  tree of projects and their apps; moving the cursor selects, `Tab`
  swaps focus with the content). The tabs are now *apps, env, debug,
  run* for the selected project, then *lint, settings, logs*. The old
  Projects, Project, Launch and Run tabs are folded into these.
- **Debug tab** (new): editor, debug ports, the selected app's debugger
  fields and the `launch.json` entries in one place; `w` writes the
  entries before any run (lldb entries use `${command:pickProcess}`
  until a run supplies the pid).
- **Run tab**: the launch picker until a run starts, then the dashboard;
  `n` on a finished run returns to the picker.

### Added
- **Import**: onboarding takes a filled-in `.env` in the app directory as
  the local env; `I` in the env grid merges any `.env`-style file into
  the current column through the file browser (or a typed path);
  `issei import <project> <app> --env <env> <file|->` does the same for
  scripts. A merge adds keys, overwrites differing values, never removes
  a key or blanks a value.
- **Env grid**: `#` marks the current key secret (or not) in every env,
  for names the secret rule misses; a secret stays masked while editing
  until `*` reveals it.
- **Project browser**: `a` in the projects sidebar opens a directory browser instead
  of a path prompt. It starts where issei was launched (or where you
  left it last time; *browser start dir* in Settings), tags each
  directory with what issei sees (`git node py rust locust`) and whether
  it is stored already, `s` lists every repo under the current tree,
  `/` filters, Enter picks the selected repo, `.` the current one, `p`
  still takes a typed path. A `..` row goes up (`h` and `~` as well) and
  `?` lists the keys, since the status bar cannot fit them all in a
  narrow terminal. An empty store opens the browser at start.

### Fixed
- `src/debug/` was never committed: the `debug` ignore rule meant for
  Cargo output matched the module, so a fresh clone failed to build.
  Build-output rules are anchored now, and `scripts/check.sh` (the
  pre-push hook) audits ignored files and builds a fresh clone of HEAD.
- Digit keys never reached a view: the shell switched tabs first, so the
  env keys `1-4` on the Debug and Run tabs did nothing. The active view
  now sees a key before the shell's own bindings.
- The store directory stayed 0755 when the log directory was created
  first (a first TUI start); every store directory is now created or
  tightened to 0700 and the log file is 0600.
- Coming back from the external editor no longer asks the terminal for
  the cursor position (ratatui's clear does since 0.30), which killed
  the TUI under a terminal that does not answer.

### Changed
- No CI: the repo is private and teammates clone and build, so the
  GitHub Actions workflow is gone and the check loop runs locally.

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
