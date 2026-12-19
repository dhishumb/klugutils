# Changelog

## [Unreleased]

## [3.56.1] — 2026-12-19

### Fixed

- **Nothing is held for more than a day.** "We should not be holding
  on for things more than a day" (the user). Pluck runs for weeks with
  the panel hidden, and what it kept for convenience only went when a
  source was next opened, or never:
  - Kludge's, HTTP's and Issei's trees kept a node for every row of
    every listing, search answer and run row ever made (each open a
    minute after the last listed its levels again). Nodes nothing
    reaches now go when the source opens and once an hour; a freed row's
    id is never given to another row.
  - Once an hour, also while the panel is hidden (no frame is drawn):
    finished runs go a day after they started, and 32 at most are kept
    per source, the oldest going first; a run still running or shown
    stays. A source not used for a day lets go of its levels, details,
    query answers, DB pages and S3 listings (Kludge, HTTP, Issei), its
    list, git states and diffs (Folders), its trees, previews and
    searches (Repos; a tree also a day after it loaded) and its listing
    (Artifactory). GitHub answers past their 10 minutes go too.
  - A profile's or a project's env values go 5 minutes after the panel
    hid (they listed in clear text) and list again when shown.
  - What the panel shows, the open detail, and a view tucked away are
    never swept. Clipboard history, pins, notes and secrets are not
    touched. No new setting: the bounds are fixed.

### Tests

- `sweep::tests`, `kludge::keep::tests`, Issei's
  `reloads_leave_the_issei_arena_at_a_fixed_size`,
  `an_issei_sweep_keeps_what_is_held_and_releases_the_rest` and
  `issei_values_are_forgotten_and_listed_again`, Repos'
  `repos_trees_and_targets_go_a_day_on_unless_held`, the panel's
  `the_sweep_keeps_what_shows_and_never_touches_the_users_content`, and
  two scenarios (`scenarios::keep`): the hourly sweep frees old
  listings with the rows, highlight and Enter unchanged; a tucked view
  survives a day, a hidden panel lets go and lists again.

## [3.56.0] — 2026-12-18

Proposed as 3.56.0 (a feature). Needs Kludge 8.21.0 and Issei 7.4.0 for
the new part; with older ones nothing changes.

### Added

- **Python and Rust together in a Debug.** A Python app that loads a
  Rust extension (pyo3 / maturin; Issei 7.4.0 finds it, or `issei app set
  <project> <app> --native-debug on`) is debugged on both sides through
  Kludge 8.21.0: debugpy for the Python, lldb-dap on the same process for
  the Rust. In Projects › Run:
  - the row ends with `· debug python + rust`, and the debug chooser tags
    the app `debug python + rust`;
  - one dim line under the row says what the Rust side still needs, in
    Kludge's words, for example `rust debugging: lldb-dap will be
    installed on first debug (brew install lldb)` or ``rust debugging is
    off: run `sudo DevToolsSecurity -enable` once …``. Nothing when it is
    ready. Pluck asks `kludge debug --native-check --json` once per run,
    on a thread, 10 s at most; it only reads and installs nothing. A
    failed check or a missing Kludge gives no line and changes nothing
    else;
  - `Shift+Enter`'s footer repeats the line after `starting in Ply…`.
- **An older Kludge or Issei** leaves the row as it was, and
  `Shift+Enter`'s footer names the version needed: `… · Kludge 8.21.0
  debugs the Rust side too (this is 8.20.1)` or `… · the Rust side needs
  Issei 7.4.0 (this is 7.3.0)`.
- **The VS Code route** is unchanged. For such an app the attach details
  also name the compound Issei writes to launch.json: `Python and Rust
  together: run "issei: api python + rust (local)" in VS Code`.
- **An app's detail** has a `rust` line (`crate shop_core (symbols yes,
  by venv)`).
- **The two-pane route attaches the Rust side too.** With Kludge 8.21.0,
  the `kludge debug --set` route (and its relaunch) passes `--native
  <app>=<crate>` for each crate Issei names, so the row's `python + rust`
  holds there as well; an older Kludge never gets the flag.
- **The line follows the editor that will debug.** When VS Code (or
  Cursor, VSCodium, Windsurf) is Issei's editor and the debug goes
  through it (`debug_editor` not `kludge`), the line names CodeLLDB
  instead of lldb-dap - ``rust debugging in VS Code: install the CodeLLDB
  extension (vadimcn.vscode-lldb), then start `issei: <app> python +
  rust` in Run and Debug`` - and says nothing once the extension's folder
  is in the editor's extensions (one folder read; nothing is run).
  Another editor gets no line.
- **A line that is not `ready` is asked again** each time Projects is
  opened, on the same thread and cap, at most once every 30 s: install
  lldb-dap or enable developer mode, open Projects again, and the line
  goes without restarting Pluck.

### Tests

- `native::tests` and `native_tests` (the parse, the row, the chooser,
  the line for every state, the version gate, the footer, a real
  stand-in `kludge` process on each exit code and a timeout), and two
  scenarios (`scenarios::native`): the row and the line with the real
  issei, and an older Kludge that keeps the row and is never asked.
  The way and CodeLLDB line, the re-ask, and the `--native` argv on the
  `--set` route and its relaunch (with and without a new enough Kludge)
  each have a test.

## [3.55.1] — 2026-12-18

### Fixed

- **A make target's Ply tab (`Shift+Enter`) pressed right after
  Projects opened** went to the session `issei` as an unnamed tab (`1`),
  not to the Ply window you were in as `make - <project>: <target>`.
  Pluck had not yet read `ply --version` and placed the tab as for an
  unknown Ply. It now reads the version first, as going to a running
  tab and `Ctrl+k` already did. Run, Test and Sync tabs go the same way.

### Tests

- **End-to-end scenarios** (`docs/TESTING.md`). The real panel, headless,
  driven by keys and read back as text, against the real Ply, Issei and
  git in a scratch folder (23 scenarios): make in the panel's run view,
  `Ctrl+k` stopping its whole process group and `Shift+Enter` giving it
  a Ply tab; Run, Test and Debug tabs in the window focused last, never
  touching other sessions, going back to your tab when they close;
  Kludge's one Debug tab, its `--stop`, the fallback for an older
  Kludge, and session `issei` with no window; Folders against real
  repositories (stage, commit, push, branch, stash, a pull request
  through a stand-in `gh` with the title as one argument, a hung git, a
  remote that wants a login); and the basics (filter and Enter, `Esc`
  one level at a time, every entry at two sizes, the help knowing every
  key a footer shows, secrets masked and never in a child's arguments).
  Five more run the `pluck` CLI as a process (and on Linux the daemon
  with no display). Every bug the user reports now gets one that fails
  before its fix.

## [3.55.0] — 2026-12-18

### Added

- **Folders** (Code › Folders, jump key `l`, or type `git`): the folders
  your Ply tabs are in, one row per repository (panes in one repository
  are one row; a worktree is its own), the folders outside git after,
  each with its branch and state (staged, changed, untracked, ahead and
  behind, stashes) read in the background (a slow or broken repository
  shows `…` or its error on its own row). `Ctrl+g` goes to its tab,
  `Ctrl+Shift+e` opens Kludge there, `Ctrl+c` copies its path.
- A repository's view: stage or unstage a file (`Enter`; its diff in the
  preview pane), stage or unstage everything (`Ctrl+a`, `Ctrl+u`), commit
  with a message (`Ctrl+Enter`; with nothing staged, "Stage everything and
  commit"), push (the first push sets the upstream), pull (fast-forward
  only), fetch, branches (switch, or a new one from HEAD), stashes (stash
  with untracked files, apply, pop, drop after a second press), and the
  branch's pull request through `gh` (open it, or create it with a title
  and text prefilled from its commits, pushing the branch first). Each
  runs in the run view with its output and exit; `Ctrl+k` stops it.
- Nothing Folders runs can force, reset, discard, delete a branch,
  amend, rebase or skip hooks, and nothing can ask: prompts are off, the
  credential helpers are reset so the Keychain is never read (SSH keys
  and gh's login only), gpg signs only with a key gpg-agent has
  unlocked, and an X.509 or custom SSH signer is not run. A remote that wants a login fails at once and says to run it
  once in a terminal.

## [3.54.0] — 2026-12-16

### Changed

- **A Debug, Run, Test, Sync or make tab opens in the Ply window you
  were in.** Until now every tab Pluck opened went to the Ply session
  `issei`. With no window on that session, Ply opened a new window for
  it, away from the one you were working in.
  - **Where it goes now.** With Ply 3.29.0, Pluck reads which window had
    the keyboard last (`ply ls --json`'s `focused_at`). The tab opens as
    a new tab in that window's session, and Ply focuses it there.
  - **What it never touches.** Pluck's own terminals (`pluck-…`) and the
    old `debug` session are never picked. Nothing of yours is moved.
  - **No Ply window open.** The tab goes to `issei` as before.
  - **Closing the tab.** When the tab closes (its run ends and you close
    it, `Ctrl+k`, or Kludge stops), Ply 3.29.0 takes the window back to
    the tab you were on, not to the one beside it.
  - **Everything later finds the tab in whichever session it is in.**
    This covers going to a running one, `Ctrl+k`, closing leftovers, a
    Kludge pane kept for the next Debug, and the one-tab check and its
    fallback. Pluck looks the tab up by its pane, not by session.
  - **With an older Ply.** Tabs stay in `issei`, and the footer says why
    (`Ply 3.29.0 opens it in the Ply window you were in (this is
    3.28.1); session issei until then`).
  - **Where the row says the tab goes.** `Ctrl+o` on a Sync or make row
    now says `tab <name> (the Ply window you were in, else session
    issei)`.

## [3.53.0] — 2026-12-14

### Changed

- **With Kludge 8.19.1, a Debug is one tab with Kludge alone in it.**
  Until now a Debug opened Issei's logs and then split Kludge beside
  them, two panes that Pluck kept in step by reading Issei's events.
  Kludge 8.19.1 can start the apps itself (`kludge debug --project`),
  attach to them, show their output and stop them (`--stop`).
  - **The call.** On the Kludge route, Pluck now makes one call: `ply
    run issei --new --tab --cwd <root> --title "debug - <name>"
    --tab-title "debug - <name>" --json -- kludge debug --project <slug>
    [--env e] [--apps a,b] [--debug-apps a,b] [--env-policy p]` (or
    `--profile <name>`). Every option `issei launch` would have had is
    passed to Kludge. The Issei Pluck uses is first on the pane's PATH,
    so Kludge starts the same one, and a `UV_PROJECT_ENVIRONMENT` Pluck
    sets is handed to Kludge, which passes it on to Issei. There is no
    split, no `--keep`, and no events file.
  - **A launch left running is stopped first.** If Kludge still runs the
    apps of that project or profile with no tab (you detached with
    `<leader> d l` and closed the tab), Pluck stops them with `kludge
    debug --project <slug> [--env e] --stop` before it opens the new
    tab, so the new launch does not clash with the old one's ports. The
    footer says so. Nothing running is the usual answer and says
    nothing.
  - **Debug again** while it runs goes to that tab and starts nothing.
  - **The row** says `in Kludge 3 m`.
  - **`Ctrl+k` stops the apps through Kludge:** `kludge debug
    --project <slug> [--env e] --stop` (or `--profile <name>`), with the
    env the launch got. Kludge gives Issei one SIGTERM and waits until
    every app is down and each `.env` is put back. Kludge's tab then
    goes; if it is still open 10 s later, Pluck closes it. The footer
    says what happened:
    - `debug - <name>: <Kludge's line>; Kludge's tab closed` (or
      `…; Kludge's tab was still open, so Pluck closed it`);
    - `debug - <name>: Kludge has nothing running for it (its apps are
      not running); …`. Within the launch's first 5 s Pluck asks again
      once, after 3 s, because Kludge starts Issei only a moment after
      the tab opens;
    - `debug - <name>: not stopped: <Kludge's line>` when Kludge is
      still stopping after 30 s, Issei ended without saying the apps
      were down, or the server is another version. The tab is then left
      open.
  - **Closing the tab stops the apps too.** With Kludge 8.19.1 a closed
    pane is not a detach.
  - **Old layouts are cleaned up.** A two-pane layout left from an
    earlier Debug of that name is closed once the new tab is open.
  - **The two-pane flow still runs, unchanged,** when:
    - Kludge is older than 8.19.1 or Issei older than 5.0.0 (8.19.0
      has `kludge debug --project` but no `--stop`, and closing its pane
      left the apps running);
    - the launch has an option `kludge debug` has no flag for;
    - `kludge debug` exits as soon as it starts.

    The footer says which, and in the last case gives the command to run
    in a terminal to see why.

  Terminal editors, VS Code, Run, make and sync are unchanged.

*Upgrading:* nothing to run. The one tab needs Kludge 8.19.1 and Issei
5.0.0. Until both are installed, Debug works as in 3.52.0.

## [3.52.1] — 2026-12-14

### Fixed

- **Linux: Pluck no longer stays dead when the session starts X after login.** On a machine that logs in on a console and starts X afterwards (xinit, or a display manager that never starts `graphical-session.target`), systemd started `pluck daemon` before there was a `DISPLAY`. It panicked in the clipboard watcher, the event loop failed, and it exited with status 0. `Restart=on-failure` does not restart a clean exit, so Pluck stayed down for the whole session: no hotkeys, no clipboard history, and nothing said so. Now the daemon checks for a display before it starts the clipboard watcher. Started by the unit with no display, it logs one line ("no display yet (…); waiting for the session's DISPLAY") and waits. It looks every 1, 2, 3, 4, then 5 s (never longer) at the user manager's environment (`systemctl --user show-environment`). Once the session has imported `DISPLAY` and the X server answers on it, it logs one more line and starts again in place with that `DISPLAY` and `XAUTHORITY`. It never gives up and logs nothing more while it waits, however long you stay at the console. A `pluck daemon` run by hand with no display says so in one line and exits with status 75. An event loop that fails for any other reason now exits 1, so systemd restarts it within the unit's start limit.
- **`pluck status`, `pluck daemon status` and `pluck doctor` say why the daemon is not up** (Linux), using the last run's own line from `pluck.log`: `why: no display yet (…)`, `event loop failed: …`, or the panic.

*Upgrading:* nothing to run. The systemd unit is unchanged, so it is not rewritten. After the update, a Pluck waiting at the console comes up by itself once X imports `DISPLAY`. macOS is unchanged.

## [3.52.0] — 2026-12-14

### Changed

- **Make targets run in Pluck's own panel.** Your words: "on pluck when i run make commands seem like they spin up a new terminal session. they should be done on plucks own ui". `Enter` on a `make <target>` row opened a new Ply tab for it. Now it runs here in the panel, in a run view like a launch's: the first line says what runs and where, then make's output as it comes (stderr dim), and at the end `exit 0 · 4.1 s` (or `exit 2 · …`, `stopped · …`); the footer says `make - <project>: <target>: done · …`, or for a failure the exit and make's own last line. No Ply is needed and none is asked. It is make itself with the target as its one argument (no shell), in the project's root, with the launch PATH. Its stdin is closed and it has no terminal, so a target that asks for input reads end-of-file at once and never hangs; the view says so. `Enter` while it runs shows its view, never a second copy; `Ctrl+k` sends one SIGTERM to make and every recipe it started (make runs in a process group of its own), never a kill, and quitting Pluck's daemon stops it the same way. The output stays once it ends (`Ctrl+o` on the row) until you run the target again.
- **Debug is one tab with two panes again.** Your words: "the debug launches two tabs one for kl and one for terminal where logs are running. they should be panes". 3.50.0 gave Kludge (or a terminal editor) a tab of its own after "the ply window is launched as split. which is kind of annoying". Now a Debug opens one new tab, `debug - <name>`, with Kludge on the left (65%) and Issei's logs on the right: `ply run issei --new --tab --tiling manual … -- issei launch …`, then `ply run issei --split left --size 65% --at <Issei's pane> --at-title "debug - <name>" … -- kludge debug …`. Pluck splits only that tab, the one it just opened, at the pane Ply named in its answer, and Ply checks the name; never a tab you work in. `--tiling manual` keeps the split as made whatever your `[layout] tiling` is. If Ply refuses the split (the pane floated, changed or is gone), Kludge opens in a tab of its own as in 3.50.0 and the footer says so and why. A Debug again keeps the Kludge pane with its files and breakpoints: the ended Issei pane is closed and the new Issei opens right of Kludge (35%) in the same tab, so the layout is the same every time. A Kludge or editor pane closed by hand while the run goes on comes back left of Issei. A Kludge or editor pane left in a tab of its own by 3.50.0 or 3.51.0 is closed at the next Debug of its target and a new one opens beside Issei.

### Added

- **`Shift+Enter` on a make row runs it in a Ply tab**, 3.50.0's way: session `issei`, tab `make - <project>: <target>`, its pane kept so the output stays, for a target that wants a terminal or input. `Enter` (or `Shift+Enter`) while it runs there goes to it. The row's keys say which is which (`Enter make test here`, `Shift+Enter in a Ply tab`). Without Ply, `Shift+Enter` gives the command to type, and `Enter` still runs it in the panel.

*Upgrading:* nothing to run. Debug needs no newer Ply than before (3.5.0 has `--split left`, `--size`, `--at`, `--at-title` and `--tiling`). No new setting.

## [3.51.0] — 2026-12-11

### Changed

- **The footer is one line, and says where the rest is.** Your words: "finding keybind for something we have developed has been a royal pain ... grouped help which is never more than a line". Every view's footer is now one line that never wraps: the view's most-used keys first, as many whole ones as fit the panel's width, then `Ctrl+/ keys`. When some do not fit, the line ends `... Ctrl+/ keys`, and `Ctrl+/` opens the help on this view's keys, every one of them there. No key is ever cut in half: the line is measured in the panel's own font, so a narrow panel shows fewer keys, never part of one. `Ctrl+/ help` no longer sits among a view's keys; the tail is it. The tuck hint keeps its corner when there is room (the gap is now exactly what is measured, so it no longer cut the last letters of the keys beside it at 300 points).
- **The help drills down from a topic.** Your words: "the idea is to drill down from topic … i think kludge does it well with drill downs". `Ctrl+/` opens on **Here: <the view you are in>** with its keys, and the topics are listed with how many keys each has: a column on the left, or one line (`‹ Here: Clipboard  8 ›   1/24`) when the panel is narrower than 520 points. `Left` / `Right` (and `Tab` / `Shift+Tab`) go to the previous or next topic and wrap around; `Up` / `Down`, `PageUp` / `PageDown`, `Home` / `End` move in its keys; a topic or a row can be clicked. Typing searches every topic at once, each hit with its topic beside it; `Esc` clears what you typed, then closes. Same layout as every klugutils product (`klug_help::HelpNav`). The topics: Type, Shared, Main menu, Clipboard, Notes, Note editor, Passwords (Yoink), Browser (Ermine), Repos, Code, data and HTTP (Kludge), Projects (Issei), Containers, Artifacts (Artifactory), Windows (Tatami), Processes, Apps, Keys (every product), pluck menu, A source's levels, Reading a detail, JSON and code, Import curl form, Edit and send, This help, Anywhere (Settings › Hotkeys).
- **The note editor's keys sheet** footer reads `Esc close the keys  Ctrl+/ close` (was `Ctrl+/ or Esc close the keys`, with the help key after it).

### Added

- **Keys: every product's keys in one search.** Your words: "the help needs to run across everything", and "i think i have come back with assumptions that things dont exist when they are there and i just cant find the needed help text". System › **Keys** (jump key `y`; **Show Keys** in Settings › Hotkeys, off until you set one): type what you want to do and get the keys of every installed klugutils product that do it, `ply · Panes · Ctrl+b %` with what it does beside it. `Enter` copies the keys. With nothing typed it drills down: the products (each with its count), a product's topics, a topic's keys. Pluck's own keys are read in-process; Ply, Kludge, Issei, Tatami, Ermine and Yoink are asked `<product> keys --json` (the shared list, schema 1), found the way Pluck finds them (`$PATH`, `~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin`). Ermine is asked through `ermine`, which answers `keys` without starting the browser (`ermine-cli keys` would go to a running Ermine). **Only a product new enough is given `keys`:** an older one may take it for something else (an Ermine before 3.15.0 opens it as a page, a Tatami before 3.1.0 shows its help on screen, a Kludge before 8.16.0 runs a search that writes to its store), so each is first asked `--version`, which every product answers with no window and no side effect, and `keys --json` runs only from ply 3.25.0, kludge 8.16.0, issei 7.2.0, tatami 3.1.0, ermine 3.15.0 and yoink 2.4.0 on. An older one, or one whose version does not read as `X.Y.Z` or whose `--version` fails, is listed once as `ermine: no key list (update it — needs 3.15.0)`. Each answer, the version with the keys, is kept, keyed by the binary's path, modification time and size (and those of the program a launcher script runs: `~/.local/bin/ermine` runs the app's binary, so a new Ermine.app is noticed): a new build is asked again when Keys opens (and every 5 s while it shows), `Ctrl+r` asks them all again. Each call has 2 s on a worker thread and is killed after that; one that is not installed is listed once as `<product>: no key list (not installed)`, one new enough whose `keys` fails, hangs or prints something else as `<product>: no key list (update it)`, and none holds the others back.
- **`pluck keys [--json|--tsv] [words]`** prints the panel's keys: the help's picture, the shared JSON (`{"schema":1,"product":"pluck","keys":[{"keys","what","topic","section"}]}`), or tab-separated. Words narrow them as typing does in the help; nothing matching exits 1. Reads only the settings; no daemon needed.

### Fixed

- **Keys the footer or the handlers had and the help did not** (a test now checks every footer against the help, and every key a handler takes against it, both ways):
  - the note editor's find bar: `Enter` / `Shift+Enter` next / previous, `Alt+Enter` replace all, `Tab` / `Shift+Tab` find ↔ replace;
  - JSON and code: `Ctrl++` unfolds all as `Ctrl+=` does; `Shift+PageUp` / `PageDown` / `Home` / `End` select lines as `Shift+Up` / `Down` do;
  - `Shift+Space` starts the jump keys as `Space` does; `Ctrl+Shift+/` opens the help as `Ctrl+/` does (a layout whose `/` needs Shift);
  - Apps: `Enter` starts the app; `pluck menu`: `Enter` picks the line.
- **The User Guide's key tables are the help's.** The hand-kept tables (which had drifted from the panel) are replaced by one generated from the same table, topic by topic, and a test fails when they differ.

*Upgrading:* nothing to run. Other products list their keys in Keys from the versions above; until then each says `no key list (update it — needs X.Y.Z)`.

## [3.50.0] — 2026-12-11

### Changed

- **Debug never splits the Ply window.** Your words: "when using pluck to debug (i did not try run) the ply window is launched as split. which is kind of annoying". Debug opened Kludge with `ply run issei --split left --size 65% --at <Issei's pane>`, so every debug tab was split in two, and a Debug again split Issei in beside a kept Kludge pane (`--split right --size 35%`) or beside its ended pane. Now no Ply call from Pluck splits anything: every tab of the session `issei` holds one pane, full size. Issei's output is in `debug - <name>`, Kludge in its own tab `kludge - <name>` (a terminal editor in `editor - <name>`). A Debug again opens a new `debug - <name>` tab, closes the ended one once it is open, keeps the Kludge pane with its files and breakpoints, tells it the new run and brings its tab forward. A Debug of a target that runs goes to its Kludge (or editor) tab. A Kludge or editor pane you closed by hand while the run goes on comes back in its own tab.
- **Run, Test and Sync never split either.** After a run ended, `Enter` put the new run into its tab beside the ended pane (`--split right --at <pane>`) until that pane closed. Now the new run opens a new tab and the ended pane is closed once it is open.
- **Where the session is missing.** As before, the first `ply run issei --new` makes the session `issei` when it is not there, and Ply opens a window for it; with the session there and no window open, Ply opens one.
- **The tuck key is shown.** Your words: "no ctrl shift h is ok. its just not mentioned anywhere". In Repos you wanted to get back to the terminal and tried `Ctrl+h`, because nothing on screen named the tuck key. Every view now shows `Ctrl+Shift+h tuck away` in the footer's right corner, or in the header's right corner when the view's own keys fill the footer, so they are never pushed out. The Help (`Ctrl+/`) lists it second among the shared keys, "in every view", and Settings › Hotkeys shows it (read-only: it is fixed). Run views no longer list it among their keys, since the corner has it. The key itself is unchanged and works in every view and mode (now tested across all of them); there is no plain `Ctrl+h`, which stays the note editor's find and replace.

### Added

- **Make targets.** Your words: "many use make files with commands; those make files should be in the root. maybe the move is to show make commands there and launch them through pluck and use output in a window there." A project with a `Makefile` (or `makefile`, `GNUmakefile`) in its root lists its targets under it in **All projects**, after its apps: `make test`, its hint the target's `## description`, else `from Makefile` (Issei 7.1.0 reads them; `issei list --json`, each project's `make`). `Enter` runs `make <target>` in the project's root, in the session `issei`, tab `make - <project>: <target>`, its pane kept when make ends so the output stays on screen (`ply run issei --new --tab --cwd <root> --title "make - <project>: <target>" --tab-title … --keep --json -- make <target>`). It works like Run: `Enter` while it runs goes to it, `Enter` after it ended opens a new tab and closes the ended one, `Ctrl+k` stops it, `Ctrl+g` goes to its tab, `Ctrl+o` shows the command, and the row's tag says `running 2 m`, then `ended · its tab is held`. A target whose name is not a plain word (`-n`, `a;b`) gets no row; the name is one argument, never a shell line. Pluck and Issei write nothing in the project.
- **No Sync rows where a Makefile is.** A project with a root Makefile has no Sync dependencies rows: its make targets say how it installs. Issei still reports the commands.

*Upgrading:* nothing to run. Make targets need Issei 7.1.0 (an older Issei: no make rows, the Sync rows as before); tab names need Ply 3.23.0.

## [3.49.0] — 2026-12-10

### Changed

- **Run works like Debug.** Your words: "the screenshot on its own is from run. that is just so convoluted that it makes no sense to me. maybe we just follow what debug does." `Enter` on a Run row asked *Where should this run?* (a list of panes, windows and sessions), then listed the launch in its own **Running in Ply** row above the projects, and a pre-flight warning needed `Ctrl+Enter`. Now, with Ply, `Enter` runs it in the one Ply session `issei`, in its own tab `run - <name>` (`ply run issei --new --tab --cwd <root> --title "run - <name>" --tab-title "run - <name>" --keep --json -- issei launch <name> --env <env> --mode run --force`), with no question first. The env is the one on the row, as before (`Left` / `Right`; prod asks twice). Its pane stays when the run ends, the last lines on screen. `Enter` again while its tab runs it goes there and starts nothing (`run - shop: running already; went to its tab (Ply issei · tab 2) · Ctrl+k stops it`); after the run ended, the new run goes into the same tab and the ended pane is closed, so dead panes never pile up. `Ctrl+t` is the same with `test - <name>`. The row's tag says what its tab does (`local · run: running 3 m`); `Ctrl+k` on the row stops it, `Ctrl+g` goes to it, `Ctrl+o` shows its details. Without Ply a launch runs in the panel as before. The place picker stays for Branch in Kludge's Git tab and Open project runner.
- **Debug is in the same session.** Debug tabs move from the Ply session `debug` to `issei` and are named `debug - <name>` (were `debug: <name>`, `debug: profile <name>`). A profile named like one of your projects is `<name> (profile)` in every tab title (and its Kludge set is `<name>--profile-`), so the two never share a tab. Debug of a project whose `run - <name>` tab runs it is refused by Issei (the same program twice), and its pane says why. A Debug tab started by an earlier Pluck in the `debug` session is not found: stop it there by hand.
- **No list of past runs.** The **Running in Ply** rows, and the debug runs among them, are gone: the Run row itself says what its tab does.
- **A pre-flight warning never stops a launch.** Every launch from Pluck passes `--force`, and Issei 6.1.0 stops only on errors and never on the app's own values (a blank value, a secret with no value, a certificate path that is not there go to the app, which says what it misses). `Ctrl+Enter` is no longer offered for warnings.

### Added

