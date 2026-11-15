# Pluck: Issei source (3.12.0; Issei 1.6.x in 3.13.0, 1.6.2 in 3.13.1, 1.6.3 in 3.14.1, 1.7.0 in 3.14.2)

## Goal

"lastly can we also build a last tab called issei. it is another product
i have. you can will need to ask for some changes to it. but it would be
cool to have." (the user, 2026-11-04). Issei (`~/source/rust/projectrunner`,
binary `~/.local/bin/issei`) is the user's "one env store and launcher
for all your projects". Pluck gets an **Issei** entry, the last one in
the launcher, built the way the Kludge entry is: nested menus over
Issei's CLI, never through a shell, everything logged as verb, exit
code and time. Issei 1.4.0 grew a CLI a program can drive (`--json`
listings, `env show | set | unset`, `launch --json`) for this, and 1.5.0
made `issei restore` stop what a killed launch left running. Version
becomes 3.12.0.

## Facts measured on the user's machine (2026-11-04, Issei 1.5.0)

All on a scratch store: `ISSEI_HOME` and `HOME` in a scratch dir, a fake
project `demo-shop` with one Node app (`api/server.js` listening on
127.0.0.1:4517, an `.env.example`, an original `.env`), fake values only.

- Issei picks its store from `ISSEI_HOME`, else `$XDG_CONFIG_HOME/issei`,
  else `~/.config/issei` (`db::store_root`).
- `issei --version` prints `issei 1.5.0`. A verb or flag it does not know
  is clap's usage error, exit 2: `error: unrecognized subcommand 'x'`,
  `error: unexpected argument '--x' found`. Other failures print
  `issei: <message>` on stderr, exit 1 (`no project \`nope\``, `no story
  \`NOPE-9\``, `\`bad key\` is not an env key …`).
- `list --json`, `env show --json`, `profile list --json`, `story list
  --json`, `story show --json`, `lint --json`, `doctor --json`: one
  pretty JSON value, the shapes in the brief. `doctor` asks the local
  model servers: 0.6 s; every other verb 10–30 ms.
- `env set` prints one line: `demo-shop/demo-api qa BRAND_NEW_KEY:
  created`, `…: set`, `…: set (secret)`. `env unset` prints
  `demo-shop/demo-api qa: removed K`; a missing key: `issei: … has no
  NOT_THERE; nothing removed`, exit 1, nothing removed.
- `launch --json` (`fixtures issei-launch*.jsonl`): `planned`, `env`,
  `spawned`, `output` (npm's banner lines included), `up`, `all_up`;
  after SIGTERM `stopping {signal: SIGTERM}`, `teardown {reason:
  stopped}`, the app's last output, `exited`, `down {restored: 1}`, exit
  0, about 1 s from the signal; the original `.env` came back byte for
  byte and `.env.issei.bak` was gone. A dying app: `exited {code: 3}`,
  `fail {reason: "service exited (code 3)"}`, `teardown {culprits}`,
  `down`, exit 1. Test mode: `exited {code: 0}`, `all_up`, `teardown`,
  `down`, exit 0. Pre-flight warnings without `--force`: the `preflight`
  lines, then `issei: pre-flight has warnings; pass --force to start
  anyway` on stderr, exit 1; an error (`port 4517 is already in use`):
  `issei: pre-flight failed`, exit 1, even with `--force`.
- **PATH.** Launched with launchd's PATH (`/usr/bin:/bin:/usr/sbin:/sbin`,
  which is what the daemon has: `launchctl print`), the same launch fails
  pre-flight with `` `npm` not found ``. The daemon's job also has
  `exit timeout = 5` s (launchd SIGKILLs 5 s after its SIGTERM).
- **`issei restore` with nothing open**: `nothing to restore`, exit 0, 30 ms.
  But (Issei 1.5.0) it is **not safe to run unasked**: `restore_open_runs`
  treats every run with no `ended_at` as crashed, and the `runs` table
  records no owner. A launch running right now in Issei's TUI or in a
  terminal is such a run, so a restore at daemon start would stop its
  apps and put its `.env` files back under it. So 3.12.0 had no restore
  at start, only a **Restore after a crash** row (decision 9), and the
  change was asked of Issei (below). Issei 1.6.0 made it (3.13.0).

## Facts measured with Issei 1.6.1 (2026-11-04, 3.13.0)

Scratch store again (`ISSEI_HOME`, `HOME` under `$TMPDIR`), three fake
Node projects (`demo-shop` 4517, `demo-web` 4518, `demo-pay` 4519), fake
values. A real-store `restore --dry-run --json` read (allowed, changes
nothing): no open run.

- `issei --version`: `issei 1.6.1`. `runs` has `owner_pid` and
  `owner_start` (`Wed Nov  4 21:26:02 2026`).
- `restore --dry-run --json` (fixtures `issei-restore-dry*.json`):
  `{"dry_run", "errors": [], "restored", "runs": [{"action": "restore" |
  "skip", "apps": [{"app", "pid", "program": "npm", "running"}], "files":
  [{"backup", "target"}], "owner": {"alive", "pid"} | null, "project",
  "run", "started_at": "2026-11-05T02:27:42Z"}], "skipped", "stopped"}`;
  with nothing open `runs: []`, all 0. Plain: `run 1 (demo-web, started
  …): 1 .env file(s) to put back, 0 of 1 app(s) still running; would
  restore`, `run 3 (demo-shop, …): issei 5357 is still running it;
  skipped`, `would restore 1 file(s), stop 0 app(s), skip 1 run(s)`.
