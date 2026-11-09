# Pluck: where a run goes, through Ply (3.16.0)

## Goal

"when i do a run or debug session in issei where will it open? right now
it opens inside pluck which is not really feasible since logs might not
fit well. can we somehow tie it to plyterm and give user a prompt to
choose where the run session should run? typically there will be a ply
terminal [for] that workspace so user can choose where the
output/run/debug session will go. if not they can start a session. this
can also be extended for edits using kludge. like which window of ply to
open the editor in… all the pieces are great individually. this is just
tying them together." (the user, 2026-11-05). Also: expose Issei 1.8.0's
env policy, and, for "the issei window is feeling a little too large",
make Pluck's run view compact.

Ply 2.7.0 (protocol 17) grew what this needs: `ply ls --json`, `ply run`
and `ply close-pane`. Issei 1.8.0 grew env policies. Pluck becomes
3.16.0.

## Facts measured (2026-11-05, scratch daemons and a scratch store)

Every Ply call ran against scratch daemons (`XDG_RUNTIME_DIR`,
`PLY_STATE_DIR` and `HOME` under `$TMPDIR`), always with `--no-window`;
every Issei call against a scratch store (`ISSEI_HOME`, `HOME`) holding
one fake Node project, `demo`, with fake values.

### Ply 2.7.0

- `ply --version`: `ply 2.7.0`.
- `ply ls --json`: `[{"last_used":0,"live":true,"name":"proj","tabs":
  [{"active":false,"index":0,"name":"1","panes":[{"cwd":"/private/var/
  folders/…/proj","focused":false,"id":0,"idle":true,"index":1,"name":"",
  "process":"zsh","title":""}]}, …],"windows_open":0}]`. `cwd` is the
  realpath (`/private/var/…` for `$TMPDIR`). A `ply run --title T` pane
  has `name` `T`; a `--keep` pane whose command ended has `process`
  `ply`; a `/bin/sh -c` command shows as `bash`. `tabs[].index` is from
  0 (the tab bar's name is it plus one).
- **On disk.** A copy of a state dir served by a second scratch daemon
  lists the session `live: false`, `process` `""`, `idle` false, with
  the saved pane ids (the held `quick` pane kept id 2). `ply run` into
  it, without `--new`, brings it back and adds the tab.
- **The daemon's start-up line is on stdout.** The first `ply ls --json`
  against a runtime dir with no daemon printed `… INFO ply::client:
  spawning daemon cmd_path="…/plyd"` (ANSI-coloured) on stdout, then the
  JSON (`ply-ls-spawning.txt`).
- **Plain `ply ls`** marks every live session `*`, with or without a
  window (`* demo` with `windows_open: 0`). 3.8.0's `terminal::reap`
  read `*` as "a window shows it".
- `ply run <s> --tab --cwd <d> --title <t> [--keep] --no-window --json
  -- <cmd…>`: `{"pane":1,"session":"proj","tab":1}`, exit 0, in 20–40
  ms. `--tab --new` works on a session that exists (a new tab) and on one
  that does not (the session, its shell as tab 1, the command as tab 2).
  Errors exit 1 before any tab is made: `Error: run: no such session:
  proj`, `Error: run: no such directory: …`, `Error: no-such-cmd-zz:
  command not found`.
- **A pane's environment** is the daemon's, plus the caller's PATH: a
  pane of a plyd started with a scratch `HOME` and `ISSEI_HOME` saw both
  (names checked, never values).
- `ply close-pane <id>`: exit 0 at once; the pane and its tab go, and
  later tabs' indexes shift down. `Error: no such pane: 99`, exit 1.

### Issei 1.8.0

- `list --json`: each app gains `"env_policy": null` (inherits) or
  `"issei-wins"`, and `"env_policy_effective": "replace"`.
- `app set demo demo-api --env-policy project-wins --json`:
  `{"app":"demo-api","env_policy":"project-wins","env_policy_effective":
  "project-wins","project":"demo"}`; `inherit` gives `"env_policy":
  null` and the setting's. Plain: `demo/demo-api: env policy issei-wins`.
  A bad policy exits 2 (`issei: --env-policy bogus: one of replace,
  issei-wins, project-wins, inherit`); an unknown app or project exits 1
  (`issei: no app `nope` in `demo``, `issei: no project `nope``).
- `launch --env-policy bogus`: clap's `invalid value`, exit 2.
- `launch --json`'s env event: `{"app":"demo-api","backed_up":true,
  "kept":3,"policy":"project-wins","type":"env"}`; `replace` says
  `"kept":0`. Plain: `issei: demo-api: .env written (original backed
  up), issei-wins: 0 of its keys kept`.
- Each policy, live, the `.env` while running and after: `replace` held
  Issei's keys only; `issei-wins` kept the project's own `PROJECT_ONLY`
  line with Issei's `FAKE_MODE`; `project-wins` kept the project's
  `FAKE_MODE` and filled its blank `FAKE_TOKEN` from Issei. After each
  launch the file was the original, byte for byte. (`issei add` seeds
  Issei's own values from a project's existing `.env`, so a key the
  project has can be Issei's too: the live test removes it first.)

### The run view

Measured headlessly with egui's own fonts: a detail's 12 pt monospace
is 14 pt a row and 85 columns at the default 640 pt width, 17 lines in
the 240 pt list band (11 pt: 13 pt, 93 columns). The font was not the
problem. A run view always took all of `panel_rows` (`list_len` is
`usize::MAX` for any detail), whatever level it was opened from; it
opened at its top and never followed the output, so a launch's log ran
off below the panel; and its `running · …` line scrolled away with it.

## Design

### Shape

```text
Issei › Run › demo-shop                        Enter on a launch
  Where should this run?                       (Ply 2.7.0)
    demo · tab 1 · ~/src/demo-shop/api · idle    sessions in the root
    notes                                        other live, by last use
    old                                          on disk
    New Ply session demo-shop in ~/src/demo-shop  or the name typed
    Here in Pluck                                the run view
