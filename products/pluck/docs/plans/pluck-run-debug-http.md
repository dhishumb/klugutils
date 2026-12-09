# Pluck 3.24.0 / 3.25.0: a Run menu with one row per project, a Debug tab, HTTP import from a link, auth when sending

## Goal
Run shows 12 rows per project (4 envs × 3 modes), and debugging needs the user to arrange a terminal and an editor by hand. HTTP can't import a collection from a link, and can't change a request's auth for one send. The user's words:
- "i think the run debug menu options could be cleaned up"
- "since debugger usually requres a terminal and an editor for it to be useful. issei starts debugger but how should editors or debuggers be handled"
- "on the http tab can we get a way to import a colletion using swagger link? http://localhost:8000/docs example"
- "when i use a preset token it shows up ans authorization with token on call. what if i want to manually change it to a different type at run time?"

## Design
Every decision below was confirmed with the user on 2026-11-11.

### Part A: Run menu (3.24.0, no dependencies)
1. **One row per project and per profile, in one list.** Projects show "N apps"; profiles show "(profile)". Today's separate Projects and Profiles levels merge.
   - Why: 12 rows per project is the clutter the user asked to clean up.
2. **Keys tied to the row**, as in Browser 3.23.0:
   - Enter runs. It goes to the existing pane picker (`ply::choices_for` / `preselect`), with a new tab or pane, or an existing one, unchanged.
   - Shift+Enter debugs (Part B).
   - Ctrl+t tests.
   - Why: the user liked keys tied to entries in Browser.
3. **Environment on the row.** Left and Right cycle local → dev → qa → prod, shown as a tag, remembered per project or profile in Pluck's config (`run_envs`). A profile starts on its saved env.
   - prod asks to confirm: "Enter again runs on prod · Esc cancels".
   - Why: env is a property of the launch, not a separate row.
4. **Running in Ply** stays its own row, with today's Ctrl+g and go-to.
5. **Footer:** `Enter run   Shift+Enter debug   Ctrl+t test   Left/Right env`.

### Part B: Debug tab (3.25.0, needs Issei 3.0.0, Kludge 8.0.0, Ply with split left and size)
6. **Where it opens.** Shift+Enter opens a NEW tab in a Ply session named `debug`, created if missing.
   - Before starting, `ply ls --json` is checked for a running debug tab for the same project or profile (title `debug: <name>`). If there is one, Pluck focuses it (`ply focus-pane`) instead of starting a second copy, which would fight over the same ports.
   - Why: the user asked for "a debugger session in ply and open a new tab there"; the guard avoids port clashes.
7. **Choosing run or debug per app.** A profile, or a project with several apps, first shows a chooser: each app with `debug` or `run` (Space cycles, Enter starts). Apps with no debugger show `run (no debugger)`.
   - The choice is remembered per project or profile in Pluck's config (`debug_apps`). The first time, every app with an adapter is set to debug.
   - A single-app project skips the chooser.
8. **Launch.** `ply run debug --new --tab --title "debug: <name>" --cwd <root> --json -- issei launch <slug|--profile p> --env <env> --debug-apps <ids> --json`, the ids exactly as `planned.apps[].app`.
   - All debugged → `--mode debug`.
   - HOME and UV_PROJECT_ENVIRONMENT are passed through, as Issei asks.
