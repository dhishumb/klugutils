# issei

一斉 — "all at once".

Two halves in one TUI. **env**: one place for every project's `local` /
`dev` / `qa` / `prod` env values, and a launcher that brings a set of
apps up together or not at all. **work**: a Jira story in, the repos
it touches, a plan you can read and edit, and a coding agent (local
model or ACP) doing the story while you watch and steer.

```
 issei   1 apps   2 env   3 run   │  4 story   5 agent   │  6 lint   7 settings   8 store   9 logs
┌ projects ────────┐┌ payments — apps ───────────────────────────────────────┐
│▾ payments      2 ││    app      kind    role     dir       port       run  │
│    api         │ ││on  api      python  service  api       PORT=8000  uv … │
│    web         │ ││on  web      node    service  web       PORT=3000  npm …│
│▸ billing       3 ││                                                        │
```

Nine tabs, one digit each, always. On the first three the projects
list is on the left and the tab belongs to the selected project (apps,
env, run). On *story* and *agent* the stories list takes the left.
Lint, settings, store and logs are global.

```
 issei   1 apps   2 env   3 run   │  4 story   5 agent   │  6 lint   7 settings   8 store   9 logs
┌ stories ────────┐┌ aalpaca · qwen3-30b-a3b — working…  turn 2 ┐┌ plan ──────────────────┐
│◉ PAY-12  Add re…││you    sent PAY-12: the story, 2 re…││✓ read the handlers     │
│○ PAY-15  Fix lo…││agent  I'll start with the API…     ││▸ add the refund route  │
│                 ││you    use the existing Money type  │├ activity  3 file(s) ───┤
│                 ││agent  Done. Changed:…▏             ││edit  Edit refunds.rs   │
│                 │├ i to type ─────────────────────────┤│  ± src/refunds.rs (+41)│
└─────────────────┘└────────────────────────────────────┘└────────────────────────┘
```

- **Onboard** a repo from inside the TUI: `a` opens a directory browser
  (it starts where you launched issei, or where you left it), each
  directory shows what issei sees in it (`git node py rust locust`) and
  whether it is stored already, `..` or `h` goes up, `~` jumps home, `s`
  lists every repo under the current tree, Enter picks one, `?` lists
  the keys. issei finds its apps (Node, Python/uv, Rust,
  Locust; monorepos included) and their env samples, proposes run / test /
  debug commands and the port key, and seeds blank skeletons for all four
  envs. A filled-in `.env` already in the app directory becomes its
  local env (and, when there is no sample at all, supplies the keys:
  the review says so, and dev / qa / prod get them blank). Nothing is
  written into the repo.
- **Edit** values in a grid (keys × envs), in your own editor (`E` one
  env; `A` all four in one file, a `[local]` / `[dev]` / `[qa]` /
  `[prod]` section each), or one key across many apps at once. `c` copies a column (dev → qa, then change
  what differs); `I` imports a `.env`-style file from anywhere into the
  current column, merging over what is there. Secrets (by key name, or
  `#` to mark one) are masked until you press `*`, while editing too. Re-sync when the sample changes. Lint for
  blanks, drift between envs or against the sample, and duplicate ports.
- **Launch** any set of apps, from one project or several, with one
  env in run, debug or test mode: in the run tab Enter on one of the
  selected project's apps runs it, `b` debugs it, and Enter on a
  profile starts its set. Pre-flight checks
  what issei itself needs first (ports, commands, folders, venvs); the
  app's values go to it as stored and the app says what it misses (a
  pre-flight warning is said, never a stop). Every service must open
  its port, every task must exit 0; if one fails, everything is torn
  down and your original `.env` files are put back. Every app gets a
  **run profile** of its own when it is added (named after the app, or
  `project/app` when that name is taken): local, run mode, what
  `issei launch --profile <app>` uses; the run tab does not list them.
  A set you keep coming back to (db, then api, then web, against qa) is
  a profile too: `a` in the run tab's profiles names one and picks its
  apps, `Space` / `m` set its env and mode, Enter starts it,
  `issei launch --profile checkout` from the shell. A profile starts
  its apps in its order, each one once the one before it is up (a
  service answers on its port, a task exited 0; a task that is still
  running after *task settle* — 15 s — or answers on its own port is
  taken as a service and the next app starts, one line saying so). In the run tab's running
  section `y` copies the shown log (`pbcopy`; the X11 clipboard on Linux) and `w` saves it to a file.
- **Alias** a project (`e` in the projects list, or `issei alias`): the
  short name issei calls it in the list, in stories and on the CLI.
- **Debug** with any editor. Apps start with inspector / debugpy listeners
  (Rust binaries are built with symbols and exposed by pid), and issei
  writes `attach` entries (`issei: <app> (<env>)`) into
  `.vscode/launch.json`. kludge (`F5`), VS Code and nvim-dap all read
  that file. One launch can debug some apps and run the rest
  (`--debug-apps`), and `--debug-wait` holds a debugged app before its
  first line until a debugger attaches.
- **Work a story** (tab 4), in four steps you move through
  yourself. *Get the story*: with Jira set, the stories list shows
  your open Jira issues under the stored ones (Enter adds one, `f`
  asks Jira again); `a` adds one by Jira key or issue URL and
  fetches it (the story API or Jira, set in Settings), `n` writes one
  from scratch; `e` edits its text right there in the tab (Esc saves),
  and `r` fetches again, asking first when that would replace text you
  changed. *Select the repos*: `s` opens the Agent pane's chat, which
  asks which of your projects the story touches; when a local model
  answers, it suggests some from the projects you have stored (Enter
  accepts, or type project names, directories or git URLs, one per
  line; anything else is a note for the agent). Then four questions,
  all required: what should be true when it is done, where the change
  goes, what must stay untouched, how it is verified. *Write the plan*:
  issei writes `.issei/<KEY>.md` in the first repo (the story, your
  notes and answers, the repo list, the rules, your coding standards
  and, when kludge has indexed the repo, the code that talks about the
  same things) and shows it in the Agent pane, where `e` edits it in
  place. *Move to the agent*: the tab says `the agent has not started —
  press s to start`, and `s` starts it on the file as it is on disk.
  No git happens on the way: the agent works in the repos as they are.
  The chat continues with the agent: it proposes the steps and waits
  for your yes, then every change it makes shows up in the chat as a
  line (`± src/pay.rs (+12 −3)`) while the activity feed has the
  detail: its plan, each tool call as it runs, diffs, files written,
  its stderr. Permission requests show up as a box (`y` allow, `Y`
  always, `n` reject; or *auto approve* in Settings); `c` cancels a
  turn mid-way, `i` types the next message. The transcript is stored
  with the story. When the story is ready to test, `b` on the story
  tab opens kludge's Git tab on its repo (asking which one when there
  are several) to make the branch there.

## Install

```sh
git clone https://github.com/dhishumb/issei.git && cd issei
git checkout v7.2.0             # optional: pin to the latest tagged release
./scripts/install.sh            # cargo build --release → ~/.local/bin/issei
```

To upgrade: `git fetch --tags && git checkout v7.2.0 && ./scripts/install.sh
--upgrade` (the binary only). `issei --version` says what is installed;
[CHANGELOG.md](CHANGELOG.md) says what each version changed and whether
anything has to be run after it (so far, nothing). See
[INSTALL.md](INSTALL.md) for the tarball path and troubleshooting.

## Quick start

```sh
cd ~/src && issei               # the TUI; an empty store opens the browser right here
```

Everything is done from inside, with one set of keys everywhere:

| Keys | |
|---|---|
| `j` `k` or ↓ ↑ | move in any list, grid or pane |
| `l` or →, Enter | go in: a project's page, a profile's apps, a story's page |
| `h` or ←, Esc | go back: to the list on the left; Esc also closes a popup or cancels an edit |
| `g` `G`, Home End, `J` `K`, PgUp PgDn | top, bottom, a page |
| `a` `e` `d` `r` | add, edit (or alias), delete (always asks), refresh (rescan, re-sync, re-fetch, relaunch) |
| Space, Enter | toggle (or cycle), open / do |
| `Tab` | the next section of a tab (run: profiles, apps, running; stories: work, agent) |
| `1`-`7`, `[` `]` | the tab with that number (from anywhere), previous / next tab |
| `?` `q` | every key by topic, opening on where you are (type to filter across them), quit |
| `F2` | the status bar's next page of keys, when they do not fit one row |

Seven tabs, the four you work in and then the three you look things up
in: `1 projects  2 run  3 env  4 stories │ 5 settings  6 store  7 logs`.
Under the tab bar each of the four has a one-line legend: where the
keyboard is (`run › profiles │ apps of orders-api │ running (0)`).
`issei --projects`, `issei --classic` and the *layout* setting of
earlier versions are accepted and change nothing (one line in the log
says so).

The status bar is one row at any width: the keys of where you are, in
order, then `? keys`. When they do not fit, it says `... 1/3  F2 more`
and `F2` shows the next page; no key is ever cut. `?` opens every key
by topic. The first topic is *Here* (`Here: run › apps`), then each
tab's states, *Type* (where you type) and *Shared*, each with its
count. Left / Right / Tab change the topic; typing filters every topic
at once, each hit with its topic; Esc clears the filter, then closes.
The same rows are `issei keys` (`--json`, schema 1, or `--tsv`; a word
narrows them) and [docs/keys.md](docs/keys.md), generated from the key
tables.

| Tab | What |
|---|---|
| **1 projects** | your projects on the left, most recently used first (this session, then by their last launch), `▶` on a running one; `/` filters as you type; `a` adds a project, `o` onboards it (library, env file, GitHub, gitops), `e` aliases, `d` removes, `r` rescans (and reads its gitops again). `l` / Enter opens the project's page on the right (under its title `make: 12 targets (Makefile)` when its root has a Makefile; the targets run from Pluck), four sections: **Apps** (each app's kind, role, port, on / off and its debug setup; Enter or `e` opens its fields, the classic editor in place (run, debug, venv, env policy …), `Space` turns it on or off, `v` makes it a service or a task), **Debug setups** (its VS Code launch configs, read only: each one with what it is folded into, `debug setup of web`, `imported as api`, or why it cannot run; Enter or `o` onboards again to import one), **Gitops** (where its envs are read from, which envs, when they were last read; Enter or `r` reads them again) and **Env** (`4 keys · 1 secret · 0 missing for local`; Enter opens this project in tab 3) |
| **2 run** | three sections, `Tab` moves between them. **Profiles** on top: your run profiles (the one-app profiles issei makes stay hidden), with the env and mode each starts in; Enter starts one (`b`: all debugged), `Space` cycles its env through its projects' real envs, `m` its mode (both saved with it), `a` new (a name, then its apps), `e` rename, `d` delete, `l` its apps (`a` adds, `d` removes one, Enter / `b` runs / debugs one alone), `w` writes its apps' attach entries. **Apps of the selected project** in the middle, with the env they start in in the title (`env [local] dit  xq1  prod`): `Space` cycles the project's real envs, Enter runs the app, `b` debugs it (*break*: it starts under its debugger), `B` debugs it waiting for your editor to attach, `t` runs its test command, `p` shows another project's apps, `w` writes its attach entry. One key starts it: no picker and no second Enter; Issei's own warnings (an `.env.local` beside the `.env`) are a line under the apps, said as it starts. **Running** at the bottom: every app of the run, of whatever project (app, project, env, mode, port, state, uptime), the selected app's output under it; `x` stops, `r` relaunches, `l` scrolls the log, `y` / `w` copy / save it |
| **3 env** | two faces, `m` switches them. **project**: the selected project's env, the grid of earlier versions (the project list on its left): for a project onboarded with gitops its env from the store, editable in place, every key × `local` and each environment, secrets masked, `- needs value` where a secret has none, where each value came from; `r` reads gitops again (your edits kept), `t` takes gitops's value for one marked `gitops differs`; `E` opens the env under the cursor in your editor (the *editor command* setting): `KEY=value` lines, each secret with no value an empty `KEY=` under `# missing secret`, a filled secret `********` while masked (keep it to keep the value); save and close applies only what you changed (a line taken out removes its value), one line says what; `I` merges a file into it, `S` sets one key in one environment across apps, `#` marks a secret, `*` reveals. A classic project's keys × local / dev / qa / prod: `Enter` edits a cell, `a` adds a key, `d` deletes one, `c` copies a column, `E` / `A` open one env or all four in your editor. The columns follow *gitops: env order* (`local, dit, xq1`, the rest, `prod`). **master**: every key across your onboarded projects × env, each one `common` (the value shown) or `differs` (`≠ 2 values`), `secret` where it is one, and the projects that use it; Enter lists each project's value of the key, Enter on one opens that cell in the project face; `h` / `l` pick the env column, `S` sets the key in that env across apps, `/` filters, `r` rebuilds the list. Secrets are masked in both faces until `*`. **Lint**: the legend counts the hygiene findings across every project (`lint 17 (8 err)`); `!` shows them in a list, Enter on one opens its cell, `!` again goes back |
| **4 stories** | the stories list on the left: the stored ones, then *your Jira* (your open issues not added yet, dim, when *jira url* and *jira token* are set; Enter or `a` adds one, `f` asks Jira again); the selected story's page on the right with two panes, `Tab` switches them. **Work**: the story's text, your notes, state and repos; `s` picks it up (the Agent pane asks for repos and the four questions, writes the plan, waits for `s`), `p` pick repos from a list, `e` edit the text in place (Esc saves), `w` write the plan and show it in the Agent pane, `b` open kludge's Git tab on a repo, `r` fetch again, `x` done. **Agent**: the chat (issei asking for repos and the planning questions, then the agent, with its changes as lines), the plan pane and the activity feed; `l` / `h` move between chat and plan, `e` edits the plan (Esc saves), `i` type, an empty line moves on (or accepts the suggested repos), `s` starts the agent, `y`/`n` answer a permission request, `c` cancel the turn, `x` stop |
| **5 settings** | everything else: timeouts, sample names, masking, and the story API / token / Jira / agent / git rules of the stories tab |
| **6 store** | what issei keeps in its own SQLite store, read-only: every table with its row count, the selected table's rows (the first 500), Enter shows a row in full; secret env values and token / secret / password settings are masked; `r` reloads |
| **7 logs** | issei's own log |

One row per thing you run: an app found in the folder and the launch
config that runs the same program are one app (6.0.0); the config is
listed under the project page's *Debug setups* as that app's debug
setup, and `b` on the app debugs as the config does.

When an app fails while starting, its last lines (a traceback, a
compiler error) are shown verbatim under issei's one-line reason in the
run tab's running section, with the app's own secret values masked.

