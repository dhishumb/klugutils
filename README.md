# issei

一斉 — "all at once".

Two halves in one TUI. **env**: one place for every project's `local` /
`dev` / `qa` / `prod` env values, and a launcher that brings a set of
apps up together or not at all. **work**: a Jira story in, its repos on
feature branches, and a coding agent (over ACP) doing the story while
you watch and steer.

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
- **Edit** values in a grid (keys × envs), in your own editor, or one key
  across many apps at once. `c` copies a column (dev → qa, then change
  what differs); `I` imports a `.env`-style file from anywhere into the
  current column, merging over what is there. Secrets (by key name, or
  `#` to mark one) are masked until you press `*`, while editing too. Re-sync when the sample changes. Lint for
  blanks, drift between envs or against the sample, and duplicate ports.
- **Launch** any set of apps, from one project or several, with one
  env in run, debug or test mode: the Run tab lists every project's
  apps and Space checks an app or a whole project. Pre-flight checks
  ports, required values and commands first. Every service must open
  its port, every task must exit 0; if one fails, everything is torn
  down and your original `.env` files are put back. A set you keep
  coming back to (the three services of checkout against qa, in debug)
  is a **run profile**: `p` saves the checked set with its env and
  mode, and from then on it is one row at the top of the Run tab (Space
  loads it, Enter starts it; `issei launch --profile checkout` from the
  shell).
- **Alias** a project (`e` in the projects list, or `issei alias`): the
  short name issei calls it in the list, in stories and on the CLI.
- **Debug** with any editor. Apps start with inspector / debugpy listeners
  (Rust binaries are built with symbols and exposed by pid), and issei
  writes `attach` entries into `.vscode/launch.json`. VS Code and nvim-dap
  both read that file.
- **Work a story** (tabs 4 and 5). `a` adds a story by Jira key or issue
  URL and fetches it (the story API or Jira, set in Settings), or opens
  your editor to paste the text when there is neither; `n` writes one
  from scratch. As soon as the story has its text, the Agent tab opens
  with the chat ready: issei asks which repos it touches and whether
  you have anything to add. Type a project name, a directory or a git
  URL, one per line (a directory issei does not know is scanned and
  added to your projects, a URL is cloned under *clone dir*); anything
  else is an instruction the agent gets. An empty line moves on to four
  planning questions, one at a time: what should be true when it is
  done, where the change goes, what must stay untouched, how it is
  verified. Each answer becomes a line of the plan file's outline and
  an empty line skips one; `s` skips them all. Then every repo goes on
  a feature branch cut from an up-to-date base (`feature/{key}-{slug}`
  by default; dirty trees are refused) and the coding agent starts on
  the first repo with the plan file: the story, your instructions, the
  outline, the repo list, the rules, your coding standards and, when
  kludge has indexed the repo, the code that talks about the same
  things. The chat continues with the agent: it proposes the steps
  under your outline and waits for your yes (or follows the ones you
  wrote with `w`), then every change it makes shows up in the chat as a line
  (`± src/pay.rs (+12 −3)`) while the activity feed on the right has
  the detail: its plan, each tool call as it runs, diffs, files
  written, its stderr. Permission requests show up as a box (`y`
  allow, `Y` always, `n` reject; or *auto approve* in Settings); `c`
  cancels a turn mid-way, `i` types the next message. The transcript
  is stored with the story, so it survives restarts and travels with
  the database. `p` on the story tab still picks repos from a list and
  `b` cuts the branches on their own.

## Install

```sh
git clone https://github.com/dhishumb/issei.git && cd issei
git checkout v2.2.1             # optional: pin to the latest tagged release
./scripts/install.sh            # cargo build --release → ~/.local/bin/issei
```