9. **Kludge on the left.** Pluck reads Issei's JSON events from the Issei pane's output.
   - That needs a channel; see Builder brief §B3. The recommendation is that Issei's events go to a file Pluck tails, and the pane shows text.
   - On each `debug_ready` it collects `{app, cwd, port, adapter}`. When every debugged app is ready, or has a `debug_fail`, it runs `ply run debug --split left --size 65% --at <issei pane> --title "kludge: <name>" -- kludge debug --set <project-or-profile> --app <app>=<cwd>:<port>:<adapter> …`.
   - A `debug_fail` shows in Pluck's status and the tab, and Kludge opens with the apps that are ready.
   - 3.47.0 (an end-to-end rehearsal: "when the flow cannot go on, the owner is told nothing"): while Kludge waits, the footer, the tab's Running in Ply row and the log say for which apps (`waiting for acme-worker (2 of 3 ready)`). After 120 s with nothing new (`QUIET`; output of an app still waited for counts as news), the apps that never reported are named and Kludge opens with the ready ones, or none ready is reported as a failure. A launch that fails (Issei's `fail`, with 4.2.0's optional `tail` of the app's last lines, masked by Issei), ends before its apps are ready, or whose tab goes with nothing said, is said in the footer, on the row (its hint; the lines in its detail) and in the log; with nothing said, the message gives the command to run it in a terminal. A pane named like the tab whose process is a shell (Ply keeps a session's last pane slot) is not a running launch: a new launch starts and that pane is closed.
   - The workspace root is `cwd` (the app's own directory).
   - 3.47.0, the editor route: "kludge is my prime case but vscode should also be supported". debugpy takes one client, so with an editor that is not Kludge, Kludge attaching first makes the editor's attach fail. Once per debug start, before the launch, Pluck asks `issei settings get editor-command --json`. No editor, the call failing, or `kludge` / `kl` (basename) is the Kludge route above, the same calls. Anything else is the editor route (its `editor-args`, `open-editor-on-debug` and `editor-is-a-terminal-app` read then): the same launch, tab, tailing and reporting; where Kludge would open, `issei debug attach-config <slug> --json` (Issei 4.2.0) once per project, then the footer, the row's tag (`running, attach from your editor`) and detail (each app's adapter and `127.0.0.1:<port>`, `run "<own config>" in VS Code` or the configuration to paste; `Ctrl+c` copies those) and the log say where to attach. With open on debug on and a GUI editor, the editor opens at each project's root once, Issei's argv rule (`{root}`, `{files}`, `--wait`/`-w` dropped), detached in the root; a terminal editor is never started (`open nvim yourself; debuggers listening on ...`). An older Issei (no `debug attach-config`) gives the ports from the `debug_ready` events. Config `debug_editor` makes the choice: `kludge` (the default, Issei not asked), `auto` (the rule above) or `editor`.
10. **Inside Kludge** (Kludge 8.0.0's own behaviour, documented in Pluck's Help, not built here):
    - one workspace per app, attached;
    - `<leader> w 1..9` switches workspace;
    - `<leader> d d` turns a debugger off or on;
    - a stop switches to that workspace; `<leader> d g` goes to a second stop;
    - reattaches by itself after a restart.
11. **Gated on versions.** Shift+Enter needs `issei --version` ≥ 3.0.0 (read with the install, once), `kludge --version` ≥ 8.0.0, and Ply's split-left support.
    - Otherwise Shift+Enter says which product needs updating, and runs nothing.
    - Why: older Issei ignores `--debug-apps` as a usage error; older Kludge has no `debug --set`.

### Part C: HTTP (3.24.0, needs Kludge 7.7.0)
12. **Import from a link.** An HTTP row "Import from a link…" (query kind): type or paste a URL, then Enter.
    - It runs `kludge http import <url> --json`. On exit 3 (401 or 403), Pluck asks: the token presets (`kludge http presets --json`, with their expiry), or "Paste a token". The paste field is masked and offers the last token-like clip (a JWT, or a 20+ character token without spaces). Pluck then retries with `--preset P`, or `--token -` with the token on stdin.
    - The result reads "Imported <collection>: N added, N updated, N removed, N kept", and Enter opens the collection.
    - The URL is its own argument; a token is never in argv, never logged, never saved.
    - Before Kludge 7.7.0 the row says "needs Kludge 7.7.0".
13. **Auth row in Edit and send.** The first row of the Ctrl+Shift+Enter form is **Auth**, with Left and Right cycling three choices:
    - As saved: `<type> (preset P, from <from>)`, read from `edit.auth`.
    - Another preset: P, from `http presets`.
    - Paste a token: a masked field, offering the last token-like clip.

    The choice goes into `--edit -` as `{"auth": {"preset": P}}` or `{"auth": {"bearer": T}}`, for one send and never saved. A field still holding `********` is refused before sending.
    - When Auth is set to anything but As saved, a hand edit of the `Authorization` header is pointless (Kludge's auth wins), so that header row dims with "set by Auth".
    - Before Kludge 7.7.0 the Auth row is hidden.

## Files
- Part A: `src/sources/issei/mod.rs` and `src/sources/issei/tests.rs`, `src/app.rs` (keys, footer, prod confirm), `src/config.rs` (`run_envs`, `debug_apps`), `src/settings.rs` if shown there, `src/ply.rs` (unchanged API; tests).
- Part B: `src/sources/issei/mod.rs` (chooser, debug launch, events), a new `src/sources/issei/debug.rs`, `src/ply.rs` (`--split left`, `--size`, `--new --tab`, focus), testdata fixtures for Issei 3.0 events, Ply run JSON and Kludge args.
- Part C: `src/sources/http/mod.rs`, a new `src/sources/http/link.rs`, `src/sources/http/edit.rs`, `src/sources/http/tests.rs`, `src/app.rs`, testdata fixtures for Kludge 7.7 (`import --json`, `show --json` edit.auth, presets).
- CHANGELOG.md, Cargo.toml / Cargo.lock, README.md, docs/USER_GUIDE.md, docs/DEVELOPER.md.

## Tests that must pass
1. Run lists one row per project and per profile; no env × mode rows remain.
2. Enter on a project gives the same `ply run … -- issei launch <slug> --env <env> --mode run` argv as 3.23's `local · run` row, through the pane picker.
3. Ctrl+t gives `--mode test`. Left and Right cycle the env on the row, and it is remembered across a reload of the config.
4. prod needs a second Enter; Esc cancels and runs nothing.
5. Shift+Enter without Issei 3.0 or Kludge 8.0 (or without Ply's split left) says which, and spawns nothing.
6. The chooser's defaults come from adapters; the choice persists per profile; a single-app project skips it.
7. The debug launch argv: `ply run debug --new --tab --title "debug: <name>"`, `--debug-apps` ids exactly as planned, or `--mode debug` when all are debugged.
8. An event stream fixture (spawned → debug_ready × 2 → output → up → all_up) leads to exactly one Kludge spawn, with `--split left --size 65% --at <issei pane>` and the `--app` specs from cwd, port and adapter. A root holding ':' passes through untouched.
9. `debug_fail` for one app: Kludge opens with the others, and the status names the failed app and the reason.
10. A running `debug: <name>` tab in a `ply ls --json` fixture → focus, not a second launch.
11. Import from a link: the URL is its own argument; exit 3 → the prompt; a preset retry argv; a pasted-token retry passes the token on stdin only (assert it is in no argv and not in pluck.log); the result line from the `--json` fixture.
12. Auth row: the three choices produce exactly `{}` / `{"auth":{"preset":"P"}}` / `{"auth":{"bearer":"T"}}` merged with the other edits. `********` is refused before spawning. Hidden before Kludge 7.7.
13. The token-like clip suggestion picks a JWT and ignores ordinary text; secrets are masked in the field and footer.
14. Every existing test still passes; Windows check clean.

## Measurement
- Rows: Run's top fits the 8-row panel with up to 7 projects and profiles; check the count with the user's real `issei list --json` (read-only).
- Keys: run a project = Enter (1 key, down from 3 or more); debug a profile = Shift+Enter, Enter (2 keys).
- Time from Shift+Enter to Kludge attached is measured on the real stack once Issei 3.0 and Kludge 8.0 are installed: report spawn → debug_ready → Kludge start. Keep everything else quiet: no other launches, no `kg index` running.
- No process per keypress or cursor move: count spawns in tests (the fake CLIs' call logs).

## Builder brief
Pluck repo: /Users/vgupta/source/rust/clippro/pluck (Rust, egui). Current release 3.23.0 (ace167a). Read this plan's Goal, Design, Files and Tests first. Build in two steps, reporting after each. Do NOT commit, tag, push or install.

**Step 1 (3.24.0): Parts A and C.** Bump to 3.24.0 and add a CHANGELOG entry.
- Part A (Run menu): see Design 1–5. Reuse the existing launch, pane-picker and Running in Ply code. Read `src/sources/issei/mod.rs` around `ENVS`, `MODES` and `Item::Launch`. Shift+Enter in step 1 only says "Debug comes in the next release" and runs nothing.
- Part C (HTTP): see Design 12–13. Kludge 7.7.0's contract, final unless Kludge messages otherwise:
  - `kludge http import <url> [--preset <PREFIX> | --token -] [--profile <p>] [--json]`. Exit 0 ok, 1 failure, 2 usage, 3 = 401/403 with one stderr line. `--json` is `{"collection","source","definition","created","requests","added","updated","removed","kept","paths":[…]}`. Swagger 2.0 is exit 1 with a line.
  - `kludge http send <path> -i --json --edit -`: stdin JSON gains `"auth": {"preset": "P"}` or `{"bearer": "T"}`. An empty value, both keys, or `********` is exit 2.
  - `kludge http show <path> --json` `edit.auth`: `{"type": none|bearer|basic|api_key|oauth2|digest|ntlm|awsv4, "preset": P|null, "from": "request"|"folder <path>"|"collection <name>", "token": "********"|null}`.
  - `kludge http presets --json`: read Kludge's help (`kludge http --help`, read-only) for its shape. If it isn't documented, use the text form's fields (PREFIX, grant, host, expiry).
  - Gate on `kludge --version` ≥ 7.7.0, read once with the install.
  - Fixtures under src/sources/testdata/ named `kludge-7.7-spec-*.json`, each with a `_fixture` note that it follows the contract, not a live read.

**Step 2 also covers Issei 3.0's other changes:**
- `issei story prep` is removed. On a story row, replace it with "Branch in Kludge's Git tab": take the repo roots from `issei story show <key> --json`. With one root, run `ply run` (pane picker) `--cwd <root> -- kludge --tab g`; with several, ask which first. Gate it on issei ≥ 3.0; before 3.0, keep prep.
- Profiles with `"default": true` (generated per app) are left out of the Run list.
- The event channel is `issei launch … --events <0600 path>`, JSON lines to the file, text on the terminal. B3 is settled: use that.
- launch.json names change from `pr: ` to `issei: `; match on `debug_ready.config`, never a prefix.

**Ply 3.5.0's contract** (tagged and installed, protocol 23):
- `--split right|down|left|up`; left and up put the new pane before `--at`.
- `--size N%` (1–99, needs --split).
- `--tab --tiling manual|master`: the debug tab MUST be created with `--tiling manual`, or dwm tiling ignores where splits go.
- The sequence:
  1. `ply run debug --new --tab --tiling manual --title "debug: <name>" --json -- issei launch …` returns `{"session","pane","tab"}`.
  2. `ply run debug --split left --size 65% --at <pane> --at-title "debug: <name>" --title "kludge: <name>" --json -- kludge debug …`.
  3. Optionally, `ply run debug --split down --at <pane> --json -- $SHELL`.
- `--new` creates `debug` when missing, and the command is the session's only tab.
- Finding the tab: in `ply ls --json`, session == "debug" and a pane whose `name` (not `title`) == "debug: <name>". Re-read ids from ls, never cache them (they restart on a cold plyd). Focus with `ply focus-pane <id> --session debug --title "debug: <name>"`.
- Gate on Ply ≥ 3.5.0.

**Step 2 (3.25.0): Part B.** Issei 3.0.0's contract (proposed, not built):
- `issei launch … --debug-apps a,b`: ids as `planned.apps[].app`, bare in one project or `slug/app` across projects. Exit 2 when unknown, or when combined with `--mode debug|test`.
- `--debug-wait`.
- `planned.apps[]` gains `mode` and `adapter`.
- `{"type":"debug_ready","app","adapter","port"|null,"pid","root","cwd","launch_json","config"}`.
- `{"type":"debug_fail","app","adapter","port","reason"}`.
- Order: spawned → debug_ready → output… → up → all_up. Start Kludge on debug_ready, not all_up.

Kludge 8.0.0: `kludge debug --set <name> [--app <app>=<root>:<port>:<adapter>]...`. Adapter is debugpy or node; the spec is parsed from the right, so a root may contain ':'. Exit 0, 1, or 2.

B3, the event channel: the Issei pane must show readable text to the user, while Pluck needs the JSON events. Pick the simplest sound way and justify it. For example:
- (a) wrap it as `issei launch … --json | tee <0600 temp file> | <a formatter>`, or
- (b) run issei as text in the pane, and have Pluck poll `ply`'s pane output, or
- (c) ask Issei for an `--events <path>` file alongside text output.

If (c) is best, stop and tell me; I'll ask Issei's session. Never put secrets in the file. Remove it when the tab closes.

Rules:
- Match the surrounding code: comment density, naming, the module docs quoting the user's words.
- Spell keys out ("Shift+Enter").
- Gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `./scripts/audit.sh`, `cargo check --target x86_64-pc-windows-gnu`. Run ignored tests by name only; never set PLUCK_LIVE_REAL_TOOLS.
- Use fake CLIs only (the existing fake runner patterns); never run real issei, kludge, ply or ermine against the user's state, and never a bare `ply`.
- Scratch-only: any daemon test uses a scratch HOME plus isolated XDG_RUNTIME_DIR and PLY_STATE_DIR, with a drop guard. At the end run `ps -axo pid,command | grep '[p]lyd'`; only the user's `plyd --adopt ~/.ply/run/handoff` may remain. Report any other by pid; don't kill it.
- Never touch the real Keychain `db-key`. Never edit the other products' repos.
- Delete `target/` when done.

Report per step:
- rows and keys as they read;
- argv for each path;
- the files touched (exact paths);
- the test count and gate results;
- the plyd check;
- what you could not verify by eye.