`?` shows the keys of the current tab in the layout every klugutils
product shares: **Type** (what you can type into from here, and the key
that opens it), **Shared keys** (`?`, `1`-`7`, `[` `]`, `q`), then
**Issei keys** (this tab's, then the ones every tab has). Type to
filter it (every word must match), Backspace edits, Esc clears the
filter and then closes; the arrows and PgUp / PgDn scroll it when it
does not fit. Plain keys only, no Alt/Ctrl
chords (except Ctrl-C to quit), so it works under zellij and tmux.

The same things exist as subcommands for scripts and CI-less automation:

```sh
issei add ~/src/payments        # scan + store without the TUI
issei import payments api --env qa secrets.env   # merge a file (or `-` for stdin) into one env
issei import widget-api web --env xq1 secrets.env   # a gitops project: into its store env xq1 (counts printed, never a value)
issei lint                      # env hygiene across every project; exit 1 on errors
issei doctor                    # what the machine has for the agent; --apply pins work: agent
issei launch payments --env local --mode run     # headless; Ctrl-C stops everything
issei launch payments billing web --mode debug   # several projects as one set
issei launch payments --env-policy project-wins  # keep the repo's own .env keys for this run
issei launch --profile checkout --debug-apps api,web   # those two in debug, the rest run; --debug-wait holds them for a debugger
issei launch payments --events /tmp/run.jsonl    # the JSON events to a 0600 file while the terminal gets text
issei debug attach-config payments api           # while a debug run is up: the VS Code attach config to paste (--json)
issei app set payments api --env-policy issei-wins   # that app's policy from now on (inherit = the setting)
issei app set payments api --venv ../.venv           # the Python venv its commands run in (off | auto = look for one)
issei app set payments api --run 'python server.py' --debug ''   # its run command; an empty debug = derive one from run
issei app set payments worker --role service        # it keeps running (a task: runs to its end, waited for in a profile)
issei app set payments api --native-debug off      # no lldb beside debugpy for its Rust extension (auto: when one is found; on: always)
issei app fold --all --dry-run                   # launch.json twins of an app (the same program) a store from before 6.0.0 has; without --dry-run: folded, a copy kept first
issei app fold payments --from debug-api --into api   # fold one by hand (app ids): its debug setup to api, its profiles rewritten
issei launch widget-api --env xq1 --mode debug   # a gitops project's real env name (issei list --json: envs)
issei profile save checkout payments billing web --env qa --mode debug
issei launch --profile checkout                  # the saved set, in its order; issei profile list | rm checkout
issei alias payments-service-backend pay         # the name it goes by from now on
issei restore                   # undo a run whose issei died: stop its apps, put back its .env files
issei restore --dry-run         # say what that would do; --json on either; --run ID picks runs
issei store export ~/issei.export   # the store for another Mac, under a passphrase (asked twice)
issei store import ~/issei.export --rewrite /Users/old=/Users/new   # on the new Mac; --replace keeps the store here aside
issei store seal --check        # is the store key sealed to the recovery key? (store recover puts it back)
issei store unlock              # after a rebuild: take the Keychain's one "Always Allow" by hand (install.sh does it)
issei store check               # the dry run of the next open: what it would change, who has the store open (install.sh runs it first)
issei story add pay-12 --repos payments,web      # fetch from Jira (or --from-file story.txt); any case, stored as PAY-12
issei story find @sam          # Jira issues assigned to sam (@me: yours), open ones, newest first; a key or URL finds one; --all, --json; stores nothing
issei story plan PAY-12         # the plan file, with kludge's related code when it has an index
issei story list | show PAY-12 | remove PAY-12
issei token                     # the story API's bearer token: cached or fetched, how long it is good; --refresh, --json, --print (pipe only)
printf '%s' "$JIRA_TOKEN" | issei token set --jira -        # the Jira token on stdin (--client-secret - for the OAuth secret)
issei token test PAY-12         # the token, then one story (Jira: /myself without a key): HTTP status and fields, no text; --json
issei settings get jira-url     # any Settings-tab field by key (get alone lists them; secrets masked; --json)
issei settings set token-client-id my-client      # set one; a secret: printf '%s' "$S" | issei settings set token-client-secret -
issei env show payments --app api --env qa     # values, secrets masked; --reveal shows them
issei env diff payments --env qa               # what a launch gives each app that this shell lacks, and from where
printf '%s' 'sk-live' | issei env set payments api qa STRIPE_KEY   # the value on stdin, never argv
issei env unset payments api qa OLD_KEY OTHER  # all or nothing
```

**Driving issei from a program** (Pluck's launcher does, the way it
drives kludge): `list`, `env show`, `profile list`, `story list`,
`story show`, `story find`, `lint`, `doctor`, `restore`, `env set`, `env unset`,
`app set`, `store export`, `store import`, `store seal`, `store
recover` and `store check` take `--json` and print one JSON value with stable field names;
`launch --json` prints one event per line (`type`: `preflight`,
`planned`, `env`, `spawned`, `output`, `up`, `done`, `debug_ready`,
`debug_fail`, `fail`, `all_up`, `stopping`, `teardown`, `down`), or
writes them to a file with `--events <path>` while the terminal gets
text. A `fail` for an app that printed something carries `tail` too
(5.0.0): its last 20 lines as it printed them, its secret values
masked; `app` and `reason` are as before. An `output` line is at most
64 KiB, a longer one ending `… [truncated: N more bytes]`; output that
comes faster than it is read waits in a bounded queue, and what did not
fit is an `output` line of the same app and stream, `issei: N line(s)
dropped here (the output came faster than it was read)`. Every other
event is never dropped and keeps its order. A Python app with no venv
(`uv run` included: issei runs it `--no-sync`, which would make an empty
venv) is a pre-flight error and a `fail`
naming it; nothing starts, `--force` or not (`uv sync` in its folder, or
`issei app set <slug> <app> --venv <path|off>`). Every launch that
declines or fails to start writes, with `--events`, at least one `fail`
with the sentence the terminal shows (one per app for an app's
pre-flight error, else one whose `app` is the profile or the
slugs: an unknown profile, project or app, a store that does not open, a
usage error) and then `down` as the last line; the exit code is as
before, and only a refusal before the file can be made (its folder is
not there) is not in it. `debug_ready` comes once a debugged app's debugger is listening
(`app`, `adapter`, `port`, `pid`, `root`, `cwd`, `launch_json`, `config`
= the launch.json entry to pick; 6.0.0: `entry`, the file the program
starts from, when issei can find it: its script, or its module's file,
`src/` layouts included; 7.4.0: `native`, only for a debugpy app with a
Rust extension, `{python_pid, crates, modules, symbols, by}`: the pid of
the Python interpreter itself (not `pid`, which leads the group and is
`uv` under `uv run`; null when it was not found), the pyo3 crate
folders, the built modules, `yes` / `no` / `unknown` debug symbols and
`venv` / `app` / `setting` for what found it); `list --json` gives
each app its `native_debug` (`auto` / `on` / `off`) and `native` (the
same without `python_pid`, or null), as `app set --json` does; `profile list --json` marks the
profiles issei made with `"default": true`, and its `env` is the env's
real name (6.0.0: `xq1`, not `dev`). `list --json` gives each project
its `envs` (6.0.0): the env names a launch takes, in the order the TUI
cycles them (`local, dit, xq1, prod` for a gitops project, `local, dev,
qa, prod` for any other), and each app its `debug_from` (the launch
config its debug setup came from, else `null`); 6.1.0: each app its
`sync`, the command that brings its dependencies up to date, picked
from the files in its folder (`uv.lock` → `uv sync`, `poetry.lock` →
`poetry install`, a uv `pyproject.toml` → `uv sync`, `requirements.txt`
with a venv → its `pip install -r requirements.txt`, `pnpm-lock.yaml` /
`yarn.lock` / `package-lock.json` → `pnpm` / `yarn` / `npm install`,
`Cargo.toml` → `cargo fetch`, `go.mod` → `go mod download`) as
`{"tool", "argv", "cwd", "by"}`, or `null`; issei runs none of them.
7.1.0: each project its `make`, the root Makefile (`GNUmakefile`,
`makefile` or `Makefile`, at the root only) and its targets read from
the text, never by running make, as `{"file", "cwd", "targets":
[{"name", "desc", "phony"}]}` (`desc` the rule line's trailing `##
text`, else `null`; recipes, variables, `define` blocks, pattern rules
and names with a variable or an unsafe character are not targets; at
most 200; a file over 1 MiB gives none), or `null` when there is none.
A pre-flight warning never stops a launch (6.1.0; `--force` is
accepted and changes nothing). `launch --env NAME`
takes one of those names (or `local` / `dev` / `qa` / `prod`, as
before); `--db-env NAME` still picks any store env by name and wins over
`--env`. The last line a failed launch prints is why: `issei: <app>
failed, so the launch stopped: <reason>` (or `pre-flight failed: <app>:
<reason>`). Data goes to stdout, messages to stderr; exit 0 is
success, 1 the thing failed (not found, lint errors, an app that died),
2 a usage error (an unknown verb or flag says `unrecognized`). `env
set` reads the value from stdin and refuses a terminal, so a secret is
never in a command line or a shell history; `store export` / `import`
take the passphrase and `store recover` the recovery secret the same
way (one line on stdin when stdin is not a terminal). A call made with
`--json` never gets a Keychain dialog: a build the Keychain does not yet
allow (every rebuild is a new binary to it) fails at once, exit 1, with
`issei: this build of issei is not yet allowed to read the store key
from the Keychain (account …); run once in a terminal: issei store
unlock`, and a locked keychain with `issei: the login keychain is
locked, …`. A store migration (encrypting a pre-2.0 store, a schema
bump) never runs while another issei has the store open: the call
fails with `issei: the store is in use by the issei TUI (pid N) and a
launch of <project> (pid M); …`, exit 1, and the store is left as it
was. Secrets are masked in `env
show` unless `--reveal`. A headless `launch` stops on SIGINT, SIGTERM or
SIGHUP alike, and when the program that started it dies or stops
reading its stdout: every app's process group is killed and every
`.env` put back before it exits. Without a terminal its text output is
plain ASCII. `restore` only touches runs whose issei is gone (each run
records its issei's pid and start time), so a daemon can run it at
start; `--dry-run` shows what it would do, and it exits 1 when a file could
not be put back (that run stays open until it is fixed by hand; each
file says what was done to it, `outcome`, and why it failed,
`last_error`, which the next dry run still shows). A program that runs issei
outside a login shell sets the *launch PATH* setting once, and apps
and pre-flight see that PATH instead of the system's.

**The environment an app starts with** is your login shell's: a launch
reads what `$SHELL -l -i` exports (`.zshenv`, `.zprofile`, `.zshrc`: a
corporate CA bundle in `SSL_CERT_FILE` / `REQUESTS_CA_BUNDLE`, the
proxy and `NO_PROXY`, PATH, anything else, read whole), and the app's
own values go over it: the store's (or the app's env file's, under a
merge policy), its command's `KEY=value`, the venv, the *launch PATH*
setting. So an app started from Pluck (a launchd agent) or a Ply pane
sees what it sees when you type `python server.py` in a new terminal.
The shell is read once per issei process (the TUI reads it on a thread
at start and never waits for it; a CLI launch waits at most 7 s), again
when one of its startup files changes (a file they source is not
watched: restart issei), in its own session with no terminal, stdin
`/dev/null`; output a startup file prints is ignored, and
`ISSEI_SHELL_ENV=1` is set in it so a startup file can skip what only a
terminal wants. A shell that takes over 5 s, fails or prints no
environment is given up (its process group killed): the launch goes on
with issei's own environment and pre-flight says so once. The values
stay in memory: never written, never logged. The *shell env* setting
(`issei settings set shell-env false`) turns it off;
`ISSEI_LOGIN_SHELL=<path>` names another shell, set empty it turns it
off too. To see the difference without guessing:

```sh
issei env diff payments --env dit          # what each app gets that this shell does not, and from where
issei env diff payments --app api --all --json
```

Each key is `+` added, `~` changed or `-` removed against the shell you
type it in (`=` the same, with `--all`), with its source: `shell` (your
login shell's startup files), `imported: gitops` / `.env` / `edited` /
`derived` (the store), `app's env file`, `command`, `issei: venv` /
`node_modules/.bin` / `launch PATH setting` / `port`, `yours`. A secret
(by its name, its value or its mark) shows as `********`. The launch
is planned exactly as `issei launch` plans it; nothing starts and
nothing is written.

## Onboarding: GitHub, gitops and the env in the store

`issei onboard <path>` (or, in the TUI, the steps after a scan, and `o`
on a project row for one already stored) first shows a new project's
**apps**: the detected apps, and under them, in a group headed
`found in .vscode/launch.json` (or the file they came from: an app
folder's `.vscode/launch.json`, a `*.code-workspace` at the root), the
project's own VS Code debug configs. A Rust extension crate (pyo3 /
maturin) in a folder of the project is not offered as an app: it is
built into another app's venv (`maturin develop`), and a note names it;
give it `[project.scripts]` or `[tool.issei]` to make it one. Each one issei can run (`python` /
`debugpy`, `node` / `pwa-node`, `lldb` / `codelldb` with a program or a
`cargo` build) shows its command and is checked, unless a detected app
already sits in its folder; Space ticks it, `v` makes it a service or a
task. A ticked one becomes an app of its own (named after the config;
its `env` goes into the app's local env, its `envFile` is its env file,
a `--port N` or a `PORT` in its env its port). **One program is one
app** (6.0.0): a config that runs the program of a detected app (the
same file, module or script, named from the root or from the app's
folder, or a service on the same port in that folder) is shown as
`debug setup of <app>` and becomes that app's debug command (its
`args`, and its `env` over the local values), not a second app. A
config that runs `-m debugpy` itself (`--listen 5678 --wait-for-client
server.py`) is read as the program it starts: issei adds its own
debugpy, once. The ones it cannot run
say why, dimmed (attach only, needs the open file, asks for input, a
type not handled yet). issei's own attach entries are not listed, and
compounds and `tasks.json` are not read. These files are only read:
onboarding never writes, reformats or creates anything in `.vscode` or
a workspace file. On the CLI they are listed with the report;
`--vscode all|none|'Name,Name'` chooses (default as above), and
`--json` has them as `vscode`.

Then it asks four things:

1. **A library?** Then it is stored with its GitHub and nothing else is
   asked: a library has nothing to run and no env.
2. **Its env file**, where its secrets and the lower environments'
   other values gitops lacks come from. Every env file found
   is offered, the likeliest first: `.env`, `.env.local`, then other
   `.env.<name>` (`.env.development`, `.env.dev`, …), `<name>.env` and
   `env` files, at the root, in `env/` and `config/`, and in each app's
   folder. Samples (`.env.example`, `.sample`, `.template`, `.dist`),
   backups and vaults are never offered. Pick one, type a path (from the
   project's folder; quotes and a pasted newline are fine), or none.
   `--env-file PATH|none` on the CLI; without it the one chosen before,
   else the first found.
3. **Its GitHub.** Read from the repo's git config when it has a GitHub
   remote; otherwise you are asked, and "no" is a fine answer.
4. **Its gitops** (optional): a folder, or the gitops repo's URL. Any
   of these works:

   ```
   ~/src/gitops/apps/widget-api                       # the project's own folder
   ~/src/gitops                                       # a checkout: the folder is searched for
   https://github.com/acme/gitops                     # the repo (also .git, a trailing /)
   https://github.com/acme/gitops/tree/main/apps/widget-api   # as the browser shows it
   git@github.com:acme/gitops.git#apps/widget-api     # # names the folder
   acme/gitops                                        # on your GitHub's host
   ```

   A repo is read from a clone of it already on disk when there is one
   (next to the project, or next to any project issei knows), else
   through your own `gh` (`gh auth login` once): one call lists the
   repo, then only the values files are fetched. Nothing is cloned and
   nothing is written to disk. Only GitHub (and GitHub Enterprise)
   repos are read that way; for GitLab, clone it and give the folder.
   The project's folder in it is the one the URL names, else the top
   when it holds the values, else the folder named like the project
   (any case, `-` = `_`); when several could be it, a short list to
   pick from (type to filter; the CLI lists them with the exact
   `--gitops` to pass and exits 1). A wrong answer is never a dead end:
   the error is under the field with what you typed still in it, and
   empty skips gitops for now (`o` asks again later).

   From that folder issei reads each environment's env values into the
   store:

   ```
   <gitops repo>/<project>/values.yaml            # the base (when it has environmentVars)
   <gitops repo>/<project>/envs/dit/values.yaml   # each environment over the base
   <gitops repo>/<project>/envs/pac/values.yaml
   ```

   The values are the plain `KEY: value` pairs of a mapping named
   `environmentVars`, wherever it is nested. Every name here is a
   setting (Settings tab, group *gitops*), and a project can override
   each one: `--values-key`, `--values-path svc.config.environmentVars`,
   `--envs-dir`, `--values-file`, `--dev-env`. When nothing is found,
   the error names what was looked for, where, and the setting to
   change; nothing is stored.

**The store is the source of truth; gitops is only imported.** Gitops
never holds a secret: it is read at onboarding and on refresh, and what
it gave lands in the (encrypted) store, where every value can be edited
in place. Keys the project's env file has and gitops does not are taken
from it: the env file is the template, and its values fill the lower
environments only (`local` and `dit`). Such a key is a **secret** only
when its name says so (`…SECRET…`, `…PASSWORD…` / `…PASSWD…` / `…PWD…`,
`…TOKEN…`, `…API_KEY…`, `…CREDENTIAL…`, a word `AUTH`, a name ending in
`_KEY` or holding `ACCESS_KEY`, `…DSN…`, `CONN_STR`, `PRIVATE_KEY`; not a
name ending `_URL`, `_HOST`, `_PATH`, `_ENDPOINT`, `_NAME`, `_ORDER`, nor
a lookup's `PORT_KEY` / `SORT_KEY` / `PUBLIC_KEY` …), or its value is a
URL with a password in it (`postgres://app:pw@db/app`). A secret
appears in every environment, and every environment with no value
shows it as `- needs value` until you fill it in; a launch there names
it. Any other key (`PORT`, `LOG_LEVEL`) is a plain value: shown, in
`local` and `dit`, simply empty in the other environments, never
missing and never stopping a launch. **You decide in the end**: `#` on
a key in the env tab, or `issei env mark <slug> <KEY> --secret|--plain`,
flips it for every environment (the value is not touched); that choice
is yours from then on, and neither a refresh nor onboarding again
changes it back. A secret is never copied upward on its own. A project
with neither `local` nor `dit` keeps the env file's values for every
environment, as before. Secrets are flagged, masked and never printed.
A store from before 5.0.0 keeps the secrets the old rule made (every
key only the env file had, `PORT` too) and unmasks nothing on a guess.
It names them where you will look: a launch refused for missing secrets
adds `3 of these are secret only by the pre-5.0 rule (PORT, FEATURE_X,
CACHE_URL): issei env relax acme makes them plain`, the env tab shows a
notice line naming them and `R`, and a refresh says the same. **`issei
env relax --all`** (`--dry-run` to list first; or one `<slug>`) makes
plain every key that is flagged secret, not marked by you, in no gitops
environment, and secret by neither its name nor any value; `R` in the
env tab does the same for that project after a yes. Each is your plain
mark, as `issei env mark --plain` would make it; `--secret` puts one
back.
`local` is the dev environment (`dit`) with the app's own host keys set
to `localhost` and its port key to the app's port, worked out at
launch so a refreshed dev flows through; a value set for `local` itself
is used over it.

The **env tab** of such a project shows every key × `local` and each
environment, editable: `Enter` (or `i`) edits a cell, `a` adds a key to
every environment, `d` deletes one, `#` flips a key between secret and
plain (yours, kept on refresh), `R` makes plain the keys an older store
made secret by the pre-5.0 rule (it asks first), `c` copies a
column into another's empty cells, `*` reveals (when *mask secrets* is
on), `/` filters. A line under the header counts what is missing:
`3 of 9 secrets missing for xq1`. The last column says where the value
under the cursor came from: `gitops`, `.env`, `edited`, `from dit`, or
`needs value`.

**`r` reads gitops again** and never writes over your work: new keys
are added, values you never touched take gitops's new value, and a
value you edited is kept and marked `gitops differs`; `t` on it takes
gitops's value. One line says what happened: `2 added, 3 updated,
1 differs`.

Once a project is onboarded with gitops, **launches take its env from
the store** instead of its `.env`, exactly as the env tab shows it:
`--env local` (the default) uses `local`, `--env dev` the dev
environment, and `--db-env pac` any other. Pre-flight says which env
each app gets. A secret with no value there is simply not in the app's
env (6.1.0: issei no longer stops the launch for it; the app says what
it misses); the env tab counts them. A project never onboarded launches
as before.

```sh
issei onboard ~/src/widget-api --gitops ~/src/gitops/widget-api   # asks what the flags leave open
issei onboard ~/src/widget-api --gitops https://github.com/acme/gitops --env-file .env.local
issei onboard ~/src/tiny-lib --library
issei refresh widget-api        # read the gitops again (a folder, or the repo through gh); edits and secrets kept
printf '%s' "$T" | issei env set widget-api web xq1 API_TOKEN   # fill a placeholder (dev / local / any env name)
issei env mark widget-api PORT --plain     # not a secret after all (--secret the other way); no value read or printed
issei env relax --all --dry-run   # keys a store from before 5.0.0 made secret only because the .env had them; without --dry-run: plain
issei env show widget-api --env xq1 --json   # the store env as the tab shows it; each row has its origin
issei dbenv widget-api --env local   # what a launch would write, secrets masked
issei master --env dit          # every key across onboarded projects: common or differing
issei master --json --detail    # each row with "schema": 1 and "values": [{"project", "value"}] (masked as the row's value is)
issei launch widget-api --db-env pac  # run against pac's values
```

The **master list** (`issei master`, the store tab's `master_env`) is
every key of every onboarded project per environment (`*` for the
secrets of a project with neither `local` nor `dit`),
which projects have it and whether their values agree; it is kept up to
date on every onboard and refresh. The env tab's master face (`3`, then
`m`) shows it, with each project's value one Enter away.
`issei master --json` keeps its fields (`env`, `key`, `value`,
`common`, `secret`, `projects`, `used_by`); `--detail` adds `"schema":
1` and `"values"`, each project's value, masked when the row is secret
exactly as the row's `value` is (there is no reveal flag for it).
The run / debug configs issei detects are copied into the store with
the env (`run_configs`), for the run / debug profiles that come next.

## The store is encrypted

`issei.db` is SQLCipher; its key is a password in your login keychain
(`dev.dhishumb.issei`), made the first time issei runs, never written
to disk. The installer signs issei with a stable self-signed identity
(`issei-codesign`); even so, a rebuilt issei is a new binary to the
Keychain, which asks once ("Always Allow", your login password). The
installer takes that prompt by opening the store once at the end;
`issei store unlock` does the same by hand, and a program's `--json`
call never waits on it (it fails with the line that names `store
unlock`). Before a release first changes the store (encrypting it,
bumping its schema) issei keeps it as it was beside it, encrypted under
the same key, as `issei.db.pre-<version>` (the last two stay), and it
never does so under a running issei. The 2.0 migration keeps the
plaintext beside the encrypted store as `issei.db.rollback-1x` until
`issei doctor --apply` (or `doctor` at a terminal; never `doctor
--json`, a status query) has seen the new issei open it, and the installer puts it
back in place (with the previous binary) if that check fails; `issei
store check` is the dry run of all that, which the installer prints
before it swaps anything, and it names a rollback copy still lying
there. Over SSH, or with the keychain locked, issei says so and does
not open the store. On Linux the key is in the Secret Service instead
(see *Linux* below). Keep a way back in: `pluck recovery create` once, and issei
seals its key to that recovery key (`store seal`); `store recover` puts
it back into a new Mac's keychain, and `store export` / `store import`
move the whole store under a passphrase. `docs/security.md` has the
details and the list of everything that leaves issei.

## Linux

Since 3.4.0, issei runs on Linux (checked on Arch with X11 and dwm):

- **The store key is in the Secret Service** (gnome-keyring, unlocked at
  login through PAM, the login keychain's equivalent), under the same
  service and account (`dev.dhishumb.issei` / `db-key`). Nothing is
  signed and nothing asks after a rebuild. With no Secret Service
  running issei says `no Secret Service (start gnome-keyring); the store
  stays closed` and exits non-zero; it never makes a key it cannot keep,
  and there is no key file. The recovery key (`db-key.age`) works as on
  macOS.
- **`y` on the run tab** copies through the X11 clipboard (arboard); the
  copy stays pasteable while issei runs, or after it once a clipboard
  manager (Pluck) has taken it.
- **`lsof`** is needed for debug mode (it sees a debugger's port
  listen); the installer warns when it is missing.
- `./scripts/install.sh` installs into `~/.local/bin` as on macOS, with
  no code signing.

## How a launch works

1. The chosen env is rendered as `.env` into each app's directory (apps
   from several projects make one set; their ids read `project/app`). An
   existing `.env` is moved to `.env.issei.bak` first and the move is
   journaled in the store, so a crash can be undone (`issei restore`).
   A backup already there is never written over: when the run that made
   it crashed and was never restored, its original goes back first;
   when that run is still going, or no run claims it, the launch stops
   and says which.
   What the file holds is the app's **env policy**: `replace` (the
   default: the store's values and nothing else, so the repo's own
   `.env` is out of the picture for the run), `issei-wins` (the repo's
   file kept line for line, the store's keys written over matching keys
   and added when missing) or `project-wins` (the repo's non-blank keys
   stay as they are, the store fills the missing and blank ones). Set it
   per app (the app's fields on the projects page, `issei app set … --env-policy`), as the *env
   policy* setting for every app without one, or for one launch with
   `launch --env-policy`; the flag wins over the app's, the app's over
   the setting. Under the merge policies the process env is the merged
   file's pairs, so the app sees the same values however it loads them.
2. Every app starts in its own process group with the env injected into
   its environment as well (loaders that do not override existing vars
   see the same values). Every app runs in the Python venv found from
   its command's directory up to the project root (`.venv`, `venv`, or
   a directory holding `bin/activate` and `pyvenv.cfg`), else in its uv
   project's (the nearest directory up, never past `$HOME`, holding
   `uv.lock` or a `pyproject.toml` with `[tool.uv.workspace]`: its
   `.venv`, so a uv workspace whose root sits above the project's is
   found; `UV_PROJECT_ENVIRONMENT` in issei's environment, relative to
   that directory or absolute, wins as it does for uv), or the one its
   *venv* setting names (the app's fields; `issei app set <project> <app>
   --venv <path>|off|auto`; `[tool.issei] venv = "<path>"` or `false`
   in `pyproject.toml`), the way `source bin/activate` would:
   `VIRTUAL_ENV`, its `bin` first on `PATH`, no `PYTHONHOME`, for every
   command of the app, `uv run …` included. A venv with no `pyvenv.cfg`
   (or an app whose *venv activate* is on) runs its commands through
   its own `bin/activate` instead. Pre-flight shows the venv per app
   (`venv: <path> (found in <dir>)` or `(set)`) and warns when an app
   that runs Python has none (an error: it is not started); an exit on an import error names the
   venv, the `python` found, and the setting that fixes it. A Node app
   gets its `node_modules/.bin` in front of `PATH`. A `uv run` command
   never syncs first: issei adds `--no-sync` (the venv is used as it
   is; a sync against a private index is yours to run).
3. Services are probed on their port; tasks must exit 0. When everything
   is up, the run tab says *all up*. A profile's apps start in the
   profile's order, each once the one before it is up (or, a task, has
   exited 0); any other set starts together. A task a profile waits for
   that answers on its own port, waits for its debugger
   (`--debug-wait`), or is still running after *task settle* (15 s; 0 =
   always wait for its exit) is taken as a service: one line says so
   (`<app>: still running after 15s; treating it as a service (set its
   role with issei app set … --role service)`), it is up, and the next
   app starts; it still fails the run if it then exits non-zero. Never
   in test mode. A newly found Python app without `main.py` / `app.py` /
   `server.py` is a task unless its run command serves (uvicorn,
   gunicorn, hypercorn, daphne, granian, `http.server`, `runserver`,
   `flask run`, a `{port}`) or `[tool.issei] port_key` is set.
4. The first failure, a `q`, or `x` in the run tab sends SIGTERM to every
   group, SIGKILL after the grace period, then restores the `.env` files.

Commands are detected per app kind and editable in the app's fields on the projects page (debugger
commands on the Debug tab).
Placeholders: `{port}`, `{debug_port}`, `{env}`, `{app_dir}`, `{root}`,
`{target_dir}`. A leading `KEY=value` token sets an environment variable,
like `env`.

## Debugging from your editor

In debug mode issei starts:

| Kind | Listener | launch.json entry |
|---|---|---|
| Node (`node`, `nodemon`, `tsx`, `ts-node` scripts) | `--inspect=127.0.0.1:<port>` | `node` attach by port |
| Node (other scripts, e.g. `vite`) | `NODE_OPTIONS=--inspect=…` (warned) | `node` attach by port |
| Python | `python -Xfrozen_modules=off -m debugpy --listen …` with the venv's own debugpy, else `uv run --no-sync --with debugpy python …` (uv fetches it: pre-flight says so) | `debugpy` attach by port |
| Rust | `cargo build` then the dev binary | `lldb` attach by pid |

An app whose debug command is empty gets one from its run command when
that runs Python (`python server.py`, `python -m pkg`, `uv run python …`,
`streamlit run app.py`, `uvicorn …`); one that cannot be derived is a
pre-flight error, never a run without the debugger. `--debug-apps a,b`
debugs those apps and runs the rest in one launch; `--debug-wait`
holds a debugged app before its first line until a debugger attaches
(debugpy `--wait-for-client`, node `--inspect-brk`). A debugged app's
debugger is reported once it listens (the run tab's line, the
`debug_ready` event), found without ever connecting to it.

Entries are named `issei: <app> (<env>)` plus a compound `issei: all
(<env>)` (entries named `pr: …` by issei before 3.0 are replaced too);
a later run replaces only those and keeps your own. In kludge, `F5`
lists them; `F9` sets a breakpoint, `F10` / `F11` step, `Shift-F5`
detaches and leaves the app running. A set that spans
projects writes each repo's own entries into its own `launch.json`. The Debug tab shows
the entries and `w` writes them before any run (an lldb entry then asks
the editor to pick the process), so the editor side is ready in advance. The same file works
in neovim:

```lua
require("dap.ext.vscode").load_launchjs(nil, {
  node = { "javascript", "typescript" },
  debugpy = { "python" },
  lldb = { "rust" },
})
```

**Python with a Rust extension** (7.4.0). A Python app that loads a
pyo3 / maturin extension can be debugged on both sides at once:
debugpy for the Python, lldb attached to the same Python process for
the Rust. Issei finds the extension from the files alone, nothing
built or run: in the app's venv, a package installed from a crate
folder (`maturin develop`, `uv pip install -e`, `uv sync` of a
workspace member: its `direct_url.json` names the folder) or a `.pth`
pointing into one; else the app's folder or the project root being the
crate. A crate is a folder whose `Cargo.toml` has `pyo3` in its
dependencies, or whose `pyproject.toml` builds with `build-backend =
"maturin"`. For such an app a debug run's `launch.json` keeps its
debugpy entry and adds `issei: <app> native (<env>)` (lldb, `attach`
to the Python pid, `sourceLanguages: rust`; the editor's process
picker until the pid is known, then the file is written again with
it) and the compound `issei: <app> python + rust (<env>)` that starts
both; `issei: all` includes it. The `debug_ready` event carries the
same as `native` (above). `issei app set <slug> <app>` prints what it
found (`native debug auto: pyo3 crate at …, symbols: yes`), and says
when the extension was built without debug symbols (a release build:
run `maturin develop` without `--release`, or set `[profile.release]
debug = true`). The app's *native debug* setting (`issei app set …
--native-debug auto|on|off`, the projects page's `native debug` field,
`[tool.issei] native_debug` in its pyproject): `auto` when one is
found, `on` always (an lldb entry even with nothing found), `off`
never. Not done: issei does not build the extension, check that the
built module is the one the venv imports, or attach lldb itself (your
editor or Kludge does, from the entry).

**VS Code.** Once a debugged app's debugger listens, issei has the
configuration VS Code attaches with, with absolute paths so it works
pasted anywhere (`.vscode/launch.json`'s `"configurations"`, your user
settings' `"launch"`): `C` in the run tab's running section copies every listening
app's, the running log shows each one's on a line, `issei launch
--mode debug` prints it under the debugger line, and `issei debug
attach-config <slug> [app] [--json]` prints it while the run is up.
When your own `launch.json` already has an attach config on that port,
issei names it instead (`VS Code: run "Attach api"`). Then *Run and
Debug* → that config → F5. *Open editor on debug* (Settings) opens the
editor once per project, on its folder, when its debugged apps listen
(VS Code: `code <folder>`; a terminal editor waits for `o`). Whether
the editor is a terminal one is *editor is a terminal app*: left unset
it follows the *editor command* (`code`, `cursor`, `windsurf`,
`codium`, `zed`, `subl`, the JetBrains launchers and `open` are GUI
editors; `nvim`, `vim`, `hx`, `kak`, `nano`, `micro`, `kludge`, `emacs`
without `-c` and anything else are terminal ones); set it `true` or
`false` and that wins, `auto` unsets it (`issei settings set
editor-is-a-terminal-app auto`). Pluck reads the same answer to choose
between a pane and a detached GUI editor. `B` on
an app of the run tab debugs it waiting for you to
attach first (`--debug-wait`), so an early breakpoint is not run past.
debugpy takes one client: a second editor attaching is told the app is
already being debugged.

On macOS, attaching lldb to a process needs Developer Tools access (the
one-time prompt, or `DevToolsSecurity -enable`). If attach is refused,
enable *rust launch fallback* in Settings to also get a `launch` entry.

## The work half: Jira, the plan, the agent

**The story API.** Where Jira sits behind a work service, Settings →
*work: story api url* names it, *story api method* (`POST`) and *story
api body* (`{"key": "{key}"}`, `{key}` becomes `PRRP-1234`) shape the
call, and the *token: …* settings get its bearer token from an OAuth
endpoint first: *token: url*, *client id* and *client secret* (the
client credentials grant); *scope*, *audience*, *payload* (`form` or
`json`) and *extra* (`k=v,k2=v2`, which also renames `grant_type` for
an endpoint that wants its own) when it wants them. The token is kept in
the store until it expires (every call, and the next start, reuses it)
and fetched again after a 401. The reply is read as a
Jira issue document wherever it sits (top level, `issue`, `data`,
`issues[0]`); anything else lands in the story's text as it came, so
you can see what the API said and tidy it with `e` (in the tab; Esc
saves). `r` fetches again and asks before it replaces text you
changed. The token and secret are masked in
Settings and the store, never logged, and scrubbed from any error the
endpoint echoes. From the shell, `issei token` says whether the token
is cached or was fetched and how long it is good (never the token;
`--print` writes it to a pipe), `issei token set --jira - |
--client-secret -` stores a secret from stdin, `issei token test [KEY]`
tries the settings end to end and prints the HTTP status and what came
back without the story's text, and `issei settings get|set` reaches
every Settings-tab field by key (`jira-url`, `token-client-id`, …);
that is how a launcher like Pluck drives them.

**Jira directly.** Settings → *work: jira url*
(`https://acme.atlassian.net` or your server), *jira user* (Cloud: the
account email) and *jira token* (a Cloud API token from
id.atlassian.com, or a Data Center personal access token with *jira
auth* = `bearer`). issei calls the v2 REST API, which works on Cloud and
Server alike, and keeps the summary, description, status and type. The
story API wins when both are set. Without either a story is still a
story: `a` stores the key and URL and opens the text for you to paste
in, right in the tab.

A key is letters, digits and `_`, a `-`, then the number (`PR_X9-21`),
typed in any case and kept upper case. `issei story find` looks issues
up without storing them: a key or URL finds that one, `@<userid>` the
open issues assigned to that person (the username on Server / Data
Center; on Cloud the email, a name or the account id, looked up for
you), `@me` yours; `--all` adds done ones, at most 50, newest updated
first. It needs Jira itself (a key alone also goes through the story
API); exit 3 means no Jira URL / token or Jira refused it.

**Your Jira in the stories list.** With *jira url* and *jira token*
set, the stories list (tab 4) shows, under the stored stories,
*your Jira*: the issues assigned to you that are not done
(`story find @me`), newest updated first, minus the ones already
stored, each with its status. It is asked in the background the first
time a stories tab shows, so the stored stories never wait, and again
on `f`. Enter or `a` on one adds it as `a` with its key would (fetched,
selected), and the flow goes on from there: `s` picks it up. With only
the story API set nothing is asked and the group does not show; a
refused token or any other failure is one dim line in the group.

**Picking a story up.** `s` on the story (or the moment a fetched
story lands) opens the Agent pane with the chat ready, and the steps
follow one at a time; the chat's title says which of four it is on.

1. *Repos.* When a local model server answers, issei sends it the
   story and the list of your stored projects (names, directory names,
   app ids and kinds; no paths, notes or values) and asks which ones
   the story touches; the chat shows the suggestion (`suggested:
   payments, web — Enter accepts`). Without a model the chat says so
   and you type them. Each line is a stored project's name, a
   directory (`~/src/payments`; one issei does not know is scanned for
   apps and added to your projects, so the env half knows it too), a
   git URL (cloned under *clone dir*, then the same), or a note, which
   is kept with the story and goes into the brief under *Instructions
   from the developer*. An empty line moves on.
2. *Four questions*, all required (an empty answer asks again): done
   when, where, do not touch, verify with. They are the questions a
   reviewer asks, and the answers head the plan file's Plan section.
3. *The plan* is written and shown in the Agent pane's plan pane; `e`
   edits it there (Esc saves), `l` / `h` move between chat and plan.
4. *The agent* waits: `the agent has not started — press s to start`.
   `s` starts it on the plan as it is on disk.

No git is involved: issei never fetches, checks out or makes a branch,
and a directory that is not a git repo is fine. When the story is ready
to test, `b` on the stories tab opens kludge's Git tab (`kludge --tab g`)
in the story's repo, asking which one when there are several, and the
branch is made there; without kludge on `PATH` issei says so.

**The plan file.** The handover to the agent is a markdown file,
`.issei/<KEY>.md` at the root of the story's first repo: the story, your
notes from the chat, the repos, the rules, your *coding standards*,
related code from kludge's index when there is one, and a **Plan**
section headed by your answers to the planning questions. `w` on the
stories tab writes it (asking before it rewrites one; n shows it as it
is) and shows it in the Agent pane, so you can lay out the steps
yourself before anything runs; `s` hands the agent the file as it is on
disk, telling it to propose a plan in that section and wait for a yes
when you left it empty, or to follow yours when you did not. The
directory is kept out of git through the `info/exclude` of the repo the
root sits in (found by walking up), so the team's repo is untouched;
`issei story plan <KEY>` writes it from the shell.

**The agent.** Two kinds, and *work: agent* = `auto` (the default)
picks: the **local model servers** first, in the order of *work: local
servers* (`aalpaca=http://127.0.0.1:11435, ollama=http://127.0.0.1:11434`,
the first that answers wins), else the **ACP command** (*work: agent
command*, `copilot --acp` by default; `gemini --acp` and `codex-acp`
speak the same protocol). So at home the story runs on aalpaca or
Ollama and at work on Copilot, with no setting to flip. `local` and
`acp` force one kind, and the install script's `issei doctor --apply`
sets one when only one kind is there (at work: no aalpaca, no Ollama,
`copilot` on `PATH` → `acp`, so a start never waits on servers that are
not there). `issei doctor` any time says what the machine has and
whether the setting matches it. Claude is not offered.

On a machine with kludge, the first start copies its agents into these
settings once: each `ollama`-kind agent becomes a local server (aalpaca
first) and its `copilot` ACP agent the ACP command; claude is skipped.
`issei kludge` shows what it finds and `issei kludge --apply` copies it
again. Everything issei wants from kludge (its agents, which repos it
has indexed, the related code for a brief) it asks the `kludge` CLI on
`PATH` (*work: kludge command*); kludge 7.x keeps its store encrypted
under its own key, which issei never holds or reads. `issei doctor`
says what it found, in kludge's own words when kludge could not answer.

On a local server issei is the agent: the model gets five tools
(`read_file`, `list_files`, `search`, `write_file`, `run`), runs them
through issei inside the story's repos only, and sees their output; a
write or a command asks you first (`y` once, `Y` for the session, `n`),
or *auto approve* lets them through. *work: local model* names the
model; empty takes the best the server lists (`qwen3-coder`,
`qwen3-30b-a3b`, `qwen3-32b`, `gemma4`, `llama3.1`, in that order,
either spelling). The agent tab's title says which server and model
answered.

With an ACP agent, issei is the client: the agent runs in the first
repo's directory and brings its own tools; file reads and writes it
asks the client for are done by issei, everything else arrives as
permission requests you answer the same way. Extra `KEY=value` pairs go
in *agent env*.

Either way the first message carries the story, your notes, every
repo path, a few rules (work in the repos as they are, do not switch
branches, commit or push unless asked, run the tests, report file by
file), your
*coding standards* (a markdown file or text), and up to *index chunks*
snippets from kludge's repo index. Every change the agent makes is a
line in the chat (`± src/pay.rs (+12 −3)`, `wrote src/new.rs`), so the
conversation reads as what happened.

**kludge.** If `~/.kludge/kludge.db` exists (or *work: kludge db* points
at one), issei asks its code index for the code that relates to the
story when the brief is built (`s`, `w`, `issei story plan`): the
story, its description and your instructions are embedded with the
embedder kludge's own config names (Ollama's `nomic-embed-text` by
default, or the OpenAI-compatible endpoint kludge is set up with, key
and all) and kludge's `vec0` table answers the nearest chunks of each
repo; the same sqlite-vec extension kludge uses is built into issei.
When the embedder is `bundled`, `disabled` or does not answer within
a few seconds, the chunks are ranked by term overlap instead, and the
chat says which happened. The lookup runs off the UI thread. Never
written, never required.