Issei › Run
  demo-shop · local · run   in Ply demo · tab 2 · pane 7   running 3 m
  …                                            Ctrl+k: ply close-pane
```

Kludge's Open Kludge and a code hit's `Ctrl+Enter` (a search's, an
answer's source) get the same level, without Here in Pluck, the
sessions in the hit's root first.

### Decisions

1. **One picker, in `ply.rs`.** `choices` builds the rows from `ply ls
   --json` (sessions inside the realpath'd root, by the pane to name it
   by: an idle shell, else the focused one, else the first; then the
   other live ones by `last_used`; then on disk; then a new unique
   session; then Here), `typed_choice` the row for a typed name,
   `preselect` the remembered row. Each source builds its own rows
   (`Item::Place { of, place }`) and loads the level on its ply runner.
2. **Never type into an existing pane.** With 2.7.0 every run is `ply
   run <s> --tab [--new] --cwd <root> --title <t> [--keep] --json --
   <argv…>`. `ply send` stays only for an older Ply.
3. **Issei's launch in Ply** is `issei launch <project> --env <e> --mode
   <m> [--env-policy <p>]` (human output, never `--json`) with `--keep`,
   titled `<project> · <env> · <mode>` (a profile: `<name> · <env> ·
   profile`), from the project's root (home when it is not on this
   machine), PATH set to the launch PATH (`launch::launch_path`; Issei's
   own `launch_path` setting still wins for the apps). Kludge's is the
   argv it had (`kludge [<file>:<line>]`), titled `kludge · <file>:<line>`,
   without `--keep` and without a PATH.
4. **The place is remembered** in config `run_places`: `issei:<slug>`,
   `issei-profile:<name>`, `issei:open`, `kludge:<root>` (`kludge:` for
   Open Kludge) → `ply:<session>` or `here`. A new session is that
   session next time; one that is gone highlights the new-session row.
   The panel takes the row once the level has loaded
   (`Source::take_preselect`), so `Enter` twice runs it there.
5. **Prod asks twice** on the place (`Armed`), as it does in the panel.
6. **Pluck tracks only what it started**: `PlyRun` (pane, session,
   title, started), drawn first under Run; `ply ls --json` every 2 s
   while the panel shows Issei says running, held (`process` `ply`) or
   ended (no such pane in a live session with that title). `Ctrl+k`
   lists first and runs `ply close-pane <id>` only when that pane, in a
   live session, has the title Pluck gave it: never a pane of anyone
   else's, never one in an on-disk session (its ids are remapped).
   Ply's SIGHUP makes Issei tear down and put each `.env` back. Pluck
   never signals the issei in the pane (Ply's child), and quitting
   Pluck leaves it running.
7. **The restore at start is unchanged.** The issei in the pane is the
   run's owner and alive, so Issei's dry run skips it. Verified live.
8. **Below 2.7.0, or without `ply`**: an Issei launch runs in the panel
   as before, its view's first line `Ply 2.7.0 or later runs this in a
   Ply tab`; the Open … levels type into a session as before, with that
   line under the sessions. Enter on a launch opens the picker while the
   version is not known yet; it then offers Here in Pluck only.
9. **`--no-window`** is passed when `PLUCK_ISOLATED=1` or
   `PLUCK_PLY_NO_WINDOW=1`: a window opened from a scratch Pluck would be
   `open -na Plyterm`, which attaches to the user's own daemon.
10. **Env policy (Issei 1.8.0).** An app is a group of Details and Env
    policy (four rows, the app's own tagged `current`; `app set …
    --json`, the answer put into `projects`); a launch's hint names the
    policy it will use (`mixed` when the project's apps differ);
    `Ctrl+p` cycles a one-off `--env-policy` for the next launch; the
    run view's env line says `, project-wins, 3 keys kept`.
11. **The run view** keeps the panel's height when it opened (at least
    5 rows, at most `panel_rows`), draws its output at 11 pt, follows
    the tail until scrolled up (`Up`, `PageUp`, `Home`, the wheel) and
    again on `End` or at the bottom, and keeps its state line above the
    output. It follows by setting last frame's bottom offset, never
    `f32::MAX` (egui lays the content out at the offset before it
    clamps it, so that frame would be blank).
12. **`reap` reads `ls --json`** (`windows_open`) when Ply answers it,
    since plain `ls`'s `*` no longer means a window.

Story prep stays in the panel: it is a short command that ends by itself
with a few lines.

## Files

- `src/ply.rs` (new): the contract, the picker's rows, `start`,
  `close`, `pane_state`, `Probe`; its tests and `FakePly`.
- `src/sources/issei/inply.rs` (new): `PlyRun`.
- `src/sources/issei/mod.rs`: `Item::Places`/`Place`/`AppDetails`/
  `AppPolicy`/`PolicyPick`, `Op::Pick`/`RunIn`/`RunTyped`/`SetPolicy`,
  `RunIn`, the picker, the Ply rows, env policy; `parse.rs`: `POLICY`,
  `App` policy fields, `AppPolicy`, the env event's `policy`/`kept`;
  `launch.rs`: `Run::note`.
- `src/sources/kludge/mod.rs`, `parse.rs`: `Item::Hit::root`,
  `Item::Sessions::root`, `Item::Place`, `Op::Pick { argv, root }`,
  `Op::RunIn`/`RunTyped`, the picker.
- `src/sources/cli.rs`: `Runner::run_env`; `src/command.rs`: `run_env`.
- `src/sources/mod.rs`: `Source::take_preselect`.
- `src/app.rs`: the ops, `Ctrl+k`/`Ctrl+p` on Issei rows, the
  preselect, the compact run view (`detail_run`, `detail_follow`,
  `detail_rows`, `detail_max`, `RUN_MIN_ROWS`, `RUN_MONO`, `Home`/`End`).
- `src/config.rs`: `run_places`. `src/terminal.rs`: `reap`.
- Fixtures: `ply-ls.json`, `ply-ls-spawning.txt`, `ply-run.json`,
  `ply-run-no-session.txt`, `issei-list-1.8.json`, `issei-app-set.json`,
  `issei-app-set-inherit.json`, `issei-launch-policy.jsonl`.

## Tests

- `ply::tests`: the listing past the start-up line, the picker's order
  and labels, the remembered and typed rows, `run_args`, `pane_state`
  (live, id and title only), `start` passing PATH, `close` touching only
  a pane it finds.
- `issei::tests`: a launch asks where and runs in a new tab of the
  project's session (args, PATH, remembered place, the Running in Ply
  row, `Ctrl+k`'s `close-pane`, nothing closed for another row); Here
  in Pluck; prod twice and a typed name; below 2.7.0; Open Issei; env
  policy set, shown, one-off and gated.
- `kludge::tests`: Open Kludge and a hit's picker, a typed name, the
  remembered root.
- `app::tests`: the run view's rows, follow, `Home`/`End`; a launch
  picked and run in Ply through the panel with `Enter` twice.
- `terminal::tests`: `reap` on 2.7.0's `windows_open`.
- Live, `#[ignore]`:
  `ply_live_scratch_launch_in_a_tab_each_policy_and_close_pane`
  (`docs/DEVELOPER.md`, Testing).