To upgrade: `git fetch --tags && git checkout v2.2.1 && ./scripts/install.sh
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
| `l` or → | go in: a project's apps, then the tab (the run tab's log is one more `l`); Enter goes straight into the tab |
| `h` or ← | go back: to the list on the left, then fold the apps (`Tab` toggles list / tab too) |
| `g` `G`, Home End, `J` `K`, PgUp PgDn | top, bottom, a page |
| `a` `e` `d` `r` | add, edit (or alias), delete (always asks), refresh (rescan, re-sync, re-fetch, relaunch) |
| Space, Enter | toggle, open / do |
| Esc | back: closes a popup, cancels an edit, else returns to the list on the left |
| `1`-`9`, `[` `]` | the tab with that number (from anywhere), previous / next tab |
| `?` `q` | the current tab's keys, quit |

The projects list on the left is a folded tree: `j` / `k` go project
to project and the tabs follow, `l` on a project opens its apps (and
`j` / `k` walk them, `h` folds them again), Enter moves the keyboard
into the tab and `h` brings it back. Only the pane with the keyboard
shows a selection bar. The letters act on the row under the cursor: on
a project row `a` browses for a repo to add, `e` gives the project an
alias, `d` removes it, `r` rescans and Space turns every app on or off;
on an app row Space turns that app on or off and `e` goes to its
fields.

| Tab | What |
|---|---|
| **1 apps** | the selected app's fields, one list, the debugger ones (debug command, pre-command, kind, program) as the last group: `Enter` edits a field or flips role / enabled, `Space` enables or disables the app, `r` re-syncs its sample. The tree on the left picks the app |
| **2 env** | the selected app's keys × local / dev / qa / prod: `Enter` edits a cell, `a` adds a key, `d` deletes one, `c` copies a column, `E` / `A` open one env or all four in your editor, `I` imports a file, `S` sets a key across apps, `#` marks a secret, `*` reveals |
| **3 run** | env and mode on top (`Space` cycles them: mode run / debug / test), the saved run profiles (`Space` or Enter loads one, `p` saves the checked set as one, `d` deletes the one under the cursor), then every project's apps (`Space` checks one or a whole project); Enter pre-flights then starts; in debug mode `w` writes the `launch.json` attach entries now (a debug run rewrites them with pids); then the running set (`l` into its log, `x` stops all, `r` relaunches, `n` a new launch) |
| **4 story** | the selected story's text, your instructions, state and repos with their branches; `s` picks it up (the chat asks for repos and instructions, cuts the branches, starts the agent), `p` pick repos from a list, `b` branches only, `w` write the plan file and open it, `e` edit the text, `r` fetch again, `x` done |
| **5 agent** | the chat (issei asking for repos, instructions and the planning questions, then the agent, with its changes as lines) and the activity feed; `i` type, an empty line moves on, `s` starts the agent now, `y`/`n` answer a permission request, `c` cancel the turn, `x` stop |
| **6 lint** | hygiene findings across every project; Enter jumps to the cell |
| **7 settings** | everything else: timeouts, sample names, masking, and the story API / token / Jira / agent / git rules of the story tabs |
| **8 store** | what issei keeps in its own SQLite store, read-only: every table with its row count, the selected table's rows (the first 500), Enter shows a row in full; secret env values and token / secret / password settings are masked; `r` reloads |
| **9 logs** | issei's own log |

`?` shows the keys of the current tab. Plain keys only, no Alt/Ctrl
chords (except Ctrl-C to quit), so it works under zellij and tmux.

The same things exist as subcommands for scripts and CI-less automation:

```sh
issei add ~/src/payments        # scan + store without the TUI
issei import payments api --env qa secrets.env   # merge a file (or `-` for stdin) into one env
issei lint                      # env hygiene across every project; exit 1 on errors
issei doctor                    # what the machine has for the agent; --apply pins work: agent
issei launch payments --env local --mode run     # headless; Ctrl-C stops everything
issei launch payments billing web --mode debug   # several projects as one set
issei launch payments --env-policy project-wins  # keep the repo's own .env keys for this run
issei app set payments api --env-policy issei-wins   # that app's policy from now on (inherit = the setting)
issei app set payments api --venv ../.venv           # the Python venv its commands run in (off | auto = look for one)
issei profile save checkout payments billing web --env qa --mode debug
issei launch --profile checkout                  # the saved set; issei profile list | rm checkout
issei alias payments-service-backend pay         # the name it goes by from now on
issei restore                   # undo a run whose issei died: stop its apps, put back its .env files
issei restore --dry-run         # say what that would do; --json on either; --run ID picks runs
issei store export ~/issei.export   # the store for another Mac, under a passphrase (asked twice)
issei store import ~/issei.export --rewrite /Users/old=/Users/new   # on the new Mac; --replace keeps the store here aside
issei store seal --check        # is the store key sealed to the recovery key? (store recover puts it back)
issei store unlock              # after a rebuild: take the Keychain's one "Always Allow" by hand (install.sh does it)
issei store check               # the dry run of the next open: what it would change, who has the store open (install.sh runs it first)
issei story add PAY-12 --repos payments,web      # fetch from Jira (or --from-file story.txt)
issei story prep PAY-12         # every repo onto its feature branch
issei story plan PAY-12         # the plan file, with kludge's related code when it has an index
issei story list | show PAY-12 | remove PAY-12
issei token                     # the story API's bearer token: cached or fetched, how long it is good; --refresh, --json, --print (pipe only)
printf '%s' "$JIRA_TOKEN" | issei token set --jira -        # the Jira token on stdin (--client-secret - for the OAuth secret)
issei token test PAY-12         # the token, then one story (Jira: /myself without a key): HTTP status and fields, no text; --json
issei settings get jira-url     # any Settings-tab field by key (get alone lists them; secrets masked; --json)
issei settings set token-client-id my-client      # set one; a secret: printf '%s' "$S" | issei settings set token-client-secret -
issei env show payments --app api --env qa     # values, secrets masked; --reveal shows them
printf '%s' 'sk-live' | issei env set payments api qa STRIPE_KEY   # the value on stdin, never argv
issei env unset payments api qa OLD_KEY OTHER  # all or nothing
```