- `restore` plain with a dead-owner run and a live one: `restored 1
  file(s), stopped 0 app(s), skipped 1 run(s) still running`, exit 0, the
  original `.env` back, the live launch untouched. `--json` without
  `--dry-run`: the same object with `"dry_run": false`.
- `restore --run 2 --json`: only run 2 in `runs`, counts for it alone.
  `--run 999`: `issei: no open run 999 (issei restore --dry-run lists
  them)`, exit 1, no JSON even with `--json`; `--run 7 --run 9`: `no open
  run 7, 9`. All 22–58 ms.
- A crashed run cannot be made by killing the launch's parent: 1.6.1
  tears down with `{"signal":"parent exited","type":"stopping"}`, then
  `teardown`, `exited`, `down {restored: 1}`, and the `.env` is back.
  A reader that closes stdout after `all_up` also leaves nothing running
  and the `.env` back (the `stopping` line itself cannot be read then).
  So the scratch crash is a snapshot: the store (`sqlite3 .backup`), the
  `.env` and `.env.issei.bak` while up, the launch stopped with SIGTERM,
  the snapshot put back; an ownerless run is that with `owner_pid` and
  `owner_start` set to NULL.
- `env set --json`: `{"action": "created" | "set", "app", "env", "key",
  "project", "secret"}` (`secret` is the key's flag after the set; the
  text says `set (secret)` then too). `env unset --json`: `{"app",
  "env", "project", "removed": ["K1", "K2"]}`; the text is `…: removed
  K1 K2` (spaces). Errors are text on stderr, exit 1, no JSON: `issei:
  demo-shop/demo-api qa has no NOT_THERE; nothing removed`, `` issei:
  `bad key` is not an env key … ``, ``issei: no project `nope` ``.
- **`launch_path`** (Settings › launch PATH, stored JSON-encoded in
  `settings`): with it set, a launch under launchd's PATH passes
  pre-flight and comes up; without it, `` `npm` not found ``.

## Facts measured with Issei 1.6.2 (2026-11-04, 3.13.1)