## Measurement (2026-11-05)

`ply run demo (a new session) in 30 ms: pane 5 tab 2`; two more
launches into a new tab of it (21–25 ms); each policy's merged `.env`
as above while running; the restore at start beside the first:
`Nothing { left: 0 }`; `ply close-pane` 14–16 ms, the `.env` back byte
for byte 55–60 ms after it; the row `ended · ran 0.7 s` on the next
poll. Kludge's picker opened `/bin/echo <file>:1` in a new tab of
`demo` (22 ms).

## Not verified

- A real Plyterm window: every live run used `--no-window`, so raising
  and opening windows is Ply's and was not watched.
- A held tab (`--keep`) of a launch that ended by itself, live: its
  shape (`process` `ply`) was measured with a quick command, and its
  rows only with that fixture.
- The `kludge` TUI in a Ply tab (`/bin/echo` stood in for it; Kludge's
  own store and server were never touched).
- The panel by eye (no keys were sent to any panel).

## Asks

- **Ply (plyterm):** send the daemon's start-up log line to stderr, not
  stdout (it lands before `ls --json`'s JSON); say what plain `ls`'s
  `*` means now (every live session has it); a `close-pane` that names
  the session and title it expects (`close-pane <id> --session S
  --title T`) would close the gap between `ls` and `close-pane`. All
  three answered in Ply 2.8.0 (3.16.1, below).
- **Issei (projectrunner-8b):** none needed; `launch`'s plain `kept`
  line reads oddly for `issei-wins` when Issei holds every key (`0 of
  its keys kept`), though it is right.
- **Kludge:** none.

## 3.16.1: Ply 2.8.0

Ply 2.8.0 (protocol 18, the plyterm-2f session) answered the asks
above. Measured 2026-11-05 on scratch daemons (`XDG_RUNTIME_DIR`,
`PLY_STATE_DIR`, `HOME` and `ZDOTDIR` under `$TMPDIR`, `PLY_NO_RC=1`,
`--no-window`):

- `ply ls --json` that spawned its daemon: stdout only the JSON; the
  `spawning daemon` line on stderr. `sessions` keeps its skip for 2.7.0.
- `ply close-pane 1 --session nope --title "demo · local · run"`: exit
  1, `Error: pane 1 is in session demo, not nope`; `--title other`:
  exit 1, `Error: pane 1 is named "demo · local · run", not "other"`;
  nothing closed either time. `--title` matches `ls --json`'s `name`.
- Plain `ls`: `* demo` (live, no window). The `  (1 window)` / `  (N
  windows)` suffix is from Ply's source (`run_ls`); no window was
  opened to see it.
- `ply daemon stop`: with a live pane, exit 1, `Error: running shells
  would end: demo (1 pane); --force to stop anyway`; `--force`, exit 0
  in 64 ms, the socket gone; again, `plyd isn't running (<path>)`,
  exit 0.

### Decisions

1. **A checked close.** `ply::CHECKS` (2.8.0). `close` keeps its `ls`
   check, then sends `close_args(session, pane, title, checked)`:
   `--session` and `--title` from 2.8.0. `checked` is the probe's
   version (`Probe::version`), asked first when the probe has aged
   out. A refusal (`mismatch`: `pane N is in session …, not …` or `is
   named "…", not "…"`) says `<title>: that tab is no longer Pluck's
   launch; nothing closed`; below 2.8.0 the bare id, as in 3.16.0.
2. **The label is `name`.** Checked: `pane_state` compares `Pane::name`
   (what `ply run --title` set); `Pane` does not read `title`. A test
   swaps the two in the fixture and finds the pane gone.
3. **Plain `ls`'s suffix.** `parse_ply_sessions` cuts `  (N windows)`
   from the name (`windows_suffix`), which `type_into` and
   `open_plyterm`'s polling also need, and reads it as "a window shows
   it" once any line has one; without one anywhere, `*` (older Ply).
   `reap` still reads `windows_open` first; its plain fallback deletes
   nothing it is not sure of.
4. **Scratch daemons are stopped.** `ply::tests::ScratchPly`, made
   before a live test's first `ply` call, runs `ply daemon stop
   --force` on drop (pass or fail) under exactly the scratch
   `XDG_RUNTIME_DIR`, `PLY_STATE_DIR` and `HOME`, after checking that
   they and the socket are under the scratch dir (`PLUCK_LIVE_SCRATCH`,
   under `$TMPDIR`); otherwise it refuses and runs nothing. Never a
   signal.

### Files

- `src/ply.rs`: `CHECKS`, `close_args`, `mismatch`, `close`'s
  `checked`, `Probe::version`; tests: `FakePly::close_err`,
  `ScratchPly` and its test, the checked close, the `name` check.
- `src/sources/issei/mod.rs`: `stop_ply` passes `checked`.
- `src/sources/issei/tests.rs`: `with_fake_ply`, the 2.8.0 `Ctrl+k`
  test, `LivePly` (records calls, `twist`s a flag), the live test's
  guard and mismatches.
- `src/terminal.rs`: `windows_suffix`, `parse_ply_sessions`; tests.

### Measurement (2026-11-05, Ply 2.8.0, Issei 1.8.0)

The live test on a scratch daemon and store: `ply run demo (a new
session) in 28 ms: pane 1 tab 2`; then, past Pluck's `ls`, a
`close-pane` naming session `not-this-one` (exit 1 in 7 ms) and one
naming title `someone else's` (14 ms): each said `demo · local · run:
that tab is no longer Pluck's launch; nothing closed`, and the pane
still ran with its `.env` merged; each `Ctrl+k` sent `close-pane <id>
--session demo --title "demo · local · run"` (7–23 ms over two runs),
the `.env` back byte for byte 57–116 ms later; three policies as with 2.7.0;
Kludge's picker opened `/bin/echo` in a new tab (30 ms). The guard
said `stopped`; `ps` listed no plyd beyond those there before. A failing
run (a scratch daemon left with a live `sleep` pane, then the test made
to fail at its first check) printed the panic, then `scratch plyd
(…/run/ply/sock): stopped`: the socket and the pane were gone.

### Not verified

- The `(N windows)` suffix from a real Ply: read from Ply's source and
  tested with a fake `ply`; no window was opened.
- A real mismatch (a pane that changed hands between `ls` and
  `close-pane`): stood in for by changing the flag Pluck sends.

### Asks

- **Ply:** none needed. (`ply daemon stop --help` is a usage error,
  exit 1, rather than help; harmless.)

## 3.17.4: a new pane in the window already open

An Issei launch sent from Pluck opened a second Ply window: the picker
highlighted a session with no window open, and `ply run` opens one for
it. The user: "it should be opening a new pane or attaching to a pane
already there". Ply 3.0.4 (its session's answer) confirmed `ply run <s>
--split right|down` splits the session's focused pane, inside its tab,
and is refused when the focused pane is floating; `ls --json`'s
`windows_open` is reliable. `--split` shipped with `run` itself (Ply
2.7.0's changelog), so `RUNS` gates it; there is no separate version.

### Decisions

1. **The windows open come first.** `choices`: the live sessions with
   `windows_open > 0`, most recently used first, each twice:
   `<session> · new pane here` (`Place::Split`, `--split right`) and
   `<session> · new tab`. A session with a pane in the project says
   `in the project (tab N, <dir>)` in its hint. Then, as in 3.16.0, the
   project's live sessions (now only those with no window), the other
   live sessions, on disk, new, and Here. Every choice that will open a
   window (no window open, on disk, a new session, a typed one) says
   `opens a new window` in its hint (`ply::OPENS_WINDOW`).
2. **The default lands in the window open.** `preselect`: the
   remembered place when its session still has a window open (or it is
   Here); else the first open window's new pane; only with no window
   open anywhere the 3.16.0 rule (the kept one if listed, a new session
   when it is gone). `Choice::window_open` carries it.
3. **A refused split goes to a tab.** `start`: a `--split` run that
   Ply refuses (exit non-zero: nothing started) is tried once more as
   `--tab` on the same session, logged as `ply run <s> refused a new
   pane (<what Ply said>); trying a new tab of <s>`. A timeout is not
   retried (it may have started). Ply's exact words for a floating
   pane are not pinned, so any refusal of a split counts.
4. **Its own key.** `Place::Split(s)` is kept in `run_places` as
   `ply-pane:<s>`; `ply:<s>` (a tab, 3.16.0) and `here` read as they
   always did.

Not done: going to the pane already running a launch (`ply
focus-pane`), which Ply does not have yet.

### Files

- `src/ply.rs`: `Place::Split`, `Choice::window_open`, `OPENS_WINDOW`,
  `choices`, `preselect`, `typed_choice`, `run_args`, `start` and
  `start_once`; tests: the order and hints, preselect (kept with and
  without a window, gone, no window anywhere), the keys, the split's
  arguments, the refused split (`FakePly::split_err`).
- `src/sources/issei/tests.rs`, `src/sources/kludge/tests.rs`,
  `src/app.rs`: the pickers' rows and defaults in the new order.

### Not verified

- A real Ply refusing a split from a floating pane: stood in for by
  `FakePly::split_err`. Its words are not matched, so any refusal
  falls back to a tab.
- No window was opened: every test runs on `FakePly`.

## 3.18.0: a new pane next to where the project runs (Ply 3.3.0)

"can it look for where the project is running or maybe ask the session
where i want to open the pane not just the current one" (the user,
2026-11-09).

### Facts (Ply 3.3.0's source, `~/source/rust/plyterm`, read only)

- `ply run <session> --split right|down --at <pane id> [--at-title T]
  [--cwd DIR] [--title T] [--keep] [--new] [--no-window] [--json] --
  <cmd…>`: `--at` takes `7` or `pane#7`; `--at-title` is checked
  against the target's `name` in `ls --json`. It splits beside that
  pane in whichever tab holds it; that tab becomes active, the new pane
  takes the focus, the windows are raised (one opens unless
  `--no-window`). `--json` prints `{"session","pane","tab"}`, `tab` the
  target's, from 0.
- Usage errors exit 2 (`--at needs --split right|down`, `--at takes a
  pane id, not X`). Refusals exit 1, `Error: run: <reason>`, nothing
  created: `no such pane: 7`, `pane 7 is in session work, not main`,
  `pane 7 is named "", not "build"`, `pane 7 is floating; split a tiled
  pane`, `pane 7 changed; try again` (`mux.rs`, `check_split_target`,
  `run_in`).
- `ls --json` lists floating panes with the tiled ones, unmarked
  (`Window::all_panes()`; `ls_json` prints `id, index, cwd, process,
  idle, title, name, focused`). `name` is a `--title` or a `rename
  pane` label alike.

### Decisions

1. **`SPLIT_AT` = 3.3.0**, read into `Listed::split_at` by
   `list_noted`. Below it the picker is 3.17.4's, unchanged.
2. **The order** (`choices_for`): Go to the running one (Issei, when it
   applies); one row per live pane inside the project (realpath'd),
   sessions with a window open first, then by last use, tab and pane:
   `new pane next to <session> · tab N · <cwd ~> · <idle|process|busy>`
   (`Place::SplitAt`); every `<session> · new pane here`; every
   `<session> · new tab`; then the rest as in 3.17.4. Pluck's own
   `pluck-*` sessions and on-disk ones are left out.
3. **`--at-title` only for a pane Pluck named** (`pluck_named`: an Issei
   launch's or profile's `a · b · c`, `issei`, `kludge`, `kludge · x`).
4. **The default** (`preselect`) is the first project pane in a window
   that is open; never a second window while one is open. A remembered
   place keys the session (`ply-at:<session>`; 3.17.4's `ply-pane:<s>`
   too), never a pane id, which changes: when that session has a
   project pane row, it is highlighted.
5. **Refusals** (`start_noted`): `changed` → `ls --json` again and, the
   same pane (id, and name with `--at-title`) still there, once more;
   gone, changed twice, floating or `no such pane` → a new tab of that
   session, said in the footer (`(pane 7 is floating, so a new tab)`);
   any other refusal is Ply's words, nothing else tried. A refused
   3.17.4 "new pane here" now says so too.
6. **`Pane::floating`** is read (`#[serde(default)]`) for a Ply that
   adds it; floating panes are then left out.

### Files

- `src/ply.rs`: `SPLIT_AT`, `Place::SplitAt`, `Listed::split_at`,
  `choices_for`, `pluck_named`, `preselect`, `run_args`,
  `start_noted`/`Went`; tests with `FakePly::at_errs`.
- `src/sources/issei/{mod,tests}.rs`, `src/sources/kludge/{mod,tests}.rs`:
  the pickers call `choices_for` and `start_noted`.
- `src/sources/testdata/ply-3.3-ls.json`.

### Not verified

- No real Ply ran: everything is on `FakePly`; the fixture is written
  from Ply's source shape, not captured. A real floating pane, a real
  `changed`, window raising, and the panel by eye were not seen.

### Asks

- Ply: `"floating": bool` per pane in `ls --json`, so a floating pane is
  never offered.