**Driving issei from a program** (Pluck's launcher does, the way it
drives kludge): `list`, `env show`, `profile list`, `story list`,
`story show`, `lint`, `doctor`, `restore`, `env set`, `env unset`,
`app set`, `store export`, `store import`, `store seal`, `store
recover` and `store check` take `--json` and print one JSON value with stable field names;
`launch --json` prints one event per line (`type`: `preflight`,
`planned`, `env`, `spawned`, `output`, `up`, `fail`, `all_up`,
`stopping`, `down`). Data goes to stdout, messages to stderr; exit 0 is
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
not open the store. Keep a way back in: `pluck recovery create` once, and issei
seals its key to that recovery key (`store seal`); `store recover` puts
it back into a new Mac's keychain, and `store export` / `store import`
move the whole store under a passphrase. `docs/security.md` has the
details and the list of everything that leaves issei.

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
   per app (Apps tab, `issei app set … --env-policy`), as the *env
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
   *venv* setting names (Apps tab; `issei app set <project> <app>
   --venv <path>|off|auto`; `[tool.issei] venv = "<path>"` or `false`
   in `pyproject.toml`), the way `source bin/activate` would:
   `VIRTUAL_ENV`, its `bin` first on `PATH`, no `PYTHONHOME`, for every
   command of the app, `uv run …` included. A venv with no `pyvenv.cfg`
   (or an app whose *venv activate* is on) runs its commands through
   its own `bin/activate` instead. Pre-flight shows the venv per app
   (`venv: <path> (found in <dir>)` or `(set)`) and warns when an app
   that runs Python has none; an exit on an import error names the
   venv, the `python` found, and the setting that fixes it. A Node app
   gets its `node_modules/.bin` in front of `PATH`.
3. Services are probed on their port; tasks must exit 0. When everything
   is up, the Run tab says *all up*.
4. The first failure, a `q`, or `x` in the Run tab sends SIGTERM to every
   group, SIGKILL after the grace period, then restores the `.env` files.

Commands are detected per app kind and editable on the Apps tab (debugger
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
| Python (uv) | `uv run --with debugpy python -m debugpy --listen …` | `debugpy` attach by port |
| Rust | `cargo build` then the dev binary | `lldb` attach by pid |

Entries are named `pr: <app> (<env>)` plus a compound `pr: all (<env>)`;
a later run replaces only those and keeps your own. A set that spans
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

On macOS, attaching lldb to a process needs Developer Tools access (the
one-time prompt, or `DevToolsSecurity -enable`). If attach is refused,
enable *rust launch fallback* in Settings to also get a `launch` entry.

## The work half: Jira, branches, the agent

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
you can see what the API said. The token and secret are masked in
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
story: `a` stores the key and URL and opens your editor to paste the
text.

**Picking a story up.** The moment a story has its text (fetched, or
saved from your editor) the Agent tab opens with the chat ready to
type, and issei asks for the repos and anything you want the agent to
know. Each line is one of four things: a stored project's name, a
directory (`~/src/payments`; one issei does not know is scanned for
apps and added to your projects, so the env half knows it too), a git
URL (cloned under *clone dir*, then the same), or an instruction,
which is kept with the story and goes into the brief under
*Instructions from the developer*. Repos that kludge has indexed are
said so. An empty line moves on to the planning questions: done when,
where, do not touch, verify with. issei has no model of its own, so
these are fixed, but they are the questions a reviewer asks, and the
answers are what the agent plans against: they head the plan file's
Plan section and the agent proposes the steps under them (the story
tab shows them as *Your plan outline*). An empty answer skips a
question; `s` at any point skips the rest, cuts the branches and
starts the agent. The same `s` on the story tab does whatever is next
(ask, cut, start), and `i` on the agent tab with nothing running
starts asking.

**Branches.** Every repo a story touches is a stored project (the env
half's list), so the same repo serves both halves. *branch template*
takes `{key}` (lowercase), `{KEY}`, `{slug}` (from the summary),
`{type}` (the issue type) and `{user}`; *base branch* is where features
start from (empty = the remote's default). `b` fetches, fast-forwards the
base and creates the branch, or checks it out if it exists; a dirty tree
or a base that cannot fast-forward stops it with the reason. Missing
repos are cloned under *clone dir* and onboarded on the spot.

**The plan file.** The handover to the agent is a markdown file,
`.issei/<KEY>.md` at the root of the story's first repo: the story, your
instructions from the chat, the repos and their branches, the rules,
your *coding standards*, related code from kludge's index when there
is one, and a **Plan** section headed by your answers to the planning
questions.
`w` writes it from the story and opens it in your editor, so you can
lay out the steps yourself before anything runs; `s` writes it if it is
not there yet and hands the agent the file as it is on disk, telling it
to propose a plan in that section and wait for a yes when you left it
empty, or to follow yours when you did not. A second `w` asks before
rewriting it (n opens it as it is). The directory is kept out of git
through `.git/info/exclude`, so the team's repo is untouched;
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

Either way the first message carries the story, your instructions,
every repo path and branch, a few rules (stay on the branch, do not
commit or push unless asked, run the tests, report file by file), your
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

`~/.config/issei/` (override with `ISSEI_HOME`):

| Path | What |
|---|---|
| `issei.db` | the store: settings, projects, apps, env values, run history, stories, their repos and branches, agent transcripts |
| `launch/<project>.json` | the last generated attach configs |
| `logs/issei.log` | the tool's own log (`ISSEI_LOG=debug` for more) |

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
