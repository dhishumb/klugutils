# Pluck: Issei source (3.12.0)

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
  But it is **not safe to run unasked**: `restore_open_runs` treats every
  run with no `ended_at` as crashed, and the `runs` table records no
  owner. A launch running right now in Issei's TUI or in a terminal is
  such a run, so a restore at daemon start would stop its apps and put
  its `.env` files back under it. So there is no restore at start, only
  a **Restore after a crash** row (decision 9), and the change is asked
  of Issei (below).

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
9. **Restore after a crash** (a Run row, never automatic): `issei restore`
   in a run view, on a second Enter within 3 s, refused while one of
   Pluck's launches runs. Its hint says what it does and that a launch
   running in Issei's TUI or a terminal would be stopped too. The log
   gets its one line (`restored N file(s), stopped M app(s)` / `nothing
   to restore`).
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

### Asked of Issei (projectrunner-8b owns it; not changed here)

- **An owner for a run**: record issei's pid (and its start time) in
  `runs`, and have `restore` skip a run whose owner is alive; and a
  `restore --dry-run --json` that lists what it would do. Then Pluck can
  restore at daemon start as the brief wanted.
- **PATH for launches**: a setting (`launch: path`) or the login shell's
  PATH resolved by Issei, so a parent with launchd's PATH (Pluck) does
  not fail pre-flight with `` `npm` not found ``.
- **A parent that goes away**: a launch whose stdout breaks (EPIPE) or
  whose parent dies could tear down as on SIGHUP, so a SIGKILLed Pluck
  leaves nothing running.
- `env set --json` / `env unset --json` answers (the text line works).

## Files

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