- **Sync dependencies.** Your words: "we can give options likes dependency updates. most node, rust, go or python have a file that can do syncs." Run has a **Sync dependencies** group (Issei 6.1.0) with one row per app Issei names a command for, from the files in its folder (`uv sync`, `poetry install`, a venv's `pip install -r requirements.txt`, `pnpm` / `yarn` / `npm install`, `cargo fetch`, `go mod download`). An app Issei finds nothing for has no row. The hint shows the exact command and the file it comes from (`uv sync · from backend/pyproject.toml`), `Ctrl+o` the command, the folder and the tab. `Enter` runs exactly that in the session `issei`, tab `sync - <project>/<app>`, its pane kept so you can read the output (`ply run issei --new --tab --cwd <app folder> --title "sync - <project>/<app>" --tab-title … --keep --json -- uv sync`); `Enter` while it runs goes to it, `Ctrl+k` stops it. Issei runs and writes nothing for it.

*Upgrading:* nothing to run. Sync dependencies needs Issei 6.1.0; tab names need Ply 3.23.0 (older: `Tab N`).

## v3.48.0 — 2026-12-09

### Fixed

- **Debug says why, and keeps saying it.** On a work project with one web app and a `.vscode/launch.json` configuration debugging that same server, Shift+Enter on the Issei Run row left a Ply tab with only Kludge in it, two tabs `[waiting]` and `attaching again when it listens`, and nothing on screen saying why: Issei had exited (both "apps" ran the same server, the second died on the port) and its pane went with its reason. Now Issei's pane runs under Ply's `--keep`, so its last lines, the reason last, stay on screen; Kludge 8.15.0 is told, app by app, that an app ended and why (`kludge debug --set <name> --ended <app> --reason -`, the reason on stdin, never in argv), so its tab stops waiting; at the end of the launch every other app Kludge attached to is told the launch ended, naming what failed. The footer, the row and the log say it as before. The next Debug of that project closes the old tab whole (the kept pane and the Kludge beside it) once its new tab is open.
- **One Kludge pane per debug set.** A headless rehearsal of the whole chain (Pluck, Ply, Issei, Kludge) found that stopping a debug launch and debugging the project again left two Kludge panes on one set: stopping closes only Issei's pane, so its Kludge stayed alone in its tab, and the next Debug, which closed a Kludge only beside a leftover Issei pane, opened a second one. Now, with Kludge 8.15.0, the next Debug reuses the Kludge pane it finds (`kludge: <name>`, running Kludge, with no launch beside it): the ended run's kept Issei pane, if any, is closed, the new Issei pane opens in that tab right of Kludge (`ply run debug --split right --size 35% --at <kludge pane> --at-title "kludge: <name>" ... --keep`), and once the apps are ready Kludge is told the new run (`kludge debug --set <name> --relaunch --app ... [--entry ...]`, a control call of at most 5 s, no pane), so its open files and breakpoints stay. If no session holds the set any more (exit 1), that Kludge pane is closed and a new one opens beside Issei as before. With no Kludge pane to reuse, a session left holding the set (its pane closed by hand) is ended first (`kludge debug --set <name> --close`) before the new pane opens. A Kludge pane of the set that is no one's (one not running Kludge, or any with an older Kludge, which is never reused) is closed once the new tab is open, before Kludge opens again. When Kludge's running server is from another version (exit 3 to any of `--relaunch`, `--close`, `--ended`), the footer and log show Kludge's own line once (`debug: acme: kludge: the running server is 8.14.0 and this is 8.15.0; run: kludge server restart`) and no Kludge pane opens. Debug of a launch that runs still goes to it.
- **A Kludge that exits at once is said.** Kludge's pane closes when Kludge exits, so a Kludge that failed on start took its message with it. Pluck now watches the Kludge pane it opened for 10 s: if it is gone, the footer and log say `debug: acme: kludge exited at once (its pane closed 2 s after it opened); to see why, run in a terminal: cd <root> && <kludge> debug --set acme`, and the launch runs on.
- **One tab number, a short path.** The `running in Ply` and `kludge: ... attached` footers of one run could name different tabs: the first was Ply's answer before the old tab closed, which shifts the tabs after it. Ply's list is read again after a close, so every footer names the tab where the run is now. A footer naming why a launch failed cuts a long path to its last two parts (`no venv at …/api/.venv`); the row's hint, its detail and the log keep the whole text.
- **One program is debugged once.** Issei 6.0.0 keeps a launch.json configuration that debugs an app's program as that app's debug setup. A list that still holds both (a store not folded yet) no longer starts the server twice: Debug of the project keeps the first, leaves the other out of the launch (`issei launch <project> --apps <kept> ...`) and says so (`debug: adapt: debug-server-py runs the same program as adaptcli; debugging it once, debug-server-py left out (Issei 6 keeps one app per program)`). Two debuggable apps are one program when they start the same file, or sit in one folder and run the same command or module or use the same port in the row's env. A profile holding both is not started: `debug: <profile>: not started: ... take one out of the profile in Issei`.

- **A Debug lands in one place, named for what it debugs.** Your rule: with Kludge or any terminal editor, everything goes in the one Ply session `debug`, one tab per thing debugged, named after the project or profile, the editor left and Issei's output right; Debug again uses that tab. With VS Code or another windowed editor, the editor opens in its own window and the tab holds Issei's output alone. Three things differed. First, Ply's tab bar showed `Tab 1`, `Tab 2`: only the panes were named. With Ply 3.23.0 the tab is named too (`--tab-title "debug: shop"`). Second, a project and a profile of the same name shared one tab and one Kludge set, so debugging one went to the other's tab. A profile's tab is now `debug: profile <name>` (Kludge set `profile-<name>`). Third, a run that had ended in its tab, with no Kludge pane to keep beside it, got a new tab while the old one closed. The new launch now goes into that tab (`ply run debug --split right --at <kept pane>`), and only the old pane closes. A terminal editor (`nvim`, `hx`) used to get no pane, only `open nvim yourself`. It now opens where Kludge would, left of Issei at the project's root, and the next Debug keeps it as Kludge's pane is kept. Whether an editor is a terminal app comes from Issei's *editor is a terminal app* setting, as before.
- **A terminal editor is one unless you say otherwise.** Issei 6.0.0's *editor is a terminal app* setting now has three states: yes, no, and not set. When it is not set, Pluck decides from the editor's name, as Issei does: `nvim`, `vim`, `hx`, `kak`, `emacs -nw` and other terminal editors open in the debug tab; `code`, `cursor`, `zed` and other windowed editors open their own window. With an older Issei, which cannot tell "no" from "not set", yes is kept and anything else is decided by the name. Before, an unset setting counted as no, so `nvim` was started with no terminal to draw in.
- **A pane closed by hand comes back.** If you closed the Kludge or editor pane of a debug launch that is still running, Debug only went to Issei's pane and the left side stayed empty. Now Debug puts the pane back left of Issei (65 %) and focuses it. Kludge comes back with `kludge debug --set <name> --join` (Kludge 8.15.0), which attaches to the set's session as it is, debuggers and breakpoints included. A terminal editor reopens at the project's root. If the new pane exits at once, the footer says so and gives the command to run in a terminal. An older Kludge cannot join a session: the footer says to use `kludge --list` and `kludge --attach <id>`.
- **A launch that never reached its debugger tells the kept Kludge pane.** When Debug reused the Kludge pane from the last run but the new launch was refused at pre-flight (a port in use, no venv) or failed before any debugger listened, Kludge still showed the last run as if it were current. Now each debugged app is told it ended (`kludge debug --set <name> --ended <app> --reason -`), with the app's own reason or the launch's.
- **A new debug tab is said, and its number agrees.** When a stop closed the last pane of a debug tab, the next Debug's tab is added at the end of the `debug` session. The footer now says `opened a new debug tab for <name>` once. With Kludge 8.14 the `running in Ply` and `kludge: ... attached` footers could still name different tabs, because Ply had not finished closing an old tab when Pluck read the list. A tab left with only panes being closed now counts as gone.

### Added

- **Run and Debug use your project's own environments.** Issei 6.0.0 lists each project's envs in its order (`envs`: `local`, `dit`, `xq1`, `prod` for a gitops project). Left and Right on a Run row cycle those, and Run and Debug launch with the name shown (`issei launch adapt --env xq1`); a profile saved on `xq1` starts there and cycles the envs its projects share. `xq1` could not be reached before, and `qa` (which such a project does not have) failed. With an older Issei the row cycles `local → dev → qa → prod` as before.
- **Kludge opens the file you debug.** When Issei 6.0.0 says which file a debugged app starts in (`debug_ready`'s `entry`), Kludge 8.15.0 is given it (`--entry <app>=<file>`) and opens it. An older Kludge gets the same arguments as before.

*Upgrading:* nothing to run. The new parts need Issei 6.0.0 (envs, entry) and Kludge 8.15.0 (entry, `--ended`, `--relaunch`, `--close`, `--join`) and Ply 3.23.0 (a named tab); with older ones Debug works as in 3.47.0, plus the kept pane, the twin guard and an old Kludge pane closed before a new one opens.

## v3.47.0 — 2026-12-08

### Fixed

- **Debug says why it could not go on.** An end-to-end rehearsal of Shift+Enter on a Run row found that when the debug flow stopped, Pluck said nothing: a launch Issei refused opened a Ply tab that vanished, with `its tab is gone` in the log only, and the events file, which held the context, was deleted. Now, when the flow ends without Kludge opening, the footer, the debug tab's row under Running in Ply and the log say why. Issei's `fail` reads `debug: acme: the launch failed: acme-worker: <Issei's reason>`; the row turns `failed` with the reason as its hint, and when Issei (4.2.0) sends the app's last output lines with it (`tail`, masked by Issei), Enter on the row shows them under `Its last lines, as Issei sent them (secrets masked):` and the footer adds `(its last 12 lines: Enter on its row under Running in Ply)`. An older Issei that sends no `tail` gets the reason alone. A launch that ends, or whose tab goes, without saying anything reads `debug: acme: the launch ended without saying why; run it in a terminal: cd <root> && <the issei launch command>` (`ended before api reported ready, without saying why` when it had planned its apps). No debugger listening reads `Kludge not opened: no debugger is listening (<app>: <reason>; ...)`, and the row says `running, Kludge not opened`. The events file is read to the end before it is removed.
- **Debug no longer waits in silence.** A profile whose first app never reported kept Pluck waiting, without a word, for up to 12 hours. While it waits, the footer, the row's tag and the log say for what: `debug: acme: waiting for acme-worker (2 of 3 ready)`. After two minutes with nothing new from Issei (a cold `uv run` making its venv takes 30 to 90 s; output from an app still waited for counts as news, output from ready apps does not), Pluck stops waiting: `debug: acme: stopped waiting: acme-worker never reported in 120 s`, and Kludge opens with the apps that are ready (the row then says `Kludge without acme-worker (never reported)`), or, none ready, `Kludge not opened: no debugger is listening (acme-worker: never reported in 120 s; ...)`. Before Issei has planned any app, two minutes of silence is said once, `debug: acme: nothing from Issei in 120 s; look at its tab` (a question in its pane, a slow pre-flight), and Pluck keeps listening. 12 hours stays only the bound for a launch that is making progress.
- **A shell left in the debug tab's place is no longer taken for a running launch.** When Issei ends in the `debug` session's only pane, Ply keeps that pane with a shell in it under the tab's name, and the next Debug of that project said `running already; going to it` and went to the shell. Only a pane whose process is not a shell (by Ply's own rule) counts as running now: a new launch starts in a new tab, and the left-over pane is then closed through Ply (`close-pane`, checked by session and name), so one tab is left. A launch really running is still gone to.
- **No stray shell tab when Ply brings the debug session back.** A rehearsal with real binaries found a second case: when the `debug` session's last pane closes, Ply saves the session rather than keeping a shell in it, Pluck's look before the launch saw nothing (a saved session is not live), and `ply run debug --new --tab` revived it, its first tab a fresh shell under `debug: <name>` and the launch in a second tab; the stray shell went only at the next Debug. Now, once the new tab is open, Pluck reads Ply's list again and closes every other pane of that name with no launch in it (a shell or idle; never the pane just opened, a pane of another name, or one whose process Ply cannot name), through the same checked `close-pane`. This one step also covers the shell left in a live session, so either way one `debug: <name>` tab is left, the launch.
- **Several apps failing are all named.** When two apps failed in one launch (two apps with no venv), the footer and the row's hint named only the last. Now one failure reads as before, and several read `debug: acme: 2 apps failed: acme-api: <reason>; api-vscode: <reason>`, each app named and each reason's first line cut to 48 characters at a word; `Enter` on the row shows every app's whole reason and its last lines, app by app, under `2 failures, app by app, with the last lines Issei sent (secrets masked):`.

### Added

- **Debug with VS Code (or any editor that is not Kludge).** "kludge is my prime case but vscode should also be supported." A debugger takes one client, and Debug always opened Kludge beside Issei, so VS Code's attach then failed ("already being debugged"). Before each launch Pluck now asks Issei which editor is yours (`issei settings get editor-command --json`, one call) and takes one of two routes. **Kludge**, exactly as before (the same Ply calls): no editor set, the call failing (an older Issei), or the editor being Kludge (`kludge` or `kl`, at any path). **Your editor**, anything else: the same launch, tab, waiting and failure messages, but no Kludge. Once the apps are ready Pluck asks Issei 4.2.0 for each project's attach configurations (`issei debug attach-config <project> --json`, once per project) and says where to attach: the footer reads `debug: acme: 2 debuggers listening; attach from VS Code (details: Enter on its row under Running in Ply)`, the Running in Ply row's tag `running, attach from your editor`, and `Enter` on the row lists each app (`api: debugpy on 127.0.0.1:5678`) with the project's own launch.json configuration that already matches (`run "Attach api" in VS Code`) or the configuration to paste into `.vscode/launch.json` (`Ctrl+c` there copies just those). With Issei's *open editor on debug* on and a GUI editor, Pluck also opens the editor at each debugged project's root, once per project, with Issei's own editor args (`--wait` left out), detached. A terminal editor is never started: `debug: acme: open nvim yourself; debuggers listening on api 127.0.0.1:5678 (...)`. An Issei without `debug attach-config` still gets no Kludge, the ports taken from its events. Apps that never became ready are named (`1 debugger listening, not ready: web`); none ready reads `nothing to attach to: no debugger is listening (...)`. `debug_editor` in config.json makes the choice: `kludge` (the default: always Kludge, Issei not asked, since Issei's editor setting starts out as `code`), `auto` (Issei's editor decides as described here; set this when VS Code is your editor) or `editor` (never Kludge).
- **The main menu's footer says `Space` is there.** The jump keys (3.35.0) take a `Space` first, on the menu with nothing typed, and nothing on screen said so: "can we put that on the footer that space is there as well". With nothing typed, the footer of the main menu (and of a group, where `Space` works too) now reads `Enter open   Space jump keys   Ctrl+, settings   Ctrl+/ help   Esc`; once something is typed the hint goes (a space is then a space), and in jump mode the footer says, as before, `a letter opens it   Up Down Enter   Esc leave`. The hint comes from the keys table (`src/keys.rs`), whose `Space` row the help (`Ctrl+/`) already listed under Type. No key changed.
- **The copy key logs what came of each press.** `Ctrl+Shift+c` sends the copy keystroke to the app in front, and a press that sent nothing looked the same as one that sent it to an app with nothing selected: a send logged nothing. Each press now logs one line: `copy key: Cmd+c sent to the app in front` (`Ctrl+c`, or `Ctrl+Shift+c` in a terminal, on Linux), `copy key: not permitted, Cmd+c not sent: Pluck has no Accessibility grant (System Settings, Privacy & Security, Accessibility)` when the keystroke failed and macOS says the grant is missing (asked without its prompt, and only after a failure), or `copy key: Cmd+c failed: <reason>`. Never what was copied: the copy path does not read the clipboard. Nothing changes on screen.

## v3.46.0 — 2026-12-06

### Changed

- **A monitor shows under the label you gave it.** Tatami 1.12 lets you name a monitor (`ctrl+r` on its line in the alt+o list, or `tatami rename-monitor`); the Tatami list and its search use that name, and the hardware name when there is none.

### Added

- **Tatami: make, rename and delete workspaces from the Windows list.** "does pluck have means to create new workspace etc": it did not; with Tatami's workspaces named and made by hand, that took `alt+w` or a shell. In the Tatami list `Ctrl+n` asks a name in the search field (`New workspace, on the monitor Tatami calls current (the pointer's)`) and runs `tatami workspace-new <name>`, which shows it there; `Ctrl+r` on a workspace asks its new name, the field starting with the old one, and runs `tatami rename-workspace <old> <new>`; `Ctrl+Backspace` on a workspace asks once (`Ctrl+Backspace again within 3 s to delete workspace notes`) and the second press runs `tatami delete-workspace <name>`. A name is checked first by Tatami's own rules (one word of at most 32 characters, no `;`, not starting with `-`, not `next` or `prev`) and refused in Tatami's words before anything runs. The command runs off the drawing thread with the panel up; the footer shows Tatami's answer (`workspace chat on DELL U2720Q`) or its refusal as it words it (`tatami: web has 2 windows; move or close them first`, a monitor's only workspace), and the list is read again. `Ctrl+m`'s list takes a new name too: when what is typed leaves no workspace, it says `Enter: a new workspace chat, Code moved there`, and `Enter` runs `move-node-to-workspace chat` (Tatami makes the workspace and moves the window in one command, so a refusal leaves nothing made) and then `rename-workspace chat chat`, which keeps it as Tatami's overview keeps a name typed there; if only that last step fails the log says the workspace holds the window but is not kept. The footer on a workspace's row now names its own keys (`Enter show  Ctrl+n new workspace  Ctrl+r rename  Ctrl+Backspace delete`), and the help (`Ctrl+/`) lists them, `Ctrl+m` in place of the `Ctrl+1`–`Ctrl+9` row that 3.45.0 retired from the keys but left in the help.

## v3.45.0 — 2026-12-06

### Changed

- **Tatami: workspaces by name, and a move picks one by name.** Tatami's workspaces are named now, one per monitor to start with and more made by hand, and its numbered keys are gone: "alt 1 to 9 would not work only way to switch would be using pluck or alt o". The Tatami source listed windows only, with `Ctrl+1`–`Ctrl+9` sending one to workspace N, which no longer means anything. It now lists every workspace by name (from `tatami list-workspaces --all --json`, empty ones too), each followed by its windows, in the overview's order: a workspace's row says `workspace · <monitor>`, its window count and `shown`. `Enter` on a workspace shows it (`tatami workspace <name>`); on a window it focuses it as before. `Ctrl+m` on a window replaces `Ctrl+1`–`Ctrl+9`: the list becomes the workspaces (`move Code here`, `the window is here`), typing narrows them by name, `Enter` moves the window there (`focus --window-id`, then `move-node-to-workspace <name>`), `Esc` goes back to the list. A failed workspace listing leaves the windows listed as before; with a Tatami from before named workspaces the list works the same, its workspaces called by number.

### Added

- **Help: every panel key in one searchable list, `Ctrl+/`.** Pluck had no way to see its keys: only the footer's few hints, and each source's Help for its own. `Ctrl+/` in the panel (any view but the note editor, where `Ctrl+/` stays the editing keys sheet) now shows them all as rows, in the layout every klugutils product now shares: **Type** first (the search field, `Space` for jump keys, `/` in Repos, the help's own filter), then **Shared keys (leader: Ctrl)** (`Ctrl+/`, Up/Down, Enter, Left, Right, Esc, Tab, `Ctrl+,`, `Ctrl+Shift+h`, `Ctrl+Shift+m`), then **Pluck keys** by view (Clipboard, Notes, the note editor, Processes, Windows, Containers, a source's levels, Kludge and HTTP, Issei, Artifactory, Passwords, Browser, Repos, a detail, JSON and code, the two HTTP forms) and the global hotkeys Settings sets. Typing in the search field filters it (every word must match: `copy json`); `Esc` clears what was typed, then closes it, as `Ctrl+/` does; the view under it is kept as it was, its search included. **Settings › Help** shows the same list, with a filter, above where things went. The main menu's footer says `Ctrl+/ help`. The list and the footers' panel-wide hints (`Enter open`, `Ctrl+, settings`, `Left back`, `Esc`, `Ctrl+Shift+h tuck away`) come from one table (`src/keys.rs`, through the shared `klug-help` crate), so they say the same thing.

## v3.44.2 — 2026-12-06

### Changed

- **Browser: one wording for an answer Google has more of.** With Ermine 3.11.2 a day's match list Google cuts short ("nfl games today": the six 1 PM games, the rest behind Google's See more) is marked like the standings' short copy, and its rest never comes. 3.44.1 said `more rows on their way from Google…` until the overview arrived and `5 rows so far` on the row, a promise this case never keeps. The row now says `6 rows + more`, the pane's header `table · 6 rows + more`, and under the table always `Google's page has more: Enter opens it` (Enter opens the results page, where See more is). When the rest does come with the overview (the full standings), it replaces the table and the note goes.

## v3.44.1 — 2026-12-06

### Fixed

- **Browser: a short table says it is short.** With Ermine 3.11.1, a table Google's page shows more of than Ermine had read (the standings' five-row copy, before the full table loads) is marked: its row says `5 rows so far`, the pane's header `table · 5 rows so far`, and under the table `more rows on their way from Google…` while the overview is awaited, or `Google's page has more rows: Enter opens it` if the rest never came. When the rest comes with the overview (20 rows), it takes the short table's place, as any answer that comes then does (an answer that comes only with the overview, such as a knowledge panel parsed after the results, joins the level: checked in a test that paints the pane).

## v3.44.0 — 2026-12-06

### Added

- **Browser: Google's own answer in the text results, and a list beside a preview pane.** You searched "nfl games tomorrow" and got only part of it: Google's page answers with a table of the games, and Pluck showed the links and the AI Overview. "i dont expect it to have full graphical views. just information is the point right. having it showin in presentable view just is leaps and bounds ahead of just showing one part of it", and "when rendering results maybe use the same background as git repo word search. it gives more room to present results". With Ermine 3.11 (`search-answers`), Browser › Google now lists Google's answers first: a sports schedule or a league table, the weather, a conversion, a clock, a knowledge panel's description, facts and opening hours; then the AI Overview as one row (its first line beside it) with its sources; then the results. The level is laid out as Repos' `/word` search, in the same expanded viewer: the list on the left and the highlighted row whole on the right. A table shows as aligned columns (by display width, numbers right-aligned; when it does not fit, the widest column gives way first and a cut cell ends in `…`; a ragged row never breaks it), facts as `label: value` (the value under its label in a narrow pane), a list as `•` lines, the overview's whole text and its sources, and a result's title, site, full snippet and address. The pane is laid out again when it changes width, and again when the overview or a later answer arrives (Ermine answers the blocks again with the overview, e.g. all 20 rows of the standings where the first answer had 5). `Enter` keeps its meaning: a result or a source opens in Ermine; an answer opens the page it quotes, else the results page, where Google shows it; the overview shows its whole text. `Ctrl+c` on an answer copies it (a table's cells tab-separated), elsewhere the overview. With an older Ermine nothing else changes: no answer rows. The overview's three card lines in the list are gone (its text is in the pane).

## v3.43.0 — 2026-12-06

### Changed

- **Browser: a text search with Ermine closed no longer brings Ermine's window up.** 3.42.0 started Ermine for the search, and its window appeared and took the focus before the results showed in Pluck: "when ermine is closed search launches ermine and then searches. cant it be done in a headless way? it takes away from the wow factor". Pluck now starts it `ermine --hidden`: an Ermine with the hidden start (`hidden-start`, `"hidden": true` in `ermine-cli --json version`) comes up with no window, no Dock icon and no focus change, and the results and the AI Overview show in the panel as with Ermine running. The level says `searching Google…` meanwhile (no `starting Ermine…`), and the panel no longer takes the focus back, since nothing took it; on Linux the window you are in is not taken out of fullscreen for it. Enter on a result (or a source, or `Open the results page`) opens it as with Ermine running, `ermine-cli open`, which shows Ermine with your last session and the page in a new tab, focused. Left alone, the hidden Ermine quits by itself 5 minutes after the search. An Ermine without the hidden start takes the flag for no URL and starts with its window as before: Pluck learns which from Ermine's answer to `version` and then takes the focus back as 3.42.0 did. Still one start, never two.

### Fixed

- **Repos: `/word` and `Enter` opened the first file found instead of listing the files.** "code search searching timeout should show the list of files it found but it jumps to the first location. if i escape from it then i get the right view". The search runs by itself once you stop typing, and a clone answers at once, so the `Enter` you pressed to end `/timeout` reached the files already listed and opened the first one at its line; pressed sooner on the list, it went into the repository's tree and dropped the search. Now, with `/word` typed, `Enter` on the list goes into the highlighted repository with the search at once, and in a repository the first `Enter` starts the search at once if it has not run and leaves the files as a list, the first highlighted and its lines in the preview pane; the footer says `Enter again opens the highlighted one`. The next `Enter` opens the highlighted file at its line, and so does any after `Down` or `Up`; `Esc` from the file comes back to the same files, the same row highlighted and the search as typed. The same for a clone, a fetched copy and GitHub's search, from the list and inside a repository.

## v3.42.0 — 2026-12-05

### Fixed

- **Repos: `/word` searched nothing in your own repositories and said "nothing found".** On your first real use, `/timeout` and `/main` inside your repository ran GitHub's code search (`exit 0`) and showed no files. Checked by hand, GitHub's API answers `{"total_count":0,"incomplete_results":true}` for any word in that repository: the only index the API searches (GitHub's older one) does not cover it, and it leaves most forks out too. Pluck no longer says "found no files" then: the row says `GitHub hasn't indexed <owner>/<repo>'s code: its search can't look inside it` (for a fork, that GitHub doesn't index forks' code), and offers the fetch below. A repository GitHub refuses to search (HTTP 422) offers it too.
- **Repos: `/word` typed on the list searched repository names.** You highlighted a repository on the list (its tree in the preview pane) and typed `/timeout`: that ran a search of GitHub's repositories, and only going in with `Enter` first made `/` search the files. On the list, `/word` now leaves the list and its highlight as they are (no repository search), and once you stop typing goes into the highlighted repository with the search, its results listed; `Esc` there comes back to the list, the same repository highlighted. With no repository to highlight, one grey row says to highlight one. The field's hint on the list ends `/word searches inside the highlighted repository`.
- **Browser: text results also when Ermine is not running.** Your first try of 3.41.0's text results opened Google's page instead: Ermine was not running, so Enter on `Search Google: rust lifetimes` hid the panel and started Ermine on the page, as before 3.41.0 (`ermine: open exit 2 … not running`, then `ermine: started on a page`). Ermine not running is the common case. Now Enter keeps the panel at Browser › Google with `starting Ermine…`, starts Ermine without a page (as Enter on `Ermine isn't running` does), waits up to 8 seconds for it to answer (a connect to its socket, then `ermine-cli --json version`, on a thread), checks it has `search-results`, and searches; if Ermine's window took the focus meanwhile, the panel takes it back when Ermine answers and when the results come. Ermine not answering in time, or older than 3.9: the results page opens as before and Ermine's statusbar says why; the page goes through `ermine-cli` only, so a second Ermine is never started while the first is coming up (if it still does not answer, nothing opens and the log says why), and Enter again within 30 seconds waits for the Ermine already started. `Esc`, leaving the level or hiding the panel stops the wait (Ermine goes on starting). Nothing retries by itself. Shift+Enter and Ctrl+Enter on the row open the page as before.

### Added

- **Repos: `/word` searches your clone first.** When the repository has a clone under your clone roots (the `clone` rows of the list), `/word` runs `git grep` in it at the open branch or tag (`<ref>`, else `origin/<ref>`, else its `HEAD`, said in a grey row), never the working tree, with no checkout and no network: instant, exact, no rate limit. The typed text is one literal phrase, any case; binary files are skipped. Each file's row shows its line number (`line 42`), the preview pane numbers its lines, `Enter` opens the file from the clone at exactly that line, and `Shift+Enter` opens it on GitHub at that line. A grey row says `in your clone at ~/source/<repo> (<ref>)`. At most 5 lines of a file, 200 lines and 256 KB are read (`git` is ended there) and 30 files shown. `Ctrl+r` looks for clones again. GitHub's code search runs only for a repository with no clone.
- **Repos: `Fetch this repository to search it (26 MB, once)`.** Offered (never done by itself) where GitHub has not indexed the code and there is no clone. `Enter` downloads the open ref (`gh api repos/<o>/<r>/tarball/<ref>`, written to a file as it comes), checks every name in it (none absolute, none with `..`, one top folder; any other is refused and nothing is unpacked), unpacks it with `tar`, takes out any symlinks, and keeps it in Pluck's cache (`~/.klugutils/data/pluck/cache/repos/<host>/<owner>/<repo>/<tree sha>/`). Then `/word` searches it with `grep`, with line numbers as for a clone, and keeps using it while the branch has not moved (a moved branch offers the fetch again and its older copy goes). The row shows progress (`Fetching <owner>/<repo>: 12.3 MB of about 26 MB…`); `Enter` on it stops the fetch, and nothing is kept. A repository over 200 MB is not fetched (one grey row says so); at most 5 copies and 500 MB are kept, the least recently searched removed first. A failure is one grey row and the tree stays usable. Nothing in a copy is ever run.

## v3.41.0 — 2026-12-05

- **Browser: a Google search shows its results as text, with Google's AI Overview.** Enter on `Search Google: …` opened Google's page in Ermine; you asked for "a text layout of top 10 results with an ai preview" instead, opened in Ermine when picked. With Ermine 3.9 (`search-results`) running, Enter now opens Browser › Google: Ermine loads the results page out of sight and Pluck lists the ten results (title, site, snippet), with the AI Overview above them once it is there (a few lines; Enter shows all of it with its sources, Ctrl+c copies it). A result, a source or `Open the results page` opens with Enter, Shift+Enter or Ctrl+Enter as every Browser page does; Shift+Enter and Ctrl+Enter on the search row still open the page. Typing in the level searches again after a pause, one search at a time. A question (`?` first) is `Ask Google: …` and its answer leads. When there are no results to show (a consent page, a CAPTCHA, a sign-in, a page Ermine cannot read, no answer in time, an older Ermine) the page opens as before and Ermine's statusbar says why. Pluck fetches nothing itself. Settings › Browser › Searches show text results (`browser_search`: `text` or `page`) turns it off.

## v3.40.0 — 2026-12-05

- **Repos: `/word` searches inside the open repository's files.** "the search is mostly going to be on a single repo and a word search is fine. local search i can just use kludge search". In a repository, text typed with `/` first (as Ermine's find on a page) asks GitHub's code search through `gh` (`gh api -X GET search/code -f q='<words> repo:<owner>/<repo>'`, with the text-match type so the matching lines come back), on the same host and login as the rest of Repos, Enterprise included. Nothing is cloned, downloaded or indexed, and the repository's path list is not asked for. It runs 400 ms after you stop typing, with 3 characters or more, one `gh` at a time: a newer text cancels the search running (and neither the top's search nor this one starts while the other's `gh` is alive). One row per file, 30 at most (`30 of N files shown · type more to narrow it` past that): its path, and the line that matched with the match in the accent; the preview pane beside or below the list shows every fragment GitHub sent for the highlighted file. `Enter` previews the file as in the tree, at the first line that matched; `Ctrl+c`, `Ctrl+p` and `Shift+Enter` (at that line) work on it. `Esc`, or clearing the field, gives the tree back as it was, its row highlighted. GitHub searches only the default branch: at another ref the rows say `@ <branch>`, a note says so, and the file opens from that branch. GitHub's code search limit (about 10 a minute) is one dim row, `wait a minute, then Ctrl+r`; nothing retries by itself, and no other code search starts for a minute. No `gh`, no login, a repository GitHub will not search, or an answer it cannot read: one dim row, and the tree stays as it was. The field's hint in a repository says `/word searches inside the files`.

## v3.39.0 — 2026-12-05

- **Pluck's folder is always `~/.klugutils/data/pluck`.** It was used only once it existed, with `~/.pluck` as the fallback, which left machines half in one folder and half in the other. Pluck no longer looks at `~/.pluck` to decide where its files are (`PLUCK_HOME` still wins), nor at `~/.ermine` for Ermine's socket and `extras.toml`; when `~/.pluck` was never moved, the daemon starts on the new, empty folder and logs once `pluck: your files are still in <the old folder>; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.`. The recovery recipient is read only from `~/.klugutils/recovery.pub` (after `DHISHUMB_RECOVERY_PUB`), and `pluck recovery create` writes it there.
- **`install.sh --migrate` (and `install-linux.sh --migrate`) has ended.** It refuses at once, changing nothing, and says `pluck: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.` Every other mode refuses the same way, changing nothing, while `~/.pluck` is a real folder and `~/.klugutils/data/pluck` is missing (`PLUCK_HOME` unset): that folder was never moved, and this build would not read it. `scripts/test-migrate-scratch.sh` checks the refusals for both installers in a scratch HOME in seconds, with no build.

## v3.38.4 — 2026-12-02

- **Linux: an app launched over a fullscreen window is tiled beside it.** Before starting an app that opens a window (a desktop entry, the Terminal, the Browser), Pluck asks the window manager to take the window you were in out of fullscreen, so the new one is not hidden behind it holding the keyboard (dwm). Bounded at 500 ms; a failure is logged and the launch goes ahead. Entries opened inside Ply are left alone.

## v3.38.3 — 2026-11-27

- **Linux: a daemon that cannot open its window says why in its log.**
  Started with no X display (no `DISPLAY`, or one nobody serves), the
  daemon stops at once, as before, with exit 0 (so its unit does not
  restart it), but the line saying why (`event loop failed: ... Failed to
  open connection to X server`) often never reached `pluck.log`: the log
  is written from a thread of its own, and the process ended first. The
  daemon now flushes the log before it returns. klugutils'
  `scripts/rehearse-hostile-linux.sh` checks the line is there.

## v3.38.2 — 2026-11-25

- **Linux: the daemon never puts up the keyring's unlock dialog.** With
  the login keyring locked, the daemon's start read of its store key made
  GNOME Keyring raise gcr-prompter, which grabs the whole keyboard and
  pointer, from a background service nobody asked; its 5 s bound only
  stopped Pluck waiting, not the dialog (`no_dialogs` did nothing on
  Linux). Every Secret Service call (the store key and each Secret value)
  now first reads whether the default collection is locked, which never
  prompts, and asks nothing while it is locked, missing or not answering:
  the store stays closed with one line naming `pluck store unlock`, then
  `pluck daemon restart`. Each call is bounded, and after one that failed
  or did not answer the daemon asks nothing more until it restarts. Only
  `pluck store unlock`, typed in a terminal, asks.
- **Linux: a daemon that crashes at start is no longer restarted
  forever.** The systemd unit said `Restart=always` with no start limit,
  so a crash at start came back every 5 s indefinitely, each start
  reading the keyring again. It now restarts on failure only, backing off
  from 5 s to 2 min, at most 5 starts in 10 min (the unit is rewritten at
  the next start). A locked keyring is not a crash: the daemon stays up.
- **A pre-3.0 Secret value whose read was refused is not read a second
  time.** Pasting one read the old keychain entry and, after any failure,
  the current one too: a second dialog straight after a refusal. The
  second read now happens only when the old entry is gone (another paste
  moved it).

## v3.38.1 — 2026-11-25

- **`pluck status` says whether Accessibility is granted.** The daemon
  checks it when asked (never the system prompt) and the answer carries
  it, so `pluck status` now prints `accessibility granted`, or
  `accessibility NOT granted (System Settings → Privacy & Security →
  Accessibility)`. Until now only the log said it, at start. klugutils'
  `klug privacy status` reads this line to tell whether Pluck still has
  the grant after a rebuild or a restart (plan `docs/plans/grant-once.md`
  in klugutils). An older daemon answers without the field, and then
  neither Pluck nor klug claims to know.
- **The installer stops promising the grant persists.** Signing said "the
  Accessibility grant persists across upgrades"; whether macOS kept it is
  now measured, not promised, so it points at `pluck status` instead (and
  says nothing about it in a klug run, which checks it itself).

## v3.38.0 — 2026-11-24

**Linux (X11).** Plan `docs/plans/linux-wave-1.md` in klugutils,
Designs 1 and 6 ("Everything"). macOS is unchanged.