Scratch store (`ISSEI_HOME`, `HOME` under the session's scratch dir),
three fake Node projects again (`demo-shop` 4517, `demo-web` 4518,
`demo-pay` 4519; `PORT` and a fake `GREETING` set with `env set`). A
crashed run is the 1.6.1 snapshot; a lost backup is that with
`.env.issei.bak` deleted; an orphan is an `npm run start` started in
its own process group (`perl -e 'setpgrp(0,0); exec @ARGV'`) whose pid
was written into the crashed run's `run_pids` row; a live run is a
launch whose parent shell stays alive (a launch whose parent exits
tears down: `stopping: parent exited`). Real store: `restore --dry-run
--json` only, no open run.

- `issei --version`: `issei 1.6.2`. `run_backups` has a `written`
  column (store schema v7).
- **A lost backup** (fixture `issei-restore-lost.json`): `restore
  --json` exits 1, stderr empty, the whole object on stdout: `"restored":
  0, "stopped": 0, "errors": ["<target>: backup <backup> is gone and the
  file still holds what issei wrote; the original is lost"]`, the run
  listed with its file and app. Same with `--run 1`. Plain `restore`:
  exit 1, stdout `restored 0 file(s), stopped 0 app(s); errors: <the
  error>`, the error also on stderr. The `.env` is left as issei wrote
  it.
- **The dry run after it** (`issei-restore-lost-dry.json`): exit 0,
  `errors: []`, `"restored": 1`, the run with `"apps": []` and its one
  file, nothing saying the backup is gone; plain `would restore 1
  file(s), stop 0 app(s), skip 0 run(s)`. Each later `restore` fails the
  same way.
- **Fixed by hand** (the `.env` rewritten): the next `restore --json`
  exits 0, `"restored": 1`, `errors: []`, the run closed and the
  hand-written file untouched. The dry run then has no run.
- **A dir it cannot write** (`chmod 555` on the app dir, the backup
  there): exit 1, `"errors": ["<target>: Permission denied (os error
  13)"]`, `"restored": 0`; the dry run lists the file; with the dir
  writable again the next restore puts the original back (`restored:
  1`, exit 0) and closes the run.
- **Running apps** (`issei-restore-dry-live.json`): a dry run with the
  orphaned run (`owner alive: false`) and a live launch (`owner alive:
  true`, `action: skip`) has `"running": true` for both apps (`ps`
  shows the orphan as `npm run start`), `"stopped": 1`, `"skipped": 1`.
- **The orphan stopped, the backup lost**
  (`issei-restore-lost-stopped.json`): `restore --run 2 --json` exit 1,
  `"restored": 0, "stopped": 1`, one error; the npm process and its
  `node server.js` child gone, the port free; the next dry run lists the
  run with `"apps": []` and its file only.
- Times: `restore` 14–76 ms, dry run 18–19 ms.

## Facts measured with Issei 1.6.3 (2026-11-04, 3.14.1)

Scratch store (`ISSEI_HOME`, `HOME` under the session's scratch dir),
four fake Node projects (`demo-shop` 4517, `demo-web` 4518, `demo-pay`
4519, `demo-new` 4520, which has no `.env`; `PORT` and a fake `GREETING`
set with `env set`). Four crashed runs by the 1.6.1 snapshot, one per
state: `demo-shop` as left (backup), `demo-web` with `.env.issei.bak`
deleted (lost), `demo-pay` that and its `.env` rewritten by hand
(resolved), `demo-new` (delete: issei's `.env` there, no original). The
store as the last launch had it was kept, so each case starts again
from it. Real store: one `restore --dry-run --json`: `runs: []`,
`restored`, `resolved`, `lost` all 0.

- `issei --version`: `issei 1.6.3`. Nothing renamed.
- **The dry run** (fixture `issei-restore-states-dry.json`): exit 0,
  `errors: []`, `"restored": 2, "resolved": 1, "lost": 1`; each file
  `{"backup", "state", "target"}` with `state` `backup`, `lost`,
  `resolved`, `delete` (`backup: null`). Plain: `run 2 (demo-web,
  started …): 0 .env file(s) to put back, 1 LOST (backup gone), 0 of 1
  app(s) still running; would restore`, `run 3 (…): 0 .env file(s) to
  put back, 1 back already, …`; the last line is still only `would
  restore 2 file(s), stop 0 app(s), skip 0 run(s)`. The counts are of
  the runs it would restore (a skipped run's files are not counted).
- **No original and the file gone already** (`demo-new`'s `.env`
  deleted; `issei-restore-states-gone-dry.json`): `state: resolved`,
  `backup: null`.
- **The restore of all four** (`issei-restore-states.json`): `restore
  --json` exit 1, stderr empty, `"restored": 2, "resolved": 1, "lost":
  1`, one error (the 1.6.2 text) for `demo-web`; each file keeps the
  state found before the restore (`backup`, `lost`, `resolved`,
  `delete`). `demo-shop`'s original back, `demo-new`'s `.env` deleted,
  `demo-pay`'s hand-written `.env` untouched, `demo-web`'s left as issei
  wrote it. 74 ms. The dry run after it
  (`issei-restore-states-after.json`): only run 2, `"apps": []`, its
  file `lost`, `"lost": 1, "restored": 0, "resolved": 0`.
- **Only a file back already** (`restore --run 3 --json`,
  `issei-restore-states-resolved.json`): exit 0, `"restored": 0,
  "resolved": 1`, the run closed. `--run 1 --run 3`: exit 0, `restored:
  1, resolved: 1`. Plain `restore --run 1 --run 4`: `restored 2 file(s),
  stopped 0 app(s)`.
- **A dir it cannot write** (`chmod 555` on `demo-shop/api`, with
  `demo-new`'s file gone too; `issei-restore-states-unwritable.json`):
  exit 1, `"restored": 0, "resolved": 2, "lost": 2`, two errors
  (`Permission denied (os error 13)` for `demo-shop`, the lost one).
  So a real restore's `lost` is every file error, not only state
  `lost`. The dry run after it (`…-unwritable-after.json`): `demo-shop`'s
  file `backup` again, `demo-web`'s `lost`, `"lost": 1, "restored": 1`;
  nothing says the first failed. Plain: `restored 0 file(s), stopped 0
  app(s), 2 file(s) back already; errors: <both>`, exit 1, the errors
  also on stderr.
- **A scratch daemon** (`PLUCK_HOME` under `$TMPDIR`, `PLUCK_ISOLATED=1`,
  `ISSEI_HOME` the scratch store) on the four runs: `restore --dry-run
  exit 0 in 22 ms`, `restore --json exit 1 in 16 ms: failed` (the shared
  call log's word for exit 1 with empty stderr), then `issei: at start:
  4 run(s) whose issei was gone: restored 2 file(s), 1 back already, 1
  not put back, stopped 0 app(s); lost 1; Run › Restore after a crash
  shows them`; the files as above, the next dry run only run 2 `lost`.

## Facts measured with Issei 1.7.0 (2026-11-04, 3.14.2)

Scratch store (`ISSEI_HOME`, `HOME` under the session's scratch dir),
five fake Node projects (`demo-shop` 4517, `demo-web` 4518, `demo-pay`
4519, `demo-new` 4520 with no `.env`, `demo-ro` 4521; app ids
`<slug>-api`; `PORT` and a fake `GREETING` set with `env set`). Five
crashed runs by the 1.6.1 snapshot, all launched together and
snapshotted while up, one per outcome: `demo-shop` as left (put back),
`demo-web` with `.env.issei.bak` deleted (lost), `demo-pay` that and
its `.env` rewritten by hand (resolved), `demo-new` (deleted),
`demo-ro` with its app dir `chmod 555` (error). Real store: one
`restore --dry-run --json`: `runs: []`, all counts 0.

- `issei --version`: `issei 1.7.0`. `run_backups` has `last_error`
  (store `user_version` 8). Nothing renamed; exit codes as in 1.6.3.
- **The dry run** (`issei-restore-outcomes-dry.json`): exit 0, each
  file `{"backup", "error": null, "last_error": null, "outcome": null,
  "state", "target"}`; `"restored": 3, "resolved": 1, "lost": 1` (a
  `delete` file counts in `restored`). Plain: the run lines as 1.6.3,
  the last line `would restore 3 file(s), stop 0 app(s), skip 0 run(s),
  1 file(s) back already, 1 LOST (backup gone)` (the tails after `skip`).
- **The restore of all five** (`issei-restore-outcomes.json`): exit 1,
  stderr empty, 118 ms. `"restored": 2` (put back + deleted),
  `"resolved": 1`, `"lost": 1` (only the `lost` file now), two
  `errors` (`<target>: Permission denied (os error 13)`, the lost
  text). Per file: `outcome` `resolved`, `error` (with `error:
  "Permission denied (os error 13)"`, no target), `put_back`, `lost`
  (`error: "backup <path> is gone and …"`), `deleted`; `last_error`
  null (the one from before it acted). `state` still the state found
  before. Plain: `restored 2 file(s), stopped 0 app(s), 1 file(s) back
  already, 1 LOST (backup gone); errors: <both>`, exit 1, the errors
  also on stderr. `restore --run 3 --run 5`: `restored 2 file(s),
  stopped 0 app(s)`; `--run 1`: `restored 0 file(s), stopped 0 app(s),
  1 file(s) back already`.
- **The dry run after it** (`issei-restore-outcomes-after.json`): runs
  2 (`demo-ro`, `state: backup`, `last_error: "Permission denied (os
  error 13)"`) and 4 (`demo-web`, `lost`, `last_error` the lost text),
  `"apps": []`; plain adds `  <target>: last restore failed: <message>`
  under each run's line.
- **A lost file fixed by hand keeps its `last_error`**
  (`issei-restore-outcomes-fixed-dry.json`): `state: resolved`, the old
  message still there, `"lost": 0, "resolved": 1`.
- **A second restore** (`issei-restore-outcomes-again.json`): exit 1,
  `demo-ro` `outcome: error` with `last_error` the first one, `demo-web`
  `resolved` (the run closed). With the dir writable again: `put_back`,
  exit 0, the run closed; the dry run then `runs: []`.
- **A skipped run** (`issei-restore-outcomes-skip.json`, a live launch
  of `demo-shop` held by its shell): `restore --run 6 --run 2 --json`,
  run 6 `action: skip`, its file `outcome: null`; `"skipped": 1`.
- **A scratch daemon** (`PLUCK_HOME` under `$TMPDIR`, `PLUCK_ISOLATED=1`,
  `ISSEI_HOME` the scratch store) on the five runs: `restore --dry-run
  exit 0 in 70 ms`, `restore --json exit 1 in 70 ms: failed`, then
  `issei: at start: 5 run(s) whose issei was gone: put back 1 file(s),
  deleted 1 (no original), 1 back already, 1 LOST (backup gone), 1
  error, stopped 0 app(s); Run › Restore after a crash shows them`; no
  path or message in the log; the next dry run runs 2 and 4 with their
  `last_error`.

## Design

### Shape

```
Issei
  Projects            › demo-shop      1 app · ~/src/demo-shop
                          › demo-api   node · service · 4517      (Enter: details)
  Env                 › demo-shop › local | dev | qa | prod › demo-api › keys
  Run                 › shop-local     local · run · 1 app        (Enter: launch)
                        demo-shop      › local · run … prod · test
                        Restore after a crash
  Stories             › DEMO-1  Add a fake refund endpoint   new · —
  Lint                › error  demo-shop/demo-api/qa API_TOKEN: blank …
  Doctor
  Help                › issei --help, issei env --help, …
  Open Issei          › the Ply sessions to type `issei` into
```

### Decisions

1. **Its own source, `src/sources/issei/`**, last in `Registry` (after
   Kludge, before a pending menu), present only when `issei` is found
   (`find_binary("issei", …)`: PATH, `~/.local/bin`, `/opt/homebrew/bin`,
   `/usr/local/bin`; off outside macOS). A tree of nodes like Kludge's
   (an arena; a row's id is its node; lazy levels load on first show,
   are kept 60 s across opens, `Ctrl+r` reloads). `issei_hotkey` (empty =
   off) opens it straight; Settings has a field for it.
2. **What is shared with Kludge, extracted rather than copied.**
   - `sources/cli.rs`: the `Runner` trait and the real binary (`Bin`),
     `find_binary`, `call` / `call_in` and their log lines (`verb exit N
     in M ms: <first stderr line, masked when it looks secret>`, never
     output), `needs_newer` (now also clap's `unrecognized subcommand` /
     `unexpected argument`), `error_text`, `strip_ansi`, `one_line`, the
     Ply session listing for an Open … level, and the press-twice
     `Armed`. A `Tool` names whose log prefix and newer-version line a
     call uses; Kludge's own `call` stays a one-line wrapper.
   - `sources/env.rs`: the key-value machinery of Kludge's profile env
     (3.9.0): `EnvEntry` (part, key, value, secret, masked, hide),
     `Envs` (values by scope, the one scope shown revealed, `hint`,
     `real_value`, `keep_hidden`, `unreveal`), `KeyEdit<T>` (the key
     being named or edited, the value fetched for it) and the
     `KeyEditor` trait the panel drives. A Kludge profile and an Issei
     project are both a scope; Kludge's `part` is `http` / `env`,
     Issei's is `<env>/<app>`.
   - The panel's edit modes become source-neutral (`Mode::KeyName`,
     `Mode::KeyValue`; the hint, the password field and `Ctrl+s` come
     from the open source's `KeyEditor`), and `Ctrl+e` / `Ctrl+n` /
     `Ctrl+Backspace` in a key level go to whichever source is open.
3. **Projects** (`list --json`): a project row's hint is its app count
   and root with `~`; `Ctrl+c` copies the root (a plain copy, it is not a
   secret). An app's row is `id` with `kind · role · <local port>`;
   Enter shows a detail from the listing (no call): dir, `.env` target,
   sample, enabled, the port per env, run / test / debug (and pre)
   commands, debug kind and program, required keys.
4. **Env** works exactly like Kludge's profile env. A project's level
   runs `env show <slug> --json` once and lists local, dev, qa, prod,
   each with the project's apps (from `list`, so an app with no keys is
   there), each with its keys. Values live in `Envs` (scope = the slug),
   never in the nodes; a masked one is drawn with `sources::mask`.
   `Ctrl+e` anywhere under the project fetches it again with `--reveal`
   (secrets stay hidden-marked: `keep_hidden`), and leaving the project
   or hiding the panel masks it again. `Ctrl+c` copies the real value
   through the copy history skips, fetched with `--reveal` when only the
   mask is here, never the mask. Enter fetches the real value into the
   search field (a password field for a secret; `Ctrl+e` shows it,
   `Ctrl+s` flips secret), Enter saves with `env set <slug> <app> <env>
   <KEY>` and the value on stdin; `--secret` / `--plain` only when
   `Ctrl+s` changed it (they set the flag in every env of the app, and a
   new key is flagged by its name otherwise). `Ctrl+n` names a new key
   first. `Ctrl+Backspace` twice within 3 s runs `env unset`. The footer
   shows Issei's line (`…: created`, `…: removed K`) and the project
   lists again.
5. **Run.** The saved profiles first (`profile list --json`; hint `env ·
   mode · N apps`), then each project, whose level is twelve Launch rows
   (`local · run` first, then debug, test, then dev, qa, prod). Enter
   runs `issei launch --profile <p> --json` or `issei launch <slug> --env
   e --mode m --json` in a run view; Enter on a row whose launch is
   running shows it. A prod launch (a prod row, a prod profile) needs a
   second Enter within 3 s. The row's tag: `running 3 m · 3 up`,
   `stopped`, `failed`.
6. **The launch run** (`issei/launch.rs`). The child is the daemon's
   (stdin closed, no TTY), streams JSONL into a view kept by the source,
   so it outlives the view and the panel's hiding. Lines are rendered
   as they come: `api  up`, `web  | <line>` (stderr dim), pre-flight
   findings, `fail api: …`, `all up`, `torn down · 2 files restored`;
   app output is capped like a run view (1 MiB, then `… truncated`), the
   events never are. No deadline. `Ctrl+k` sends **SIGTERM, once, never
   SIGKILL**, and waits for `down` and the exit; after 20 s the view says
   `still stopping…` and Pluck still does not escalate (Issei's own
   teardown SIGKILLs its apps after its grace). A pre-flight-warnings
   refusal (exit 1, warnings, no plan) says `Ctrl+Enter launches with
   --force`, which starts it again with `--force` (a prod one asks
   twice again).
7. **PATH for a launch.** The daemon has launchd's PATH, with which no
   real launch passes pre-flight. A launch gets config `issei_path` when
   set, else the directories that exist of `~/.local/bin`,
   `~/.cargo/bin`, nvm's default node (`~/.nvm/alias/default`, else the
   newest), `~/.bun/bin`, `~/go/bin`, `/opt/homebrew/bin`,
   `/opt/homebrew/sbin`, `/usr/local/bin`, then the daemon's own PATH.
   Pluck never runs the login shell to ask (it would source the user's
   dotfiles from the daemon).
8. **A launch does not outlive Pluck by accident.** Live launch pids are
   kept in a fixed table. `pluck quit` (`quit_now`) sends each SIGTERM
   and waits up to 4 s for them to end. The daemon's SIGTERM (launchd at
   logout, `pluck daemon restart`, `install.sh --upgrade`) runs a
   handler that does only async-signal-safe things: SIGTERM to each live
   launch, a wait of up to 4 s (launchd's exit timeout is 5 s) polling
   `waitpid(WNOHANG)` and the table, then the default action. It is
   installed only when Issei was found. A SIGKILLed daemon still leaves
   them: decision 9.
9. **Restore after a crash** (a Run row): `issei restore` in a run view,
   on a second Enter within 3 s, refused while one of Pluck's launches
   runs. Its hint says what it does and that a launch running in Issei's
   TUI or a terminal would be stopped too. The log gets its one line
   (`restored N file(s), stopped M app(s)` / `nothing to restore`).
   **3.13.0 (Issei 1.6.0):** the row is a level: `restore --dry-run
   --json` as one row per open run (`run 2 · demo-web`, hint `started
   2026-11-05 02:27 · owner dead (pid 4569) · 1 file · 1 app (0
   running)`, tag `restore` / `skip`; Enter: its files and apps), then
   `Restore N runs` (press twice): `restore --run <id>… --json` (1.6.1;
   1.6.0 plain `restore --json`) of the runs listed as restorable, its
   view a line per run, the summary and each error. An ownerless run's
   hint warns it could be a running launch. `no open run` (a run closed
   after the list) is not a failure; the level reads the dry run again
   after any restore. Still refused while a launch of Pluck's runs.
   1.4–1.5 keep the single row.
10. **Stories** (`story list --json`): `KEY  summary`, hint `state ·
    status`. Enter: `story show --json` as a readable detail (summary,
    state, source, status, type, URL, repos and branches, description,
    notes, transcript size). `Ctrl+Enter`: `issei story prep <key>` in a
    run view (plain lines, the same SIGTERM-only stop). `Ctrl+c` copies
    the story's URL.
11. **Lint**: entering it runs `lint --json`; rows grouped by severity,
    errors first (`error  project/app/env KEY: label (detail)`), a dim
    `no findings` when clean; its row's tag counts errors and warnings
    once run. Enter on a finding shows it in full.
12. **Doctor**: `doctor --json` as a readable detail (servers with model
    counts or errors, the ACP command, Kludge's store, the agent, the
    verdict). **Help**: `issei --help` and each group's (`env`, `launch`,
    `profile`, `story`, `lint`, `doctor`, `restore`). **Open Issei**: the
    Ply session level of Open Kludge, typing `issei` into the chosen
    session.
13. **Feature detection.** `issei --version` is asked once per open
    (kept 60 s); below 1.4.0 every level that needs the 1.4.0 verbs is
    one dim `needs a newer Issei (1.4.0 or later)` row, and so is any
    call whose stderr is clap's usage error. Help and Open Issei work
    with any Issei.
14. **Logging**: `issei: <verb> exit N in M ms`, a failure's first stderr
    line masked when it looks secret; a launch logs its start (pid), the
    SIGTERM, its end (exit, time, how many apps came up, files restored).
    Never a value, never output.
15. **Restore at daemon start (3.13.0, Issei 1.6.0 or later).** On its
    own thread after the SIGTERM handler: `--version`; nothing while a
    launch of Pluck's runs; `restore --dry-run --json`; pick the runs with
    `action == "restore"` and an owner with `alive == false`; restore
    exactly those with `restore --json --run <id>…`. Never an ownerless
    run (a pre-1.6.0 row could be a launch running now): those stay on the
    row. With 1.6.0 (no `--run`) only when nothing restorable is
    ownerless. `no open run`: read the dry run once more. The log gets
    counts only. A scratch, isolated daemon does it only with
    `ISSEI_HOME` set. **This resolves 3.12.0's reason for no restore at
    start** (the facts above).
16. **A restore's errors (3.13.1, Issei 1.6.2).** An exit 1 whose stdout
    parses as the restore JSON is a result: at start `Auto::Restored`
    with an error count (`…; 1 error(s); Run › Restore after a crash
    shows them`), in the run view the summary (`no file put back,
    stopped 0 app(s), 1 error` when `restored` is 0, never `restored`),
    a line per run (`1 file could not be put back: still open`) and each
    error, the footer `<title>: <summary>`. Exit 1 with no JSON stays a
    failure, `no open run` stays closed meanwhile. Since the next dry run
    does not say why a file is still listed, Pluck keeps the last
    restore's errors by run (the source's own restore, else the one at
    start) and the run's row hint starts `1 file could not be put back:
    fix it by hand, then restore again`; its detail shows the error. The
    error's text never goes in the log.
17. **A file's state (3.14.1, Issei 1.6.3).** The new fields are
    optional (`RunFile::state`, `RestorePlan::resolved` / `lost`), so
    1.6.0–1.6.2 read as before.
    - **The Restore level** flags a lost file from the dry run, with no
      failed restore first: the row starts `1 file LOST (backup gone):
      fix it by hand, then restore again` (a skipped run: without the
      advice), a resolved one adds `(1 back already)` to its file count,
      the Restore row adds `1 file LOST (backup gone): left as it is, its
      run stays open`, and `Enter` shows each file and its state with
      `~` paths.
    - **The 3.13.1 note of the last restore's errors stays**, because a
      file Issei could not write is `backup` again in the next dry run
      (measured) and only that error says why. It is narrowed to files
      the dry run still has to put back: a `lost` file is said once,
      from the dry run, and one `resolved` since says nothing.
    - **Summaries**: `, 1 back already`; a dry run's `, 1 LOST (backup
      gone)`, a restore's `, 1 not put back` (its `lost` is every file
      error, an unwritable dir included), and no `, N error(s)` when
      `lost` counts them. `restored: 0` is `no file put back` (`no file
      to put back`), never `restored`. A run with only files back
      already: `closed: 1 file back already, 1 app`.
    - **At start** every `crashed` run is restored whatever its files'
      states: an all-`resolved` run is closed by it (off the level and
      Issei's own prompt, any app it left stopped), a `lost` one has its
      apps stopped and stays open. Skipping the all-`resolved` runs
      would leave them listed for ever; restoring them is harmless. A
      lost file is a count (`lost N`), never `Failed`, never a path.
18. **Outcomes and the last error (3.14.2, Issei 1.7.0).** The new
    fields are optional (`RunFile::outcome` / `error` / `last_error`),
    so 1.6.x reads as before.
    - **A real restore with outcomes** is counted from them, each on its
      own: `put back 1 file(s), deleted 1 (no original), 1 back already,
      1 LOST (backup gone), 1 error, stopped 0 app(s)` (`, N other
      error(s)` for an error about no file). `not put back` stays for
      1.6.3, where it is accurate (its `lost` is every file error). A
      run's line: `restored: 1 file put back, 1 app`, `closed: 1 file
      back already, 1 app`, `still open: 1 file LOST (backup gone), 1
      app`, `still open: 1 error, 1 app`.
    - **The dry run's `last_error`** is a run's hint (`last restore
      failed: Permission denied: fix it, then restore again`, the
      message on one line, `~` paths, the ` (os error N)` dropped; two
      or more: `last restore failed for 2 files: fix them, …`) and a
      line under the file in its detail (the whole message). Not for a
      `lost` file (its state says it) nor a `resolved` one (its
      `last_error` stays, measured). A restore's own `last_error` is
      ignored: it is the one from before.
    - **The 3.13.1 note is the fallback for 1.6.x only.** With
      `--version` 1.7.0 or later the source's `restore_failed` is empty
      and the restore at start notes nothing; the note, `names` and
      `not_put_back` stay for 1.6.0–1.6.3, which have no `last_error`
      (removing it would lose 1.6.3's unwritable-dir explanation).
    - **At start** the log is `RestorePlan::summary` (counts only) and
      `; Run › Restore after a crash shows them` when there were errors
      (`Auto::Restored { told: true }`).

### Asked of Issei (projectrunner-8b owns it; not changed here)

Done in Issei 1.6.0–1.6.1 and adopted in 3.13.0:

- **An owner for a run** (`owner_pid`, `owner_start`; `restore` skips a
  live one) and **`restore --dry-run --json`**, then **`--run <ID>`**.
- **PATH for launches**: the `launch_path` setting.
- **A parent that goes away**: teardown on parent exit or a closed
  stdout (`stopping: parent exited | stdout closed`).
- **`env set --json` / `env unset --json`**.

Done in Issei 1.6.2 and adopted in 3.13.1: `apps[].running` (also for a
live run; npm matched by file name), a lost backup as an error with exit
1, `restored` counting only the files put back (the two asks
below, as asked):

- **`apps[].running` is false for a running app.** In a dry run while
  `demo-shop` was up, its app `{"pid": 4663, "program": "npm",
  "running": false}` was running (`ps`: `4663 npm run start`, its child
  `node server.js`). npm's process name is `node`, so a check of the
  process name against `program` likely fails; then a restore would not
  stop an orphaned npm app either. Pluck shows the field as given.
- **A restore with nothing to put back says it restored.** A run whose
  `.env.issei.bak` was gone, in a directory made unwritable, answered
  `"restored": 1, "errors": []` and the run was closed. An error per
  file not put back would let Pluck show it.

Asked after 3.13.1's measurements:

- **A dry run does not say a file cannot be put back.** After a restore
  failed on a lost backup, `restore --dry-run --json` lists the run's
  file with `errors: []` and `"restored": 1` (`would restore 1
  file(s)`), the `backup` path given though it is gone. Pluck can only
  say so from a restore it saw (here or at start); after its daemon
  restarts with an ownerless run, or a failure in Issei's TUI, it
  cannot. A per-file flag (`"backup": {"path", "exists"}`, or `"lost":
  true`) or dry-run warnings would let it.
- **A file fixed by hand counts as restored.** With the backup gone and
  the `.env` rewritten by hand, `restore --json` answered `"restored":
  1`, exit 0, though nothing was put back (the file kept the hand-made
  text). A separate count (`settled`, say) or 0 would match "`restored`
  counts only the files actually put back".

Done in Issei 1.6.3 and adopted in 3.14.1: both asks above, as a
per-file `state` (the dry run says LOST) and `resolved` beside
`restored`.

Asked after 3.14.1's measurements:

- **A real restore's `lost` counts every file error.** A dir it cannot
  write gives `"lost": 2` with one file in state `lost`, and that
  file's `state` stays `backup` (the state found before acting). A
  separate count for files that failed for another reason, or a
  per-file outcome in a real restore (`put back` | `deleted` |
  `resolved` | `error: <text>`), would let Pluck say which is which
  without matching error text to paths.
- **The next dry run forgets why a `backup` file failed.** After the
  `Permission denied`, the dry run calls the file `backup` with no
  hint; Pluck keeps the last restore's error itself, so after its
  daemon restarts (or a restore in Issei's TUI) it cannot say. A
  stored last error per file (`"last_error"`) would close that gap.
- **The plain dry run's last line** (`would restore 2 file(s), stop 0
  app(s), skip 0 run(s)`) does not count the files back already or
  LOST, which the run lines and the JSON do.

Done in Issei 1.7.0 and adopted in 3.14.2: all three asks above, as a
per-file `outcome` and `error` in a real restore (and `lost` counting
only `lost` files), a stored `last_error` per file in every later dry
run, and the plain summary lines' `, N file(s) back already` / `, N
LOST (backup gone)` tails.

Asked after 3.14.2's measurements:

- **`last_error` outlives the fix.** A lost file rewritten by hand is
  `state: resolved` in the next dry run with its old `last_error` still
  set (`issei-restore-outcomes-fixed-dry.json`), and the plain dry run
  still prints `last restore failed: …` under a run that only has a
  file back already. Pluck ignores `last_error` on a `resolved` file.
  Clearing it when the file is found resolved (or only printing it for
  `backup` / `delete` / `lost`) would match "until it goes back".

## Files

3.14.2: `issei/{restore,mod,parse,tests}.rs`, fixtures
`issei-restore-outcomes{,-dry,-after,-fixed-dry,-again,-skip}.json`;
docs (USER_GUIDE, DEVELOPER, this plan), CHANGELOG 3.14.2, Cargo.toml,
Cargo.lock.

3.14.1: `issei/{restore,mod,parse,tests}.rs`, fixtures
`issei-restore-states{,-dry,-after,-gone-dry,-resolved,-unwritable,-unwritable-after}.json`;
docs (USER_GUIDE, DEVELOPER, this plan), CHANGELOG 3.14.1, Cargo.toml,
Cargo.lock.

3.13.1: `issei/{restore,launch,mod,parse,tests}.rs`, fixtures
`issei-restore-{lost,lost-dry,lost-stopped,dry-live}.json`; docs
(USER_GUIDE, DEVELOPER, this plan), CHANGELOG 3.13.1, Cargo.toml,
Cargo.lock.

3.13.0: `src/sources/issei/restore.rs` (new), `issei/{mod,parse,launch,
tests}.rs`, `src/main.rs` (the restore at start), fixtures
`issei-restore-{dry,dry-ownerless,none,run}.json`,
`issei-restore-no-run.txt`, `issei-env-{set,unset}.json`; docs,
CHANGELOG 3.13.0, Cargo.toml.

3.12.0:

- `src/sources/cli.rs` (new), `src/sources/env.rs` (new),
  `src/sources/issei/{mod,parse,launch,tests}.rs` (new),
  `src/sources/testdata/issei-*` (fixtures from the scratch store).
- `src/sources/mod.rs`: `SourceId::Issei`, `Action::Issei`, `Registry`.
- `src/sources/kludge/{mod,parse,run,doctor,tests}.rs`: use the shared parts.
- `src/command.rs`: a stream that stops with SIGTERM, takes an
  environment and hands out the pid.
- `src/app.rs`: the neutral key modes, Issei's ops and chords, the run
  time in minutes.
- `src/main.rs`, `src/config.rs`, `src/settings.rs`: `issei_hotkey`,
  `issei_path`, `Event::ShowIssei`, the SIGTERM handler and `quit_now`.
- Docs: README, USER_GUIDE, DEVELOPER, CHANGELOG 3.12.0, Cargo.toml.

## Tests that must pass

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test`, plus:
  - `sources::issei::tests` on the measured fixtures: each level's rows,
    hints and tags; the app detail; env masked, revealed, masked again on
    leaving and on hide, a copy never the mask, an edit pre-filled and
    saved with the value on stdin and the flag only when changed, a new
    key, a delete on the second press; the launch's lines and tags from
    `issei-launch*.jsonl`, the warnings refusal offering `--force`, a
    prod launch asking twice; lint grouped, the clean row; doctor and
    story details; an Issei below 1.4.0 and a clap usage error give the
    newer-Issei row; the PATH built from a fake home.
  - `command::tests`: the SIGTERM stream (a shell that traps TERM and
    exits later is not killed; its pid is handed out).
  - `sources::cli::tests`: `needs_newer` on clap's words; `find_binary`.
  - Registry: Issei last before the menu, absent without the binary.
  - Kludge's and the panel's existing tests, unchanged in what they check.
- Live, `#[ignore]`, on a scratch Issei store only (they refuse a real
  `HOME` or `ISSEI_HOME`): the levels against the real Issei, env
  edits, a launch stopped with SIGTERM (`down`, the `.env` restored, the
  port free), lint, doctor, stories; a child process with the SIGTERM
  handler, SIGTERMed while its launch runs.

## Measurement

- Every level against the scratch store: the rows match the CLI's JSON.
- A launch from the Run level: `all up` in the view; Ctrl+k: `stopping`,
  `torn down · 1 file restored`, the original `.env` back, port 4517
  free, the tag `stopped`; the time from SIGTERM to `down`.
- The SIGTERM'd test process: its launch is down and the `.env` back
  before it exits.
- A scratch Pluck daemon (`PLUCK_HOME`, `PLUCK_ISOLATED=1`) logs `issei:
  found …` and lists Issei last in the root.

## 3.16.0: where a launch runs, and Issei 1.8.0's env policy

Plan `docs/plans/pluck-ply.md` (shared with Kludge). With Ply 2.7.0,
Enter on a launch or a profile asks **Where should this run?**: the Ply
sessions in the project's root, the other live ones, those on disk, a
new session named after the project (or the name typed), or Here in
Pluck. A Ply launch is a new tab (`ply run … --tab --keep -- issei
launch …`, the launch PATH handed on), tracked as a **Running in Ply**
row under Run; `Ctrl+k` there is `ply close-pane` (SIGHUP; Issei puts
the `.env` back), only for a pane Pluck started. Open Issei uses the
same picker. The restore at start needs no change: the pane's issei is
the run's owner and alive (verified live). Below Ply 2.7.0 a launch runs
in the panel, its view saying so.

Issei 1.8.0 (`parse::POLICY`): an app's **Env policy** row under
Projects (`app set … --env-policy … --json`), the policy a launch will
use in its hint, `Ctrl+p` for a one-off `--env-policy`, and the `env`
event's `policy` and `kept` in the run view. Measured on a scratch
store: the shapes and each policy's merged `.env` are in
`pluck-ply.md`. The run view keeps the panel's height and follows its
output (`pluck-ply.md`, decision 11).

## 3.18.0: Issei 2.1.0's venvs

Issei 2.1.0 (its source, `~/source/rust/projectrunner`, read only:
`cli_out.rs`, `launch/venv.rs`, `orchestrator.rs`, `preflight.rs`) runs
each app in the venv it finds from the command's directory up to the
project root, or the one the app's `venv` setting names. All of it is
additive, so nothing reads Issei's version: each new path keys off the
output itself, and an older Issei reads exactly as before.

### Decisions

1. **Pre-flight `info`** (`venv: <path> (found in <dir>)` or `(set)`,
   `, via bin/activate`) is dim, counts as nothing, never offers
   `--force`. Only `warn` counts as a warning, `error` as an error; any
   other level (`debug`, none) is dim like `info`.
2. **The plan's venvs**: `planned`'s apps carry `venv` (an object or
   null): under `starting …`, `venv <path ~> (found in <dir ~> | set)[ ·
   via activate]`; `venv none` for a Python app (one the `python app: no
   venv found` warning named, or one with a venv); nothing for another.
3. **The no-venv warning** shows whole; it is the warnings → `--force`
   path as before.
4. **An import error's `fail` reason** (`… python could not import a
   package …`) is split at `; ` into lines under `fail <app>: service
   exited (code N)`, every word kept; the footer has it on one line.
5. **A venv that is not one** (`venv: <path> (set) is not a venv: …`) is
   a pre-flight error.
6. **`list --json`'s `venv` and `venv_activate`** show read-only in an
   app's Details, with `issei app set <slug> <app> --venv <path>`.
7. `~` for the home dir only in 2.1.0's text.

### Files

- `src/sources/issei/parse.rs`: `NO_VENV`, `IMPORT_HINT`, `Venv`,
  `venv_lines`, `preflight_counts`, `Event::Planned::venvs`, `App`'s
  venv fields.
- `src/sources/issei/launch.rs`: `RunOut::event` (levels, `~`, Python
  apps, the plan's lines), `first_fail`.
- `src/sources/issei/mod.rs`: the run's home dir, the Details hint.
- `src/sources/issei/tests.rs`, `src/sources/testdata/issei-2.1-*`.

### Not verified

- No real Issei 2.1.0 ran: the fixtures are written from its code. The
  wrapped fail lines and the dim lines were not looked at in the panel.
- Launches in Ply use Issei's text output, not `--json`: unchanged.