## Where things live

`~/.klugutils/data/issei/` (the store moved there from `~/.config/issei/`
or `$XDG_CONFIG_HOME/issei`; moving it ended with klugutils tag
`last-migrate`); `ISSEI_HOME` overrides it. Issei never looks in the old
folder to find its store: on a Mac whose store was never moved it starts
on an empty new folder and says, once, where the old one is (the
installer refuses there: check out klugutils tag `last-migrate`, run
`./klug update` there, then come back to main):

| Path | What |
|---|---|
| `issei.db` | the store: settings, projects, apps, env values, run profiles, run history, stories, their repos, agent transcripts |
| `launch/<project>.json` | the last generated attach configs |
| `logs/issei.log` | the tool's own log (`ISSEI_LOG=debug` for more) |
| `logs/saved/` | app logs you saved with `w` in the run tab (never swept) |

The *store* tab (`8`) shows every table in `issei.db` with its rows,
secrets masked. The store is a 0600 file in a 0700 directory and prod
values sit in it in plaintext, as do the Jira token and the OAuth
secret; secrets are masked in the grid, in Settings and on the store
tab and never logged. A setting that holds `KEY=value` pairs (*work:
agent env*, *token: extra*) shows its keys and hides the value of a
secret-named one, so a token copied in from kludge is not on screen. Keep the directory out of backups you would
not trust with your `.env` files. The agent sees the repos you point it
at and whatever its own tools can reach; *auto approve* removes the one
prompt standing between it and an edit.

## Development

```sh
./scripts/check.sh                          # fmt, clippy, tests, then a fresh clone of HEAD is built and tested
git config core.hooksPath scripts/hooks     # once per clone: run it before every push
```

Every change ships as a version bump, the way kludge does it: patch
for a fix, minor for a feature, major for a change that moves what you
have. The release commit is `release: vX.Y.Z — …`, tagged `vX.Y.Z`,
and the gate checks that `Cargo.toml`, the CHANGELOG's latest entry and
the pins in this file and INSTALL.md agree.

See [CLAUDE.md](CLAUDE.md) for the architecture and conventions, and
[CHANGELOG.md](CHANGELOG.md) for what changed.