- **The store key in the Secret Service.** The data key and the Secret
  values go where the Keychain's go on macOS: service
  `dev.dhishumb.pluck`, account `db-key` (a scratch folder's
  `db-key-<hash>`), through `keyring` 3 as plyd and Yoink use it
  (`username` is the account's attribute). No Secret Service: the store
  stays closed and says "no Secret Service (start gnome-keyring); the
  store stays closed"; no key is made that cannot be kept, and none is
  ever written to a file. `pluck store unlock` and every store verb exit 1
  with that line. The recovery key (`db-key.age`) works unchanged.
- **Running:** a systemd user unit, `pluck.service`, written by `pluck
  daemon install` (`Restart=always` after 5 s, `KillMode=process` so a
  window Pluck started outlives a restart, stderr appended to
  `systemd.log`); `pluck daemon start|stop|restart|status` and Settings ›
  Launch at login drive it. `scripts/install.sh` hands over to
  `scripts/install-linux.sh`: the binary in `~/.local/bin`, the unit, the
  same safe-upgrade order (stage, prove the key, back up, keep
  `pluck.prev`, swap, check, roll back) and `--upgrade` / `--migrate`;
  the macOS-only steps are skipped in one line. `pluck.log` is written on
  Linux too. Links and files open with `xdg-open`.
- **The clipboard:** one long-lived clipboard context. Each copy used to
  open two X connections and a thread that never ended; a copy now stays
  pasteable after Pluck writes it, and history works on X11 (30
  clipboard changes: threads and file descriptors unchanged).
- **The panel:** shown centred on the monitor under the pointer
  (RandR), hidden at start (X11 mapped it at start, focused), an X11
  dialog with class `pluck` and title "Pluck panel", so dwm floats it
  (the rule, to be sure: `{ "pluck", NULL, "Pluck panel", 0, 1, -1 }`).
  It takes the focus when it shows (checked again for half a second, as
  macOS does). As on macOS it stays open when it loses the focus; Esc,
  the hotkey or an action closes it.
- **Hotkeys (X11 grabs), on Super:** Super+v the clipboard, Super+Space
  the main menu, Super+y Passwords, Super+a Browser, Super+c copy,
  Super+Shift+n a note, Super+Shift+k Processes, Super+Shift+1…9 the
  slots. Alt is dwm's, Ctrl+Shift+c and v are the terminals', and Ply's
  Linux keymap takes Super with the other letters (and mirrors each onto
  Ctrl+Shift). config.json overrides them as on macOS; a chord another
  program holds is logged by name ("another program already holds this
  chord … pick another"). A hotkey changed in Settings is registered
  again on Linux too (the hotkeys were in a thread-local the socket
  thread's Reload could not reach).
- **A terminal-safe paste:** a picked clip goes in with Ctrl+Shift+v when
  the window is a terminal by `WM_CLASS` (Ply, st, alacritty, kitty) and
  Ctrl+v elsewhere; the copy hotkey sends Ctrl+Shift+c there. The keys
  wait for the hotkey's own modifiers to be let go.
- **Integrations:** Kludge, HTTP, Issei, Passwords (Yoink), Browser
  (Ermine), Containers and Artifactory are on, behind the same version
  checks; Tatami stays macOS-only. Kludge 8.10.0's and Issei 3.4.0's
  Secret Service lines read as a closed store, shown as they are.
- **Apps** (System › Apps, Linux): the desktop entries of the XDG data
  dirs, Enter starts one (detached); Terminal (Ply: `ply-main` when it is
  there, else `ply`) and Browser (Ermine) first. A command for a terminal
  runs in Ply.
- Tests: the clipboard tests accept the refusal with no X display (and
  say so); under Xvfb they run in full; the window-sizing tests give
  their monitor in each OS's own units.

## v3.37.0 — 2026-11-24

Needs Kludge 8.9.0 for the new parts; with an older Kludge everything is
as in 3.36.0.

- **HTTP › Flows** (plan `docs/plans/kludge-flows-section.md`, Design 7).
  "it should be similar to providers in its own section. when i select
  excuteflow or preview i should be asked which flow and shown a list"
  (the user). A new row after Providers lists every collection's flows
  (`kludge http flows --json`) as `name · collection · FLOWID`. A flow
  that fills one request opens Edit and send for it with the flow
  applied (`http show <path> --entry <name> --json`) on `Enter`, and
  `Ctrl+Enter` sends with it (`--entry`). A flow that fills several
  (executeFlow and previewWorkflow) asks which first: its level lists
  them (`http flows targets <collection> <name> --json`, `METHOD url` in
  grey), and `Enter` / `Ctrl+Enter` on one are as above.
  `Ctrl+Backspace` twice deletes a flow (`http flows delete`). Before
  Kludge 8.9.0 the level says what it needs.
- **Collections**: only the requests a flow fills open a level of
  flows (from `http flows --json`'s targets); before, every request of a
  collection with any flow did.
- **Import curl**: a curl that becomes a flow lands on it in HTTP ›
  Flows, highlighted, instead of on its request.
- **Import file…** also offers a `.sh`, `.curl` or `.txt` that starts
  with `curl`; Kludge 8.9.0 makes a flow of an executeFlow or
  previewWorkflow one, and Flows lists again after any import.
- Not done: saving an edited body back to a flow (`Ctrl+s`, as
  Providers have). Kludge has no verb that saves an entry's body.
- `scripts/live-kludge-flows.sh` builds the monorepo's Kludge
  (`products/kludge`) by default instead of `~/source/rust/kludge`, and
  its live test walks HTTP › Flows too.

## v3.36.0 — 2026-11-23

- **Passwords: open a login, reveal a field in place** (plan
  `docs/plans/passwords-drilldown.md`, Designs 4 to 8). "show the names.
  then let the user drill down and get to it with a reveal option" (the
  user). The list is unchanged (title, username, site or kind), but
  `Enter` (or `Right`) on a login now opens it, from the list or from a
  main-menu search hit, instead of copying its password. The entry lists
  the fields it has: a login's Password, Username, Site and Notes, a
  card's Number, Holder, Expiry, CVV and Notes, a note's Note, then a dim
  row of its tags and when it was updated. Only the fields Yoink 2.0.1's
  `ls --json` names in `fields` are listed; with Yoink 2.0.0, which does
  not say, every row for the kind is. Username and Site show their values;
  every other field is hidden (`••••••••`).
- **`Enter` on a field copies it**: a hidden one through the secret paste
  as before (never in history, off the clipboard after 30 s), Username as
  a normal clip, Site opens the site and copies the password. Password is
  first and highlighted, so `Enter`, `Enter` copies a password.
- **`Ctrl+e` on a hidden field shows it in place**, and again hides it.
  The value is read with `yoink reveal <id> --field <f>` on a worker
  thread (stdout pipe, never argv or the log) and kept only in Pluck's
  memory, zeroized when hidden: on `Ctrl+e`, on leaving the entry, on the
  panel hiding or tucking away, and 30 s after it was read. It is never
  in the log, the clipboard history or the search (the entry's search
  matches labels). The plan's `Ctrl+r` is the reload of every level-based
  source, Passwords among them, so the reveal is `Ctrl+e`, Pluck's reveal
  key in detail views and key levels. A locked vault while revealing
  shows the locked row, whose `Enter` unlocks in a terminal.
- Footers: a login `Enter open · Ctrl+u copy username · Ctrl+o open
  site`; a hidden field `Enter copy · Ctrl+e reveal` (`Ctrl+e hide` when
  shown); Username `Enter copy`; Site `Enter open site`. The main menu's
  Passwords row reads "logins; Enter opens one".
- Tests: the Yoink fixture (`yoink-2.0-spec.sh`) emits `fields` (and
  leaves it out with a `no-fields` file); in tests `say!` keeps its lines
  (`brand::said`) so the Passwords tests assert that no revealed, pasted
  or generated secret reached the log.

## v3.35.0 — 2026-11-23

- **Passwords: Yoink in the panel** (plan `docs/plans/yoink-2.0.md`,
  Design 9). "lets get yoink integrated and make sure its compliant"
  (the user). A main-menu entry after Notes, shown when the `yoink` CLI
  (2.0.0, the SQLCipher vault) is found on `PATH` or in `~/.local/bin`.
  It lists `yoink ls --json` (titles, usernames, sites, tags; no secrets),
  read once per show and searched by all four; the main menu's search
  finds a login by its title. `Enter` runs `yoink reveal <id> --field
  password` (a card's `card.number`) after the panel hid and hands the
  value, read from the child's stdout, to `paste::paste_secret`: never in
  argv, the log or clipboard history, and off the clipboard once pasted
  or after 30 s. A note copies its text (Yoink has no password for a card
  or a note). `Ctrl+u` copies the username as a normal clip; `Ctrl+o`
  opens the site in Browser (Ermine, else the default browser; `http` or
  `https` only), then puts the password on the clipboard with no paste
  keystroke (`paste::copy_secret`). **New password…** takes the length
  and symbols in the search field (`24 no symbols`) and runs `yoink gen`;
  **Save as login…** takes `title, username, URL` and runs `yoink gen
  --save`. A locked vault (exit 3) is one row whose `Enter` runs `yoink
  store unlock` in a terminal window (Plyterm first). The root is eight
  rows now, what `panel_rows = 8` shows; a pending `pluck menu` makes a
  ninth, which scrolls.
- **`pluck recovery status` lists Yoink** (2.0.0+: `yoink store status
  --json`, Ermine's shape; a stale seal names `yoink store seal`, and a
  vault this Mac cannot open adds Yoink's line, naming `yoink store
  unlock`). Checked against the real Yoink 2.0.0 in a scratch HOME.
- **Secrets are marked concealed and transient on the clipboard.**
  `paste_secret` (a Clipboard secret, a password) and `copy_secret` write
  the text with `org.nspasteboard.ConcealedType`,
  `org.nspasteboard.TransientType` and Pluck's no-history type, as
  `copy_text(_, false)` did (it gains the transient one), so other
  clipboard managers skip them too; the clip put back afterwards is
  plain.
- **Jump keys** (Design 9b): "can each entry get a shortcut? ... it gets
  tedious sometimes to search" (the user). On the main menu or a group,
  `Space` with nothing typed (or `Ctrl+Shift+Space` again) lists one
  letter per entry; the letter opens it at any depth: b Browser, g Google
  search, w Confluence search, k Passwords, h HTTP, d DynamoDB, s S3,
  r Valkey, q Databases, a Ask, c Search code, e Open editor, n Notes,
  x Containers, p Projects, o Processes, m Windows, f Artifacts. An entry
  whose tool is missing has no letter; `Esc` leaves; a space after typed
  text is a space. Letters change in Settings › Hotkeys › Jump keys
  (`jump_keys`, `name=letter`).
- **Global shortcuts by default: Browser `Ctrl+Shift+a`, Passwords
  `Ctrl+Shift+y`** (new `passwords_hotkey`). The plan's `Ctrl+Shift+b`,
  `k` and `h` all clash with Ply's default keymap (`ctrl_shift_alias`
  gives every `cmd+<key>` a `ctrl+shift+<key>` twin: borders, focus up,
  focus left), and `Ctrl+Shift+h` is the panel's tuck key; `a` and `y`
  are the only Ctrl+Shift letters free in Ply, Ermine and Tatami, so
  HTTP keeps no default. A config from before gets them once
  (`seen_shortcuts_335`), only where the field is empty and no other
  shortcut has the chord.

## v3.34.0 — 2026-11-20

- **Pluck reads the klugutils layout, and `install.sh --migrate` moves it
  there** (docs/plans/klug-migrate.md, wave 2). Pluck's folder is
  `~/.klugutils/data/pluck` once that folder exists, else `~/.pluck`
  (`$PLUCK_HOME` still wins), through the shared `klug-paths` crate, so a
  Mac that has not migrated keeps working. The socket, the log, the lock
  and launchd's `launchd.log` follow the folder.
- **The Keychain account rule, kept once for every product.** The store
  key is `db-key` for the user's real folder, the old one or the new one,
  under the home the password database gives this user (never `$HOME`),
  with neither `PLUCK_HOME` nor `KLUG_HOME` set; any other folder gets
  `db-key-<12 hex>` exactly as before, so a scratch `HOME` without
  `PLUCK_HOME` is hashed too. Secret values follow it. Existing scratch
  hashes are unchanged.
- **The other products' paths Pluck works out itself** go through the
  same crate: Ermine's socket name and its `extras.toml` come from
  `$ERMINE_DIR`, else `data/ermine` once it exists, else `~/.ermine`; the
  recovery recipient is `$DHISHUMB_RECOVERY_PUB`, else
  `~/.klugutils/recovery.pub` once klug has copied it there, else
  `~/.config/dhishumb/recovery.pub`. Ply, Kludge, Issei and Tatami are
  reached through their own CLIs, which find their own sockets; the
  scratch-plyd guard of the live tests now also checks Ply's migrated
  fallback socket.
- **`./scripts/install.sh --migrate`** builds and stages first, refuses a
  store whose account is hashed (the moved store would not open), stops
  Pluck, renames `~/.pluck` to `~/.klugutils/data/pluck`, rewrites the
  LaunchAgent's plist (`launchd.log`), upgrades as `--upgrade` does (the
  key proof included), starts it, and checks the store opens, the daemon
  runs the new version on the moved folder with the counts it had, and
  `pluck show` works over the socket. Any failure puts the folder,
  `Pluck.app.prev`, the plist and the old daemon back and exits 1. Run
  again, or with only the new folder there, it is `--upgrade`.
- **One signing certificate, either app folder.** `SIGN_IDENTITY` names
  the identity (`PLUCK_CODESIGN_CERT` still wins); without either the
  installer signs with `klugutils-codesign` when it exists, else
  `pluck-codesign` as before. `APP_DIR` (was `PLUCK_APP_DIR`, still
  honoured) defaults to `/Applications` when it is writable, else
  `~/Applications`; `~/.local/bin/pluck` links into the app wherever it is.
- **`KLUG_SCRATCH=1`** is a scratch-`HOME` install: ad-hoc signing, no
  certificate, no Hoarder clean-up, nothing in `/Applications`, and a
  refusal when `HOME` is the real one. The app honours it too: it never
  runs `launchctl` (the plist is written, not loaded; `pluck daemon start`
  starts a detached daemon), it is isolated (no clipboard, no hotkeys), and
  a debug build takes `PLUCK_TEST_KEY` for a folder that is not the real
  one. `scripts/test-migrate-scratch.sh` runs `--migrate` in a scratch
  `HOME` with history items, with a failure injected after the rename and
  after the install (`KLUG_MIGRATE_FAIL_AFTER`), and checks everything is
  put back each time, then that the history is read from `data/pluck`.

## v3.33.3 — 2026-11-20

- **No notice after a build.** Cargo 1.100 ended every build with "the
  following packages contain code that will be rejected by a future
  version of Rust: proc-macro-error2", from age 0.11. age 0.12 drops it
  but pulls crypto-bigint 0.5.5, a known vulnerability (RUSTSEC-2026-0387),
  so age stays on 0.11 and `.cargo/config.toml` turns the notice off (the
  user: "go with option 1, hide the notice"). A Rust that really rejects
  it fails the build; move to age 0.12 once its crypto-bigint is fixed.

## v3.33.2 — 2026-11-19

- **Installs again on Rust 1.100.** After a Rust update at work,
  `./scripts/install.sh --upgrade` stopped at `icon PNGs not found at
  …/target/icons` and `Pluck.app build failed`. Cargo 1.100 puts a build
  script's output one folder deeper (`build/pluck/<hash>/out`, was
  `build/pluck-<hash>/out`), and `build.rs` found the target folder by
  counting four folders up from it, so the icons went to
  `target/release/icons`. It now goes two above the `build` folder, which
  is right for both layouts.
- **No `homepage` warning.** Cargo 1.100 warns that `package.homepage` is
  redundant when it is the same as `package.repository`; the `homepage`
  line is gone.

## v3.33.1 — 2026-11-18

- **Import curl makes a flow again** (Kludge 8.1.0 or later). "the import
  still did not work and i feel we are running in circles" (the user, with
  `cfaas` chosen and the curls from their screenshot). Opened straight
  from the panel, the form never asked `kludge --version`, so it took
  Kludge for one without flows: the preview asked Kludge without the
  collection, and `Ctrl+Enter` imported a plain request (`cfaas/POST
  /api/v1/executeFlow/…`) with `--name`, which skips Kludge's match. The
  form now asks the version when it opens and waits for it, then previews
  with the collection: the curl shows as a flow of `cfaas/executeflow` or
  `cfaas/previewWorkflow`, its name filled with the FLOWID, and
  `Ctrl+Enter` adds the flow (FLOWID, body and headers; never the
  Authorization header). `Ctrl+Enter` before Kludge has answered for what
  the form holds says `asking Kludge what it takes` or `checking whether
  it is a flow`; press it again. Nothing is imported meanwhile.
- **Found on the real Kludge, not a fake.** The fake's tests always asked
  the version first, so they never saw it. `scripts/live-kludge-flows.sh`
  builds Kludge from its repo (a debug build: the test key, never the
  Keychain), gives it a scratch store and a `cfaas` collection shaped like
  the user's, and runs `live_flows_on_a_scratch_kludge`: the form opened
  at once, both curls imported as flows, each request lists both flows,
  and each flow as sent carries its FLOWID, headers and body. It fails
  without this fix.
- Flows still list under every request whose URL reads their vars (the
  user, asked: "Under both requests").

## v3.33.0 — 2026-11-17

- **Run › Stories opens with your open Jira stories** (Issei 3.1.0).
  "this can be more feature rich where when i land on story i see open
  and in progress stories and have the option of moving on from here",
  that is "those stories show in the list. then the flow continues as we
  have designed".
  - **One list.** Your stored stories first, as before (`KEY  summary`,
    `state · status` in grey). Then the issues assigned to you that are
    not done and not stored yet, in the order Issei lists them: `KEY
    summary`, hint `Jira · In Progress · not added`. Then Help. An
    issue you have already is listed once, as your story.
  - **Your stories never wait for Jira.** Opening Stories runs `issei
    story list --json` as before and `issei story find @me --json` on a
    thread of its own; the Jira rows join when it answers, and the
    highlight stays on the row it was on. They are fetched again each
    time you enter Stories, and when it lists again.
  - **`Enter` on a Jira row adds it** (`issei story add KEY`, as a found
    issue does). Stories lists again with the highlight on it, now one
    of your stories, so the flow continues as designed: `Enter` shows
    it, `Ctrl+Enter` branches in Kludge's Git tab.
  - **When Jira can't be asked**, one grey row at the end says why.
    With no Jira address or token, or the credentials refused (Issei's
    exit 3), it is `Jira: <Issei's line>`, and `Enter` on it opens Token
    › Settings, where the Jira URL is set (Set Jira token is one level
    up). Any other failure is `Jira: <the error>`. No open issues adds
    nothing. Before Issei 3.1.0 Pluck never asks, and Stories is as it
    was.
  - **Typing filters both groups** (the hint counts too: `review` finds
    the issues In Review); a typed Jira key (`Add story PROJ-2134`) and
    `@userid` still come first.
  - Pluck needs no new Issei for it: Issei 3.1.0's `story find @me
    --json` is that list already. Issei 3.2.0 shows the same group in
    its own story tab.

## v3.32.0 — 2026-11-17

- **Big lists stay smooth.** "can you try it with s3 and other github
  loading a lot of data? i think we should so lazy laods if possible and
  use search to effectively show data". Tried with a fake S3 folder of
  70,000 keys: a frame took 116 ms with nothing typed (every row was laid
  out, every frame) and 13 ms with a word typed (the whole folder was
  filtered again on every call, several times a frame). Now (release
  test runs): 0.25 to 0.35 ms with nothing typed (0.02 ms on a 15-row
  panel), 0.12 to 0.26 ms for the frame a key is typed in, and 0.03 ms
  with a word typed.
  - **Rows are built once per change.** An S3 level's rows and a Repos
    repository's are kept between frames and built again only when the
    level, the section, the typed text or the data changes (a load, a
    mark, `Ctrl+r`). The level's rows with nothing typed are kept too, so
    clearing the search is instant. Other lists are built as before.
  - **Only the rows on screen are drawn.** The list lays out the 15 or so
    rows in view, whatever the list holds; the highlighted row is still
    scrolled to, and a click picks the row under it. The key column
    (where leaf hints line up) is measured once per list, over its 64
    longest keys.
  - **Search over a big level runs on a worker.** Typed text over more
    than 5,000 entries (an S3 folder listed whole, a big repository's
    paths) is filtered on a thread 60 ms after the last key; what showed
    stays meanwhile, and the footer starts `searching 70,000…`. A newer
    text stops the one running. `Enter` acts on what is typed: a filter
    still waiting is done there and then. Up to 5,000 entries filter on
    the frame, once per typed change: about 0.3 to 0.5 ms for S3 text or
    Repos paths, 1.5 to 2.5 ms for an S3 wildcard (release build).
  - **An S3 wildcard matches faster**: two cursors and the last `*`
    instead of a table per pattern character.
- **Repos opens lazily.** rust-lang/rust's whole tree is 16.6 MB and took
  2.7 s (torvalds/linux 17.6 MB, 3.8 s) before anything showed.
  - **A repository opens on its top folder** (`gh api
    repos/o/r/git/trees/<ref>`, not recursive), and each folder is one
    call the first time it opens (`git/trees/<its sha>`), kept with the
    tree for 10 minutes as before: going back down asks nothing. A link
    into a folder lists each folder down to it.
  - **Every path is asked for the first time you type** in that
    repository (`git/trees/<ref>?recursive=1`, on a thread). Until it is
    in, the search covers the folders opened so far and the footer says
    `indexing paths…`; then it covers the whole repository, as before. A
    path list GitHub cuts short keeps today's rule: folders open one at
    a time and the search says it covers only those.
- **Cloud › S3 loads lazily.**
  - **A folder still shows one page; its last row says when more keys
    may follow**: `More keys may follow: Enter lists the whole folder`.
    Kludge says so on stderr when S3 has another page (`one page of …`);
    a Kludge that says nothing gets the row when the page is S3's whole
    page of 1,000. `Enter` on it lists the folder whole (`cloud s3 ls
    <bucket/prefix> --all --json`, once, on a thread; the row reads
    `listing the whole folder…` meanwhile), and that listing becomes the
    folder's rows, as a wildcard's does.
  - **A wildcard that starts with text lists only the keys that start
    with it.** `report-2026*` runs `cloud s3 ls
    <bucket>/<prefix>report-2026 --all --json`, not the whole folder, and
    the folder keeps its page. Kludge hands that prefix to S3 as given (a
    prefix need not end in `/`) and names each key in full, so the names
    read as the folder's own. S3 compares that start as typed, case and
    all, so when no key or subfolder starts with it (`report-2026*` where
    the keys are `Report-2026…`), the whole folder is listed instead,
    once, and matched in any case as in 3.31.1: `report-2026*` still
    finds `Report-2026-11.JSON`. The footer then says `no keys start with
    "report-2026"; searched the whole folder`, so the wait is explained.
    A start with hits runs nothing more, and a longer start reads the
    same listing. A wildcard that starts with `*` or `?`, or
    has a `/` before its first `*` or `?`, lists the whole folder as in
    3.31.1; once a folder is listed whole, every wildcard reads that.
- **Pull requests: `Search GitHub for "<text>"`.** A list holds GitHub's
  100 at most. In a full list (100 or more) with text typed, the last row
  is `Search GitHub for "<text>"`: `Enter` runs that list's `gh search
  prs` with the list's qualifiers and the words (after `--`, so a typed
  `-x` is a word), on a thread, and the pull requests the list did not
  hold follow its own, then `GitHub found 3 more for "<text>"`. A list of
  99 or fewer is all there is: no row.

## v3.31.3 — 2026-11-17

- **No command runs on the drawing thread while you browse.** "plucks
  interface is feeling a little choppy. i dont think we have overloaded
  it. but can you take a gander please". The cause: every 2 s while a
  root search was typed, or while Processes or Windows was open, the
  panel ran `ps` (about 30 ms) and Tatami's `list-windows --all --json`
  and `list-monitors --json` (0 to 70 ms) on the thread that draws it,
  so typing at the root froze the panel for 2 to 6 frames every 2 s.
  - **Both now run on a worker thread.** The frame never waits: the old
    list stays on screen until the new one arrives, then the panel
    redraws. One of each runs at a time; a refresh due while one runs
    waits for it.
  - **The highlight stays on the same process or window** when the new
    list arrives and it is still listed, as before. Opening Processes or
    Windows shows the last list at once, if there is one, and starts at
    the top.
  - A failure is as before: the list is emptied, and Windows says why in
    the footer (`tatami is not running`).
  - **Also off the drawing thread:** opening Containers looked for Ply
    (10 to 30 file checks) before it tidied old Ply sessions on a
    thread; the lookup is on that thread now.
- **A slow-frame line in `~/.pluck/pluck.log`.** Any frame of 50 ms or
  more logs `slow frame 63 ms: rows 41 ms, draw 12 ms; 120 rows`: the
  phases that took 1 ms or more, and the rows listed. At most one line a
  second. The next "choppy" can be read from the log.

## v3.31.2 — 2026-11-17

- **HTTP › Import curl: why a curl is not a flow.** "flow imports did not
  work at all … they just created simple imports". The cause was
  Kludge's: a saved URL starting with `{{CFAAS_HOST}}`, which the profile
  defines, only matched a curl from that exact host, and the curls came
  from `localhost:8002` and the dev host. Kludge 8.5.0 lets a leading
  `{{VAR}}` take any host, so both now become flows of the saved request.
  When a curl still is not a flow, Kludge 8.5.0 says which request was
  closest and why, and the preview's first line shows it before
  `Ctrl+Enter`: `Not a flow: nearest flows/cfaas/runFlow: segment 3:
  runFlwo is not runFlow` (or `host dev.test is not localhost:8002`,
  `4 segments, the curl has 6`). Before 8.5.0, or with nothing close, no
  line.

## v3.31.1 — 2026-11-17

- **Cloud › S3: wildcard search in a folder.** "the s3 bucket view is
  good. can it have wildcard search within a folder?" At a bucket or a
  prefix, typed text with `*` or `?` is a wildcard over that folder's
  names: the keys (without the prefix) and the subfolders. `*` matches
  any run of characters and `?` one; the match ignores case and covers
  the whole name, so `*.json` is the names ending in `.json` and
  `report-2026*` the names starting with it. A wildcard never crosses a
  `/`: it covers this folder, not the folders below it.
  - **The whole folder is searched.** A plain listing is one page, so the
    first wildcard at a folder lists it with `kludge cloud s3 ls
    <bucket/prefix> --all --json`, once, on a thread; the rows say
    `searching all keys…` meanwhile. That listing becomes the folder's
    rows, so later wildcards there ask nothing, and with nothing typed
    the folder now lists every key. `Ctrl+r` lists it as one page again;
    the next wildcard lists it whole again.
  - Text without `*` or `?` filters as before.
  - The search field's hint at a folder ends `* and ? match names in
    this folder`.
  - Nothing matching says `no name in this folder matches <pattern>`; a
    listing that fails shows Kludge's first line.
- **Repos: the preview follows its cursor.** "once i open the preview
  pane for git preview. it shows the file but the cursor goes beyond the
  screen and the view does not move". Down, Up, Page Down, Page Up, Home,
  End and a find's match now keep the cursor's line on screen, from the
  frame the preview opens on. Scrolling with the mouse still moves the
  view freely; the next key that moves the cursor brings its line back.
  - **The cause:** the view placed the cursor's line one line height
    apart per line, but lines are drawn 4 points further apart than that
    (the list's spacing), so it reckoned the cursor higher than it was
    drawn, and the further down the file, the further off it was. In
    the test's panel, with the old reckoning, Down from line 1 of a
    400-line file put the cursor on line 31, below the bottom, with the
    view not yet moved.
  - **Also fixed:** the same view draws a code hit's lines (Search code)
    and every JSON viewer (a clipboard item, an HTTP response, Cloud's
    values), which had the same fault.

## v3.31.0 — 2026-11-16

- **HTTP: a provider opens ready to edit, and `Ctrl+s` saves its body.**
  "kludge has access to providers which i run through pluck. they work
  sort of similarly as flows. the providers once saved are fetched from
  sqlite. can it also get similar treatment where if i load a provider
  and edit it. it can be saved if i choose to". `Enter` on a provider
  (HTTP › Providers, Kludge 7.3.0 or newer) now opens **Edit and send**
  for the runprovider request: method, URL, headers and Auth from `http
  show <runprovider> --json`, the body the provider's (`http providers
  show <name> --json`). The title names the provider and where the body
  came from: `provider-001 · body from the saved entry` (or `the
  schema`). The row reads `Enter open (edit before sending)   Ctrl+Enter
  send`.
  - **`Ctrl+Enter`** sends `http send <runprovider> -i --json --provider
    <name> --edit -`, only what changed on stdin. Kludge fills the
    provider's body first, then applies the edit, so a changed body wins.
    Left alone, the edit is `{}`, which is `Ctrl+Enter` on the row.
    Sending never saves.
  - **`Ctrl+s`** saves the body, and only the body, as the provider's
    entry: `http providers save <name> - --json` (Kludge 8.4.0), the body
    on stdin, never in argv. Over a saved entry the first `Ctrl+s` asks
    under the form (`Ctrl+s again replaces the saved entry for
    provider-001 · Esc keeps it`), and only the second writes; `Esc`
    keeps it, and the form. A body left as Kludge gave it is saved as
    Kludge gave it, not as the form's pretty copy. Method, URL, header
    and Auth changes stay for this send, and the line says so: `saved
    the body; header and URL changes are not saved`. After a save the
    title reads `body from the saved entry` and the Providers rows list
    again (the saved marker). Kludge's error shows under the form, which
    stays open; an empty body is refused before Kludge.
  - **`Ctrl+d`** shows the old read view, the body as Kludge fills it
    (`As filled: …`); `Esc` goes back to the form with the edits kept.
  - The form's footer starts `Ctrl+Enter send   Ctrl+s save body
    Ctrl+d as filled   Esc back`; its last line says nothing is saved
    unless `Ctrl+s` is pressed.
  - **Older Kludge:** before 8.4.0 the form opens and sends, the footer
    leaves `Ctrl+s` out, and `Ctrl+s` says `saving a provider needs
    Kludge 8.4.0 (this is 8.3.1)`. Before 7.3.0, `Enter` shows the body,
    as before. With no runprovider request, `Enter` says Kludge's line
    (`no runprovider request open or in a collection - …`); with more
    than one and none picked, it says to pick one first.
  - The read view's dim line says `body from the saved entry` where it
    said `body from the saved`.
  - Flows are unchanged.

## v3.30.0 — 2026-11-13

- **HTTP: Enter on a request opens it ready to edit.** "when using http
  once i get to the point where i see the request i am trying to run, i
  cant edit it at run time" ... "i went to collections, opened a request
  and pressed enter and then right before ctrl enter". `Enter` on a
  request now opens **Edit and send** itself (Kludge 7.3.0 or newer):
  Auth, method, URL, headers and body, filled from `kludge http show
  --json`'s `edit` object as before. `Ctrl+Enter` sends it once; with
  nothing changed the edit is `{}`, which sends it as saved, so `Enter`
  then `Ctrl+Enter` does what it did before. Nothing is saved to Kludge.
  The row reads `Enter open (edit before sending)   Ctrl+Enter send`.
  - **The request as sent** (the old `Enter` view: `{{KEY}}` resolved,
    secrets masked, `Ctrl+e` shows them, `Ctrl+c` copies) is `Ctrl+d`
    from the form, titled `As sent: GET ping`. `Esc` (or `Left`, or
    `Ctrl+d` again) goes back to the form with what you typed in it;
    `Ctrl+Enter` there sends the form. The form's footer starts
    `Ctrl+Enter send   Ctrl+d as sent   Esc back`.
  - **Flows:** `Enter` on a request with flows still lists them. `Enter`
    on a flow or on **As saved** now opens the form, filled from that
    flow (`http show <request> --entry <name> --json`), as `Shift+Enter`
    did; `Ctrl+Enter` on a flow sends with it at once. `Ctrl+d` shows a
    flow's request as sent (`http show <request> --entry <name>`).
  - **Unchanged:** `Ctrl+Enter` on a request row sends at once (a `REAL
    AWS` collection still needs it twice); `Ctrl+Shift+Enter` and
    `Shift+Enter` still open the form. With a Kludge older than 7.3.0,
    `Enter` shows the request as sent, as before.

## v3.29.0 — 2026-11-13

- **Repos: browse a GitHub repository and grab what you need, without
  cloning.** "can you take a look and maybe see if can build a sort of
  ghgrab in pluck"; "i do like the idea of not cloning the repo and just
  seeing what i need quickly like it does without going through the
  steps of opening a broswer typing url then fiding repo and then
  looking for file." A new entry, **Code › Repos** ("browse a GitHub repo
  without cloning"; `repos`, `github`, `ghgrab` find it from the main
  menu). Everything goes through `gh` on the same host as Pull requests
  (Settings › Browser, else Ermine's extras.toml, else `github.com`;
  `GH_HOST` on every call), so an Enterprise login works with no new
  setup; Pluck never runs `gh auth`.
  - **Getting to a repository:** Repos' top lists `From clipboard: …`
    when the newest clip is a link on the host, the last 10 repositories
    browsed (`recent`; `Ctrl+Backspace` forgets one) and the clones
    Pull requests' scan finds (`clone`). Typed `owner/repo` or a link is
    a row of its own, first. Typed words (3 characters or more) search
    GitHub (`gh search repos --json … --limit 20 -- <words>`) once you
    stop typing for 400 ms; a newer text cancels the search running and
    starts when it has ended, so typing never has two `gh` going. A row
    is `owner/repo  description`, `★ 28k · 2d` at the right.
  - **From elsewhere:** a GitHub link typed in Browser or at the main
    menu offers `Browse owner/repo/path in Repos`; `Ctrl+g` on a pull
    request row (Browser, Pull requests, the main menu) opens its code
    at its head branch (`gh api repos/o/r/pulls/N`: `head.repo` and
    `head.ref`), so a fork's pull request opens the fork.
  - **The repository:** one `gh api repos/o/r` (the default branch, when
    no ref is given) and one `git/trees/<ref>?recursive=1`, kept by the
    daemon for 10 minutes per repository and ref (`Ctrl+r` asks again).
    Folders first; `Enter` goes in, `Left` (or `Backspace` with nothing
    typed) goes back. The search field reads `Search Repos ›
    tokio-rs/axum @ main /axum/src`. A link's ref may hold a `/`
    (`tree/feature/x/src`): it is the longest branch or tag the link
    starts with (`git/matching-refs/heads/…` and `tags/…`), else the
    first segment. A ref GitHub does not have says `no branch or tag …`
    and offers `Open owner/repo at main`; a repository that is not there
    says `not found, or no access on <host>`.
  - **Typing finds any file in the repository**, not just this folder:
    each word in order (`rout mod` finds `axum/src/routing/mod.rs`),
    names that start with the text first, 200 rows at most. Submodules
    and symlinks are grey and can't be grabbed. A tree GitHub cuts short
    (`truncated`) is listed one folder at a time (`contents`), and the
    search says it covers only the folders opened.
  - **Preview:** `Enter` on a file opens it in the code view (coloured,
    expanded; `gh api …/contents/<path>?ref=<ref>`, GitHub's raw media
    type, at most 1 MB). A binary file says `binary · 47.1 KB`, a Git LFS
    pointer `LFS pointer · 128.9 KB` (the real file is not fetched), a
    file over 1 MB `too big to preview` (not fetched). `Esc` comes back
    with the search and the row kept.
  - **Copy, in the list or the preview:** `Ctrl+c` the file's text (at
    most 1 MB; a clip like any other), `Ctrl+p` its raw link
    (`raw.githubusercontent.com/o/r/<ref>/<path>`, or
    `<host>/o/r/raw/<ref>/<path>` on Enterprise; on a folder its page).
    `Shift+Enter` opens the file's or folder's page in a pane of the
    browser.
  - **Mark and save:** `Space` (nothing typed) marks a file or a folder
    (a folder is everything under it; the footer counts them); `Ctrl+s`
    saves what is marked, or the row. The save form is the search field:
    **Destination**, starting at the folder of the focused pane of your
    most recently used Ply session (`ply ls --json`), else `~/Downloads`;
    `Left` and `Right` go through that folder, `~/Downloads/<repo>` and
    the last destination; type any other. Above it: `Save 2 files and 1
    folder (43 files) · 212 KB to …`. Each file keeps its path below the
    folder it was marked in; a lone file goes straight in. Nothing is
    overwritten: files already there are skipped and listed (`1 exists,
    skipped · Ctrl+Enter overwrites`). More than 500 files or 100 MB asks
    for a second `Enter`. Four downloads at a time, the count in the
    form; `Esc` stops (what is written stays). Done, `Enter` opens the
    folder in a new tab of that Ply session (Finder without one).
  - **Safety:** a path with `..`, an absolute path, a NUL, `\` or `:` is
    refused; folders are made one at a time and a symlink on the way, or
    where a file goes, is refused, so nothing lands outside the
    destination; files are created new (`O_EXCL`, `O_NOFOLLOW`) unless
    overwriting, mode 644, and nothing runs from them. Owner, repository,
    ref and path are checked and percent-encoded into the API path, each
    `gh` value its own argument, never a shell. The log has `api repo`,
    `api tree`, `api contents`, `search repos`, the exit codes, the
    counts and the times; never a file's contents, and no path past
    `owner/repo`.
  - **Live, read-only, on the home Mac** (gh 2.92.0, github.com,
    tokio-rs/axum, release build): repo call 545 ms, tree call 498 ms
    (162 KB, 697 paths, not truncated, indexed in 1 ms); the whole-repo
    search 0.03–0.19 ms per keystroke of `rout mod` (5.1 ms at worst on
    a made-up 100,000-path tree); a 27.1 KB preview in 382 ms; saving
    `axum/src/routing` (16 files, 211.9 KB) into a scratch folder in
    1531 ms, and again 0 written, 16 there, no call. Enterprise and
    private repositories are tested with fakes only.
  - Settings: `repos_recent` and `repos_last_dest` are written by the
    panel; Repos has no settings of its own.

## v3.28.0 — 2026-11-13

- **Browser's top is a jump list.** "seconding the browser stuff is just
  not helpful right now ... the idea is to use ermine and broser in pluck
  for easy access ... the :jump is good but i want to that and search in
  pluck and not use ermines if it makes sense." With nothing typed,
  Browser lists every tab and pane of every Ermine window (`ermine-cli
  --json tabs`), labelled as Ermine's `:jump` labels them (`t3` a tab of
  the active window, `t3.2` a pane, listed for a tab with several,
  `w2:t1` a tab of window 2), then a line, **Pull requests ›**,
  **Bookmarks ›** and **New tab**. `Enter` on a tab or pane goes to it,
  as the old Tabs rows did. The tabs are read once per panel show while
  Ermine runs, as the bookmarks are; not running, the section is one
  row, `Ermine isn't running · Enter starts it`, and nothing typed
  starts Ermine.
  - **Gone:** Tabs (it is the top now), Extensions (`:jump`, `:prs`,
    `:term`) and Help. Setting up Confluence is in Settings › Browser's
    text. The only `:command` Pluck sends is the fixed `:open -p`.
- **Typing in Browser finds tabs, bookmarks and pull requests.** "also
  can pluck have its own search to get to where i want to go." In order:
  the Jira rows and `Open: …`; every tab and pane it matches; five
  bookmarks, then `N more in Bookmarks`; five pull requests, then `N
  more in Pull requests` (`Enter` opens Pull requests searched for the
  same text); the Search rows. Matching is Ermine's: each typed word
  appears, in order and in any case, in the label, title or address (a
  bookmark's folder too; a pull request's `owner/repo#N`, title and
  author), and a label that starts with the text comes first. So `work
  board` finds `Work/Jira/Board`, and not `Board/Work`; this replaces
  3.27.0's substring match. `#812` is pull request 812. A typed jump
  label (`t2.3`) is no address.
  - **`pr`:** "the prs should be pr maybe?" A leading `pr` or `prs`
    (then a space or nothing) lists only pull requests, the rest
    filtering them: `pr`, `PR retry`. `PRAB-21` stays a Jira key and
    `print` is words.
  - **The main menu's search** adds three tabs or panes (tagged `tab`,
    `pane`) and three pull requests (`PR · author · age`) at most to
    3.27.0's three bookmarks, the same rows with the same keys; `pr`
    works there too.
- **Pull requests.** "it has shortcuts for author and all open prs which
  are the most useful ones. we dont do prs where there is indivudual
  assignment." Four lists, each `gh search prs --state=open --json
  number,title,repository,url,author,updatedAt,isDraft --limit 100`:
  **Mine** (`--author=@me`), **Waiting on my review**
  (`--review-requested=@me`), **My repos** (`--repo owner/name` for each
  local clone) and **Orgs** (`--owner <org>` for each of Settings ›
  Browser › Pull request orgs; none set, the row says so). A row is
  `owner/repo#812  title`, `author · 3h · draft` at the right, newest
  first; it opens as any page (`Enter` a tab, `Shift+Enter` a pane,
  `Ctrl+Enter` private) and starts Ermine when it is not running. No
  Assigned to me.
  - **Host and clones** are Ermine's extras': Settings › Browser ›
    **GitHub host** (`browser_github_host`), else `~/.ermine/extras.toml`
    `[github] host` (read only, once per run), else `github.com`; every
    `gh` call has `GH_HOST` set to it. `gh` is found on `$PATH`, then
    `/opt/homebrew/bin`, `/usr/local/bin`, `~/.local/bin`. A clone is a
    directory up to four levels under **Clone roots**
    (`browser_repo_roots`, else extras.toml's `[repos] roots`, else
    `~/source`; hidden directories, `node_modules`, `target`, `vendor`,
    `build`, `dist` and `Library` skipped) whose `.git/config` `origin`
    names a repository on the host; found once per run and again on
    `Ctrl+r` in Pull requests.
  - **Batches:** GitHub caps a search's length, so My repos sends its
    `--repo` qualifiers in batches of at most 3000 characters of query
    and 100 repositories, one after another, the answers merged by URL.
    Measured live (gh 2.92.0, github.com, distinct repositories): 214
    repositories (5760 characters) answered; 216 (5816) and more got
    HTTP 502 every time, and from 241 (6534) HTTP 414.
  - **No `gh`, no login:** each list is one grey row saying what to run
    (`brew install gh`, `gh auth login --hostname <host>`). Pluck never
    runs `gh auth`. GitHub's rate limit says to try again in a few
    minutes.
  - **Cached in the daemon for 5 minutes:** Browser's top and Pull
    requests show the cache at once (`updated 3 min ago`) and refresh
    what is stale in the background, one list after another; `Ctrl+r`
    refreshes now. The main menu refreshes Mine and Review when they are
    15 minutes old. Typing never runs `gh`. The log has the verb, the
    list, the exit code and the time, never a URL, repository or token.
  - **Live, read-only, on the home Mac:** Mine 0 pull requests (exit 0,
    1373 ms), Waiting on my review 0 (exit 0, 1167 ms), My repos 17
    clones under `~/source` in 1 batch (query 398 characters), 14 pull
    requests (exit 0, 1117 ms). Orgs is tested with a fake `gh` only (no
    org set here). Tab listing is tested with fakes (Ermine was not
    running).
- **Curl import: credentials are left out, and the preview says so**
  (Kludge 8.3.1). "when importing from a curl from bruno it copies over
  the authorization. that needs to not be part of our import since it
  comes form our presets." Kludge 8.3.1 reads Bruno's curl (`--url`,
  combined short flags, CRLF) and never imports `Authorization`,
  `Proxy-Authorization`, `-u`, `--oauth2-bearer` or URL userinfo. The
  preview's last line names what it left out: `Left out: Authorization
  (your presets supply it)` when a credential is among them, else `Left
  out: Cookie, X-Tenant`; nothing left out, no line. A flow's preview
  says it the same way (it said `dropped` before). Built against Kludge
  8.3.1's contract as its session gave it (not yet released): the
  fixtures are spec, not a live read.

## v3.27.1 — 2026-11-12

- **A profile key Kludge 8.2.0 adds as a placeholder reads `not set
  (placeholder)`.** Kludge 8.2.0 adds a key made in one profile to every
  other profile, empty (`profile show --json`: `"placeholder": true`);
  Code › a profile's keys showed it as an empty value. It is not set
  there until you set it, and Kludge reads it as absent. Rows from
  Kludge 8.1 and Issei's env are unchanged.

## v3.27.0 — 2026-11-12

- **Typing finds Ermine's bookmarks.** "lastly for ermine. can we also
  get bookmarks to show": "Typing finds bookmarks: in Pluck's Browser
  (and the main-menu search), typed text also lists matching bookmarks,
  with the usual Enter, Shift+Enter and Ctrl+Enter."
  - **In Browser**, what you type lists the bookmarks whose name, address
    or folder holds it (in any case, as Browser › Bookmarks' search
    does), after the Jira rows and `Open: …` and before the Search rows:
    `Team space · wiki.work.example`, its folder dim at the right. Five
    at most, then a dim `2 more in Bookmarks`; `Enter` on it opens
    Bookmarks searched for the same text.
  - **In the main menu's search**, from two characters, three at most,
    tagged `bookmark`, after the Search rows.
  - Each opens as a bookmark does: `Enter` a new tab, `Shift+Enter` a
    pane, `Ctrl+Enter` private (`ermine-cli open <url>`, `pane-open
    <url>`, `open <url> --private`, the URL its own argument).
  - **Read once per show**, never per key: `ermine-cli --json bookmarks`
    when Browser opens, or when the main menu opens with Ermine running
    (the check is a connect to its socket, no process). Every keystroke
    filters that list, and Browser › Bookmarks lists the same one in that
    show (`Ctrl+r` there reads it again). Ermine not running, or the read
    failing: no bookmark rows and no error row (Bookmarks still says why).
- **HTTP: Export a collection… › Hurl** (Kludge 8.2.0). After Postman and
  curl: `kludge http export <c> --format hurl --out <path> --json`,
  `<path>` a free name in `~/Downloads` (`flows.hurl`, `flows-2.hurl` …),
  never `--force`; the same footer (`exported 2 requests (2 entries) to
  <path>`, `left out: API_KEY, OKTA_TOKEN (set them after importing)`),
  the path copied. Before Kludge 8.2.0 the row is dim and says `Hurl
  needs Kludge 8.2.0 (this is 8.1.0)`, and Enter runs nothing; Postman and
  curl still need 8.1.0. Built against Kludge 8.2.0's pinned contract
  (not yet released): the fixture is spec, not a live read.

## v3.26.0 — 2026-11-12

- **Jira keys and people in Browser.** "jira needs a little more help our
  tickets have format like PR....-21... the text and number with a - in
  the middle. i also want to pull up stories by userid." Type a Jira key
  in any case (`proj-2134`) and the first row is `Open PROJ-2134 in
  Jira` (`<jira>/browse/PROJ-2134`); type `@userid` (or `@me`) for
  `Jira: assigned to userid` (`<jira>/issues/?jql=` and `assignee =
  "userid" ORDER BY updated DESC`, encoded; `@me` is `assignee =
  currentUser()`). Both take `Enter`, `Shift+Enter` and `Ctrl+Enter`, the
  URL its own argument; the search rows follow. A key is
  `[A-Za-z][A-Za-z0-9_]*-[0-9]+`, the whole of what is typed.
  - **The Jira address** is Settings › Browser › **Jira address**
    (`browser_jira`). Empty, it is Issei's `jira-url` (`issei settings
    get jira-url --json`, Issei 3.1.0), read once per run on a thread,
    never per keypress; with neither, no Jira rows.
- **Jira in Run › Stories** (Issei 3.1.0). A typed key not stored yet is
  `Add story PROJ-2134`, first: `issei story add PROJ-2134`, then Stories
  lists again. `@userid` (`@me`) is `Find @userid's open Jira issues`:
  `Enter` (never a keypress) runs `issei story find @userid --json` on a
  thread and lists `KEY  status  summary  assignee`, a dim `stored` on
  yours; `Enter` adds one or opens a stored one, `Include done` lists
  them with `--all`. Exit 3 says to set the Jira address and token in
  Run › Projects › Token; exit 1 shows Issei's line; none says `no open
  issues for @userid`. Before Issei 3.1.0 the `@` row says what it needs.
- **HTTP: Export a collection…** (Kludge 8.1.0). "now that i have an
  import i need export :)". A collection, then Postman
  (`.postman_collection.json`) or curl (`.sh`): `kludge http export <c>
  --format postman|curl --out <path> --json`, `<path>` a free name in
  `~/Downloads` (`flows.sh`, `flows-2.sh` …), never `--force`; should
  Kludge say it exists (a race), the next name once. The footer reads
  `exported 2 requests (2 entries) to <path>`, with `left out: API_KEY,
  OKTA_TOKEN (set them after importing)` when secrets were left out, and
  the path is copied. Before 8.1.0 the row says `Export needs Kludge
  8.1.0 (this is 8.0.0)`.
- **HTTP: flows** (Kludge 8.1.0). "i have a collection to run workflows
  … selecting each of them would give me a list of flow names that i
  have selected. selecting whatever would replace my FLOW_ID variable and
  requestbody and append headers to token which comes from presets."
  - Entering a collection asks `kludge http entries <collection> --json`
    once (per `http ls`). With any, its requests open a level (tag
    `flows`): `http entries <path> --json` (Kludge's rule for which
    apply), `As saved` first, then each flow, its vars dim
    (`FLOW_ID=1234`). A collection with none is as before.
  - On a flow: `Enter` sends `kludge http send <path> --entry <name>`
    (run view, history); `Shift+Enter` is Edit and send filled from `http
    show <path> --entry <name> --json`, sent with `--entry <name> --edit
    -`; `Ctrl+Backspace` twice deletes it (`http entries delete
    <collection> <name> --json`). Masked values stay masked; never
    `--reveal`. On the request itself `Ctrl+Enter` still sends as saved.
  - **Import curl into a collection**: the dry run names the collection
    (`--collection <c> --dry-run --json`, no `--entry`). When Kludge says
    `kind: "entry"`, the form asks for the flow's name (Kludge's, the
    first value captured; empty when none) and shows what matched, the
    vars, the headers kept and dropped; `Ctrl+Enter` adds it (`--entry
    <name>`) and says `added flow <name> to executeFlow`. A name taken
    offers `Ctrl+Enter` again to replace it (`--replace`), or another
    name. `kind: "request"` imports as before; so does any Kludge before
    8.1.0.

## v3.25.3 — 2026-11-12

- **Reading views open compact; only code search opens expanded.** "the
  pane that opens for response is really large. i think it might be too
  large for most things that require pluck. code search yes but rest of
  them its too much." A code hit's lines and the code search's list with
  its preview open expanded, as before. An HTTP reply and any other run,
  Ask's answer, the JSON viewer, a clipboard item or note opened with
  `Ctrl+o`, any other detail, and Edit and send open compact.
  `Ctrl+Shift+m` still gives a view more room and keeps it for its kind;
  a kind you already set keeps your setting.
- **What is tucked away is kept.** "the tuck away works great but when i
  bring it back its a new start i have lost what i was tucking away."
  Only `Ctrl+Shift+v` brought a tucked panel back; any other hotkey (the
  launcher, Browser, HTTP …), `pluck show` or a menu replaced it with
  its own view. Now that view opens as usual and what was tucked waits
  beside it: a run keeps going and keeps all it prints.
  - **`Ctrl+Shift+h` brings it back** as it was: the view, a run and its
    output, the search and the highlight. While something is tucked it
    is a global hotkey, from any app; it is registered only then, so
    other apps keep `Ctrl+Shift+h` the rest of the time. In the panel,
    with nothing waiting, it still tucks. If another app holds it, the
    footer says so once and `Ctrl+Shift+v` still brings it back.
  - **The footer** of every view starts with `Ctrl+Shift+h back to
    <what>` while something waits, e.g. `Ctrl+Shift+h back to HTTP run:
    kludge http send get-items`.
  - A pending `pluck menu` is still answered by the other view, and the
    Import curl and Edit and send forms still close (what is typed can
    hold a token); the view a form was opened from waits instead.

## v3.25.2 — 2026-11-11

- **Debug set and app names Kludge 8.0 takes.** Kludge names a debug
  set's workspaces `<set>/<app>` and takes only letters, digits, `_` and
  `-` in either name. A profile spanning projects has app ids like
  `shop/api`; Pluck now sends `shop-api` (and a profile `my shop` is the
  set `my-shop`), always the same way, so Kludge's remembered workspace
  for an app survives another project joining the profile.

## v3.25.1 — 2026-11-11

- **`UV_PROJECT_ENVIRONMENT` reaches Issei in Ply.** `ply run` hands a
  pane the caller's PATH and nothing else (Ply's session confirmed: the
  rest is plyd's environment), so a venv outside the project named by
  `UV_PROJECT_ENVIRONMENT` never reached Issei, in Run or in the debug
  tab. It now goes as `env UV_PROJECT_ENVIRONMENT=…` in front of
  `issei launch` (no shell; `env` execs Issei in place, so the pane's
  process is still Issei). Only when Pluck's own environment has it.

## v3.25.0 — 2026-11-11

- **The Debug tab.** "since debugger usually requres a terminal and an
  editor for it to be useful. issei starts debugger but how should
  editors or debuggers be handled". `Shift+Enter` on a project or a
  profile in Issei › Run opens a new tab in the Ply session `debug` (made
  when missing): Issei on the right, Kludge on the left (65%), attached
  to each app's debugger. Needs Issei 3.0.0, Kludge 8.0.0 and Ply 3.5.0;
  with an older one the footer names what to update (`Debug needs Kludge
  8.0.0 (this is 7.7.0)`) and nothing runs.
  - **Which apps.** A profile, or a project with several apps, shows a
    chooser first: each app `debug`, `run`, or `run (no debugger)`.
    `Space` flips it, `Enter` starts. The first time, every app with a
    debugger (debugpy or node) is debugged; the choice is kept per
    project or profile (`debug_apps` in config.json). A project with one
    app starts at once.
  - **The launch** is `issei launch … --mode debug` (every app) or
    `--debug-apps api,web` (some) in a `--tiling manual` tab titled
    `debug: <name>`. Issei shows its usual text in the pane and writes
    its events to a 0600 file of Pluck's, which Pluck reads on a worker
    thread and removes when the launch ends (or at its next start).
  - **Kludge** opens once every debugged app's debugger listens or
    failed: `kludge debug --set <name> --app <app>=<dir>:<port>:<adapter>`,
    left of Issei. A failed debugger is named in the footer with Issei's
    reason, and Kludge opens with the others; an lldb app runs ("no
    debugger Kludge can attach"). Pluck never connects to a debug port.
  - A `debug: <name>` tab already running is gone to (`ply focus-pane`),
    never started twice. The tab is a **Running in Ply** row. Prod asks
    twice.
- **Stories: Branch in Kludge's Git tab** (Issei 3.0.0, which drops
  `story prep`). `Ctrl+Enter` on a story reads its repos (`issei story
  show --json`), asks which one when there are several, then where to
  open it, and runs `kludge --tab g` there. Before Issei 3.0.0 it is
  `story prep`, as before.
- **Shift+Enter no longer says "Debug comes in the next release".**

## v3.24.0 — 2026-11-11

- **Run is one row per project and per profile.** "i think the run debug
  menu options could be cleaned up". Issei › Run listed twelve rows per
  project (four envs times run, debug and test); it now lists each saved
  profile (`(profile) · run · 1 app`) and each project (`2 apps`) once,
  with the env it launches in as its tag (`local`).
  - **Keys tied to the row**, as in Browser: `Enter` runs it (through
    the same "where should this run?" picker, or here in Pluck),
    `Ctrl+t` tests it, `Shift+Enter` debugs it (Pluck 3.25.0; for now it
    says `Debug comes in the next release` and runs nothing). The footer
    reads `Enter run   Shift+Enter debug   Ctrl+t test   Left/Right env`.
  - **The env on the row**: `Left` and `Right` cycle `local → dev → qa →
    prod`, remembered per project and per profile (`run_envs` in
    config.json). A profile starts on its own env and launches as before
    (`issei launch --profile <name>`), with `--env` only when you changed
    it; a project's `Enter` is exactly 3.23.0's `local · run` launch
    (`issei launch <slug> --env local --mode run`).
  - **Prod asks on the row**: `Enter again runs on prod · Esc cancels`.
    The second `Enter` goes on, and the place picker then runs it on one
    press; `Esc` forgets it and stays on the row.
  - The tag says how the launch is doing (`local · running 3 m · 3 up`,
    `local · test: stopped`, `qa · local: failed` for a run in another
    env). **Running in Ply** keeps its rows, `Ctrl+g` and go-to.
  - Issei 3.0.0 makes a profile for every app; those (`"default": true`)
    are left out of Run, as the app's project row launches it already.
- **HTTP: Import from a link…** (Kludge 7.7.0). "on the http tab can we
  get a way to import a colletion using swagger link?
  http://localhost:8000/docs example". Type or paste the link, then
  `Enter`: `kludge http import <url> --json`, the URL its own argument.
  The row reads `Imported Orders API: 12 added, 3 updated, 1 removed, 4
  kept`, and `Enter` opens the collection.
  - A link that answers 401 or 403 offers your token presets, each with
    `cached, 12m left` or `fetches a token` (one that does not resolve is
    dim, with Kludge's reason), and **Paste a token**. A preset imports
    again with `--preset <PREFIX>`. A pasted token is typed into a hidden
    field that already holds the token you copied last (a JWT, or a long
    string with no spaces), and goes to Kludge on stdin (`--token -`):
    never on a command line, never in the log, never saved.
  - With an older Kludge the row says `needs Kludge 7.7.0`.
- **Edit and send: Auth for this send.** "when i use a preset token it
  shows up ans authorization with token on call. what if i want to
  manually change it to a different type at run time?" With Kludge 7.7.0
  the form's first row is **Auth**: `Left` and `Right` pick As saved
  (`bearer (preset QA, from collection Orders API)`), another token
  preset, or Paste a token (hidden, the token you copied last already in
  it). The choice goes to Kludge in the edit on stdin, for this send
  only; nothing is saved. Off As saved, the `Authorization` header row is
  dim, `set by Auth`. A token still holding `********` is refused before
  anything is sent. No Auth row before Kludge 7.7.0.
- **Fix: `Tab` in Edit and send skipped a field** (Method went to the
  first header, not URL), as egui moved the focus a second time. It now
  goes to the next field.

## v3.23.0 — 2026-11-11

- **Browser opens on five rows, and the keys say where a page opens.**
  "the browser has too many entries for blank opening. i think maybe they
  can be oraganized a little better. maybe we keep a key bind for new
  tab/pane and it is just tied to each entry where its opened". The
  blank Browser was eleven rows in an eight-row panel; it is now **New
  tab**, **Tabs**, **Bookmarks**, **Extensions** (when Ermine's extras
  are there) and **Help**. The search field says what typing does:
  `type to search Google / Confluence, or a URL`.
  - **Typing** gives a `Search Google: <what you typed>` row per engine,
    then the rows it matches. An address (a scheme, or no space and a
    dot, `localhost` or a `:port`: `docs.rs/serde`, `localhost:3000`)
    adds `Open: <it>`, first. Words always go to the engines' rows,
    never to Ermine's own default engine.
  - **One set of keys** on every row that opens a page (New tab, a
    search, Open, a bookmark, and the main menu's `Search Google: …`
    rows): `Enter` a new tab, `Shift+Enter` a new pane in the current
    tab, `Ctrl+Enter` private. The footer shows the three while such a
    row is selected. On a tab `Enter` still goes to it and on an
    extension it runs it; `Shift+Enter` and `Ctrl+Enter` there say they
    do nothing.
  - **Gone from the list**: Search Google…, Search Confluence…, Set up
    Confluence search (now in Help; the address is still set in
    Settings › Browser), Open URL or search…, New pane (`Shift+Enter`
    on New tab), Private window (`Ctrl+Enter` on New tab) and New window
    (Ermine is asked for a single window).
  - **Private.** Ermine's session is asked for `ermine-cli open [URL]
    --private` (a private tab), `"private"` in `--json tabs` and
    `"features"` in `--json version`. Pluck reads the features once per
    run (the first time Browser shows with Ermine running, or on the
    first `Ctrl+Enter` before that), never per key; a missing field is
    none. With `private-tabs`, `Ctrl+Enter` runs `open [URL] --private`,
    the URL its own argument. Without it, `Ctrl+Enter` on New tab opens
    Ermine's private window (the fixed `:open -p`, as the old row did)
    and on a page says `private tabs need a newer Ermine` and runs
    nothing: typed text never goes through a `:command`. A private tab
    is tagged `private` in Tabs.
  - Ermine not running or not installed: as before, on the shorter list.
    `Ctrl+Enter` on a page says to start Ermine first (a page meant to
    be private is never opened as a normal one); without Ermine it says
    private needs Ermine.

## v3.22.1 — 2026-11-11

- **The panel stays open when you click somewhere else.** "when i run an
  http call or anything as a matter of fact and click somewhere else the
  pluck menu closes. i think it persisting and using escape for closing
  is better". Losing the focus no longer hides it: a run keeps going and
  stays on screen. `Esc` (back a level, then close) and `Ctrl+Shift+v`
  close it, as do the actions that always did (a paste, a pick).
  - **The hotkey brings it back.** With the panel open behind another
    app, `Ctrl+Shift+v` raises it where it is, the view as it was (a run
    still running); the other Pluck hotkeys raise it and open their view.
    Clicking on it makes it the window you type into; that click selects
    the row under it without running or pasting it. A paste then goes
    to the app you were in last, not the one before the panel opened.
  - **What used to close with the focus closes on purpose.** A run or a
    go-to in a Ply pane (Open editor, a code hit, an Issei launch,
    `Ctrl+g` on a Running in Ply row) and a note opened in its editor
    (`Ctrl+Shift+e`) hide the panel once Ply or the editor has it; when
    it could not open, the panel stays and says why. The note editor's
    "click elsewhere: save and close" is gone; it still saves one second
    after you stop typing. A `pluck menu` stays open too (clicking away
    no longer cancels it).
- **`Ctrl+Shift+h` tucks the panel away.** "can i get a keybind to move
  it back? if i need". It hides with everything kept: the view, a run
  (it keeps running, its output kept), what you typed, the highlight, a
  pending `pluck menu`. `Ctrl+Shift+v` brings it back exactly as it was,
  on the screen under the mouse; a run that ended meanwhile does not
  bring it back by itself. Any other Pluck hotkey opens its own view
  instead (a run view closes there; the run keeps going and `Ctrl+o` on
  its row shows it). Values shown with `Ctrl+e` are hidden again when
  it is tucked away. A run's footer says `Ctrl+Shift+h tuck away`. The
  Settings example for the HTTP hotkey is now `Ctrl+Shift+u` (a global
  `Ctrl+Shift+h` would take the key from the panel).

## v3.22.0 — 2026-11-11

- **A grouped main menu, named by what things do.** "i also think it
  would be a good time to maybe organize the dmenu a little since it is
  getting big. we should also maybe rename the items to more generic
  terms rather than products that i have". The root was nine sources and
  a pending menu in an eight-row panel; it is now seven rows, so nothing
  scrolls: **Clipboard**, **Notes**, **Browser**, then the groups
  **Code** (Search code, Ask, Knowledge notes, Open editor), **Data &
  cloud** (Cloud, Databases, HTTP), **Run** (Projects, Containers,
  Artifacts) and **System** (Windows, Processes, Settings, Check tools).
  - **One table** (`sources::root`): groups, entries, their hints and
    aliases. Sources keep their logic; Kludge's ten-row top level is
    split into start nodes (`Source::enter_at`, `Start`), so Code, Cloud,
    Databases and Check tools share one Kludge tree, its loads, runs and
    profile. Cloud lists S3, DynamoDB, Valkey, Vault, then **Account**
    (Profile, Login, Logout). The 3.18.0 "HTTP moved" row is gone.
  - **Back goes up one menu level**: a member to its group, a group to
    the root, where you came from highlighted. `Left` and `Esc` from
    Kludge opened at Cloud land on Data & cloud, never Kludge's old top.
  - **Old names still work**: typing `kludge` lists Code, Cloud and
    Databases (`Cloud · kludge`), `issei` Projects, `tatami` Windows,
    `artifactory` Artifacts, `ermine` Browser, `aws` and `s3` Cloud, `db`
    and `sql` Databases. Root search through every source is unchanged.
  - **Generic labels**: Open Kludge → Open editor, Check Kludge → Check
    tools, Ask Kludge… → Ask, Open Issei → Open project runner, New Ply
    session → New terminal session, Kludge's active → Active profile,
    Projects' own list → All projects (so no `Projects › Projects`);
    breadcrumbs follow the entries (`Search Cloud (local)`, `Search
    Projects`). Hints, errors and version messages keep the product
    (`kludge cloud logout`, `needs Kludge 7.4.0`). Config keys, the log's
    names and the `pluck` commands are unchanged; `kludge_hotkey` opens
    the Code group.
  - The first root shown says once: "The menu is grouped now: type to
    find anything, or Settings › Help for where things went."
    (`seen_menu_322`). Settings › Help has the table.
- **Browser.** "can i also get an entry for ermine browser, with submenu
  to create tab, pane, maybe search something in google. if possibe
  searching something on work confluence, maybe have shortcuts for
  tools, extensions we have built". Ermine through `ermine-cli`:
  `Search Google…`, `Search Confluence…`, `Open URL or search…`, New
  tab, New pane, New window, Private window, **Tabs** (every tab, its
  panes under it; `Enter` goes to it), **Bookmarks** (by folder; `Enter`
  a new tab), **Extensions** (`:jump`, `:prs`, `:term`, when Ermine's
  bundle has `ermine-extras` and `extras.enabled` is on), Help.
  - `Enter` opens a new tab, `Shift+Enter` a new pane beside the page.
    At the main menu, 2 characters or more add `Search Google: <what you
    typed>` after every other match. `browser_hotkey` (off by default)
    opens Browser ready to type: the hotkey, the words, `Enter`.
  - **Pluck builds the search URL** (the query percent-encoded, RFC 3986's
    unreserved characters kept), so Google is Google whatever Ermine's
    default engine is. `browser_engines` holds Google and anything you
    add; Settings › Browser's **Confluence address** picks Cloud's
    `/wiki/search` for `atlassian.net` and Server and Data Center's
    `/dosearchsite.action` otherwise (the work Confluence is self-hosted).
    Pluck never calls Confluence: Ermine opens the page.
  - **No shell, no input in a `:command`**: every value is its own
    argument of `ermine-cli`, found in Ermine's bundle first (the
    `~/.local/bin` copies are `/bin/sh` wrappers); the only `:command`s
    are the fixed `:open -w`, `:open -p`, `:jump`, `:prs`, `:term`. The
    log has the verb and the time, never a URL.
  - **Not running** (`ermine-cli` exits 2, cannot connect): a search
    starts `ermine <url>`; the other rows say "Ermine isn't running ·
    Enter starts it". **Not installed**: searches open in the default
    browser. The root runs no process; Tabs and Bookmarks run one call
    each when opened.
- **A bigger viewer.** "cant we increase the size of the viewing area.
  sort of like a floating pane. something that is still keeps the spirit
  and is easy on the eyes". Lists stay the compact panel; the JSON
  viewer, a code hit's lines, a run, Ask's answer, a hit list with its
  preview, a `Ctrl+o` view and Edit and send open **expanded**: the same
  window grown in place and centred, 72 % × 78 % of the screen's visible
  frame (`viewer_width`, `viewer_height`), at most 1400 × 1000, never
  smaller than the panel. Still a floating window (only a move and a
  resize: Tatami leaves it alone).
  - 13 pt monospace, lines 1.35 high, 16 pt padding, the text column
    about 110 characters and centred; the kg preview beside the list.
    Measured: 14 lines visible compact, 35 expanded (1512 × 945).
  - **`Ctrl+Shift+m`** flips a view between expanded and compact and the
    choice sticks per kind (`viewer_expand`). (`Ctrl+Shift+f` formats
    JSON in the note editor.) A compact footer keeps its first keys and
    ends with `Ctrl+Shift+m more room`. Masks are unchanged.

## v3.21.0 — 2026-11-10

- **JSON is formatted wherever it shows.** "some of the json formatting
  is missing on the cloud and other tabs that show json results". One
  formatter, HTTP's (`http::json_text` over `body_spans` and
  `json::pretty`: key order kept, two-space indent, 3.18.0's colours and
  masks), for every view that shows JSON:
  - **Kludge's Cloud**: an S3 object (`cloud s3 get --json`), a Valkey
    value (`cloud valkey get`), a DynamoDB item (`cloud ddb scan`); a
    **DB** value (`db get`); a Kludge note (`notes show --raw`) that is
    JSON. Text that is not JSON shows as before. `Ctrl+c` copies it as
    stored, `Ctrl+j` pretty (now offered on these too). Vault values are
    still never read.
  - **JSON inside JSON.** A string that holds a JSON object or array (a
    DynamoDB attribute, a Valkey session) is formatted below the block,
    under a grey `.payload: formatted from a JSON string`; a value that
    is one JSON string holding JSON opens with `formatted from a JSON
    string`. Each is a block of its own (fold, `Ctrl+y`, `Ctrl+p`,
    `Ctrl+Shift+e`). At most 20, one level.
  - **The JSON viewer is any source's** (`jsonui::print`; Kludge's and
    HTTP's before), not while a run runs, under the 2 MB cap. A text
    body that is JSON as a whole is formatted by the viewer itself, once
    per body. `Ctrl+Shift+e` from outside Kludge opens Kludge's place
    picker through its menu.
  - **A clipboard item or a note, read-only** (`Ctrl+o`, `TextView`): the
    text formatted when it is JSON (`Ctrl+o view JSON` in the footer when
    it looks like it). What is stored, what `Enter` pastes and the note
    are untouched; nothing goes through the note editor.
  - **Masks hold.** A field whose name says secret is masked as in a
    send. A JSON string whose JSON holds one (`"{\"password\":…}"`) is
    masked on its own line too (`secret_span` cannot see inside the
    escapes); a string masked on its line is never expanded. A revealed
    DB value is formatted with every piece secret: every `Ctrl+y`,
    `Ctrl+p` and Open in Kludge temp file (0600) is masked. A secret
    that runs over lines (a clipboard secret, a value Kludge masked) is
    no document while hidden: masked a line at a time it would show each
    line's last four characters.
  - Containers has no inspect or env view and Issei and Artifactory show
    no raw JSON today; the viewer takes theirs if they ever do.
- **A code hit's preview.** "for kg search i get the results of the line.
  can i get function preview or something. cause its tough to read the
  entire path of where i found without opening it".
  - While a list holds code hits (`kg search`, `kg symbol`, an answer's
    code sources) the hit under the cursor is previewed below the list
    (the panel grows six rows; from 960 points wide, to its right): the
    symbol in the accent and its kind, where it is, then its code
    numbered from its first line and coloured (`code::colour`), as many
    lines as fit and `… N more lines`. The lines of the symbol a chunk
    holds (Kludge's `symbol_lines`) are lit; a chunk in no symbol says
    `outside any symbol`.
  - No process per cursor move: a search's hit already has its code (the
    preview is built once per hit, `KludgeSource::hit_preview`). A
    symbol's hit (a signature only) asks `kg show` once after the cursor
    rests on it 400 ms (`wants_lines`); the lines are kept.
  - Kludge's search gives the enclosing symbol's name and kind for a
    chunk, not its signature line (that is `kg show`'s and `kg
    symbol`'s), so the header shows the name and kind.
  - **Paths read file first**: `main.rs:20-28` in the text colour, then
    `repo › src/sources/` dim, the repo by its name (never its absolute
    path); narrower, the middle directories go first (`src/…/kludge/`,
    `…/kludge/`), then the directories (`code::dirs_label`, counted in
    characters). In hit rows (`row_spans` now takes the room), the
    preview and the code view's header. Hovering a hit row shows its
    whole `repo/path:line`; `Ctrl+p` on it copies that.
  - **Code index (kg) › Help** says all of it, keys spelled out.

## v3.20.0 — 2026-11-09

- **The code index gets 3.19.0's treatment.** "can the kg search also
  get the same treatment for coloring and shortcuts". Colour, find,
  copy, browsing keys and Open in Kludge, as the JSON viewer and the
  note editor have them, for Kludge's code hits.
  - **Hit rows in colour** (`kg search`, `kg symbol`, an answer's code
    hits): the symbol in the accent, its kind in grey brackets (`[fn]`,
    `[method]`), the path grey with the file's name in the text colour,
    the lines a number, the score faint (`Tone::Faint`). A hub's and a
    dependency's rows, and a hub's report and a dependency's detail,
    are coloured too (`Source::row_spans`).
  - **A hit's lines are code** (`kg show <t> --json`, Kludge 5.16.0's,
    so they start at the right line; output that is not its JSON shows
    as text, as before). A line-number gutter, the hit's line lit and
    the view centred on it, monospace. A hit with no symbol shows its
    snippet numbered from its line. Notes linking the symbol and
    Kludge's stderr (`the file has changed since it was indexed`) sit
    below the code, unnumbered.
  - **Light syntax colouring** (`src/sources/kludge/code.rs`): a small
    hand-written tokenizer per family, picked by extension: Rust,
    Python, JS/TS, Go, Java/Kotlin/C#, shell, TOML, YAML, JSON; anything
    else plain. Keywords, strings with escapes, line and block comments,
    numbers, types and capitalised names (`Tone::Kw`, `Comment`,
    `Type`). Coloured a line at a time with a state carried between
    lines: block comments (Rust's nested), Python's and TOML's triple
    quotes, Rust's raw strings (`r#"…"#`), JS template and Go raw
    strings; Rust's lifetimes and chars told apart. No syntect or
    tree-sitter (no new crate). Once per body, never per frame; over
    5,000 lines the code is plain.
  - **The same keys as JSON where they mean the same**: the cursor line
    (`Up`, `Down`, `PageUp`, `PageDown`, `Home`, `End`), blocks folded by
    indentation (`Left`, `Right`, `Enter`, `Ctrl+-`, `Ctrl+=`/`Ctrl+0`,
    `Ctrl+1`..`Ctrl+4`; a folded block reads `fn main() {…}  12 lines`),
    `Ctrl+f` find (`2 of 5`, `Enter`/`Ctrl+g` next, `Shift+Enter`/
    `Ctrl+Shift+g` previous). New for code: `Shift` with a move selects
    lines, `Ctrl+y` copies the line (or the lines selected), `Ctrl+p`
    copies `repo/path:line`, `Ctrl+c` the code (not the notes below it),
    `Ctrl+Shift+e` opens `kludge <file>:<line>` at the cursor's line
    through the Ply place picker (`Ctrl+Enter` still opens the hit's),
    `Alt+Down`/`Alt+Up` show the next or previous code hit of the same
    list in place. The footer names the main ones; **Code index (kg) ›
    Help** lists them all, spelled out, before `kludge kg --help`. None
    clashes with the global hotkeys (`Ctrl+Shift+v`, `Ctrl+Shift+Space`,
    `Ctrl+Shift+p`, `Ctrl+Shift+n`, `Ctrl+Shift+c`, the `Ctrl+Shift`
    slots) or the detail's own (`Ctrl+e`, `Ctrl+j`, `Ctrl+k`); the
    chords match exactly (3.19.0's `lead_key`), and `Alt+Down`/`Alt+Up`
    and `Shift` with a move are taken before the plain moves.
  - The JSON viewer's model is shared, not copied:
    `sources/http/jsonview.rs` gains `Doc::code` (indentation blocks,
    `lines_of`, `Folds::go`) and `app/jsonui.rs` draws both.
  - An answer's code source without a symbol no longer carries its "Ctrl+Enter
    opens it" text as a snippet (it is not code); its detail says the same.

## v3.19.0 — 2026-11-09

- **The note editor has basic editor keys.** "the editor we use on
  pluck. does it have some basic editor qualities? i dont want it to be
  a full fledged thing but the idea is a quick way to reference things
  copy paste and get things that require me to open a complete editor."
  egui's text field already moved by word and line, selected, undid and
  redid, and cut, copied and pasted a selection (with Command on macOS).
  New, in `src/editing.rs` (pure text operations, unit-tested) and
  `src/app/editor.rs`:
  - **Find** (`Ctrl+f`): case-insensitive, every match lit, `3 of 7`,
    `Enter`/`Ctrl+g` next, `Shift+Enter`/`Ctrl+Shift+g` previous, `Esc`
    closes it. **Replace** (`Ctrl+h`): `Enter` one, `Alt+Enter` all.
  - **Lines**: `Ctrl+d` duplicate, `Ctrl+Shift+k` delete, `Alt+Up` /
    `Alt+Down` move, on the line or every line the selection touches.
    `Tab` / `Shift+Tab` indent and outdent (two spaces) and no longer
    leave the body; `Ctrl+l` goes back to the label. `Enter` keeps the
    line's indent. `Ctrl+Shift+l` toggles a `- ` bullet, `Ctrl+Shift+x`
    a `- [ ] ` box (again: ticks it).
  - **Format JSON** (`Ctrl+Shift+f`): the selection, or the whole note,
    through HTTP's formatter (two spaces, key order and lexemes kept);
    not JSON says `not JSON` and changes nothing.
  - **Monospace** per note (`Ctrl+Shift+m`), kept in the note
    (`notes.json` gains `mono`, written only when on; older files read
    as off). **Soft wrap** (`Ctrl+Shift+w`), on by default, one setting
    for all notes (`note_wrap`).
  - **Copy the line**: the copy key with nothing selected copies the
    line (also the global `Ctrl+Shift+c`). On macOS, Control+c, x, v, z,
    Shift+z and a now copy, cut, paste, undo, redo and select all in the
    editor, as Command does.
  - **The footer** shows `Ln 3, Col 7 · 12 lines` and the selection's
    length. `Ctrl+/` lists the editing keys in the editor.
  - One editing key is handled per frame, at the front of the frame's
    input; what was typed before it lands first, so fast typing stays in
    order.
- **Open in Kludge, or your editor** (`Ctrl+Shift+e` in a note). The
  note goes to a `0600` file in a `0700` directory of its own
  (`$TMPDIR/pluck-edit-<uid>`), and opens in a Ply pane where Open
  Kludge went last: `kludge <file>` when Kludge is installed, else
  `$VISUAL`/`$EDITOR` through the login shell; without Ply, TextEdit.
  Every save there comes back into the note and is saved as usual. The
  file goes when the editor exits (the pane's command leaves a marker),
  after 12 hours at most, or at the next start (`src/outside.rs`). The
  panel's own copy of a note no longer writes over the store when
  nothing was typed in it (it hid while the outside editor saved).
- **JSON in a detail view can be browsed.** "does pluck json have some
  coloring way to minimize things search copy paste, browse". A pretty
  JSON block in an HTTP or Kludge detail (a send, a provider's body, a
  history entry, a DB value) is drawn a line at a time, 3.18.0's colours
  and masks kept (`src/sources/http/jsonview.rs`, `src/app/jsonui.rs`).
  - Fold: a marker on each object and array (click it), `Left` folds or
    goes to the parent (with nothing to do, back as before), `Right`
    unfolds or goes to the first child, `Enter` toggles, `Ctrl+-` folds
    all, `Ctrl+=`/`Ctrl+0` unfolds all, `Ctrl+1`..`Ctrl+4` show that
    many levels. A folded line reads `{…}  12 keys` / `[…]  40 items`.
    Over 2,000 lines, arrays of more than 50 items open folded.
  - Browse: a cursor line, `Up`/`Down`/`PageUp`/`PageDown`/`Home`/`End`.
  - Find: `Ctrl+f`, the same keys as the note editor; matches in folds
    open them; `2 of 5`.
  - Copy: `Ctrl+y` the value at the cursor (a string unquoted, a
    container pretty), `Ctrl+p` its jq path (`.data.items[3].id`), both
    always masked; `Ctrl+c` and `Ctrl+j` as before.
  - The document is built once per body (a fingerprint of its pieces),
    never per frame, and over 2 MB the body stays as it came.
  - `Ctrl+Shift+e` writes the block at the cursor, pretty and masked,
    to a private temp `.json` and opens `kludge <file>` through the Ply
    place picker; read-only, deleted 30 s after Kludge starts on it (or
    at the next start).
- **Open a request in Kludge.** "also an option to just open on kl
  would help". `Ctrl+Shift+e` on an HTTP request (or in its details)
  runs `kludge --tab http --request <path> --profile <HTTP's profile>`
  with Kludge 7.4.0 (the request in Kludge's HTTP tab; nothing sent or
  saved) through the place picker, and `kl http` (the tab) before 7.4.0,
  saying `Kludge 7.4.0 opens the request itself`.
- **Issei › Token** (Issei 2.2.0; below it one dim row, `needs Issei
  2.2.0`). A new top-level Issei row after Doctor (Help and Open Issei
  move down one): the work token's status (`issei token --json`: `token:
  cached, expires in 42m · host`, or Issei's stderr line), Refresh
  (`--refresh`), Test (`issei token test [KEY] --json`, a line per step
  and the error; exit 1 still read), Set Jira token and Set client
  secret (the hidden value field; the value on stdin only to `issei
  token set --jira|--client-secret -`), Clear… (Jira token, client
  secret, cached token; press twice), and Settings (`issei settings get
  --json`, the 14 work keys; an ordinary key saved with `settings set
  KEY VALUE`, a secret one always as `settings set KEY -` on stdin;
  Issei's refusal shown under the setting; secrets as `********`).
  `--print` is never used; the log keeps the verb, the exit code and a
  masked stderr line only (`src/sources/issei/token.rs`).

## v3.18.0 — 2026-11-09

- **HTTP is its own entry on the main menu.** "maybe http just needs to
  move out of kludge and be an http tab on the main menu". The launcher
  lists **HTTP** right after Kludge, whenever the `kludge` CLI is found:
  Profile, Collections, Token presets, History (the last 50 sends;
  `Enter` shows one, its secrets masked until `Ctrl+e`), Providers,
  Import curl, Import file… and Help. It is the same tree over the same
  CLI as before, now built with HTTP's own menu. The Import curl form
  and the file scan moved out of the Kludge source into
  `src/sources/http/`.
  - Kludge's menu no longer lists HTTP. For this release its old place
    is a dim "HTTP moved to the main menu" row, and `Enter` there opens
    HTTP.
  - New optional `http_hotkey` (empty: off), in Settings › Hotkeys as
    "Show HTTP".
  - HTTP has its own profile, `http_profile`, picked at HTTP › Profile
    or in Settings › HTTP. A config from before 3.18.0 starts it as
    `kludge_profile`, which Kludge keeps for Cloud. The Import curl
    form's last collection is now `http_import_collection`; the old
    `kludge_import_collection` still loads and is rewritten.
- **A response body reads as JSON.** "can the response have some basic
  json formatting. it is hard to read." A send now runs `kludge http
  send <path> -i --json`, and its view lists the status line, each
  header on its own line, then the body.
  - When the content type says JSON, or the body parses as JSON, it is
    pretty-printed with a two-space indent and keys in the order they
    came. Strings and numbers are kept byte for byte, using a small
    formatter rather than `serde_json`, so no dependency was added.
  - Keys, strings, numbers, `true`/`false`/`null` and punctuation are
    coloured in muted tones mixed into the text colour, so they read on
    light, dark and custom themes alike.
  - A body over 2 MB, or one that isn't JSON, is shown as it came (the
    2 MB case with a note). Kludge's stderr notes are dim below.
  - Only what Kludge returned is formatted. Secret headers and every
    secret-named JSON field stay masked until `Ctrl+e`.
  - `Ctrl+c` copies the body as received, and **`Ctrl+j`** copies it
    pretty-printed. It is not `Ctrl+Shift+c`, because that is the global
    copy chord. Either copy stays out of the clipboard history when
    anything was masked.
- **Providers (Kludge's "adapt").** "kludge runs adapt which is a very
  customized way of running can it be included?" HTTP › Providers lists
  the provider names from Valkey (`kludge http providers --json`), and
  typing filters them.
  - `Enter` shows the body Kludge would fill (`providers show --json`),
    formatted as above.
  - `Ctrl+Enter` sends the runprovider request with it (`http send
    <path> -i --json --provider <name>`), into the same view.
  - The runprovider request is the collection request whose URL ends in
    `runprovider`. With more than one, the first row picks it, and the
    pick is kept per profile (`http_runprovider`). With none, the row is
    Kludge's own line.
  - Without Valkey or the Cloud addon, the level shows Kludge's stderr
    line.
- **Edit and send.** "can i edit the request/headers when i send?"
  `Ctrl+Shift+Enter` on a request, or in its details, opens a form: the
  method, the URL, the request's headers (a row each, `Ctrl+n` adds,
  `Ctrl+Backspace` removes; the collection's own headers are listed
  read-only) and the body (pretty when JSON; a form or multipart body is
  read-only).
  - `Ctrl+Enter` sends it once, with only what changed, as `kludge http
    send <path> -i --json --edit -` with the JSON on stdin (`{}` when
    nothing changed).
  - Nothing is saved to Kludge, and the form says so.
  - Secrets stay `********`. Left as they are, Kludge keeps the saved
    values. A changed field that still holds a mask is stopped with
    "this field holds a secret; edit it in Kludge", so Pluck never
    reveals one.
  - Kludge's refusal (exit 2) shows under the form, which stays open.
  - It needs Kludge 7.3.0. An older Kludge gets "Edit and send needs
    Kludge 7.3.0 (this is 7.2.0)".
- **A new pane next to where the project runs (Ply 3.3.0).** "can it
  look for where the project is running or maybe ask the session where
  i want to open the pane not just the current one". Issei's "Where
  should this run?" and Kludge's picker now start with one row per pane
  of a live Ply session inside the project, "new pane next to
  <session> · tab N · <dir> · <what runs>", sessions with a window open
  first.
  - `Enter` runs `ply run <s> --split right --at <pane>`, adding
    `--at-title` when Pluck named that pane. The new pane lands beside
    it, in whichever tab holds it.
  - Then come each open window's "new pane here", then its "new tab",
    then the rest as before.
  - The default is the first such pane in an open window. A remembered
    new pane is kept by its session (`ply-at:<session>`), since pane ids
    change.
  - If Ply says the pane changed, Pluck lists again and tries once more.
    If the pane is floating or gone, the run goes to a new tab of that
    session and the footer says so. Any other refusal is shown as Ply
    said it. A refused "new pane here" now says so too.
  - Ply 3.3.0 doesn't mark floating panes in `ls --json`, so one may be
    offered and then refused.
  - Below Ply 3.3.0 the picker is as in 3.17.4.
- **Issei 2.1.0's venvs.** Issei 2.1.0 runs each app in the Python venv
  it finds from the command's directory up to the project root, or in
  the one the app's new venv setting names. Pluck now shows which.
  - A launch's pre-flight `info` line (`venv: ~/src/app/.venv (found in
    ~/src/app)`, `(set)`, `, via bin/activate`) is dim. It never counts
    as a warning and never brings the `--force` offer. A level Pluck does
    not know is shown the same way.
  - Under the plan's `starting …`, each app gets `venv <path> (found in
    <dir> | set)[ · via activate]`. A Python app with none gets `venv
    none`.
  - The new no-venv warning (`python app: no venv found …`) shows whole
    and keeps the `Ctrl+Enter` `--force` offer. A venv setting that is
    not a venv is a pre-flight error.
  - An app that exits on an import error shows its `fail` reason whole,
    a part a line: the venv it ran in, the `python` it got, and the
    `issei app set <project> <app> --venv <path>` that fixes it. The
    footer has the reason on one line.
  - Projects › app › Details shows the app's venv and activate settings
    read-only, with that command. Changing them stays in Issei.
  - Paths show the home dir as `~`. Everything keys off what Issei
    prints, so an older Issei reads exactly as before.

## v3.17.4 — 2026-11-06

- **Artifactory takes three settings: Base URL, Repository, Package
  prefixes.** Settings › Artifactory lists them in that order, each with
  an example (`artifactory.example.com`, `pypi-prereleases-local`,
  `xxx-xxxx-`). "Alias" is now **Package prefixes**; its config key stays
  `artifactory_alias`, so existing configs load unchanged.
  - **Repository** (`artifactory_repo`, a comma-separated list) narrows
    the listing to `auto-trashcan/<repo>/`. AQL matches the path
    `<repo>` or `<repo>/*`, which a non-admin's query may need. The file
    list asks only each repository's folder. Restores still go back
    where each file was deleted from. With no repository set, the whole
    trash can is listed as before, and a row says a repository is
    recommended.
  - **Base URL** is taken as typed, with `https://` assumed. Every call
    is `<base>/api/…`, and a JFrog Platform host serves that under
    `/artifactory`. So a URL that does not end in `/artifactory` is
    pinged as typed, then with `/artifactory`, and the one Artifactory
    answers is used (the Refresh row says so). When neither answers, the
    listing says so with both URLs. Nothing is guessed.
  - **Test connection** names each URL it pinged, says which base it
    uses, suggests the `/artifactory` form when neither answered, and
    checks each repository's folder in the trash can.
- **Creating or rotating the recovery key seals Pluck right away.**
  Settings › Security and `pluck recovery create | rotate` ask the
  running daemon to seal its store key to the new recipient, using the
  key it already holds (a new `Seal` request; the Keychain is not read
  again). Before, Pluck stayed unsealed until the daemon restarted. The
  status then shows "sealed to the current key". When it cannot seal
  (Pluck not running, its store closed), it says so and names `pluck
  store seal`.
- **Recovery status says what is wrong and how to fix it.** "sealed to
  an old key (or not yet); it reseals at its next start" is now one of
  three lines, each ending with the product's seal command (`pluck
  store seal`, `kludge db seal`, `issei store seal`, `ply store seal`,
  `ermine store seal`):
  - "not sealed yet" when there is no sealed key;
  - "sealed to an older key" when the status names the old one;
  - "not sealed to the current key" when it cannot tell.
- **A run from Pluck lands in the Ply window you already have open.**
  The picker lists each session with a window open first, most recently
  used first, twice: "<session> · new pane here" (`ply run --split
  right`, beside its focused pane, the default) and "<session> · new
  tab". Choices that will open a window say "opens a new window". A
  remembered place wins only while its session has a window open.
  Otherwise the default is the open window's new pane, not a new
  session. When Ply refuses the split (the focused pane is floating),
  the run goes to a new tab of the same session instead, and the log
  says so. A new pane is kept as `ply-pane:<session>`; older
  `run_places` values still load.
- **Go to the running one (Ply 3.2.0).** `Ctrl+g` on a Running in Ply
  row, or its detail, runs `ply focus-pane <pane> --session <s> --title
  <t>`. That makes the pane's tab active and raises its window. When
  you launch the same project, env and mode again, the picker's first,
  highlighted choice is "Go to the running one (<session> · tab N ·
  pane M)". If Ply refuses, its reason shows in the row's detail, and
  "no such pane" marks the row ended. Older Ply behaves as before.
- **Issei 2.0.7's run output.** When Issei put back the backup an
  earlier run left, the `.env` line says ", the backup run <N> left was
  put back first". The new `.env` refusals (another launch holds it, a
  backup nobody claims, a backup that could not be put back) show in
  full as the run's error. The new "no .venv" pre-flight warning offers
  `Ctrl+Enter` to launch with `--force`, like the other warnings. Older
  Issei shows exactly what it did before.
- **Scratch daemons leave Ply alone.** An isolated daemon
  (`PLUCK_ISOLATED`, the tests') no longer lists or reaps Ply sessions
  at start. Its `ply ls` could reach the user's own Ply, or start a
  daemon of its own. The end-to-end tests now give every daemon and
  client a scratch recovery key file and Ply runtime and state dirs.
- **docs/upgrade-all.md** says which Keychain prompts have Always Allow.
  "Change Certificate Trust Settings" takes only your password, and
  "Keychain wants to unlock" has only OK. After a plain Allow, run
  `<product> store unlock` (`kludge db unlock` for Kludge). Afterwards,
  run the seal command of any product `pluck recovery status` shows as
  not sealed.

## v3.17.3 — 2026-11-05

- **Issei's doctor says how it read Kludge.** Issei 2.0.6 reads Kludge
  7.x's encrypted store through `kludge`'s own CLI. Pluck's Issei doctor
  view shows `via`: the repos counted through kludge, Kludge's own line
  when it did not answer (instead of "0 repo(s) indexed"), or that the
  store is encrypted and no `kludge` is on PATH. Older Issei reads as
  before.

## v3.17.2 — 2026-11-05

- **Recovery status reads Ermine.** Ermine 2.0.0 shipped its store, so
  `pluck recovery status` and Settings › Security read `ermine store
  status --json` (only `recovery`) instead of "pending its release"; an
  older Ermine says `needs Ermine 2.0.0`, and a store Ermine could not
  open shows Ermine's own line (no key here, a key that does not open
  it, a build not allowed yet).

## v3.17.1 — 2026-11-05

The follow-ups to the security pass, now that Kludge 7.1.0, Issei 2.0.5
and Ply 3.0.x are out. **Install it at the screen**: the new build's one
Keychain prompt needs you (`./scripts/install.sh --upgrade`, then *Always
Allow*).

- **Live tests leave the real tools alone.** The ignored live tests that
  drive the user's own Ply, Kludge and Issei now skip unless
  `PLUCK_LIVE_REAL_TOOLS=1` is set, so a broad `cargo test -- --ignored`
  can no longer open sessions or send requests with them.
- **A second unreadable `items.json` no longer overwrites the first
  aside copy**: it gets `items.json.corrupt-<unix secs>`.
- **The containers test proves side by side without a clock**: each fake
  engine waits for the other, so a busy machine cannot fail it.
- **Pluck is described as the hub it has become.** The README, Settings ›
  About and Cargo.toml's `description` now say "one key to reach
  everything: clipboard history, notes and secrets, Kludge, Issei, Ply,
  Tatami, containers and Artifactory". No names, paths, ids or commands
  change.
- **Every rebuild is a new binary to the Keychain.** With no team ID,
  macOS files the data key's access by cdhash, so a new build can read
  it only after one "Always Allow".
  - The daemon, `pluck doctor` and every other command now read the data
    key with Keychain dialogs off (`SecKeychainSetUserInteractionAllowed
    (false)`) and give up after 5 s.
  - A build that has not been allowed yet, a locked login keychain, or a
    Keychain that does not answer keeps the store closed. It never
    prompts, hangs or mints a key. The panel (in the history and notes,
    footer and empty list), `pluck doctor` and the log show one line:
    "Pluck's data is locked: run `pluck store unlock` in a terminal".
    The log line also carries the Keychain's own words.
  - Secret values are read as before, when you pick one.
- **`pluck store unlock [--json]`** reads the store key in the
  foreground, with the Keychain's dialog allowed. It proves the key
  opens the encrypted files, then reads it again with dialogs off, so
  "Allow" is told apart from "Always Allow". It never writes or makes a
  key. It prints `unlocked: this build reads the store key (account …)`,
  or that there is nothing to unlock yet.
- **`pluck store backup LABEL [--json]`** copies the data files and the
  sealed key into `~/.pluck/backup/LABEL/` (0700/0600, written to a tmp
  dir, then renamed).
  - Encrypted files are copied as they are, and each is checked with the
    key.
  - A plaintext data file would be encrypted on the way in.
  - The newest two backups are kept.
- **`pluck doctor --json`**: the store (open, source, account, its line,
  the Keychain's words), modes, the recovery seal, and the daemon's pid,
  version, counts and store state. Never data or key material.
- **The installer never leaves the running Pluck worse off**
  (`install.sh`, both modes). In order:
  1. It stages and signs the new build in `dist/`.
  2. It runs `<staged> store unlock` in the foreground, after a line
     saying macOS will ask once. On Deny or any failure it stops: the
     running daemon and the installed app are untouched, and it says why.
  3. It reads the counts the daemon has now, then runs `store backup
     pre-<version>`.
  4. It keeps the installed app as `/Applications/Pluck.app.prev` (the
     bare binary as `pluck.prev`).
  5. It copies the staged bundle in byte for byte (`ditto`), so the
     cdhash is the one just allowed, and restarts the daemon.
  6. It checks with `doctor --json` that the daemon runs the new version
     with its store open, the same pinned, Secret and note counts, and no
     smaller history.
  7. If not, it puts `Pluck.app.prev` back, restarts it and says why
     (exit 1).

  `PLUCK_APP_DIR` moves the app, for scratch runs. A relative or
  absolute `PLUCK_BIN` now both work: an absolute one used to get the
  repo path in front of it.
- **No key across an exec.** Pluck's daemon is restarted by launchd
  (`kickstart -k`), never by re-exec'ing itself, so there is no parent
  to hand the key to (`--key-fd`). A restart of the same build does not
  ask, because its cdhash was allowed.
- **`PLUCK_TEST_KEY` is proved against the files** (debug builds only),
  like the Keychain's key. A wrong one leaves the store closed instead
  of starting an empty history over it.
- **Kludge 7.1.0: queries on stdin.** The typed text of `notes search`
  (text and related), `kg search`, `kg symbol` and `kg show` (typed, or
  a code hit's symbol), including Ask Kludge…'s searches, goes to Kludge
  on stdin with `-` in its place, never in argv. Pluck reads `kludge
  --version` once per panel. A Kludge below 7.1.0 gets argv as before.
  `kg why`, `kg neighbourhood` and `kg links` take no `-` in 7.1.0 and
  keep argv. `docs/security.md` says so.
- **The other products' new lines are hints, never a bare failure or an
  empty list.** Pluck never runs an unlock, recover, import or `--apply`
  itself.
  - Kludge 7.1.0's `this build cannot read the store key without a
    prompt` shows "Open a terminal and run `kludge db unlock`".
  - Issei 2.0.2's three Keychain lines (`not yet allowed`, `the login
    keychain is locked`, `could not be read from the Keychain`) show as
    they are.
  - Issei 2.0.3's `the store is in use by …` shows with "(try again in a
    moment)".
  - Ply 3.0.x with its saved state locked still lists its sessions, each
    with "Ply's saved state is locked: run `ply store unlock`". Pluck
    sees this in `ply ls`'s stderr, or from 3.0.0 in `ply store status
    --json`'s `state` (3.0.4's `ls --json` says nothing).
- **Recovery status for every product.** `pluck recovery status` and
  Settings › Security show each product with its version:
  - Ply 3.0.0+: `ply store status --json`'s `recovery` and `state`, and
    nothing else.
  - Kludge 7.1.0+: `kludge db seal --check --json`.
  - Issei 2.0.0+: `issei doctor --json`'s `store.recovery`, never
    `--apply`.
  - Ermine: "pending its release".
  - Older versions say what they need (`needs Ply 3.0.0`, `needs Kludge
    7.1.0`, `needs Issei 2.0.0`).
  - A Kludge or Issei store that would not open shows its hint.
  - Pluck's own line adds the locked line when the daemon's store is
    closed.

## v3.17.0 — 2026-11-05

The security pass shared by every product (`docs/plans/security-baseline.md`).
Pluck's data key moves into the Keychain, every file under `~/.pluck` is
owner-only, the store can move to a new Mac, and a recovery key opens it
without the Keychain. What leaves Pluck is listed in the new
`docs/security.md`.

- **The data key is in the Keychain.** Login keychain, service
  `dev.dhishumb.pluck`, account `db-key`. There is no key file any more.
  At the first start of 3.17.0 the daemon writes the old `~/.pluck/.key`
  into the item, reads it back, checks that the read-back key decrypts
  `items.json` (or another encrypted file), and only then deletes
  `.key`. If any step fails it keeps `.key`, keeps using it, and logs
  one line. The log line never contains key material.
  - A data dir other than `~/.pluck` (a scratch `$PLUCK_HOME`) uses
    account `db-key-<first 12 hex of sha256(the dir)>`, and its Secret
    values use `<id>-<same hex>`. Tests and scratch daemons can never
    read, overwrite or delete your items.
  - Accessibility: the item is in the login keychain, which is never
    iCloud synced. `WhenUnlockedThisDeviceOnly` would need the
    data-protection keychain and an entitlement that a self-signed
    binary cannot have.
  - With no Keychain (an SSH session, a locked keychain), the log and
    `pluck doctor` say so and the encrypted files stay closed. Nothing is
    read, moved aside, swept or written, and Pluck never falls back to
    plaintext.
  - If the data is encrypted and there is no item, or the item does not
    open it, Pluck makes no new key. It stays closed and says to run
    `pluck store recover` or `pluck store import`.
- **`pluck doctor`** shows:
  - where the key is (Keychain, `.key` not moved yet, or CLOSED) and its
    account;
  - whether every file is owner-only;
  - the recovery seal;
  - the daemon's counts.
  It never shows data or key material. `pluck doctor kludge` is
  unchanged.
- **Owner-only files.** `main` sets `umask 077` first. On every start the
  daemon tightens `~/.pluck` and its subdirectories to 0700 and every file
  to 0600: blobs, logs, `config.json`, `pluck.lock`, and `launchd.log`
  (which launchd creates). `atomic_write` sets 0600 even over a stale
  tmp file. The socket stays 0600, and every connection's peer uid is
  checked (`getpeereid`).
- **A new Mac.**
  - `pluck store export FILE`: every data file plus the Secret values in
    one file (0600). It is encrypted with XChaCha20-Poly1305 under an
    Argon2id key from a passphrase (64 MiB, 3 passes, stored in the
    header). The passphrase is asked twice, must be 12 characters or
    more, and comes from the terminal with echo off or from stdin, never
    argv or env. The Keychain key is never exported.
  - `pluck store import FILE [--replace]` runs with the daemon stopped,
    holding its lock. It checks the passphrase, re-encrypts under this
    Mac's key, puts the Secret values into this Mac's Keychain, then
    swaps the files in. It refuses when there is data already, unless
    `--replace`, which keeps the current files in
    `before-import-<stamp>/`, still encrypted, with their Secret values.
    A wrong passphrase touches nothing.
  - The messages follow Kludge 7.0's (`docs/plans/pluck-move-mac.md`).
- **The recovery key.**
  - `pluck recovery create` makes an age X25519 pair and prints the
    secret `AGE-SECRET-KEY-1…` once. The secret is never stored, logged
    or added to history. The recipient goes to
    `~/.config/dhishumb/recovery.pub` (0600, dir 0700;
    `$DHISHUMB_RECOVERY_PUB` overrides it). `create` refuses if a
    recipient already exists.
  - `rotate` replaces the pair. Old copies still open with the old key.
  - `status` lists each installed product as sealed to the current key,
    sealed to an old one, or unknown:
    - Pluck, from its own `db-key.age`;
    - Kludge 7.1.0+ through `kludge db seal --check --json`, otherwise
      "needs Kludge 7.1.0";
    - Issei 2.0.0+ through `issei doctor --json`'s `store.recovery`,
      otherwise "needs Issei 2.0.0";
    - Ply and Ermine: "pending their release".
  - The daemon seals its data key to the recipient at every start
    (`~/.pluck/db-key.age` and `.recipient`, 0600); `pluck store seal
    [--check]` does it by hand.
  - `pluck store recover` reads the secret from the terminal with echo
    off, or as one stdin line. It opens the blob, proves the key opens the
    files, and writes the key into the Keychain. It never replaces an item
    that already opens the files.
  - **Settings › Security** has the same three actions. A new secret is
    masked: Ctrl+e reveals it, Ctrl+c copies it without it entering
    clipboard history, and closing the view clears it. Rotate needs a
    second press.
- **Kludge 7.0 and Issei 2.0 say why a store is closed.** When either
  tool cannot open its store, Pluck's views show the tool's own stderr
  line as the row's hint instead of an empty list or "failed". That
  covers no Keychain (for `keychain locked`, a sentence about unlocking
  it is added), no key, and a key that does not open the store. When
  Kludge refuses a one-time encryption, the hint is `Kludge needs a
  restart to encrypt its store: kludge server restart`. Pluck never runs
  `server restart`, `db recover` or `store import` itself. `pluck doctor
  kludge` shows the same hints.
- **Logs keep an hour.** `pluck.log` and `launchd.log` drop records
  older than an hour, trimmed in place at start and every 5 minutes.
  ERROR and panic records are kept for a day. The 1 MiB rotation and
  `pluck.log.1` are gone; a 4 MiB cap remains as a safety net. The panic
  hook now writes `ERROR panic: …`.
- **Nothing sensitive in logs or other apps' clipboards.**
  - A Secret's label is no longer logged.
  - An unexpected daemon answer is logged by its kind, never its
    contents.
  - serde errors and panic messages are logged without their quoted
    values.
  - Copies kept out of history (tokens, revealed values, the recovery
    key) are marked `org.nspasteboard.ConcealedType`, so other clipboard
    managers skip them. They also carry Pluck's own type, which every
    Pluck daemon skips, so a copy from the Settings window never enters
    history either.
  - An isolated daemon never writes the clipboard.
- **Artifactory through curl.**
  - `-q`: `~/.curlrc` is not read.
  - TLS only; plain `http://` only to localhost.
  - No login in the URL.
  - curl's environment is only proxy, CA and locale settings.
- Other fixes:
  - The Plyterm temp script is 0600 and created new.
  - `open` is run by absolute path.
  - The installer imports the signing key for `codesign` only (no `-A`).
    To narrow an existing `pluck-codesign` key, edit its Access Control
    in Keychain Access.
  - `uninstall.sh --purge` also deletes the data key's items.
- **Dependencies.**
  - `cargo update`; base64 0.23, global-hotkey 0.9.
  - New: age 0.11 (0.12 adds a vulnerable crypto-bigint), argon2 0.6,
    sha2 0.11, zeroize.
  - `cargo audit`: 0 vulnerabilities. The memmap2, tokio and yanked
    clipboard-win warnings are cleared by the update. Two "unmaintained"
    build-time proc macros of age are ignored, with reasons, in
    `.cargo/audit.toml`.
  - `scripts/audit.sh` is the fifth release gate.
- Under the hood:
  - Code: `crypto::{Vault, Keychain, resolve, init, KeyState}`,
    `paths::{key_account, dir_tag, tighten, create_private_dir}`,
    `recovery.rs`, `transfer.rs`, `storecli.rs`, `secret_input.rs`,
    `settings_security.rs`.
  - `ipc::Request::Doctor` and `Response::kind`.
  - `migrate::run` writes under the Keychain key.
  - Unit tests use a fixed key and a temp data dir under `cargo test`.
    They never reach the Keychain, `~/.pluck` or
    `~/.config/dhishumb`.
  - The end-to-end tests use `PLUCK_TEST_KEY` (debug builds with
    `$PLUCK_HOME` only).
  - `tests/keychain_scratch.rs` proves export, import, seal and recover
    on the real Keychain under scratch accounts only. A drop guard
    removes every item it made.

## v3.16.1 — 2026-11-05

Pluck adopts Ply 2.8.0 (protocol 18), which answered 3.16.0's asks. With
Ply 2.7.0 everything works as in 3.16.0.

- **A checked close.** With Ply 2.8.0, `Ctrl+k` on a **Running in Ply**
  row runs `ply close-pane <id> --session <s> --title <the tab's
  title>`, after the same `ply ls` check as before. If the pane has
  changed hands in between (another session, another title), Ply closes
  nothing and the footer says `demo-shop · local · run: that tab is no
  longer Pluck's launch; nothing closed`. Pluck reads the title from
  `ls --json`'s `name` (what `ply run --title` set), never the
  terminal's own `title`.
- Fixed: Ply 2.8.0's plain `ply ls` writes `* demo  (1 window)` for a
  session a window shows. Pluck read that whole line as the session's
  name, so a Containers terminal in Plyterm could miss the session it
  had just opened once a window showed it (`Plyterm did not open
  session …`) or miss an earlier one it should have deleted first. The suffix is now read
  as the window count and is not part of the name. The leftover
  cleanup (`reap`) still reads `ls --json`'s `windows_open`; its plain
  fallback reads the suffix and, without one, deletes nothing it is
  not sure of.
- Ply 2.8.0 logs its daemon start-up on stderr, so `ls --json`'s
  stdout is only the JSON; Pluck still skips that line for 2.7.0.
- Under the hood:
  - Code: `ply::CHECKS`, `close_args`, `close(…, checked)`,
    `Probe::version`; `terminal::parse_ply_sessions` and
    `windows_suffix`.
  - Tests: every live test that starts a scratch plyd now stops it on
    the way out, pass or fail, with `ply daemon stop --force` under
    exactly the scratch env (`ply::tests::ScratchPly`, a drop guard).
    The guard first checks that the socket, `XDG_RUNTIME_DIR`,
    `PLY_STATE_DIR` and `HOME` are all under the scratch dir, and runs
    nothing otherwise. The Ply live test also sends two deliberately
    mismatched closes (another session, another title) to a real 2.8.0
    daemon and checks that nothing closed.
  - Plan: `docs/plans/pluck-ply.md`, "3.16.1".

## v3.16.0 — 2026-11-05

Pluck, Ply, Issei and Kludge, tied together. "when i do a run or debug
session in issei where will it open? right now it opens inside pluck
which is not really feasible since logs might not fit well. can we
somehow tie it to plyterm and give user a prompt to choose where the
run session should run? … this can also be extended for edits using
kludge." Needs Ply 2.7.0 for the Ply parts and Issei 1.8.0 for env
policies; with older ones everything works as in 3.15.0.

- **Where should this run?** With Ply 2.7.0, `Enter` on an Issei launch
  or profile asks where it should run, in this order:
  - the Ply sessions with a pane inside the project's root (`demo · tab
    1 · ~/src/demo-shop/api · idle`);
  - your other live sessions, most recently used first;
  - the sessions on disk;
  - **New Ply session demo-shop in ~/src/demo-shop**, named after the
    project and made unique (type a name for another);
  - **Here in Pluck**, the run view as before.
  The place you picked last for the project is highlighted, so `Enter`
  twice launches there. Prod still asks twice.
- **A new tab, never typing.** A launch in Ply is `ply run <session>
  --tab --cwd <root> --title "demo-shop · local · run" --keep -- issei
  launch …`, with Issei's own output in the terminal and the launch PATH
  handed on. The tab stays open when it ends, so the log can be read.
- **Running in Ply.** Each launch Pluck started there is a row at the top
  of Issei › Run with its session, tab, time and state (running, ended,
  or ended with its tab held), read from `ply ls --json` every 2 s while
  the panel shows Issei. `Ctrl+k` closes its pane through Ply (SIGHUP),
  so Issei stops the apps and puts each `.env` back. Pluck closes only a
  pane it started, and only after `ply ls` shows it with the title Pluck
  gave it. A launch in Ply outlives Pluck, and the restore at daemon
  start leaves it alone.
- **Kludge opens the same way.** Open Kludge and a code hit's
  `Ctrl+Enter` (a search's, an answer's code source) ask which session
  to open Kludge in, the sessions in the hit's root first, and open it
  in a new tab there; there is no in-Pluck choice for an edit. Open
  Issei does the same for Issei's TUI.
- **Issei 1.8.0's env policy.** Under Projects › app, **Env policy:
  replace (inherited)** opens `replace`, `issei-wins`, `project-wins`
  and `inherit` (`issei app set … --env-policy …`). Each launch's hint
  names the policy it will use, `Ctrl+p` on a launch picks a one-off
  one for its next launch (`--env-policy`, here or in Ply), and the run
  view's `.env` line says `project-wins, 3 keys kept`.
- **A compact run view.** It used to take the panel's full height
  whatever level it came from, open at its first line and never follow
  the output. Now it keeps the panel's height (at least 5 rows, at most
  your Rows setting), draws its output at 11 pt, follows the newest
  line until you scroll up (`End` follows again, `Home` goes to the
  top), and keeps its `running · 12 s` line in view.
- With an older Ply, or none, a launch runs in the panel and its view
  starts with `Ply 2.7.0 or later runs this in a Ply tab`; Open Kludge
  and Open Issei type into a session as before and say the same.
- Fixed: on Ply 2.7.0 the Containers source's leftover `pluck-*`
  sessions were never cleaned up, since plain `ply ls` now marks every
  live session `*`; `reap` reads `ls --json`'s `windows_open`.
- Under the hood:
  - Code: `ply.rs` (the picker's rows, `ply run`, `close-pane`,
    `ls --json` past the daemon's start-up line, which Ply prints on
    stdout); `sources/issei/inply.rs`; `Runner::run_env`;
    `Source::take_preselect`; config `run_places`; `Item::Hit::root`.
  - Tests: fakes on shapes measured from scratch Ply daemons and a
    scratch Issei store, and a live `#[ignore]` test that launches a
    fake project in a scratch Ply tab once per policy, checks the merged
    `.env`, closes the pane and finds the `.env` back byte for byte.
  - Plan: `docs/plans/pluck-ply.md`.

## v3.15.0 — 2026-11-05

**Artifactory**, the launcher's last entry: what was deleted into
Artifactory's trash can under your alias, and putting one version back.
"one more entry called artifactory … look in the trash can. have all
items under a certain alias (xxx-xxxxxxx-<package name>) be listed. it
will have a tar gz and whl. pressing a key restores them."

- **Packages, then versions.** One row per package under
  `artifactory_alias` (`xxx-xxxxxxx-`, or a comma-separated list), with
  how many of its versions are in the trash can and when the newest was
  deleted. Inside, its deleted versions, newest deletion first. Each row
  shows its files (`tar.gz · whl`, or `whl only (no tar.gz)`), when and
  by whom it was deleted, and the repo it came from. `Enter` shows each
  file's original path, size and deleted time. Typing filters the
  packages.
- **`Ctrl+Enter` twice within 3 s restores that version only**: its
  `.tar.gz` and `.whl` together, each back to the repo and path it was
  deleted from. Each file's result is reported, and a partial restore
  says so: `restored`, `already gone from the trash can` (404), `already
  exists: left as it is` (Pluck checks first and never restores over a
  file), or `not allowed` (400 or 403: restoring needs Manage permission
  or an admin). The list is read again afterwards.
- **Names match as Python spells them.** `-`, `_` and `.` count as the
  same and case is ignored, so `xxx_xxxxxxx_pkg-1.2.3-py3-none-any.whl`
  and `xxx-xxxxxxx-pkg-1.2.3.tar.gz` are one version. Versions are read
  as PEP 440 reads them (`1.0-1` is `1.0.post1`).
- **Your login.** **Update credentials** asks for the user ID, then the
  password, API key or identity token, in the search field (the
  password as dots; empty keeps what is saved). They are kept encrypted
  in `~/.pluck/artifactory.json` (0600, like `items.json`), never logged
  and never on a command line: Pluck runs `/usr/bin/curl` with its
  config on stdin. The user ID is shown masked; the password never is.
- **Test connection** checks the server (ping), the login, the trash
  can and AQL, one line each. When your instance refuses AQL, Pluck
  lists the trash can's files and their properties instead, and the
  Refresh row says which way it listed.
- **Nothing is ever blank.** With no URL or alias set, the top row says
  what to set and opens Settings. With no login it says `Enter: set
  credentials`. A 401, a 403 or a network error is shown as such.
- Settings → **Artifactory** (URL, alias) and Hotkeys → **Show
  Artifactory** (`artifactory_hotkey`, off by default).
- Under the hood:
  - Code: `sources/artifactory/` (`mod.rs` the source, `api.rs` the REST
    calls through curl, `names.rs` PEP 503 and 440, `creds.rs` the login
    file); `KeyEditor::secret_fixed`; `Event::ShowArtifactory`. No new
    crate.
  - Tests: a fake Artifactory on 127.0.0.1 that the real curl talks to;
    fixtures `artifactory-*`. No real host was contacted.
  - Plan: `docs/plans/pluck-artifactory.md`.

## v3.14.3 — 2026-11-05

Kludge 6.12.0: Pluck stops working around three things Kludge now does
itself. Kludge masks its own HTTP history, `kludge ask --dry-run` names
the agent an ask would use, and a code source carries its root. Kludge
6.10.0 and 6.11.0 still work as in 3.14.0. Every shape below was
measured on a scratch Kludge store (fake notes and code, fake secrets
such as `Bearer fake-token-123`, sends to a throwaway localhost server),
with Kludge's echo agent.

- **An HTTP source's history entry is masked by Kludge.** With 6.12.0,
  `kludge http history show` masks secrets itself:
  - Authorization keeps its scheme (`Bearer ••••••••`).
  - Cookie, Set-Cookie and secret-named headers are masked.
  - Secret JSON fields are masked in place, in the request and the
    response.

  Pluck draws Kludge's masks hidden, with `masked by Kludge` in grey
  below. `Ctrl+e` fetches the entry again with `--reveal`, and it is
  masked again when you leave it or the panel hides. `Ctrl+c` copies
  the revealed entry, kept out of the clipboard history. Kludge's
  `secret values masked` line is not shown as an error. With an older
  Kludge, Pluck still hides what looks secret itself.
- **The Ask row names its agent.** The first time you type a question
  (then at most once a minute), Pluck runs `kludge ask --dry-run --json`
  on a thread. It retrieves nothing and calls no model. The Ask row's
  hint then says `Enter: ask aalpaca from your notes, code and HTTP
  history`. With no agent it says `no agent configured: set [search]
  ask_agent (kludge config edit)` before you ask, and an `ask_agent`
  that names a missing agent says ``no agent `x` in [[agents]] ([search]
  ask_agent)``.
- **Check Kludge and `pluck doctor kludge`** say `ask: available (agent
  aalpaca, ollama, from chat default)`, or Kludge's reason there is no
  agent, from `kludge ask --dry-run --json`. They no longer read
  Kludge's TOML on 6.12.0, and never run a real ask. With 6.10.0 or
  6.11.0 they fall back to `ask --help` and the config, as before.
- **A code source opens from its own root.** 6.12.0's code sources say
  where their root is (`root`), so an answer no longer asks `kludge kg
  roots` (an older Kludge's answer still does).
- `http show` no longer masks empty values in 6.12.0. Pluck never
  relied on that: it shows `http show` as Kludge prints it, and its own
  masking never hid an empty value.
- Under the hood:
  - Code: `parse::{AskPlan, ask_plan, history_masked}`, and
    `AskSource::root`; `DetailState::Masked`, `Payload::History`,
    `history_view`, `KludgeSource::{ask_plan, masks_history, ask_hint}`,
    and `reveal_args` for a history entry; `doctor::ask_help` as the
    fallback.
  - Fixtures: real 6.12.0 output (`kludge-6.12-*`): the history list
    and an entry, masked and revealed, in text and JSON; `http show`;
    `ask --dry-run` (ok, chat default, no agent, missing agent, plain);
    `config export`'s stderr; an ask whose code sources carry `root`.
    The answer text in `kludge-6.12-ask.jsonl` was rewritten (the echo
    agent prints the prompt back).

## v3.14.2 — 2026-11-04

Issei 1.7.0: Restore after a crash stops guessing. Issei 1.7.0 says
what a real restore did with each file (`outcome`, and the `error` for
one it could not put back) and keeps why a file could not go back
(`last_error`) for every later dry run. Pluck used to match error text
against paths and remember the last restore itself; with 1.7.0 it
reads both from Issei. Every shape below was measured on a scratch
Issei store (five fake Node projects, fake values), one run per
outcome.

- **A restore counts each outcome on its own.** The summary reads `put
  back 1 file(s), deleted 1 (no original), 1 back already, 1 LOST
  (backup gone), 1 error, stopped 0 app(s)`. Issei 1.7.0's `lost`
  counts only lost backups, so a file in a directory it cannot write is
  an `error`, not LOST and not `not put back`. Each run's line says the
  same: `restored: 1 file put back, 1 app`, `closed: 1 file back
  already, 1 app`, `still open: 1 file LOST (backup gone), 1 app`,
  `still open: 1 error, 1 app`.
- **The list says why a file is still there, from Issei itself.** A run
  whose last restore failed starts its row with `last restore failed:
  Permission denied: fix it, then restore again`, and `Enter` shows the
  whole message under the file, paths shortened to `~`. It now also
  shows after Pluck's daemon restarts or after a restore in Issei's own
  TUI. A LOST file is still said once, from its state, and a file put
  back by hand since says nothing (Issei keeps its old `last_error`).
- **The restore at start** logs `issei: at start: 5 run(s) whose issei
  was gone: put back 1 file(s), deleted 1 (no original), 1 back
  already, 1 LOST (backup gone), 1 error, stopped 0 app(s); Run ›
  Restore after a crash shows them`, counts only, no path, and keeps no
  note of its own.
- Issei 1.6.0 to 1.6.3 still work as in 3.14.1: the new fields are
  optional, and the 3.13.1 note of the last restore's errors is kept
  for them only.
- Under the hood: `RunFile::outcome` (`Outcome`) / `error` /
  `last_error`, `parse::OUTCOMES`, `RestorePlan::outcomes`,
  `Auto::Restored { told }`, `restore::auto_noting` in tests, and
  fixtures from Issei 1.7.0
  (`issei-restore-outcomes{,-dry,-after,-fixed-dry,-again,-skip}.json`).

## v3.14.1 — 2026-11-04

Issei 1.6.3: Restore after a crash knows a lost file before any
restore. Issei 1.6.3 gives every file of an open run a state (`backup`,
`delete`, `resolved`, `lost`), in the dry run too, and counts
`resolved` and `lost` next to `restored`. Every shape below was
measured on a scratch Issei store (four fake Node projects, fake
values), one run per state.

- **A lost file shows up in the list itself.** A run whose
  `.env.issei.bak` is gone while its `.env` still holds what issei wrote
  starts its row with `1 file LOST (backup gone): fix it by hand, then
  restore again`. You no longer need a failed restore to find out, so
  it also shows after Pluck's daemon restarts or after a restore in
  Issei's own TUI. The **Restore N runs** row adds `1 file LOST (backup
  gone): left as it is, its run stays open`.
- **`Enter` on a run shows each file's state**, with paths shortened to
  `~`: `~/src/demo-shop/api/.env  backup` with the backup that goes back
  over it, `delete` (there was no original), `resolved` (back already:
  put back by hand, or edited since) and `LOST` with what to do.
- **Files back already are counted, and nothing reads as restored when
  nothing was.** The dry run reads `would restore 2 file(s), 1 back
  already, 1 LOST (backup gone), stop 0 app(s)`. A restore reads
  `restored 2 file(s), 1 back already, 1 not put back, stopped 0
  app(s)`, or `no file put back, 1 back already, stopped 0 app(s)` when
  `restored` is 0. A run whose files were all back already says `closed:
  1 file back already, 1 app`. In a real restore, Issei's `lost` also
  counts a file in a directory it cannot write, so Pluck calls it `not
  put back` there.
- **A file Issei could not write is still explained.** After a restore
  fails with `Permission denied`, Issei's next dry run calls that file
  `backup` again. So the 3.13.1 note of the last restore's errors
  stays, for those files only: the row says `1 file could not be put
  back: …` and `Enter` shows the error. A LOST file is said once, from
  the dry run.
- **The restore at start restores every run whose issei is gone,
  whatever its files' states.** A run whose files are all back already
  is closed, so it leaves the list and Issei's own prompt. A lost file
  is counted, never a failure: `issei: at start: 4 run(s) whose issei
  was gone: restored 2 file(s), 1 back already, 1 not put back, stopped
  0 app(s); lost 1; Run › Restore after a crash shows them`. No path is
  logged.
- Issei 1.6.0 to 1.6.2 still work as before (the new fields are
  optional).
- Under the hood: `RunFile::state` (`FileState`), `RestorePlan::resolved`
  / `lost` / `lost_files`, `OpenRun::lost`, `Auto::Restored { lost }`,
  and fixtures from Issei 1.6.3
  (`issei-restore-states{,-dry,-after,-gone-dry,-resolved,-unwritable,-unwritable-after}.json`).

## v3.14.0 — 2026-11-04

Ask Kludge, for real: Kludge 6.10.0's `kludge ask` answers questions
about your notes, code and HTTP history in the panel. "ask questions
about data, code, whatever it has in its vector db". Kludge 6.11.0's
status, re-embed and fallback output is read too. Every shape below was
measured on a scratch Kludge store (fake notes and code, one localhost
send), with Kludge's echo agent and a local llama3.2:1b.

- **Ask: *your question*.** In Ask Kludge… (and when you type at
  Kludge's top, or pick **Ask Kludge** in the root's search), the first
  row is **Ask: *what you typed***. The code and note searches still
  answer below as you type. Only `Enter` on the Ask row asks Kludge's
  agent (`kludge ask - --json`), so there is one model call per
  question, never one per keystroke.
- **The answer streams into a run view.** Kludge's notes come first in
  grey (`vectors unavailable: …; text matches only`, `ask: nothing in
  the store matched; answering without context`), then the answer, then
  its sources in grey (`code  fakeproj:main.py:1-5  fibonacci  0.43`,
  `note  Ping endpoint`, `http  GET http://…/ping  #…`). Only code
  shows its score; a note's or an HTTP row's is not comparable. `Ctrl+k`
  stops the answer, `Esc` leaves it running, `Ctrl+c` copies it (kept
  out of the history), and `Ctrl+Enter` asks again. The footer says
  `Ask: answered by tiny · sources note 6, code 8, http 1 · 2.4 s`.
- **Sources you can open.** Once the answer ends, its sources are rows
  under the Ask row (`Source · code 0.43`).
  - A code source works like a code search hit: `Enter` shows its
    lines, and `Ctrl+Enter` opens Kludge at the file and line.
  - A note source opens the note.
  - An HTTP source opens its history entry (`kludge http history
    show`), with secrets hidden until `Ctrl+e`.

  `Enter` (or `Ctrl+o`) on an Ask row you already asked shows its
  answer again. With nothing typed, **Last answer: …** brings back the
  answer you asked for last.
- **Failures say why.** For example, `Kludge could not answer: no agent
  configured: set [search] ask_agent or add an [[agents]] entry (kludge
  config edit)`, in Kludge's own words. An older Kludge's Ask row is a
  grey `Ask: needs a newer Kludge` line.
- **Private by construction.** The question goes to Kludge on stdin and
  never on a command line (`ps`). Pluck's log has only the exit code,
  the time, the sources per kind and the agent, never the question, the
  answer or a source.
- **Check Kludge and `pluck doctor kludge`** add `ask: available (agent
  tiny)` or `needs a newer Kludge`, from `kludge ask --help`, never from
  a real ask. The agent is `[search] ask_agent`.
- **Kludge 6.11.0.**
  - `server status` is read as `--json` (an older Kludge's text still
    works).
  - While the server re-embeds, Check embeddings says `re-embedding by
    the server: notes/items 37% (153/403)` with `fix none needed`, not
    a mismatch, and the doctor sums it up the same way.
  - The related note search now falls back to text matches like the
    code search, and the hits it falls back to show `text` in place of
    a score (`Code · function text`, `Notes · text`).
  - The code index's re-embed is said once, in Kludge's own words
    (`index: re-embedding (1/2 repos, 59/307 chunks) …`).
  - `db list`'s `(2048-dim, llama3.2:1b, re-embedding 288/307)` shows
    whole.
  - The bundled model's `embeddings: loaded …` line is not shown as a
    search's note.
- Under the hood:
  - Code: `RunKind::Ask` reads its events into `run::AskOut`;
    `parse::{AskEvent, AskSource, ask_source, code_ref, http_ref_id,
    ask_known, ask_failure, ask_agent, server_status_json, Progress}`;
    `Item::History` and `Item::AskSource`;
    `KludgeSource::{ask_nodes, last_answer, copy_answer}`;
    `read_server_status`; `Scored::text_only`.
  - Fixtures: real 6.10.0 and 6.11.0 output (`kludge-ask*.{jsonl,txt}`,
    `kludge-config-search.toml`, `kludge-6.10-kg-roots.json`,
    `kludge-6.11-*`). The answer text in `kludge-ask.jsonl` was
    rewritten.

## v3.13.1 — 2026-11-04

Issei 1.6.2, as it really answers. Issei 1.6.2 made a lost `.env`
backup an error instead of a success, and `issei restore` now exits 1
when it has errors while still printing its JSON. Every shape below
was measured on a scratch Issei store (fake Node projects, fake
values).

- **A restore with errors is a result, not a failure.** When `issei
  restore --json` exits 1 with its answer on stdout, the run view
  shows what it did and each error on its own line (`error  ~/…/.env:
  backup ~/…/.env.issei.bak is gone and the file still holds what issei
  wrote; the original is lost`), and the footer reads `issei restore
  --run 1: no file put back, stopped 0 app(s), 1 error`. When no file
  went back, the summary never says `restored`, and the run's own line
  says `1 file could not be put back: still open`. An exit 1 with no
  JSON (a store error) is still a failure, and `no open run` is still
  "closed meanwhile".
- **Restore after a crash says what to fix.** Issei keeps such a run
  open with just the file it could not put back, and its next dry run
  lists that file without saying why. So the run's row now starts with
  `1 file could not be put back: fix it by hand, then restore again`,
  and `Enter` on it shows the error. Once the file is fixed, the next
  restore closes the run.
- **The restore at start counts its errors.** The log says `issei: at
  start: 1 run(s) whose issei was gone: no file put back, stopped 1
  app(s); 1 error(s); Run › Restore after a crash shows them`. The
  error text is never logged, because it names paths. Restore after a
  crash shows the errors on the run's row.
- **Running apps are counted right.** Issei 1.6.2 now sees a running
  npm app as running (also for a launch that is still alive), so a
  row's `1 app (1 running)` is true and a restore stops an orphaned npm
  app. Pluck shows the field as Issei gives it.
- Under the hood: `RestorePlan::counts` / `not_put_back`,
  `OpenRun::hint` / `text` taking the last restore's errors,
  `restore::at_start_with` / `noted`, `Payload::Ran { failed }`, the
  restore at start through `call_stdout`, and fixtures from Issei 1.6.2
  (`issei-restore-{lost,lost-dry,lost-stopped,dry-live}.json`).

## v3.13.0 — 2026-11-04

Issei 1.6.x, as Issei 1.6.1 really prints it. Issei now records which
issei owns each run, and `restore` leaves alone a run whose issei is
still alive, so Pluck can put right what a killed launch left behind
by itself. Every shape below was measured on a scratch Issei store
(fake Node projects, fake values).

- **Restore at start.** When the daemon starts (Issei 1.6.1 or later),
  it asks `issei restore --dry-run --json` in the background and
  restores only the runs whose issei is known to be gone, by id
  (`issei restore --run <id>…`). A run with no owner recorded (one
  written before Issei 1.6.0) could be a launch running right now, so
  it is never restored unasked: it waits on **Run › Restore after a
  crash**. Nothing is done while a launch of Pluck's own runs. With
  Issei 1.6.0, which has no `--run`, the restore runs only when every
  run it would touch has a dead owner. The log gets counts only
  (`issei: at start: 1 run(s) whose issei was gone: restored 1 file(s),
  stopped 0 app(s); 1 with no owner left for Run › Restore after a
  crash`), never a path or a value. A scratch, isolated daemon restores
  only a store `ISSEI_HOME` names.
- **Restore after a crash shows what it would do first.** With Issei
  1.6.0 or later, opening it lists one row per open run: `run 2 ·
  demo-web`, when it started, whether its issei is alive, dead or
  unknown, its file and app counts, tagged `restore` or `skip`. `Enter`
  on a run shows its files and apps. **Restore N runs**, pressed twice,
  restores exactly the runs listed (by id with 1.6.1); a run with no
  owner is called out in its hint. The run view has a line per run,
  Issei's summary (`restored 1 file(s), stopped 0 app(s), skipped 1
  run(s) still running`) and each error on its own line. If a run closed
  between the list and the restore, that is not a failure: the list is
  read again. It is still refused while one of Pluck's launches runs.
  Before Issei 1.6.0 the row works as in 3.12.0.
- **Why a launch stopped**, in words: `stopping: the process that
  started it exited`, `stopping: nothing reads its output any more`,
  `stopping (SIGHUP: its terminal went away)`, `stopping (SIGINT,
  Ctrl+C)`, `stopping (SIGTERM)`. Issei 1.6.0 tears a headless launch
  down when its parent exits or its stdout closes, so a killed Pluck no
  longer leaves one running (measured: the apps stopped, the `.env`
  back).
- **Env edits read Issei's JSON.** With Issei 1.6.0 or later, `env set`
  and `env unset` run with `--json`; the footer line is unchanged
  (`demo-shop/demo-api qa K: set (secret)`, `…: removed K1 K2`). Issei
  1.4 and 1.5 keep the text answer.
- **Issei's own `launch_path`.** Issei 1.6.0's Settings tab has a
  `launch_path`: when it is set, Issei starts apps (and runs pre-flight)
  with it, whatever PATH Pluck passes. It is the alternative to Pluck's
  `issei_path`, which matters only while Issei's is empty.
- Under the hood: `issei/restore.rs` (the restore at start), the
  `restore --json` run kind in `launch.rs`, `RestorePlan` / `OpenRun`,
  `set_said` / `unset_said` and `stopping_words` in `parse.rs`, and
  fixtures from Issei 1.6.1.

## v3.12.1 — 2026-11-04

Kludge 6.8.0's embeddings, as Kludge really prints them. Kludge 6.7.0
and 6.8.0 changed what a vector search says when the embedder fails,
added `kludge embeddings check`, and a 6.8.0 server now re-embeds a
store written by another model by itself. Every shape below was
measured on a scratch store (fake notes and code, ollama's
nomic-embed-text, then llama3.2:1b for a real mismatch).

- **Text hits when the embedder fails.** Kludge 6.8.0's code search
  (and Neighbourhood) still gives its full-text hits when the embed
  fails, and Pluck shows them under a dim `kludge: vectors unavailable:
  <why>; text matches only` row, never as an error or an empty list.
  `Enter` on that row checks the embeddings. The related note search
  has no such fallback in 6.8.0: it still fails, and its row says why.
- **A store being re-embedded says how far it is.** When a vector
  search is empty, failed or fell back, Pluck asks `kludge server
  status`, and a re-embed of that search's table shows as `re-embedding
  notes/items for nomic-embed-text: 19% (77/404)… results may be partial
  until it ends`. While one runs, every vector search asks again, so the
  row follows it and goes away when it is done.
- **An empty search says what the embeddings check found.** With no
  server re-embedding, an empty or failed vector search runs `kludge
  embeddings check` (at most once a minute) and names a table written
  by another model, with Kludge's fix: `embeddings check: notes/items
  written by ollama nomic-embed-text at 768-dim, the active model makes
  2048; start or restart the server …`.
- **Check embeddings reads `--json`:** the embedder and its probe, one
  row per vector table starting with `ok` or `MISMATCH` (with Kludge's
  reason), the verdict, what the server is re-embedding, and the fix
  (`none needed` while the server is already at it). Kludge's exit 1 on
  a mismatch is shown as the answer it is, not as a failure. A Kludge
  whose check has no `--json` shows its text.
- **Check Kludge and `pluck doctor kludge`** add one line each for the
  embeddings check (`MISMATCH · ollama llama3.2:1b (2048-dim) ·
  mismatched: notes/items`) and the server (`running · embeddings …,
  remote · re-embedding …`). They never show a probe's error, the
  store's path or a note.
- **Fixed: DB cut a vector table's model off its hint.** 6.8.0's `db
  list` adds `(768-dim, nomic-embed-text)`, and the hint kept only
  `(768-dim,`. It shows all of it now; table names were never affected.
- Under the hood: `sources::cli::answer` reads a call whose exit 1
  still carries its answer (Issei's `lint --json` uses it too), and
  `failure_text` words a failure. The guessed 3.11.1 fixtures are now
  real 6.8.0 output. `kludge ask` is still not out; its detection is
  unchanged.

## v3.12.0 — 2026-11-04

An **Issei** entry, the last one in the launcher: your Issei store
(projects, env values, launches, stories) as menus. "lastly can we also
build a last tab called issei. it is another product i have." It needs
Issei 1.4.0 or newer (`--json`, `env`, `launch --json`); with an older
one its levels say `needs a newer Issei (1.4.0 or later)`.

- **Projects**: each project's apps (`id  kind · role · port`); `Enter`
  on an app shows its dir, sample, port per env, run / test / debug
  commands and required keys; `Ctrl+c` copies a project's root.
- **Env**: project › local, dev, qa, prod › app › its keys, working as
  a Kludge profile's do: masked until `Ctrl+e` (masked again on leaving
  or hiding), `Ctrl+c` copies the real value (kept out of the history),
  `Enter` edits it in the search field (`Ctrl+s` secret), `Ctrl+n` adds
  a key, `Ctrl+Backspace` twice deletes one. Values reach Issei on stdin
  (`issei env set`), never on a command line; secret on or off is passed
  only when you changed it, since Issei applies it to every env of the
  app.
- **Run**: your saved profiles, then each project's launches in each env
  and mode. `Enter` runs `issei launch … --json` in a run view: `api
  up`, `web  | <output>`, `all up`, `fail api: …`, `torn down · 1 file
  restored`. It keeps running when you leave the view or close the
  panel; its row says `running 3 m · 3 up`, `stopped` or `failed`.
  `Ctrl+k` stops it with one SIGTERM and never more: Issei stops the apps
  and puts the `.env` files back (`still stopping…` after 20 s). Prod
  asks for a second `Enter`; pre-flight warnings offer `Ctrl+Enter` to
  launch with `--force`. **Restore after a crash** runs `issei restore`
  on a second `Enter`, never by itself (below).
- **Stories** (`Enter`: `story show`; `Ctrl+Enter`: `story prep` in a run
  view; `Ctrl+c`: its URL), **Lint** (errors first, `no findings` when
  clean, its row counts them), **Doctor**, **Help**, **Open Issei**
  (types `issei` into one of your Ply sessions).
- **A launch's PATH.** The daemon has launchd's PATH, with which every
  real launch failed pre-flight (`` `npm` not found ``). A launch now
  gets your tool directories that exist (`~/.local/bin`, `~/.cargo/bin`,
  nvm's node, Homebrew, `/usr/local/bin`) before it; `issei_path` in
  `config.json` sets your own.
- **Quitting stops a launch first.** `pluck daemon stop`, Settings →
  Quit, and launchd's SIGTERM (logout, `pluck daemon restart`, an
  upgrade) send each running launch its SIGTERM and wait up to 4 s.
- **No restore at start.** `issei restore` cannot yet tell a crashed
  launch from one running in Issei's TUI or a terminal, so running it
  when Pluck starts could stop yours. Until Issei records who owns a
  run, it is the Run row only.
- Settings → Hotkeys → **Show Issei** (`issei_hotkey`, off by default).
- Under the hood: Kludge's runner, call logging and profile-key editing
  moved to `sources/cli.rs` and `sources/env.rs`, shared by both
  sources; the panel's key edit modes now serve whichever source is
  open. An older tool's usage error also matches clap's words
  (`unrecognized subcommand`, `unexpected argument`). A run view counts
  long runs in minutes (`running · 3 m 5 s`).

## v3.11.1 — 2026-11-04

Kludge's searches answer where you type. "teh vector stuff just does not
work … none of the searches work. i should be able to ask questions
about data, code, whatever it has in its vector db. nothing shows any
results."

- **Fixed: typing a question at Kludge's top (or in the root's search)
  ran no search.** It only filtered the menu rows and the HTTP requests
  and note titles already loaded, so a question listed nothing; the
  searches sat two levels down (Notes › Related (vector)…, Code index ›
  Search). Typing at Kludge's top now also asks Kludge (below the menu
  rows it matches), and the root's search has an **Ask Kludge** row that
  opens Ask Kludge… on the same text.
- **Ask Kludge…** (a row at Kludge's top): `kludge kg search`, `notes
  search --related` and `notes search` side by side on what you type,
  one list grouped Code, then Notes, each row tagged with its kind and
  score (`Code · function 0.76`, `Notes · related 0.79 · text` for a note
  both found). `Enter` opens a hit as before.
- **An empty or failed search says why,** never a blank: Kludge's stderr
  line (`notes search: nothing matches …`, `vectors unavailable: …` above
  the hits it fell back to, an embedder that does not answer, embeddings
  of another dimension, a missing model) is a dim row; a code search
  with nothing indexed says `nothing indexed yet`. An embedding search's
  row offers `Enter: check embeddings` (`kludge embeddings check`, in a
  run view; `needs a newer Kludge` until Kludge has it).
- **Answer** (on top of Ask Kludge…'s hits once Kludge has `kludge ask`):
  `Enter` streams the answer into a run view, and its sources become
  rows under it to open. With a Kludge that has no `ask` (6.6.0 and
  older) it is a dim `Answer: needs a newer Kludge` line at the bottom,
  and the searches work as above.
- The `kg` verbs run on `Enter` (Show, Why, Neighbourhood, Links) show
  what Kludge said on stderr dim below their output (`nothing found -
  index a root first`).
- Each search level's empty line says what it searches (`type to search
  code`, `type to search notes / code`).
- **No silent empties.** A level whose call failed ends its row with the
  exit code (`… (exit 1)`); an answer Pluck cannot read says `couldn't
  read Kludge's answer (…)`; a `kludge` that cannot start says so. The
  log has each call's verb, exit code and time, and on failure the first
  stderr line (masked when it looks like a secret).
- **Check Kludge** (the last row of Kludge's top) and **`pluck doctor
  kludge`**: Kludge's calls as Pluck makes them, from the daemon and (the
  command) from the terminal, with exit codes, times, stderr, sizes,
  whether Pluck reads each answer, and PATH, HOME and `KLUDGE_*`; never
  a note's or code's text. `Ctrl+c` copies the report to send.
- Every parser checked against Kludge 6.6.0's real output (fake data);
  they all read it.

## v3.11.0 — 2026-11-04

Import curl is a form that says what it is asking for, and an imported
request shows where Kludge put it. "the whole experience is a little
goofy and tough to interpret … it created a collection called curl which
did not even show in pluck".

- **Fixed: a request whose name has `/` landed in folders that are not
  there.** Kludge names an imported `curl -X POST …/v1/orders` `POST
  /v1/orders`, and Pluck split the request's path on every `/`, so it
  showed as `curl` › `POST ` › `v1` › `POST orders`. Kludge 6.4.0 lists
  each request's collection, folder and name, and Pluck builds HTTP
  from those; with 6.3.1 a name that starts with its method (or with `/`)
  stays one name. Requests whose name starts with their method show the
  name alone (`POST /v1/orders`).
- **Fixed: a reload could be lost.** An import that ended while HTTP was
  being listed did not list it again, so the new collection could be
  missing until `Ctrl+r`.
- **The Import curl form.** Kludge › HTTP › **Import curl**, `Ctrl+i` on
  a curl command in the Clipboard, or `pluck import-curl` opens it in the
  panel, as the note editor opens: **Curl command** (the newest one you
  copied, editable, so pasting works), **Preview** (method and URL,
  headers, query, body and auth as Kludge would store them, secrets as
  dots; the query as its own lines, from a dry run as you type), **Collection** (required; your
  collections offered as you type, `new collection` for a name that is
  not there; the last one you used is filled in), **Folder** (optional;
  that collection's folders offered) and **Request name** (Kludge's name
  for it until you type your own). `Tab` / `Shift+Tab` move between
  fields, `Up` `Down` and `Tab` pick a suggestion, `Enter` is a newline
  in the command and the next field elsewhere, `Ctrl+Enter` imports,
  `Esc` cancels; the footer spells them out.
- **After the import** the panel opens at Kludge › HTTP › the collection
  › the folder with the new request highlighted, and the footer says
  `added <name> to <collection>`. When Kludge refuses (a name that is
  taken, say), the form stays with Kludge's message under that field;
  `Ctrl+Enter` again replaces the request when Kludge can (`--replace`).
  The run view is gone for curl imports (Import file… keeps it).
- **With Kludge 6.3.1 and older,** which cannot name the collection or
  the request: the form has the command and its method and URL, says
  `needs a newer Kludge to name the collection and request`, and
  `Ctrl+Enter` imports into `curl` as before, then shows the request.
  Naming, the dry run and `--replace` need Kludge 6.4.0.
- **Kludge's names are checked before it is asked:** a `/` in a
  collection name and an empty folder part (`a//b`) are said under the
  field, as 6.4.0 would say them. A collection or folder in other case
  (`Shop` for `shop`) is the same one, as in Kludge, so it is not marked
  `new collection`.
- The command goes to Kludge on stdin, never on a command line or in the
  log; closing the panel drops it.

## v3.10.0 — 2026-11-03

Kludge › DB shows the store's data, not only its tables. "the database
view does not actually show data".

- **A table's rows.** `Enter` on a table under Kludge › DB lists its
  rows (`kludge db rows`): the key, then the size and the start of the
  value (`812 B · {"env":…`), `••••••••` where Kludge masked a secret.
  The search field names the table with its rows and size. 200 rows at
  a time; a last **more…** row loads the next 200 (`--after`). Typing
  lists the keys that start with it (`--prefix`, after a short pause).
  `Ctrl+c` copies a row's key. A key that is not text shows as Kludge
  gives it (`hex:…`, passed back as it is); `http/history`'s time keys
  show their time in grey. 3.9.0 repeated the `db list` line.
- **A row's value.** `Enter` on a row shows it (`kludge db get`, pretty
  JSON when it is JSON). A value Kludge masked is hidden until
  `Ctrl+e`, which fetches it with `--reveal`; a second `Ctrl+e`, leaving
  the view or closing the panel hides it again. `Ctrl+c` copies the
  real value (fetched with `--reveal` when only the masked one is
  there; never the mask), kept out of the history. Over 1 MiB it is cut
  in the view, `… truncated`, and copied whole.
- **Read-only.** Nothing deletes, drops or compacts from Pluck.
- These need Kludge 6.2.0 (`db rows`, `db get`); with an older one a
  table's level says `needs a newer Kludge (update Kludge)`. Measured
  with 6.2.0 on a scratch store: `db rows` and `db get` 11–20 ms.
- At the DB level, typing finds tables by name; the full-text indexes
  `db list` prints after its total are never listed as tables.

## v3.9.0 — 2026-11-02

Kludge's busy work without opening Kludge: import a curl command or a
collection file, run a collection, and edit a profile's keys.

- **Import curl.** Kludge › HTTP › **Import curl** imports the curl
  command you copied last (its grey text names it by method and URL
  only) into Kludge's `curl` collection: `kludge http import --curl -`,
  the command on stdin, never on a command line. In the Clipboard,
  `Ctrl+i` on a curl command imports that one (the footer offers it only
  there, and only with Kludge installed). Secrets are never offered.
- **Import file…** Type a path (`~` works), or pick one of the
  collections in `~/Downloads` and `~/Desktop` changed in the last 30
  days: Postman and Insomnia `.json`, OpenAPI `.yaml`/`.yml`, `.har`,
  Bruno folders. `Enter` imports it (`kludge http import`), `Ctrl+Enter`
  on a Bruno folder keeps it linked (`--link`). macOS may ask once
  whether Pluck may read Downloads and Desktop.
- **Run a collection.** `Ctrl+Enter` on a collection or folder runs
  every request in it (`kludge http run`, `--env` for the profile you
  picked) in the run view: a line per step, then `run …: 1 passed, 1
  failed`, also in the footer. `Ctrl+k` stops it, `Ctrl+o` shows it
  again.
- **Costs money: press twice.** A run or a send in a collection named
  `REAL AWS` starts only on a second `Ctrl+Enter` within 3 s; the first
  says `costs money: Ctrl+Enter again within 3 s to run`. 3.8.0 sent
  such requests on one press.
- **A profile's keys.** Profile › **<name> env** lists the profile's
  HTTP and Env keys (`kludge profile show`), secret values (and those
  Kludge hides because their name looks secret) as `••••••••` until
  `Ctrl+e` (hidden again when you leave or close the
  panel). `Ctrl+c` copies the real value, kept out of the history.
  `Enter` edits a value in the search field (dots for a secret until
  `Ctrl+e`, `Ctrl+s` secret on or off), saved with `kludge profile set`,
  the value on stdin. `Ctrl+n` adds a key, `Ctrl+Backspace` twice
  deletes one. These need Kludge 5.19.0; until then the level says
  `needs a newer Kludge (update Kludge)`.
- After an import, HTTP loads again; a level being reloaded above the
  one shown says `loading…` and comes back by itself. A refused run
  shows Kludge's message instead of its error report.
- `command::run_input` and `command::stream_input` (stdin for a child).

## v3.8.0 — 2026-10-30

Kludge after a day at work: tokens are the presets, Login only logs in,
nothing opens a terminal, and secrets stay hidden until you ask.

- **Tokens are the presets.** HTTP › Tokens lists the profile's token
  presets (`kludge http presets`), each with its cached expiry, grant
  and host (`no token cached` when there is none). `Enter` fetches one
  (`http token --preset`) and shows it; `Ctrl+c` fetches and copies it;
  **Fetch all** stays. 3.7.0 listed every request that used a token.
- **Login only logs in.** Cloud › Login runs `kludge cloud login
  --json`: it resolves and stores the profile's credentials with no AWS
  call, then says `logged in: dev · stored · expires in 54m` (`static
  keys` for fixed keys) and Cloud reloads. 3.7.0 ran `cloud check`,
  which lists all buckets, which the user's role may not do; Pluck never
  calls it now. S3 and DynamoDB come only from Kludge's `cloud s3 ls` /
  `cloud ddb ls`, which list the profile's own buckets and tables.
- **Runs in the panel, not in terminals.** A send (`Ctrl+Enter`), a
  token fetch, Login, Logout and an index run with no terminal and
  stream into a run view: a spinner and the time, then `exit 0 · 1.2
  s`; stderr grey, colours stripped, capped at 1 MiB. `Esc` leaves it
  running (the row's tag says `running 12 s`, the footer says when it
  ends); `Ctrl+o` on the row shows the last run; `Ctrl+k` stops one;
  `Ctrl+Enter` in a finished one runs it again.
- **Hidden until you reveal.** Tokens, the values of `Authorization`,
  `Cookie`, `Set-Cookie` and other token, secret or key headers, and
  token, secret or password fields in a response show as `••••••••`
  plus the last four characters. `Ctrl+e` reveals them in that view
  (and hides them again); leaving the view or closing the panel hides
  them. `Ctrl+c` copies the real value, and the history never records
  it. A request's `Enter` view is masked by Kludge; `Ctrl+e` there shows
  `http show --reveal`, and `Ctrl+c` copies that. Clipboard Secrets get
  a view too: `Ctrl+o` on one shows it, hidden until `Ctrl+e`. Tokens
  are dropped when their view closes and never logged.
- **Open Kludge picks a Ply session.** Open Kludge, and `Ctrl+Enter` on
  a code search hit, list your Ply sessions; `Enter` types `kludge`
  (with `<file>:<line>` from a hit) into that session's focused pane and
  brings Plyterm forward. No session open: `no Ply session open: start
  one in Plyterm first`, and nothing opens. Pluck never starts one.
- **No leftover Ply sessions.** A `pluck-…` session whose window was
  closed while its command ran (Containers' shell or logs) is deleted
  the next time Pluck starts, opens Containers or opens a terminal.
  Other sessions are never touched. 3.7.0's held terminal (`press Enter
  to close`) is gone with Kludge's terminals.
- **An older Kludge says so.** Presets, `cloud login` and `--preset` are
  new in Kludge 5.18.0; with an older one, Tokens and Login show `needs
  a newer Kludge (update Kludge)` and do nothing else.
- `command::stream` (output as it arrives), `terminal::reap` and
  `terminal::type_into`; the panel's levels keep their typed text, so a
  code search comes back after the Ply session level.

## v3.7.0 — 2026-10-29

A sixth launcher source, Kludge, and menus with levels.

- **Nested levels.** A source can now be a tree. `Enter` or `Right` on
  a group (`▸`) opens it, `Left` (with an empty search field) or `Esc`
  goes back up one level with the row you were on highlighted again
  (and scrolled to), then to the launcher or closed, as before. The
  search field is the breadcrumb, `Search Kludge (local) › HTTP ›
  cfaas-local (no AWS)`, cut from the left with `…` when it does not
  fit. Typing searches the leaves loaded below the level, each with its
  path in grey on the right; clearing it brings the level back with the
  same row. A grey count sits at the right of a group. Levels load on
  worker threads: a grey `loading…` row, an error row with the first
  line of the message (`Enter` shows all of it), `Ctrl+r` to reload.
  A detail view replaces the list for a row's text: `Up`, `Down`,
  `PageUp`, `PageDown` scroll, `Ctrl+c` copies, `Left` or `Esc` go back.
  Flat sources (Clipboard, Notes, Processes, Tatami, Containers, `pluck
  menu`) behave as before.
- **Kludge.** With `kludge` installed (`PATH`, `~/.local/bin`,
  `/opt/homebrew/bin`, `/usr/local/bin`), the launcher lists **Kludge**
  after Containers: Kludge's command-line quick access as menus.
  **Profile** (pick the profile HTTP and Cloud use, saved as
  `kludge_profile`), **HTTP** (Tokens, the collections tree, Help;
  `Enter` shows a request as sent with secrets masked, `Ctrl+Enter`
  sends it in a terminal that stays open, `Ctrl+c` copies it as curl,
  `Ctrl+t` its token), **Notes** (text and related search, the category
  tree, `Enter` shows the markdown), **Code index (kg)** (the verbs of
  `kludge kg --help`: Search and Symbol run as you type, debounced, a
  newer call stopping the older one; `Enter` shows the source,
  `Ctrl+Enter` opens Kludge's editor at the line; Show, Why,
  Neighbourhood, Links run on `Enter`; Hub, Deps, Roots, Index),
  **Cloud** (Login and Logout, S3, DynamoDB, Valkey, Vault, read-only),
  **DB** (`db list`), a **Help** row per group (`kludge <group>
  --help`), and **Open Kludge**. Typing at the root also finds HTTP
  requests and note titles. Every call runs `kludge` without a shell,
  off the UI thread, with a time limit (5 s; 30 s for the first call
  that embeds, then 10 s), and is logged as verb, exit code and time
  only. Tokens and a copied curl command never reach Pluck's history.
- **Terminal hold.** A command opened with `hold` (an HTTP send, an
  index run, a login) ends with `[exit N] press Enter to close`, so its
  output can be read.
- **Keys are spelled out everywhere.** Footers and hints say `Enter
  TERM`, `Left back`, `Esc`, `Enter save   Esc cancel`, `Name this
  secret, then Enter`; Settings' panel keys line says `Enter or Right
  open, Left or Esc back`. A test checks that no hint or footer has
  ⏎ ↵ ← → ⌘ ⌃ ⇧ ⌫ in it. README and the User Guide follow.
- **Settings.** Hotkeys → **Show Kludge** (`kludge_hotkey`, off by
  default, registered only when `kludge` was found). A **Kludge**
  section with **Profile** (`kludge_profile`, empty = Kludge's active).
- `command::run_with`: a cancel flag, an output cap, the exit code and
  stderr. `paste::copy_text` for the launcher's copies.

## v3.6.0 — 2026-10-29

A fifth launcher source, Containers, and builds that do not stay on disk.

- **Containers.** With Podman or Docker installed (`podman` in `PATH`,
  `/opt/homebrew/bin`, `/usr/local/bin` or `/opt/podman/bin`; `docker`
  in `PATH`, `/usr/local/bin`, Docker.app's `Contents/Resources/bin` or
  `~/.docker/bin`; looked up once at start, macOS only) the launcher
  lists **Containers** after Tatami. It shows the running containers,
  newest started first, as the name with the image (no registry, no
  digest), the status and, when both engines are installed, the engine
  in grey; a running Podman machine comes last as `podman machine`.
  The list says `loading…` until the first answer, then refreshes
  every 2 s on a worker thread (`podman ps`, `docker ps` and `podman
  machine list` run side by side), keeping the highlight on the same
  container. A listing that fails (Podman did not answer in 5 s) keeps
  the last rows and puts the reason in the footer; `podman is not
  running` when its VM is down. Docker not running while Podman works
  stays out of the footer and is logged once per open. Docker rows with
  an id Podman already listed (Docker's `podman` context) are skipped.
- **Keys.** `Enter` opens a shell inside the container in a terminal
  window (`<engine> exec -it <name> sh -c 'command -v bash >/dev/null
  && exec bash || exec sh'`), `Ctrl+l` follows its logs (`logs -f
  --tail 200`), `Ctrl+s` stops it (the panel stays open; `stopped
  searxng` in the footer). `Ctrl+a` shows stopped containers too, after
  the running ones, as `Exited 18 h ago` (`Exited` when the engine has
  no real exit time), with `Search Containers (all)` in the search
  field; it is saved as `containers_show_all` and sticks. `Enter` or
  `Ctrl+s` on a stopped container starts it. `Enter` on the `podman
  machine` row runs `podman machine ssh <name>`. Footer hints follow
  the highlighted row.
- **Terminals** (`terminal.rs`, config `terminal`, Settings →
  Containers → **Terminal**): `auto` picks the first installed of
  Plyterm, Ghostty, kitty and Terminal. Plyterm opens a session
  `pluck-<name>` through Plyterm.app and types ` /bin/sh <script>` into
  it until its shell runs it (a new zsh with a heavy configuration
  takes 4–5 s and can drop what is typed meanwhile); the script deletes
  itself, flushes the extra typed copies, runs the command, then closes
  the window and deletes the session, after `exit` or after `Ctrl+c`
  stops the logs. Ghostty and kitty get `open -na … --args`, Terminal
  an AppleScript `do script`.
- **Settings.** Hotkeys → **Show containers** (`containers_hotkey`, off
  by default, registered only when an engine was found) opens the panel
  straight into Containers. A new **Containers** section has **Show
  stopped containers too** and **Terminal**.
- **Builds are not kept.** `scripts/install.sh` (from a build it made)
  and `scripts/bundle-app.sh --install` delete `dist/Pluck.app` and run
  `cargo clean` once Pluck is in `/Applications`; `scripts/make-dmg.sh`
  keeps only the `.dmg`. `KEEP_BUILD=1` keeps the build for iterating.
  `SKIP_BUILD=1` with no build to reuse now says so and stops.
- `command.rs`: external commands run with a deadline and both pipes
  drained on threads.

## v3.5.0 — 2026-10-28

Two new launcher sources: Notes and Tatami. The root now lists
Clipboard, Notes, Processes, Tatami (when installed), then a pending
`pluck menu`.

- **Notes.** `Ctrl+Shift+n` (`notes_hotkey`, Settings → Hotkeys → **New
  note**, re-registered on reload) or `pluck note` opens the panel as a
  note editor at its full height: a one-line **Label** (the cursor
  starts there), then the body. `Enter` or `Tab` in the label goes to
  the body, so a quick note is `Ctrl+Shift+n`, `Enter`, type; `Enter`
  in the body is a new line and `Shift+Tab` goes back. `Ctrl+Enter`,
  `Esc`, `Ctrl+Shift+n` again and clicking away all save and close
  (`Esc` from the Notes list saves and returns to it). The note also
  saves one second after the last keystroke. A blank new note is not
  kept; an emptied one is (delete is explicit). The panel's clipboard
  keys are off in the editor.
- **The Notes source** lists notes newest change first: the label (or
  the body's first line), then in grey the body's first line and the
  age (`now`, `5 m`, `2 h`, `3 d`, `4 w`); search covers label and
  body, also from the root. `Enter` opens a note, `Ctrl+Enter` pastes
  its body into the app you came from (like a clip; "Paste on select"
  applies), `Ctrl+n` writes a new one, `Ctrl+Backspace` deletes it
  (`deleted standup` in the footer for 2 s).
- **Notes are stored on their own**, encrypted in `~/.pluck/notes.json`
  (`HRDR1`, written atomically), loaded at start (`notes: N loaded`).
  The history cap, "Persist history" and `pluck clear` never touch
  them. Their text is never logged: `note saved (id 7, 42 chars)`.
- **Tatami.** With the `tatami` CLI in `PATH`, `~/.local/bin`,
  `/opt/homebrew/bin` or `/usr/local/bin` (looked up once at start;
  macOS only), the **Tatami** source lists what Tatami's `Alt+o`
  overview shows: every window, by monitor and workspace, as the app
  with the title, `<workspace> · <monitor>` and `focused` / `minimized`
  in grey. It refreshes every 2 s while open and keeps the highlight
  on the same window. `Enter` focuses the window, `Ctrl+1`–`Ctrl+9`
  sends it to workspace N, `Ctrl+Backspace` closes it: the panel hides,
  then Pluck runs `tatami focus --window-id <id>` and the follow-up off
  the UI thread (`tatami: focus 6738` in the log). If Tatami is not
  running the footer says `tatami is not running`.
- **`tatami_hotkey`** (Settings → Hotkeys → **Show Tatami windows**)
  opens the panel straight into Tatami's windows. Off by default and
  blank stays blank, since Tatami's own overview holds `Alt+o`: unbind
  it in Tatami (`"alt+o" = []` under `[keys]`), then set this to
  `Alt+o`. Without the `tatami` CLI it is not registered, and the log
  says why.
- `pluck note` and the IPC request `NewNote` open the editor; the log
  says `panel shown (note, 8 rows)`.

## v3.4.1 — 2026-10-27

- **Keys are written out.** Every hint, badge and doc says `Ctrl+`,
  `Shift+`, `Cmd+`, `Backspace` instead of the ⌃ ⇧ ⌘ ⌫ glyphs, which
  read as keys of their own. Control is the labelled leader inside the
  panel again (`Ctrl+p` pin, `Ctrl+s` secret, `Ctrl+n` name,
  `Ctrl+Backspace` delete, `Ctrl+,` settings); Cmd still works for them
  on macOS, unlabelled. The slot badge on a row reads `Ctrl+Shift+N`.
- **`Ctrl+Shift+p` opens Processes directly** (Settings → Hotkeys →
  **Show processes**), skipping the launcher root.

## v3.4.0 — 2026-10-27

The panel becomes a small launcher whose first source is the clipboard.

- **Launcher root (`⌃⇧Space`).** A new global hotkey, `menu_hotkey`
  (default `Ctrl+Shift+Space`, Settings → Hotkeys → Show launcher,
  re-registered on reload like the others), opens the panel one level
  up: a list of sources. `⏎` or `→` opens one, `←` (with an empty
  search) or `Esc` comes back; the search hint names where you are
  (`Search`, `Search Clipboard`), and the tab strip shows only for a
  source with sections. Typing at the root searches every source: the
  matching source names, then up to 20 hits from each, after the
  source's name in grey; `⏎` acts on a hit directly. `⌃⇧v` and `pluck
  show` still open straight into the clipboard with no level above it,
  and the clipboard's `⌘p ⌘s ⌘n ⌘1–9 ⌘⌫` work exactly as before, inside
  the clipboard only.
- **Processes.** The second source lists your own processes (`ps -x -U
  <uid>`), busiest first, as the app or executable name with the pid,
  `% cpu` and `% mem` in grey; search by name or pid. `⏎` sends
  SIGTERM, `⌘⌫` SIGKILL; the panel stays open, the footer reports `sent
  TERM to 1234 Safari` (or the failure) for 2 s, and the list refreshes
  every 2 s with the highlight kept on the same process. Pluck's own
  daemon is listed but refuses: use `pluck daemon stop`.
- **`pluck menu [--prompt TEXT]`.** dmenu over the panel: with stdin
  piped, the lines open in the panel (the prompt as the search hint);
  the picked line is printed with a newline, exit 0; `Esc`, clicking
  away or `⌃⇧v` exit 1 with nothing printed; errors exit 2. Focus goes
  back to the shell. A second menu while one is open cancels the first.
  The lines are not stored, pasted or logged (the log says `ipc menu (N
  lines): picked|cancelled`). With a terminal on stdin, `pluck menu`
  opens the launcher root. New socket requests `ShowMenu` and `Menu {
  lines, prompt }`, answered `Pick(line)` or `Cancelled`; a `Menu`
  connection has no timeout on either side.
- **`pluck show` while a menu or the launcher is up** switches the panel
  to the clipboard (a pending menu is cancelled); while the clipboard is
  up it still does nothing.
- The log's show line names the view: `panel shown (clipboard, 8 rows)`,
  `(root, 2 rows)`, `(menu, N rows)`, `(processes, N rows)`.

## v3.3.0 — 2026-10-27

- **⌘ is the panel's leader, with letters that mean something.** `⌘p`
  pin, `⌘s` save as a Secret (was `⌃e`), `⌘n` name (was `⌃l`), `⌘1`–`⌘9`
  bind a slot, `⌘⌫` delete, `⌘,` Settings. Control still works for all
  of them, unlabelled, so `⌃p` and friends keep doing what they did; the
  old `e` and `l` letters are gone. The global keys (`⌃⇧v`, `⌃⇧c`,
  `⌃⇧1`–`9`) are unchanged. Windows keeps `Ctrl` with the new letters.

## v3.2.0 — 2026-10-25

The installer now removes a Hoarder install completely, so a machine
that still runs Hoarder ends up with only Pluck.

- **`install.sh` deletes Hoarder once its data is over.** Before the
  daemon starts it stops Hoarder, unloads both LaunchAgent labels it
  ever used (`Hoarder`, `com.dhishumb.hoarder`), removes the 1.x login
  item and every copy of `hoarder` (`~/.local/bin`, `/usr/local/bin`,
  `~/.cargo/bin`), and copies a 1.0-era `~/Library/Application
  Support/Hoarder` to `~/.hoarder` so the migration sees it. After the
  daemon's first start (which copies `~/.hoarder` into `~/.pluck`) it
  runs `pluck migrate` and deletes `Hoarder.app`, `~/.hoarder`, the
  Application Support folder, the `Hoarder` keychain entries, the
  `hoarder-codesign` certificate, the old Accessibility grant and the
  caches macOS kept for the old bundle id. `~/.hoarder` goes only when
  `MIGRATED-TO-PLUCK` says nothing was skipped, the keychain entries
  only when no secret still points at them; what it kept is printed,
  and a later `install.sh --upgrade` finishes. `PLUCK_KEEP_HOARDER=1`
  deletes nothing. The same list is in `scripts/hoarder-lib.sh`, which
  `uninstall.sh` uses too (`--purge` now also removes the Application
  Support folder and the old certificate).
- **`pluck migrate`.** Moves every Secret value still under the
  `Hoarder` keychain service to `Pluck`'s now, instead of one by one as
  they are pasted; prints `moved N` and `remaining N`. macOS may ask once
  per secret; a dismissed prompt leaves that secret under the old
  service, still readable.

## v3.1.2 — 2026-10-24

- **No kind mark on panel rows.** Rows no longer start with `¶`, `▣` or
  `▤`; the MEDIA tab and the thumbnail already say what an item is.
  `pluck ls` keeps its kind column.
- **Slightly translucent panel.** With "Follow system theme" on, the
  background is now 85 % opaque in dark mode and 88 % in light (was 97 %
  and 98 %), so a little of the window behind shows through. A custom
  `background_color` is still used verbatim.

## v3.1.1 — 2026-10-24

- **Shorter panel, not narrower.** 3.1.0 read "thinner" as width; it
  meant height. The default `panel_width` is back to 640, and the bands
  shrink instead: header 38 pt (was 44), rows 30 pt (was 36), footer
  20 pt (was 24), thumbnails 24 pt, slightly smaller search and row
  fonts. Eight rows now take 298 pt instead of 356.

## v3.1.0 — 2026-10-24

The last of the Hoarder name goes, and the panel gets a tab for images
and files.

- **Tabs are `TEXT · MEDIA · PINNED · SECRETS`.** Text and media (images,
  files, folders) no longer share one list: `TEXT` is the old `ALL`
  without them, `MEDIA` is them alone, newest first with thumbnails.
  `PINNED` still shows pinned items of every kind, and `Tab`/`⇧Tab`
  cycle through all four. The panel sizes itself for the current tab's
  rows before its first frame, as before.
- **Thinner panel.** Default `panel_width` is 560 (was 640). (Reverted
  in 3.1.1, which makes the panel shorter instead.)
- **Repository and certificate renamed.** The repo is
  `github.com/dhishumb/pluck` (GitHub redirects the old URL) and the
  signing certificate is `pluck-codesign`. Because the app's TCC and
  Keychain identity is bundle id + certificate, this upgrade asks once
  for the certificate trust, once to re-enable Pluck under Accessibility,
  and once per Secret saved by an older build the first time it is read.
  The `hoarder-codesign` certificate can be deleted in Keychain Access.
- Only `brand::legacy` and `migrate.rs` still spell the old name; they
  are what moves a `~/.hoarder` into `~/.pluck`.

## v3.0.0 — 2026-10-24

**Hoarder is now Pluck.** The command is `pluck`, the app `Pluck.app`
(bundle id `com.dhishumb.pluck`), the data directory `~/.pluck`, the
LaunchAgent `com.dhishumb.pluck`, the keychain service `Pluck`. This
release closes the arc that started with 2.6.0: Hoarder was a tray app
with a text-only corner popup that nothing restarted when it died and
that could lose its history on a crash; Pluck is a launchd-supervised
daemon with a centred panel, an `xclip`-style command line for text,
images and files, and a Settings app.

What changed between 2.5.1 and 3.0.0, in one place:

- **Nothing is lost on a crash** (2.6.0): every file is written to
  `<file>.tmp`, fsynced and renamed; the log is appended, rotated at
  1 MiB and timestamped to the millisecond; a panic logs a backtrace and
  aborts; the clipboard watcher restarts itself; a poisoned lock keeps
  the last good state; a heartbeat line every 10 minutes.
- **Supervised** (2.6.0, 2.9.0): a LaunchAgent with `KeepAlive` restarts
  the daemon within 5 s of any exit; `pluck daemon
  start|stop|restart|install|uninstall|status` and Settings → Daemon
  control it; `pluck status` shows the agent and how often the daemon
  restarted.
- **Text, images and files, one list** (2.7.0, 2.8.0): images as
  encrypted PNGs with thumbnails, Finder files as paths that paste back
  as files; capture priority files → text → image; pinned items flagged
  in one `items.json`.
- **Command line** (2.7.0): `pluck copy` / `paste` / `ls` / `rm` / `pin`
  / `clear` / `show` / `status` over a private Unix socket;
  `echo hi | pluck` copies, like `xclip`.
- **Centred panel, no tray** (2.8.0): Spotlight-like, on the monitor
  under the cursor, as tall as its matches, `ALL · PINNED · SECRETS`;
  paste on select is on by default with a no-Accessibility fallback;
  tiling window managers leave it alone (`AXFloatingWindow`).
- **Settings is an app** (2.9.0): Spotlight → Pluck, `pluck settings` or
  `⌃,`; every change applies to the running daemon at once.

New in 3.0.0:

- **`src/brand.rs`** holds every form of the name: app and command
  name, bundle id, agent label, keychain service, data dir,
  `PLUCK_HOME` / `PLUCK_ISOLATED`, the window titles (`Pluck panel`,
  `Pluck Settings`), the socket / lock / log file names (`pluck.sock`,
  `pluck.lock`, `pluck.log`, `launchd.log`) and the `pluck:` log prefix
  (one `say!` macro writes every log line). The usage text is built from
  it and aligns itself. The scripts carry the same names in variables at
  their top. The pre-3.0 names live in `brand::legacy`, read only by the
  migration.
- **`scripts/install.sh`** builds and signs `/Applications/Pluck.app`,
  makes `~/.local/bin/pluck` a symlink to the binary inside it (one
  binary, so the CLI and the daemon can never be on different versions,
  and TCC sees one identity), retires Hoarder (boots out its `Hoarder`
  agent, stops the `hoarder` process, removes `Hoarder.plist` and
  `~/.local/bin/hoarder`; keeps `/Applications/Hoarder.app` and
  `~/.hoarder`), runs `pluck daemon install`, and waits up to 10 s for
  `pluck status` to say `running`. `--upgrade` restarts the supervised
  daemon (`pluck daemon restart`). `scripts/uninstall.sh` stops and
  removes Pluck; `--purge` (asks first, unless `--yes`) also deletes
  `~/.pluck`, `~/.hoarder`, `/Applications/Hoarder.app` and the Secret
  values under the `Pluck` and `Hoarder` keychain services. The signing
  certificate keeps its name, `hoarder-codesign` (a new one would cost a
  trust prompt and change nothing).
- **New icon**: an amber guitar pick on deep indigo, drawn by `build.rs`.
- The LaunchAgent records the bundle's binary even when `pluck daemon
  install` runs through the `~/.local/bin` symlink, and writes
  `config.json` (`autostart`) *before* loading the agent, so the daemon
  it starts never sees launch-at-login off.
- If the old `Hoarder` agent is still loaded, the daemon log and `pluck
  status` say so (two clipboard managers would fight over `⌃⇧v`).
- `.gitignore` covers `dist/` and `*.dmg`; the old `Hoarder.app` and
  `Hoarder-1.0.*.dmg` build outputs in the checkout are gone.

### Migrating from Hoarder

Run `./scripts/install.sh`. The first time the Pluck daemon starts it
finds `~/.hoarder` and no `~/.pluck/items.json`, and moves everything
over before it loads anything: the `.key` (so every file and image blob
decrypts unchanged), history and pins (`history.json` + `permanent.json`
from 2.6 and earlier, or a 2.7+ `items.json`, plus `blobs/`), the
secrets' labels, and `config.json` (dropped keys removed, new ones at
their defaults: `paste_on_select` is on). Launch at login follows the
Pluck agent, not the old `autostart_path`. `~/.hoarder` is left as it
was, plus a `MIGRATED-TO-PLUCK` file saying when and what; it is never
read again (delete it, or `uninstall.sh --purge`). Secret **values** are
not touched at startup: each one moves from the `Hoarder` to the `Pluck`
keychain service the first time you paste it (saved under `Pluck`, then
the old entry deleted, then `secrets.json` updated; if the save fails it
keeps reading the old entry), so a keychain prompt, if macOS shows one,
appears while you are there to answer it. Pluck has a new bundle id, so
macOS asks for **Accessibility** again; until you allow it, a picked item
goes to the clipboard and the footer says `⌘v to paste`. A file that
cannot be read is skipped, named in the log and the marker, and left in
`~/.hoarder`.

- Installed on this machine (2.5.1 running as pid 7545 under the old
  agent and a LaunchServices job):

  ```
  $ ./scripts/install.sh
  ▸ unloaded the Hoarder LaunchAgent
  ▸ stopping the running Hoarder…
  ▸ removed ~/Library/LaunchAgents/Hoarder.plist
  ▸ removed ~/.local/bin/hoarder
  installed and loaded com.dhishumb.pluck
  ✓ daemon running:
  $ pluck status
  running
  pid 4810
  items 100 (0 pinned)
  secrets 2
  hotkeys ok
  version 3.0.0
  agent: installed, loaded, pid 4810, runs 1 (com.dhishumb.pluck)
  $ pluck ls | wc -l
       100
  $ launchctl list | grep -i hoarder; pgrep -x hoarder   (both empty)
  $ pluck show; osascript -e 'tell application "System Events" to tell (first process whose unix id is 4810) to get {name, subrole} of every window'
  Pluck panel, AXFloatingWindow
  $ tatami list-windows --json      (2 windows: ply, and the system Accessibility prompt; no Pluck)
  2026-10-24 00:45:12.326 pluck: migrate: ~/.hoarder → ~/.pluck: 100 items (0 pinned), 2 secrets (values move from keychain service "Hoarder" to "Pluck" on first use), 0 image blobs, config.json converted, key copied
  ```

  `./scripts/install.sh --upgrade` afterwards restarted it through
  launchd (`runs 2, last exit signal Terminated: 15`), did not migrate
  again, and the panel check gave the same answers.
  The same conversion was first run on a copy of `~/.hoarder`: 100
  items, 2 secret refs with `service = "Hoarder"`, legacy files
  byte-identical afterwards. Not verified here: pasting a migrated
  secret (the lazy keychain move needs a real paste, with Accessibility
  granted for the new bundle id), and a launch of `Pluck.app` from
  Spotlight.
- Tests: 74 unit tests (new: the migration of a 2.5-era fixture written
  with `crypto::encrypt_with` — 3 history items, 1 pinned, 1 secret ref,
  a config with `popup_width` and the old binary as `autostart_path` —
  into 4 items, 1 ref marked `Hoarder`, a sanitized config, legacy files
  untouched, a second run a no-op and the marker stopping a re-import; a
  2.7+ `items.json` with an image blob into a dir that already has its
  own key (blob re-encrypted, launch-at-login from the installed agent);
  an unreadable file skipped while the rest moves; the lazy keychain
  move's save-then-delete order; the usage table; the two in-place
  `permanent` + `history` conversion tests in `store` became the
  migration tests), and the `#[ignore]` end-to-end test against the
  renamed binary.

## v2.9.0 — 2026-10-23

- **Settings is an app.** Opening Hoarder from Spotlight, Finder or the
  Dock (or `hoarder settings`, or `Ctrl+,` in the panel) opens
  **Hoarder Settings**: a normal, resizable 520×620 window with a Dock
  icon while it is open, which a tiling window manager tiles like any
  app window. The daemon stays a background process with no Dock icon.
  Sections: General (Launch at login, Paste on select, Trim line
  breaks), Capture (history size, text cap, image cap — new in the UI —,
  skip password-manager copies, pause, keep history), Hotkeys (show,
  copy chord, slot modifier), Appearance (theme, custom colours, panel
  width, rows), Daemon (running / pid / uptime / items, the LaunchAgent's
  state, restarts since the log began; Restart daemon, Quit daemon, Open
  log, or Start daemon when it is not running) and About (version, data
  dir, socket, config, log, agent). Only one window opens at a time; a
  second one brings the first forward. The Settings view inside the
  panel is gone (nothing opened it any more).
- **Every setting applies to the running daemon at once.** The window
  saves `config.json` and sends `Reload`; the daemon re-reads every
  field, logs which ones changed (`config reloaded (panel_width)`),
  re-registers the global hotkeys only when a hotkey changed, evicts at
  once when the history size is lowered, and rewrites `items.json` when
  history persistence is turned off. A hotkey field applies when you
  leave it or press Enter, so a half-typed chord is never registered.
  Without a running daemon the window still edits `config.json`.
- **What a bare `hoarder` does depends on how it was started.** From
  LaunchServices (`__CFBundleIdentifier` is `com.dhishumb.hoarder`, or a
  `-psn_` argument) it opens Settings; with something piped in it copies
  it, as before; in a terminal it opens the panel, or runs the daemon
  when none is running (also when the socket is stale after a
  `kill -9`). The LaunchAgent runs `hoarder daemon` explicitly, as
  since 2.7.0, and `scripts/install.sh` now relaunches with
  `open -a Hoarder.app --args daemon`.
- **`hoarder daemon start|stop|restart|install|uninstall|status`.**
  `install` writes `~/Library/LaunchAgents/Hoarder.plist` and loads it
  (same as Settings → Launch at login); `start` bootstraps or kickstarts
  it, or starts an unsupervised background daemon when no agent is
  installed; `stop` boots the agent out (so KeepAlive does not restart
  it) and asks a daemon that still answers to quit; `restart` is
  `launchctl kickstart -k`; `uninstall` unloads and removes it; `status`
  prints the agent's state. A bare `hoarder daemon` still runs the
  daemon in the terminal. Settings → Launch at login *off* only removes
  the plist: a daemon launchd is running keeps running until you quit it
  or log out.
- **`hoarder status` shows supervision**: `agent: installed, loaded, pid
  N, runs N, last exit …` and `restarts since <first log line>: N (last
  <time>)`, counted from `hoarder: starting` lines in `hoarder.log`.
  With no daemon it prints `not running` and those two lines (exit 1).
- **Scratch homes get their own agent.** With `HOARDER_HOME` set, the
  agent is `Hoarder.scratch-<hash of the path>` and its plist passes
  `HOARDER_HOME` (and `HOARDER_ISOLATED`) to the job, so install /
  start / stop / uninstall can be tested without touching the real
  `Hoarder` agent. A scratch daemon still never installs or loads an
  agent by itself, and an isolated one no longer shows the
  Accessibility prompt (a launchd-run scratch binary is not trusted, so
  2.8.0's isolated job would have put the system dialog on screen).
- `src/autostart.rs` became `src/launchagent.rs`; the plist for the real
  agent is byte-for-byte what 2.7.0–2.8.0 wrote, so upgrading does not
  rewrite or reload it.
- `hoarder status | head -1` and friends end quietly on a closed pipe
  instead of panicking.
- Checked with tatami running, on scratch homes (`HOARDER_HOME` under
  `$TMPDIR`, `HOARDER_ISOLATED=1`, `Ctrl+Alt+Shift` hotkeys); the
  installed 2.5.1 and its `Hoarder` agent were left alone:

  ```
  $ osascript -e 'tell application "System Events" to tell (first process whose unix id is 90663) to get {name, subrole, position, size} of every window'
  Hoarder Settings, AXStandardWindow, 4843, -155, 1141, 1424
  $ osascript -e 'tell application "System Events" to get {name, visible, frontmost, background only} of (first process whose unix id is 90663)'
  hoarder, true, true, false
  $ tatami list-windows --json        (trimmed)
  {"app":"hoarder","bundle_id":null,"focused":true,"frame":{"h":1424.0,"w":1141.0,"x":4843.0,"y":-155.0},"handle":11487,"kind":"tiled",…,"title":"Hoarder Settings","workspace":"1"}
  ```

  Launched through LaunchServices from a scratch copy of the bundle
  (`open -n -a …/Hoarder.app --env HOARDER_HOME=…`, `LSUIElement`
  true, no arguments) it opened Settings, logged `activation policy
  Regular` (switched from the bundle's Accessory), the Dock's item list
  included `Hoarder`, and tatami listed `Hoarder | Hoarder Settings |
  tiled | com.dhishumb.hoarder`. Typing 800 into Panel width:

  ```
  2026-10-24 00:16:22.963 hoarder: ipc reload
  2026-10-24 00:16:22.963 hoarder: config reloaded (panel_width)
  $ hoarder show; osascript … (daemon pid 90585) … get {name, subrole, position, size} of every window
  Hoarder panel, AXFloatingWindow, 4312, 269, 800, 104
  ```

  (3432 + (2560 − 800)/2 = 4312.) Changing Show panel to
  `Ctrl+Alt+Shift+b` on a non-isolated scratch daemon logged `config
  reloaded (toggle_hotkey)`, `unregistered global shortcut
  Ctrl+Alt+Shift+v`, `registered global shortcut Ctrl+Alt+Shift+b`, and
  the new chord toggled the panel. The scratch agent went through
  `daemon install` (job pid answering `status`, plist with
  `EnvironmentVariables` HOARDER_HOME / HOARDER_ISOLATED), `restart`
  (`runs 2, last exit signal Terminated: 15`), `kill -9` (back in under
  7 s: `runs 3, last exit signal Killed: 9`, `restarts since …: 3`),
  `stop` (still down 6 s later), `start`, Settings → Launch at login off
  and on, and `uninstall` (`launchctl list` no longer shows it). A
  Settings window spawned by the agent's daemon (own process group)
  survived `daemon restart` and `daemon stop`. Not verified: a launch
  from the real `/Applications/Hoarder.app` via Spotlight (the
  installed copy is still 2.5.1; that is Milestone 5's install), and
  mouse clicks in the window — synthesized clicks did not register in
  egui here, so the window was driven with Tab / Space / typing.
- Tests: 70 unit tests (new: role selection for our bundle id, another
  app's bundle id, `-psn_`, piped stdin, with and without a daemon
  socket; `daemon` subcommand parsing; the `launchctl print` parser on
  two captured samples; the real plist byte-identical to 2.8.0; scratch
  label and its environment; the log's start counter; config
  changed-field list), and the `#[ignore]` end-to-end test now also
  checks the agent and restart lines of `status` and a raw `Reload`.

## v2.8.0 — 2026-10-23

- **The popup is now a centred panel.** It opens on the monitor your
  cursor is on, centred horizontally with its top edge at 30 % of that
  screen's height (Spotlight-like), instead of in the top-right corner
  where it was easy to miss on a wide desktop. It is `panel_width` wide
  (default 640, 360–1200) and exactly as tall as it needs to be: a 44 pt
  search header, one 36 pt row per match up to `panel_rows` (default 8,
  3–20), and a 24 pt footer. It shrinks and grows as the search narrows
  or the list changes, staying on the monitor it opened on. Settings
  (`Ctrl+,`) uses the full height.
- **Tabs are `ALL · PINNED · SECRETS`.** ALL shows every item, pinned
  ones marked with a dot; PINNED and SECRETS are as before. Every key
  binding is unchanged (`Ctrl+1`–`9` on an unpinned item pins it first,
  as on the old Clips tab). The panel reopens on the list, not on
  Settings.
- **Key hints in a footer**: `↵ paste  ⌃p pin  ⌃e secret  ⌃, settings
  esc`. The key glyphs (`⌃ ⌘ ⏎ ⌫`) come from the system's Apple Symbols
  font; egui's own fonts don't have them, so slot badges and Settings
  hints used to show boxes.
- **Paste on select is the default again.** Enter, click and the slot
  hotkeys paste into the app you came from. If Accessibility is not
  granted, Hoarder copies the item and hands focus back instead of
  sending a keystroke the OS would drop, and the footer says `⌘v to
  paste · click to enable Accessibility` (click opens the right System
  Settings pane). Secrets take the same fallback: they wait on the
  clipboard for your `⌘v` for 30 s instead of being cleared half a
  second after a dropped paste. An existing `config.json` keeps its
  current `paste_on_select` value.
- **Tiling window managers leave the panel alone.** The panel window now
  reports the `AXFloatingWindow` accessibility subrole (a borderless
  winit window reports `AXStandardWindow`, which tatami, yabai and
  AeroSpace tile), sits at the floating window level, is left out of
  Mission Control and the ⌘` cycle, and cannot be dragged. Its title is
  `Hoarder panel`. Checked with tatami running, panel shown with
  `hoarder show` on a scratch daemon:

  ```
  $ osascript -e 'tell application "System Events" to tell (first process whose unix id is 82907) to get {name, subrole, position, size} of every window'
  Hoarder panel, AXFloatingWindow, 4392, 269, 640, 104
  $ tatami list-windows --json
  [{"app":"Plyterm","bundle_id":"com.dhishumb.plyterm","focused":true,"frame":{"h":1424.0,"w":2544.0,"x":3440.0,"y":-155.0},"handle":11076,"kind":"tiled","minimized":false,"monitor":"05A72D2C-7A0E-4CF0-BE7F-76B5732F9D96","title":"ply","workspace":"1"}]
  ```

  The panel is not in tatami's list, the list is byte-identical with the
  panel shown and hidden (the tile did not re-layout), and the log shows
  `window subrole AXFloatingWindow level 3 movable false` and collection
  behaviour 329 (CanJoinAllSpaces | Transient | IgnoresCycle |
  FullScreenAuxiliary). Position: the cursor was on the 2560×1440
  monitor at (3432, −163); 3432 + (2560 − 640)/2 = 4392 and
  −163 + 0.30 × 1440 = 269, height 44 + 1 × 36 + 24 = 104 for one item.
  With 3, 5 and 15 items the window measured 640×176, 640×248 and
  640×356 (capped at 8 rows), top edge fixed at 269; after `hoarder
  clear` it shrank back to 640×104. Not verified: the three-monitor
  20-press run (`cliclick` is not installed, so the cursor could not be
  moved between monitors) and the Accessibility footer on screen (the
  test daemon inherited the terminal's Accessibility grant).
- **No tray icon.** Open the panel with `Ctrl+Shift+v` or `hoarder
  show`; Settings is `Ctrl+,` inside it. The `tray-icon` dependency,
  its two listener threads and the tray glyph are gone.
- **No quit hotkey.** `Ctrl+Shift+q` is no longer registered (under
  launchd's KeepAlive it would only cause a restart). Quit with
  Settings → Quit Hoarder; the socket's `Quit` request still works.
- **Hotkey changes apply without a restart.** Editing a hotkey in
  Settings re-registers all global hotkeys when you leave the field
  (or close Settings); a `Reload` request on the socket does the same
  after re-reading `config.json`. Each unregister/register is logged.
- **Capture prefers text over an image.** When a copy carries both (a
  cell range from Excel, a slide from Keynote, a selection in a
  browser), the text is kept; an image is recorded only when there is no
  text. Files still win over both. (2.7.0 preferred the image.)
- `config.json`: `popup_width`, `popup_height`, `margin_top`,
  `margin_right` and `quit_hotkey` are dropped (a file that still has
  them loads normally and is rewritten without them); `panel_width` and
  `panel_rows` are new.
- Tests: 60 unit tests (new: panel placement for the 2560×1440 monitor
  at (3432, −163), row clamping, config defaults and clamps, legacy keys
  dropped on save, capture priority files → text → image), and the
  `#[ignore]` end-to-end test.

## v2.7.0 — 2026-10-23

- **Images and files are clipboard items now.** A copied screenshot or
  image is kept as a PNG (encrypted, in `~/.hoarder/blobs/<id>.png`,
  skipped above `max_image_bytes`, default 20 MiB) and shows a thumbnail
  in the popup; copied Finder files are kept as their paths and paste
  back as files. When a copy carries several kinds, files win over an
  image, which wins over text. Rows are marked `¶` text, `▣` image,
  `▤` files; search also matches file names. The same image (same
  bytes) or the same files copied again move to the top instead of
  being stored twice, as text already did. Only text can become a
  secret.
- **Command line.** `hoarder copy` (stdin text; `--image` for PNG;
  `FILE...` for files; `--image FILE.png`), `hoarder paste [-n N]
  [--image] [--clipboard]`, `hoarder ls [-n N]`, `rm N`, `pin N`,
  `clear`, `show`, `status`, `daemon`. `echo hi | hoarder` copies, like
  `xclip`. The commands talk to the running Hoarder over
  `~/.hoarder/hoarder.sock` (owner-only); Hoarder itself is now
  `hoarder daemon`, and a bare `hoarder` with nothing piped in still
  starts it. macOS only for now; on Windows the commands say
  "unsupported". Unknown options print the usage and exit 2.
- **One history file.** Clips and pins are stored together in
  `items.json` (pinned items flagged; `history_size` counts unpinned
  items only). The first start converts `permanent.json` and
  `history.json` into it and keeps them as `*.migrated`. Checked on a
  copy of this machine's 2.5.1 data: 100 history items and both secrets
  came across. Pinned items now stay where they are in the list when
  pinned or unpinned, so positional slot hotkeys count pinned items in
  the Pinned tab's order (newest copy first) rather than pin order.
- An `items.json` that cannot be decrypted is moved aside to
  `items.json.corrupt` instead of being overwritten by an empty list.
- The LaunchAgent now runs `hoarder daemon`; an existing plist is
  rewritten on the next start.
- Tests: 54 unit tests (store dedupe/eviction/migration, every IPC
  message through JSON, a 1 MiB image through base64, CLI parsing), and
  an `#[ignore]` end-to-end test (`cargo test -- --ignored`) that drives
  a real daemon in a scratch `HOARDER_HOME` with `HOARDER_ISOLATED=1`
  (no clipboard, no hotkeys) through copy / paste / ls, a `kill -9` and
  restart.

## v2.6.0 — 2026-10-23

- **Fix: history could vanish after a crash or power loss.** Every file
  (`history.json`, `permanent.json`, `secrets.json`, `config.json`, the
  `.key`) is now written to `<file>.tmp`, fsynced and renamed into place,
  so an interrupted save leaves the previous file intact and decryptable
  instead of a truncated one that loads as empty history. Files are
  created owner-only (0600).
- **The log survives relaunches.** `~/.hoarder/hoarder.log` is appended
  to instead of truncated on every launch, rotates to `hoarder.log.1`
  past 1 MiB, and every line starts with a local timestamp to the
  millisecond. It is opened only after the single-instance check, so a
  second launch from Spotlight no longer wipes the running copy's log.
- **Launch at login now supervises Hoarder.** The LaunchAgent
  (`~/Library/LaunchAgents/Hoarder.plist`) is written by Hoarder itself
  with `KeepAlive`, a 5 s `ThrottleInterval` and launchd's own output in
  `~/.hoarder/launchd.log`; an existing pre-2.6 plist is rewritten on the
  first launch. If Hoarder crashes, launchd restarts it within 5 s.
  Quit (`Ctrl+Shift+q`, Settings → Quit) unloads the agent first, so quit
  still means quit until the next login. The `auto-launch` dependency is
  gone; on Windows, Launch at login is not supported in this build (the
  toggle logs "unsupported").
- **Capture can no longer stop silently.** If the clipboard watcher ever
  returns, it is rebuilt a second later (`clipboard watcher stopped;
  restarting` in the log). A panic while the history lock is held no
  longer poisons every later access; Hoarder carries on with the last
  good state. A `heartbeat items=N captures=M` line every 10 minutes
  shows that capture is still moving.
- **Crashes are logged, then end cleanly.** A panic logs its message,
  location and a backtrace, then aborts (release builds use
  `panic = "abort"`), rather than leaving a half-working app that shows
  stale history.
- `HOARDER_HOME` overrides `~/.hoarder` (data, lock and log); such a
  scratch instance never touches the real LaunchAgent.
- `scripts/uninstall.sh` unloads the LaunchAgent before stopping Hoarder,
  so launchd doesn't restart it mid-uninstall.

## v2.5.1 — 2026-10-11

- **Fix: pasting a clip typed an extra Enter.** Whole-line selections
  (terminals especially) arrive with a line break at the start or end,
  and that newline was pasted along with the text. New Capture setting
  **"Trim surrounding line breaks"**, on by default: the ends of a clip
  are trimmed when captured and again when selected, so existing history
  is cleaned too. Lines inside an item are never touched.

## v2.5.0 — 2026-10-10

- **Selecting an item now copies it and returns you to your app; you
  paste with `⌘v`.** The synthesized paste keystroke is off by default
  because it kept landing in the wrong place (or nowhere, without the
  Accessibility grant). Enter, click and the slot hotkeys all behave this
  way. Turn **Settings → Paste → "Paste on select"** on to get the old
  one-motion paste back; the Accessibility banner and launch prompt only
  appear in that mode.
- **Secrets without the keystroke:** the secret waits on the clipboard
  for your `⌘v`, then the previous clipboard text is put back (or the
  clipboard cleared) after 30 s or as soon as you copy something else.
  Capture still skips the secret.
- **Fix: focus never returned to Plyterm** (and any app launched through
  a shim script): macOS reported it with no pid, so the hand-back gave
  up. Hoarder now asks the window server who owns the front window, and
  if the previous app still can't be named or refuses activation, it
  deactivates itself so AppKit brings the previous app back.

## v2.4.5 — 2026-10-09

- **Fix: Enter / click put the item on the clipboard but never pasted.**
  The synthesized `⌘v` was being dropped because Hoarder's Accessibility
  entry was stale (left over from earlier, differently-signed builds);
  macOS shows the toggle as on and never prompts again, so the failure
  was silent. Now:
  - Hoarder asks for Accessibility at launch (the system dialog) when it
    isn't trusted.
  - The popup shows a banner while the grant is missing; clicking it
    opens System Settings → Privacy & Security → Accessibility. The
    banner clears on the next open once the toggle is on — no restart.
  - If the toggle is already on but pastes still don't land, run
    `tccutil reset Accessibility com.dhishumb.hoarder` and re-enable it.
- **Log file.** When launched from Finder or the login item, stderr goes
  to `~/.hoarder/hoarder.log` (truncated each launch), so "paste synth
  failed" and focus hand-back results are no longer lost. A terminal
  launch still logs to the terminal.

## v2.4.4 — 2026-10-08

- **Fix: 2.4.3 pasted nothing.** Activating on show meant the "previous
  app" was captured after Hoarder was already frontmost, so there was
  nothing to hand focus back to. It is now captured in the native show
  path, before activation.

## v2.4.3 — 2026-10-08

- **Fix: popup sometimes opened without keyboard focus**, so Enter went
  to the previous app (a stray newline) and the hotkey had to be pressed
  twice. Activation on macOS 14+ is cooperative and can be refused; the
  show path now activates explicitly and retries every 80 ms (up to 4×)
  until Hoarder is active and the popup is the key window. Each attempt
  is logged. The hide-on-focus-loss grace is 1 s.
- **Fix: Enter key-repeat leaked into the target app.** The paste now
  waits (up to 600 ms) for Return to be released before handing focus
  back.
- Windows: the popup takes the foreground explicitly when shown.

## v2.4.2 — 2026-10-07

- **Fix: Enter did not paste.** The focus hand-back ran before the popup
  was actually hidden, so Hoarder was still the active app when the
  synthesized paste fired. It now happens 40 ms after the hide, on the
  main thread, using macOS 14's cooperative activation (yield +
  activateFromApplication) with the old API as fallback. The previous
  app and the activation result are logged.

## v2.4.1 — 2026-10-07

- `⌃⌫` deletes on every tab: clips and pinned items outright, secrets
  from the keychain as before.

## v2.4.0 — 2026-10-07

- **`Ctrl+Shift+c` copies.** A global chord that sends the OS copy
  keystroke (⌘c / Ctrl+c) to the frontmost app, so copy, popup and paste
  are all on Control. Rebindable in Settings ("Copy"). Plain `Ctrl+c` is
  not used: it is the interrupt key in terminals.

- **Secrets no longer linger in the system clipboard.** Saving a clip as
  a secret (`⌃e`) clears the clipboard if it still holds that value.
  Pasting a secret puts the previous clipboard text back (or clears the
  clipboard) half a second after the paste, and the watcher skips the
  secret so it never re-enters history.

## v2.3.0 — 2026-10-07

- **Control is the leader now, everywhere.** Global: `Ctrl+Shift+v`
  toggle, `Ctrl+Shift+1`–`9` slots, `Ctrl+Shift+q` quit. In the popup:
  `⌃p` pin, `⌃e` secret, `⌃l` name, `⌃1`–`⌃9` bind a slot, `⌃⌫` delete,
  `⌃,` settings. ⌘ is left alone so apps that use ⌘-hold chords as a
  leader (plyterm) keep theirs. Configs on any former default migrate.

## v2.2.2 — 2026-10-07

- **Back to `⌘⇧v` / `⌘⇧1`–`9` / `⌘⇧q` by default** (`Ctrl+Shift+…` on
  Windows). The Alt-based chords from 2.2.0/2.2.1 never fire on keyboards
  whose Option key is remapped — the press reaches the frontmost app as a
  plain paste instead. Configs holding those defaults are migrated back.
  Letters stay lowercase in every hint and badge.

## v2.2.1 — 2026-10-07

- **Global hotkeys keep ⌘, just without Shift.** Defaults are `⌘⌥v`
  (toggle), `⌘⌥1`–`⌘⌥9` (slots) and `⌘⌥q` (quit); `Ctrl+Alt+…` on
  Windows. 2.2.0's Alt-only defaults are migrated to these.
- Key letters are shown lowercase everywhere (`⌘l`, not `⌘L`): a capital
  reads as "hold Shift", and none of these chords need it.

## v2.2.0 — 2026-10-07

- **No more Shift in the global hotkeys.** Defaults are now `Alt+V`
  (toggle), `Alt+1`–`Alt+9` (slots) and `Alt+Q` (quit) — Option on a Mac
  keyboard. The slot modifier and the quit key are configurable in
  Settings next to the toggle key (restart to apply). A config.json still
  holding the old `CmdOrCtrl+Shift+V` default is migrated to `Alt+V`;
  any other custom toggle is kept.
- Slot badges in the list show the configured chord (`⌥3`).

## v2.1.0 — 2026-10-07

- **Names for pinned clips.** `⌘L` on a clip or pinned item sets a short
  name, shown before the preview and matched by search. `⌘L` on a secret
  renames it.
- **Assignable slot hotkeys.** `⌘1`–`⌘9` on a highlighted pinned item or
  secret binds it to that `⌘⇧N` slot (shown as a badge on the row). On
  the Clips tab the item is pinned first so the binding survives
  eviction. Assigning a slot the item already has clears it; a slot with
  no explicit item keeps the old positional meaning.

## v2.0.1 — 2026-10-07

- **Fix: the popup only opened once.** A hidden eframe window never runs
  a frame (AppKit delivers no redraw to a window that is ordered out), so
  after the first show/hide the toggle event was queued but never
  processed. Hotkey and tray events now order the window front natively
  on the main thread before asking for a frame; slot pastes and quit run
  without a frame at all.

## v2.0.0 — 2026-10-07

- **UI rewritten on egui/eframe; Dioxus and the webview are gone.** The
  popup is now drawn natively (no WebKit / WebView2), which removes the
  JavaScript focus hacks, the dead tray-menu items and the webview-only
  bugs behind 1.2.x. Same keybinds, same data files.
- **Windows support.** Builds and runs on Windows: tray icon, global
  hotkeys (`Ctrl+Shift+V`, `Ctrl+Shift+1–9`, `Ctrl+Shift+Q`), focus
  hand-back for paste, popup on the monitor under the cursor, secrets in
  the Credential Manager.
- **Three tabs: clips · pinned · secrets.** Pinned clips moved out of the
  Clips list into their own tab. `Tab` / `⇧Tab` cycle through all three.
- Clicking a row pastes it. The tray menu gained `Show Hoarder` and
  `Settings…` (custom menu items work now).
- Slot hotkeys (`⌘⇧1–9`) no longer re-activate a stale "previous app"
  when the popup was not open.
- Secrets use `keyring-core` with the native OS store crates directly,
  dropping the `keyring` facade's embedded database (and a C library)
  from the dependency tree.

## v1.2.3 — 2026-10-07

- **Fix: popup opened on the wrong display.** It was always placed at the
  top-right of the *primary* monitor, which on a multi-display desk is
  often the laptop screen off to one side — so ⌘⇧V and the tray click
  looked like they did nothing. The popup now opens on the monitor the
  mouse cursor is on, falling back to the primary monitor.

## v1.2.2 — 2026-10-07

- **Fix: ⌘⇧V showed nothing on most Spaces.** The popup window was bound
  to the Space that was active when Hoarder launched (at login, usually
  Desktop 1). Pressing the hotkey anywhere else "showed" it on that other
  Space, so nothing appeared. The window now has
  `CanJoinAllSpaces | FullScreenAuxiliary`, so it follows the user to any
  Space and can appear over full-screen apps.
- Focus gain/loss on the popup window is now logged to stderr; losing
  focus is the one hide path that used to be silent.

## v1.2.1 — 2026-10-06

- **Fix: autostart registered the `.app` directory.** 1.2.0 passed the
  bundle path to `auto-launch`, which writes a LaunchAgent plist that
  launchd execs directly — a directory can't be exec'd, so login launch
  was silently broken. Back to the executable path (the bundle's
  `Info.plist` is still honoured). A recorded path that is not a regular
  file is treated as stale and re-registered on the next launch, so
  affected installs heal themselves.
- **Fix: a dev build could hijack the login item.** The "follow the binary
  when it moves" logic now only re-registers when the previously recorded
  target no longer exists; running a second copy (`cargo run`,
  `~/.local/bin/hoarder`) leaves the login item alone.
- Global shortcut registration results, popup show/hide, and the computed
  popup position are now logged to stderr. Registration errors used to be
  discarded.

## v1.2.0 — 2026-10-06

**Compact popup.** Same features, a fraction of the chrome. The popup is
now a search field over a list of one-line clips, with Secrets on their
own tab.

- Removed: the header bar (title, item count, Settings button), the
  bordered `⌘⇧N` slot badges, `#id` labels, per-row character counts, the
  📌 / 🔒 emoji, the `(hidden)` suffix, the uppercase section headers,
  and the keybind-hint placeholder. Settings is reached with `⌘,`.
- **Clips / Secrets tabs.** `Tab` (or clicking the tab name) switches.
  Pinned clips sit at the top of the Clips tab with a 2px accent bar and
  a hairline below them. The Secrets tab lists labels only.
- Flat material: solid background, hairline border, 8px radius, 12px text,
  3px row padding. No backdrop blur. About twice as many rows fit in the
  same window.
- Placeholder is `Search`; in save-secret mode it reads `Name this
  secret, then ⏎`. A dim `paused` sits next to the tabs while capture is
  paused.
- Slot hotkeys `⌘⇧1`–`⌘⇧9` still work with the same ordering (pinned,
  recent, secrets); they are just not drawn.
- Internals: `SectionHeader`, `HistoryRow`, `Row`, `orig_idx` and the
  section-jump logic are gone; rows take `Arc<str>` directly.

## v1.1.0 — 2026-10-05

Memory audit + installer rework. No on-disk format changes; `config.json`
gains two optional fields.

### Memory

- **Entry text is `Arc<str>`.** The render path cloned every entry's full
  text roughly eight times per render (snapshot, filter list, four keybind
  closures, three section vectors, row props). Those are now pointer
  copies, and `Snapshot` comparison short-circuits on pointer equality.
  The four closures also share one `Rc<Vec<_>>` instead of four `Vec`
  clones.
- **Generation counters instead of timer clones.** The popup used to clone
  the entire history every 200 ms and the `Config` every 400 ms forever,
  hidden or not. Both pollers now read an atomic counter and only clone
  when something changed.
- **`max_entry_bytes`** (Settings → Capture → *Max item size*, default
  1 MiB). Larger copies are skipped with a log line. Oversized items in a
  persisted history are also dropped at load, so lowering the cap frees
  memory on the next launch. Worst-case footprint is now
  `history_size × max_entry_bytes`.
- **Move-to-front dedupe.** Copying something already in Recent moves it
  to the top (same id) instead of adding a duplicate; copying text that
  matches a Pinned item is a no-op. Previously only the newest entry was
  checked, so "copy A, copy B, copy A" grew history every time.
- **Single-instance lock** on `~/.hoarder/hoarder.lock`. A second launch
  (autostart + double-click, or an installer relaunch) now exits instead
  of running a second watcher, a second history, and a set of hotkeys that
  silently fail to register.
- **Config sanitised on load**: `history_size`, `max_entry_bytes`, sizes
  and margins are clamped to the Settings ranges, so a hand-edited
  `config.json` can't ask for a 0-item or 4 GB history.

### Installer (`scripts/`)

- **`scripts/install.sh`**, in the plyterm/kludge style: non-interactive,
  builds → `~/.local/bin/hoarder` → signs → smoke-tests `--version` →
  `/Applications/Hoarder.app` → relaunches a running instance.
  `--upgrade` for `git pull` updates. Knobs: `PREFIX`, `SKIP_BUILD`,
  `HOARDER_BIN`, `HOARDER_SKIP_MACAPP`, `HOARDER_SKIP_CODESIGN`,
  `HOARDER_CODESIGN_CERT`, `HOARDER_NO_RELAUNCH`. Removes the 1.0.x
  `~/.cargo/bin/hoarder` so it can't shadow the new binary.
- **Stable local code signing.** `scripts/codesign-lib.sh` creates a
  self-signed `hoarder-codesign` certificate once and signs the binary
  and the .app with it, so the Accessibility grant and saved Secrets
  survive upgrades. Falls back to ad-hoc when skipped or unavailable.
  This retires the 1.0.0 "re-save your secrets after upgrading"
  limitation for installed builds.
- **`scripts/uninstall.sh`** (moved from the root) also removes the login
  item; `--purge` / `--keep` make it non-interactive.
- `bundle-app.sh` outputs to `dist/`, accepts `--install`, `SKIP_BUILD=1`
  and `HOARDER_BIN`; `make-dmg.sh` writes `dist/Hoarder-<v>.dmg` and no
  longer mentions GitHub releases (the repo is private, nothing is
  published).
- Root `install.sh` / `uninstall.sh` removed.

### App

- **`hoarder --version` / `--help`** return before any UI, clipboard, or
  `~/.hoarder/` work. Unknown arguments (and LaunchServices' `-psn_…`) are
  ignored with a log line rather than treated as fatal.
- **Autostart follows the binary.** The login item is re-registered when
  the path it was created with changes (tracked in
  `config.autostart_path`), and when running from `Hoarder.app` the
  bundle is registered rather than the inner executable.
- Unit tests for `clipboard::insert_text`, `Snapshot::nth`, and the
  `crypto` round-trip (`cargo test`, 11 tests).

### Docs

- README install/upgrade/uninstall rewritten around `scripts/`; stale
  references to the three-item tray menu, "restart required" for
  width/height, and the v1.0.0 Dock-flash status removed. New "Memory
  footprint" section.

## v1.0.3 — 2026-05-16

- **Tray right-click menu trimmed to just "Quit Hoarder".** The custom
  *Show Hoarder* and *Settings…* items were silently broken: muda
  emits the click but the event never reaches our handler on macOS.
  Predefined items (the new Quit) work because they dispatch via
  `NSApplication.terminate:` at the AppKit layer. Rather than ship
  broken menu items, we surface those actions through the paths that
  *do* work:
  - **Show**: left-click the tray icon, or press `⌘⇧V`.
  - **Settings**: in-popup Settings button, or press `⌘,`.
- Removed `use_tray_menu_event_handler` block and dead imports.

## v1.0.2 — 2026-05-16

- **Fix: in-popup Settings button** was firing inconsistently. Added
  `type="button"` to prevent default form-submit semantics, hooked
  `onmousedown` in addition to `onclick` so the view-switch latches
  even if one event is intercepted by macOS focus handling, and added a
  diagnostic `hoarder: settings button clicked` log line so the click
  path is verifiable. The `⌘,` shortcut also remains as a guaranteed
  alternative.

## v1.0.1 — 2026-05-16

- **macOS `.app` bundle** via `./install.sh --app` (or
  `scripts/bundle-app.sh` directly). Includes `LSUIElement=true` in
  `Info.plist` — eliminates the brief Dock-icon flash at launch and
  removes Hoarder from `⌘-Tab` switcher cleanly.
- **Generated app + tray icons** — `build.rs` draws a "stacked
  clipboard" mark procedurally at compile time. Tray icon is a 64×64
  monochrome template image embedded as raw RGBA in the binary. App
  icon is a colored rounded-square `.icns` built into the bundle.
- **`uninstall.sh`** also removes `/Applications/Hoarder.app` and any
  repo-local bundle.

## v1.0.0 — 2026-05-15

First public release. Hoarder is a tray-resident clipboard manager for
macOS, written in Rust on top of Dioxus 0.7 desktop.

### Features

- **Global hotkey popup** — configurable, defaults to `⌘⇧V`. Frameless,
  transparent, always-on-top window anchored to the top-right of the
  primary screen.
- **Slot hotkeys** — `⌘⇧1` through `⌘⇧9` paste a specific item directly
  without showing the popup.
- **Search filter** — type to filter the list by case-insensitive
  substring. `↑↓` navigate; `⏎` pastes; auto-scroll keeps the selection
  in view.
- **`Tab` / `⇧Tab`** to jump between Pinned, Recent, and Secrets
  sections.
- **Pinned section** — `⌘P` pins / unpins; pinned items survive FIFO
  eviction and app restarts.
- **Secrets section** — `⌘E` moves a clipboard item out of the on-disk
  buffer and into the macOS Keychain. Only label metadata persists on
  disk (encrypted); values are fetched on demand and synthesized into
  the previously focused app via `⌘V`.
- **In-popup Settings** — `⌘,` swaps the popup to a settings view.
  Appearance (OS-aware theme or custom), layout (live width/height,
  margins), capture (history size 1–1000, pause toggle, sensitive
  clipboard skip, persistence toggle), startup (autostart at login),
  keybinds (toggle hotkey, restart required).
- **OS-aware theme** — popup respects macOS Light/Dark via CSS
  `prefers-color-scheme` by default; custom mode lets you override.
- **Sensitive clipboard skip** — payloads tagged with community UTIs
  (`org.nspasteboard.ConcealedType`, `TransientType`, etc.) by password
  managers like 1Password and Bitwarden are never captured.
- **Encrypted persistence** — `history.json`, `permanent.json`, and
  `secrets.json` are XChaCha20-Poly1305 blobs on disk, keyed by a
  32-byte secret in `~/.hoarder/.key` (mode `0600`).
- **Focus restoration** — captures the frontmost app PID before stealing
  focus and re-activates it via `NSRunningApplication.activate` before
  the synth-paste fires, so pastes land in the right app even when the
  binary was launched from a terminal.
- **Three ways to quit** — right-click tray → Quit Hoarder (native
  `NSApplication.terminate:`), Settings → Quit Hoarder button, or
  `⌘⇧Q` from anywhere. All paths terminate via `libc::_exit(0)` on
  macOS to bypass any stuck `atexit` handlers.
- **All data under `~/.hoarder/`** — `config.json`, `history.json`,
  `permanent.json`, `secrets.json`, `.key`. Legacy installs are
  migrated once from `~/Library/Application Support/Hoarder/`.

### Known limitations

- macOS only verified; Linux / Windows code paths exist but untested.
- Unsigned binary — brief Dock-icon flash at launch until the app is
  bundled with `LSUIElement=true` in `Info.plist`.
- Toggle hotkey rebinding requires restart.
- Saved-secret values are bound to the binary identity in the macOS
  Keychain; in development each `cargo install` rebuild produces a new
  binary that can't read previously-stored secret values. Metadata is
  preserved; users would re-save secrets after upgrading. Solved by a
  signed app bundle.
- Plaintext-typed passwords look like regular clipboard text and *are*
  captured unless you pause capture before copying them, or `⌘E` them
  into Secrets immediately.
