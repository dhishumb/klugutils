# Changelog

All notable changes to kludge will land here. Following [Keep a
Changelog](https://keepachangelog.com/en/1.1.0/) loosely; versions
follow [SemVer](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [8.21.1] — 2026-12-19

### Fixed

- **A server that runs for days no longer grows.** Every long-lived in-memory structure now has a size bound, and anything unused for 24 hours is released by an hourly sweep that costs nothing while idle. No user content is lost: only copies that come back by themselves on next use are dropped. Before, each of these grew for the server's whole life.
  - **The editor's shared documents.** A file's text was kept for the server's life once any session opened it. A clean file now goes when its last view closes, or after 24 hours unused, and clean text is capped at 256 MB (the least recently used goes first). The next open reads the disk again. Unsaved text is never dropped.
  - **The chat transcript** is capped at 8 MB or 5000 entries. Past the cap, the oldest quarter is saved as a transcript named `auto-<time>` and the chat says so (`chat: N older entries moved to the store to bound memory - !load auto-<time> shows them again`), so nothing is thrown away. A reply that is still streaming is never moved.
  - **A session that gets no input for 24 hours** sheds once what it can rebuild: the same caches a detach sheds, the Git tab's viewed-marks memo and diff caches, the Notes tab's decoded images, and the Files tab's folder listings (read again from disk on the next key or draw, the cursor on the same name; a folder of 31,000 entries held about 9 MiB). It is not ended, and no text, buffer or cursor changes. The first key starts the clock again.
  - **Bounded caches:** the editor keeps no git state for a closed buffer, the Git review's viewed-marks memo holds 64 entries and the Notes image cache 8 images. The least recently used is dropped first, and a dropped image decodes again when shown.
  - **Undo** keeps at most 64 MB of snapshots beside its 100-entry limit. The oldest go first, the most recent always stays. A new change now ends the redo history, as in vim. Before, `U` after a new edit could restore a replaced branch. `u`, then `i` and `Esc` with no change, then `U` still redoes.
  - **Frames to a client that stops reading** are bounded at 64 frames or 256k cells. Past that, the queued frames are replaced by one full repaint, so the client ends on the latest picture. Messages that are not frames (a shell suspend, a switch, the quit) keep their order. Before, the queue grew for as long as a stalled terminal held the session.
  - **A WebSocket transcript** keeps 5000 messages or 8 MB, the newest kept, with a `(N older messages dropped)` line.
  - **Secrets and credentials leave memory within minutes of expiry**, not at the next use: cloud credentials (also after 24 hours unused), Vault tokens, OAuth in-flight slots, idle Valkey connections and stale table lists are swept every 5 minutes.
  - **A debug session that runs Node workers** (vscode-js-debug) let each closed child connection go at once. Before, a closed child's connection and state stayed until the debug session ended.

## [8.21.0] — 2026-12-18

### Added

- **Debug the Rust inside a Python app.** A Python app that loads a pyo3 / maturin extension gets a second debugger: lldb-dap attached to the same Python process beside debugpy. With Issei 7.4 or newer, `kludge debug --project` attaches it by itself to an app Issei marks native (its `debug_ready` names the interpreter's pid - not `uv`'s - the crates and the built modules); in any debug set `<leader> d m` turns it on and off for the front app. The header reads `1 api [attached + native]`. A breakpoint in a `.rs` / `.c` / `.cpp` / `.h` file goes to lldb-dap (it resolves when the extension loads), a `.py` one to debugpy. A stop in Rust brings the app forward as `[stopped: rust]` with lldb's stack, variables and step keys until `F5` continues; meanwhile Python is paused too, and a request to debugpy gives up after 3 s with `python is paused while rust is stopped` instead of hanging. A second `<leader> d h` while the app runs pauses Rust. The Rust side is let go first and debugpy second, always with `disconnect` (the app runs on); lldb-dap going away leaves the app and Python debugging as they were. An extension built without debug symbols is named once, with how to rebuild it.
- **lldb-dap is found, or installed once.** Looked for in `[native] adapter`, on `PATH`, in the Command Line Tools / Xcode (`xcrun`, only when `xcode-select -p` names a directory, so no install dialog), Homebrew's `lldb` (and `llvm` for an older install), then `lldb-vscode` and versioned names. None there and Homebrew present: the first Rust debug runs `brew install lldb` (stdin closed, its own process group, no auto-update, no `sudo`; about 470 MB download, 1.9 GB on disk with llvm), its output in the console; `<leader> d m` cancels it. A failure or cancel is remembered and not tried again by itself. No Homebrew: one line saying what to run (`xcode-select --install` on macOS, the distribution's `lldb` on Linux). `[native] install = "auto" | "ask" | "off"`.
- **Nothing attaches that would raise a dialog.** Before any attach (and again after an install) the permission is checked: macOS developer mode and the `admin` / `_developer` groups, Linux `ptrace_scope`, a python macOS protects. Each refusal is one line naming the fix; Python debugging carries on in every case.
- **`kludge debug --native-check [--json]`**: the same verdict without attaching anything, for Pluck: one line, or `{ready, state, adapter, from, line, install, blocked}`; exit 0 ready, 1 not, 2 usage. `state` is `ready`, `off`, `blocked`, `will-install`, `ask-install`, `not-installed`, `install-failed` or `bad-config`.
- The `debug` document's `[native]` table (`mode`, `install`, `adapter`), each as a commented line with its default. A debug adapter may be `connect://host:port` (an adapter already listening).
- A container proof (`tests/native-debug/run-in-container.sh`, by hand): a maturin-built crate, debugpy and lldb-dap on one pid, both stops, the frozen debugpy, the detach. It passes with lldb-dap 23 and lldb-vscode 14.
- **Rust values read as Rust.** When `rustc` is on the session's `PATH`, the lldb-dap attach loads rustc's own LLDB formatters from `rustc --print sysroot` (`lldb_lookup.py` and `lldb_commands`, as `rust-lldb` does): a `String` shows `"tick-3"` and a `Vec` its length and items instead of raw pointers. No `rustc`: nothing is added and nothing is said.
- **`kludge debug --set ... --native <app>[=<crate dir>]`** (also `--relaunch` / `--join`): the two-pane route gets the Rust side too. `<app>` must be a debugpy `--app`; the crate dir is absolute or relative to that app's root, repeatable. Pluck 3.56.0 passes it from Issei's `debug_ready`.
- A real-binary check, by hand: `tests/native-debug/real-kludge.sh` builds the debug `issei` and `kludge` in a `rust:1-bookworm` container with lldb 23 and runs the scenario `native_real` (ignored in the normal suite): `kludge debug --project` in a terminal, a `.rs` breakpoint resolved and hit (`[stopped: rust]`, the Rust locals with their formatters), continue, a Python breakpoint, a pause from each side, `<leader> d m` off and on, `<leader> d q` while stopped in Rust, and a pane closed while stopped in Rust; after each, no app process and no lldb left, the tty restored. `--case blocked` runs it without `CAP_SYS_PTRACE` and with Yama's scope 1; `KLUDGE_NATIVE_CACHE=1` keeps the build in two named volumes.

### Fixed

- **Stopping while Rust is stopped lets the app go cleanly.** `<leader> d q`, the last client going and the session's end now disconnect lldb-dap first (it resumes and detaches the process) and send Issei its SIGTERM only once lldb-dap has gone, or after 3 s. Before, the SIGTERM could reach a process lldb still held stopped, and lldb-dap was left behind after the apps were down (seen in the container run).
- **`<leader> d m` while stopped in Rust** takes `stopped at line N` off the buffer as the app runs on; before, the line stayed until the next stop.

### Changed

- **The scenario harness's generic half is shared with Issei and Ply.** The pseudo-terminal and screen (`Term`), the keys, the scratch home with its environment allowlist and the leftover-process check moved from `crates/kludge-scenario` to klugutils' `shared/klug-scenario`; `kludge-scenario` keeps the config, the server and the fakes and re-exports the rest, so the scenarios read as before. A leftover is now killed with every process under it and every process group it leads. Tests only: nothing in the `kludge` binary changed.

## [8.20.1] — 2026-12-18

### Fixed

- **`<leader> e` opens the project's tree with the file you are in shown, not that file's folder.** Open a file a few folders down and press `<leader> e`: the tree starts at the project, the folders down to the file are open, and the cursor is on the file; `h` walks back up. Before, the tree started at the file's own folder and `h` could not leave it. The top of the tree is the folder you started kludge in when the file is under it and that folder is inside the file's project (start in a subfolder of a big repo and the tree stays there); otherwise the file's project (the nearest folder holding `.git`, `.kludge`, `.hg` or `.svn`, never above your home folder); otherwise the file's folder. In a debug set the app's root comes first; with no file open it is the folder you started in, as before. The same holds where else a tree is made: opening a file outside the tree, a restored workspace, the debug column's `<leader> d k` swap and `:Lex <path>`. This was never fixed for `<leader> e`: the project root of 2026-05 covered only a tree already open when another file was opened.

### Added

- **A scenario suite drives the real `kludge` in a terminal.** `cargo test -p kludge-core --test scenarios` (part of `cargo test --workspace`) starts the debug build in a pseudo-terminal with a home, server and socket of its own per scenario - no real config, store, Keychain or network - and reads the screen as a terminal would. 13 scenarios: resizes at 50 ms, 200 ms and 1 s and a later one; keys never echo and the terminal stays raw, with a terminal that answers and one that does not; telemetry never on the status row or a panel; a project debug's column at 150 columns and not at 80, and `<leader> d k`; the explorer's root (a nested file, a start in a subfolder, a file outside any project); and the basics (`:wq` saves and exits 0, `:q` gives the terminal back, help opens and closes, a second terminal sees the same unsaved text, a session outlives its terminal). Each user-reported bug from 8.20.0 and this release fails its scenario on the build before its fix. About 8 s; `docs/TESTING.md` says how to run one and add one.

## [8.20.0] — 2026-12-16

### Fixed

- **A pane resized at the start no longer leaves Kludge drawing in its top-left corner.** The client read the terminal size once, before it started the server, shook hands and asked the terminal about images and glyph widths, and nothing listened for a resize until its input thread polled for the first time. A Ply pane starts at 80x24 and grows when its window shows, which is inside that time: the session drew 80x24 for good (later resizes were honoured). The size now goes to the server right before the session starts, and the input thread compares the terminal's size with the last one it sent after every poll (every 50 ms or event) and sends a resize when they differ. Measured in a scratch pty (pane started at 80x24, resized to 200x60 after the delay, then to 150x45): before, 50 ms, 200 ms, 1 s and two quick resizes stayed at 80x24; now every case paints 200x60, then 150x45.
- **Arrow keys no longer print `^[[B^[[A` over the screen.** Kludge asked the terminal about image support before it took the terminal into raw mode. A terminal that answers nothing - a Ply pane before its window shows - left that question's reader waiting on the keyboard after Kludge had given up on it; the first key pressed woke it, it took that key and put the terminal back into the mode it had found (echo on, line by line). Every later key was echoed at the cursor and reached Kludge only after Enter. Kludge now enters raw mode and the alternate screen first, asks one status question (600 ms), and asks about images and glyph widths only when it is answered; with no answer it uses half-block images and no glyph table at once.
- **`[telemetry] debugpy` no longer shows on the status line.** An adapter's `output` events of category `telemetry` are dropped for every adapter before the console, the Output tab or the status line see them (the protocol view still has the raw event).
- A status line never holds an escape sequence or control character from a program's words.

### Changed

- **Debugging a project looks like VS Code's Run and Debug view.** In a terminal of 100 columns or more the debug column (Variables, Watch, Call Stack, Breakpoints) is on the left, where the file tree would be, from the start. Before a stop each part says what fills it: Variables "shown when an app stops at a breakpoint", Watch "no expressions - <leader> d a to add", Call Stack "running" with every app and its state, Breakpoints the ones set or "none - F9 on a line to set one". `<leader> d k` now swaps the debug column and the file tree (it used to pin the column on the right); `<leader> e` shows the tree with the keys. The file tree is back when the apps are down. Under 100 columns the layout is 8.19.1's: the column shows on the right at a stop, and `<leader> d k` keeps it while the apps run.
- The header row shows the step-key hints that fit whole and leaves out the rest; it no longer ends in a cut hint such as `F5 continue  F10`.

## [8.19.1] — 2026-12-14

### Fixed

- **Closing the pane stops the apps.** A `kludge debug --project` session whose last client goes away (the pane or the Ply tab closed, the client killed or crashed) now sends Issei its one SIGTERM, and Issei stops the apps and puts the `.env` files back. Before, the session, Issei and the apps kept running with their ports taken and nothing on screen. Only `<leader> d l` leaves the apps running. Moving the terminal to another session with the switcher does not stop them: the apps run on and the debug is there when you switch back. If that terminal then closes while no other terminal is on the debug session, the apps stop then. The session itself stays, detached, showing the apps stopped.
- **Ending the session or the server waits for `down`.** A quit, `kludge --end`, `--set ... --close` and `kludge server stop` / `restart` now stop the session's launch and wait up to 10 s for Issei's `down`. A launch left running with `<leader> d l` is stopped when the server stops. Before, a server stop could exit first and leave the apps running. If Kludge is killed and cannot run any code, Issei notices its parent is gone and stops the apps itself.
- **Issei gets the pane's environment.** Through the server, Issei used to start with the server's environment, so `UV_PROJECT_ENVIRONMENT` given to `kludge debug --project` was lost. The client now sends `PATH`, `UV_PROJECT_ENVIRONMENT`, `ISSEI_HOME` and `KLUG_HOME` from its own environment, and Issei starts with them. A variable unset in the pane is unset for Issei too. The profile's `[env]` part still goes on top. The values are never logged.
- A project and a profile with the same name no longer share a debug set: the profile's set is `profile-<name>`.

### Added

- **`kludge debug (--project <slug> | --profile <name>) [--env <env>] --stop`** stops a launch from outside, from the moment it starts, also before any debugger attaches and for a launch with no debuggable app. It sends Issei its SIGTERM, waits for `down` and prints `debug project <slug>: stopped - every app down, .env files restored`. Without `--env` it stops every env of that project or profile. Exit 0 when every launch wrote `down`; 1 when nothing is running for it, no server runs, or it did not end within 30 s; 2 for a usage error; 3 when the running server is another version. It never starts a server (protocol 28).

## [8.19.0] — 2026-12-14

### Added

- **`kludge debug --project <slug>` / `--profile <name>`: start and debug a project in one tab.** Kludge runs `issei launch` itself (no pane of its own) and attaches a debugger to each app as its debugger listens. The tab is laid out like VS Code's: a top row of the apps with their state and the step keys; a side column with Variables, Watch, Call Stack and Breakpoints that shows at a stop, hides while everything runs, and stays with `<leader> d k`; and a bottom panel across the whole width, a third of the height, with OUTPUT (every app's output from its first line, before the debugger listens), DEBUG CONSOLE and ISSEI tabs. In the panel `s` picks whose output shows (the front app, one app, or every app with each line tagged), `f` zooms, and `o` / `c` / `i` switch tabs. A failing app shows `[failed]` with its lines in OUTPUT. `<leader> d q` stops the apps (one signal to Issei, which restores the `.env` files), and `<leader> d l` leaves them running for `kludge debug --project` to take back later. `<leader> d p` and the palette's "Debug a project..." (keymap `debug.project`) list Issei's projects, apps and profiles. Needs Issei 5.0.0 or newer on `PATH`; without it, one line names `kludge debug --set ... --app ...`.

### Changed

- `<leader> d p` now picks a project to debug. The debug panel stays on `<leader> o`.

## [8.18.0] — 2026-12-14

### Fixed

- **A debug set's console shows the program's output.** Kludge's debugpy attach now asks for `redirectOutput`. Without it debugpy sent none of the program's output, so the console stayed empty while the program printed. `print` and `sys.stderr` writes now reach the console, and the program's own pane still gets every line, because debugpy copies the output rather than taking it. A logging handler the program built before Kludge attached is not copied, so those lines show only in the program's own pane. Node already sent `console.log` / `console.error`, and `process.stdout.write` shows only in the program's own pane.
- **Zoom always does something.** `<leader> d z` with no pane focused now focuses the Output pane and zooms it, instead of "focus a pane first". In a debug set with no file open, zoom makes the pane fill the whole body; before, it did nothing there. Every press says on the status line what it did, and the next press restores. Every pane's title says `f zoom`. The Output pane zooms on `f` because its `z` is the viewer's `zz` / `za`. The guide no longer says `z` zooms in every pane.
- A debug set's program output no longer goes to the status line. A server's log stream there hid every other message.

### Changed

- **A debug set opened with no file looks like a debugger.** A short note on top says where the app is and how to open a file, and the debug panel fills the rest of the body: the console, with Variables beside it when there is room. Before, the debug panel was a strip under an empty page. The console has the keys, so `f` zooms, `/` searches and `Esc` gives the keys to the explorer. `=` / `-` say why they change nothing while the panel fills the body. While the console has the keys, `q`, `Tab` and the digits are its keys too: `q` gives them to the explorer instead of asking to end the session, and `Tab` walks the panes instead of the tabs. With an entry file (`--entry`), the file keeps the keys as before.
- In a debug set the console's title names the front app (`api console`). Switching apps shows that app's output so far, kept while it ran in the background.

## [8.17.0] — 2026-12-11

Upgrading: `./klug update` installs it, then `kludge server restart`.
No storage or protocol change. A saved config document is not rewritten.

### Added

- **`kludge config export --defaults [keymaps|debug|rules]`** prints the full commented default for a document whatever is saved. `kludge config export` shows your own text once you have saved one, so the complete list of options was out of reach from then on. The Settings tab's title for a saved document names the command.

### Changed

- **The commented default config lists every key Kludge accepts.** 39 were missing (`[[agents]]` and its models and policy, `[coder.ship]`, `[policy.roles]`, `[router.embeddings.network]`, the chat recency weights and others). A test now fails when a key the config structs accept is not in the template.
- Keys that are accepted and currently do nothing are marked "accepted, currently no effect" instead of being described as working (`chat.max_tokens`, `chat.plan_temperature`, `coder.test.timeout_ms`, `[policy.roles]`, several `coder.ship` and agent policy keys). The per-agent `[network]` claim, the pointer to `docs/AGENTS.md` and the `~/.kludge` paths in the template and `docs/guides/config.md` are corrected.

## [8.16.0] — 2026-12-11

Upgrading: `./klug update` installs it, then `kludge server restart`.
No storage or protocol change.

### Changed

- **The which-key sheet is one line at every level.** `Space  / search
  text  1-9 jump to tab  c cycle chat ...` - each key with its word, a
  group as `+name` (`d +debug`), the tail `? keys` (or `F1 keys` on a
  level where `?` is no chord). A level wider than the terminal pages:
  `... 1/3  Right more`, and `Right` / `Left` show the next / previous
  page; nothing is dropped. `Backspace` goes back one level (the tab
  group to the leader's level; at the first level it cancels), `Esc`
  cancels as before. Right, Left and Backspace are no chord of any
  level, and they page or go back only while the sheet is up, so they
  change no binding. `[editor] which_key_delay_ms` and the `keys` pin
  work as before. The sheet takes one row at the bottom of the tab.
- **The footers are one line from the key tables.** The Git review, the
  DB view and the HTTP Profiles view draw one line from the state's
  help table (most useful key first) with `? keys` at the end (`F1
  keys` where `?` is taken: the review, a DB filter or search), paged
  `... 1/n` when it does not fit; the state text stays (`unified |
  src/a.rs`, the DB's counts). The profile picker and the session
  switcher do the same, and `?` / `F1` there now opens the help over
  them (`Esc` gives them back).
- **The `?` modal's rows are one line each.** A long description is cut
  with `...` (its highlights and its `~related` tag kept); the selected
  row's whole text shows in a detail line at the bottom.

### Added

- **`kludge keys` with no query lists every key** in the reference's
  order (`key  what  (section)`); `--tsv` gives the same rows as
  `keys / what / topic / section` columns, `--json` `{"schema": 1,
  "product": "kludge", "keys": [{keys, what, topic, section}]}` -
  `topic` the reference's section title, `section` `type` for the
  Global keys, else `product`. `--tab` narrows it. The query form is
  unchanged.

## [8.15.0] — 2026-12-09

Upgrading: `./klug update` installs it, then `kludge server restart`:
the wire protocol is 27 (a new control message), so a running 8.14
server refuses the new client until it restarts. No storage change: a
remembered debug set reads unchanged.

### Added

- **A debug set opens on the app's file.** `kludge debug --set <name>
  --app ... --entry api=app.py` (once per app; absolute, or relative to
  the app's root) opens the front app on that file with its colours, so
  `F9` sets a breakpoint at once. A file that is not there is named on
  the status line and the set opens anyway. An `--entry` for an app no
  `--app` names is a usage error (exit 2).
- **"The app ended" reaches the debugger.** `kludge debug --set <name>
  --ended <app> [--reason <text> | --reason -]` tells the running
  session that has the set open that an app ended, with the reason
  (`-` reads it from stdin; one line, at most 300 characters). It never
  starts a server or opens a window: exit 0 delivered, 1 when no running
  session has the set open (or it has no such app), 2 on a usage error.
  The header reads `1 api [ended: <reason>]`, the debug panel and the
  status line give the whole reason, and that app is no longer attached
  again by itself; `<leader> d d` twice attaches it after a new launch.
- **Relaunch and close a set from the launcher.** `kludge debug --set
  <name> --relaunch --app <app>=<root>:<port>:<adapter>... [--entry
  <app>=<file>]...` hands the running session the apps' new runs (a new
  port is fine): `ended` / `failed` cleared, attached as soon as the
  port listens; stdout `debug set <name>: relaunched in session N`.
  `kludge debug --set <name> --close` ends every session holding the
  set, its debuggers disconnected first, and its clients exit; stdout
  `debug set <name>: ended session N`. Both are control calls (never a
  server, session or window): exit 1 when no session holds the set, 2
  on a usage error, 3 when the running server is another version
  (`--ended` too).
- **A closed debug pane can be put back.** `kludge debug --set <name>
  --join` (with the same `--app` / `--entry` words as `--set`, or none)
  attaches this terminal to the session holding the set when no
  terminal has it, its debuggers and breakpoints as they are; when no
  session holds it, it opens the set as `--set` does. A session holding
  it in another terminal is named, exit 1.

### Fixed

- **Kludge no longer holds a program's debug port.** A debug
  connection stayed open after the program ended, after `--ended`, and
  for as long as a detached session lived, so debugpy's adapter kept
  the port (`--listen 127.0.0.1:5678`) and the next run could not
  listen on it. Kludge now disconnects and closes the connection when
  the program's debugger says it ended, on `--ended`, on `--close` and
  when the session ends - a detached session too. (The session manager
  kept the last session alive, and an ended session's socket was never
  shut.) A client leaving while the program runs lets nothing go: the
  session stays attached, as in 8.14, so `kludge --attach <id>` or a new
  pane on the set is attached at once with its breakpoints. (A
  rehearsal build disconnected there, and debugpy's adapter then exits:
  nothing listened, and a client back waited for the rest of the run.)
- **A set name used again with another root opens the new entry.** It
  showed the old root's remembered file, and `F9` there answered
  `breakpoint kept: ... is under no app`; the remembered workspace of
  another root is dropped and the `--entry` file shown.
- **A server of another version is one plain line**, on every entry
  point: `kludge: the running server is 8.14.0 and this is 8.15.0; run:
  kludge server restart` (exit 1; 3 from the control calls), not an
  error report.
- **After a continue the status no longer says `stopped at line N`**:
  the stop's line is cleared and the status reads `dap: running`.

### Changed

- **A debug set never opens on the gray "no buffer open" page.** With
  no file to show it opens on the explorer at the app's root (with the
  keys), the debug panel below in its waiting state, and one line
  naming the keys: `l` / `Enter` or `:e <path>` to open a file, then
  `F9` (`<leader> d b`). The panel's title says where the app is
  (`waiting for api to listen on 127.0.0.1:5678`) instead of flickering
  between `idle` and `attaching...` on each retry.

## [8.14.0] — 2026-12-08

Upgrading: nothing to do; `./klug update` installs it. No protocol or
storage change.

### Added

- **`<leader> w l` lists your workspaces.** The saved workspaces with
  their buffer counts, read from the store each time it opens, so one
  saved or deleted in another terminal shows at once. Type to narrow,
  `Enter` switches (refused while a buffer is unsaved, as `<leader> w N`
  is), `Esc` closes. The one you are in says `(current)`; one another
  terminal has in front says `(session 4)` - switching to it is allowed,
  the text is shared. In a debug set the set's apps come first with
  their state (`1 api [attached]`), then the other workspaces dimmed.
- **`/` filters the Flows block** as it filters the providers: by name,
  collection or flow id (never by a secret value), `Enter` keeps the
  filter, `Esc` clears it, and the head reads `- flows  (2 of 5)  /night`.
  The filter stays through `r` and through changes from another window.
  Before, `/` there did nothing.

### Changed

- **The providers block is drawn like the Flows block.** `+ providers`
  folded, `- providers  (3)` listed, `- providers  (2 of 3)  /add`
  filtered, one `name` row per provider with `saved` beside one that has
  an entry - instead of the `[ ] providers` / `[x]` checkboxes. An empty
  listing reads `(none under <prefix>)` and a failed one `(the listing
  failed: r lists again)` on the head. The keys are the same.
- **The Adapt view's header names the Valkey connection** the hash was
  read over: `Adapt: <name> (<env>)  valkey <connection>  provider_id
  ...`.

### Fixed

- **A debug set's workspaces could be overwritten.** `:wload other`
  inside a set loaded another workspace into the front app, and the next
  save wrote it over that app's row. Inside a set only its apps load now
  (another name is refused and says how to leave the set), and `<leader>
  w n` / `p` cycle the set's apps. Outside a set, `<leader> w n` / `p` /
  `1..9` skip a set app's `<set>/<app>` row, which only works inside its
  set.
- **An Adapt open that lands after you connected elsewhere** is dropped
  with a status line, instead of showing a hash read over the old
  connection under the new one. A picked connection removed from another
  window now says which connection is used instead.
- **A breakpoint reached only one of two debug-set apps that share a
  folder.** Two apps with the same root - one folder run two ways, as
  Issei can hand over (the folder's app and one from a VS Code launch
  config), each its own process and debug port - now both get the
  folder's breakpoints, when set, removed, on attach and on reattach.
  Before, only the last of them did, so a request to the other ran
  through without stopping. A stop still brings forward the workspace of
  the app that stopped, and the two stay two apps and two workspaces. A
  nested app root still wins alone over its parent's. `<leader> d u`'s
  run-to-cursor line goes to the app in front only.
- **The server log's line about a handed store key says what happened.**
  On a store that did not exist yet it read `the handed key does not
  open the store; reading the Keychain`, even where no Keychain was
  asked (a debug build's test key). It now names the case - no store
  there yet, the key does not open it, it could not be checked, it was
  not read - and where the key comes from instead (`the Keychain
  dev.dhishumb.kludge/<account>`, `the Secret Service ...`, `the test
  key`). The key handling itself is unchanged.
- **The README's `kludge --version` examples** show what it prints, the
  wordmark and the version (`:(){:k|:l|:u|:d|:g|:e&};: 8.14.0`), as it
  has since 1.2.0.

## [8.13.0] — 2026-12-07

Upgrading: nothing to do; `./klug update` installs it.

### Performance

Typing in the Editor, measured and cut
(`typing_perf_tests::typing_perf_editor_matrix`, an `#[ignore]`d probe:
generated Rust, Python, TypeScript and Markdown files of 300 to 50,000
lines, typed into mid-file and at the end, with and without git changes
and closed folds, every key timed through the session's whole frame
path; release with debug assertions, M1 Max, no language server unless
said).

- **Each key you type in the Editor now costs about the same in a small
  file and a big one.** A key used to redo work over the whole file: the
  text rebuilt and compared, copied for the next key, measured again for
  folds, the syntax colours worked out again for every row from the edit
  to the bottom of the screen, the brackets rescanned. Now a key's change
  is worked out once, as the rows it touched, and each of those steps
  redoes just those rows - typing inside a line colours that one line
  again and stops as soon as the rest of the file would come out the
  same. Typing letters mid-file, the server's work per key, p50 / p95 in
  ms, before -> after: Rust 300 lines 3.16 / 3.52 -> 1.11 / 1.49; Rust
  11,000 lines 5.42 / 5.73 -> 1.27 / 1.37; Rust 50,000 lines 11.2 /
  12.9 -> 1.88 / 2.05; Python 11,000 5.17 / 5.52 -> 1.13 / 1.34;
  TypeScript 11,000 9.93 / 10.7 -> 1.59 / 1.91 (its grammar was the
  slowest to colour again); Markdown 50,000 9.12 / 9.83 -> 1.30 / 1.55.
  The key itself (before the frame is drawn) went from 1.6 ms to 0.2 ms
  at 11,000 lines and from 7.5 ms to 0.8 ms at 50,000; what is left of
  a key is mostly drawing the frame, the same in a small file. With
  every fold closed, 50,000 lines: 12.0 / 13.7 -> 1.81 / 1.95.
- **Backspace in a big file no longer copies the file one line at a
  time.** Every Backspace in insert mode saves an undo step (as before),
  which copied each line separately; the undo copy is now one block, and
  `u` gives back exactly the same text. Backspace in an 11,000-line
  file, key to frame: 7.3 -> 2.0 ms.
- **Folds no longer slow typing in a big file.** The folds (by indent,
  by Markdown heading, or the language server's) were worked out again
  over the whole file on every key; a key that adds or removes no line
  and changes no indent, heading or fence now keeps them. Markdown,
  50,000 lines: 9.1 -> 1.3 ms a key.
- **Git change marks no longer stall typing every third of a second.**
  While you type, the Editor asks git for the file's changes 300 ms into
  every burst; with a `PATH` set by the profile, starting git copied the
  whole server process first, and every session's next frame waited for
  it. git is now started directly. Typing with Backspace and Enter in a
  50,000-line file with git changes, p95 / max: 18.4 / 22.1 -> 2.95 /
  3.74 ms.
- **The completion list no longer slows every frame while it is up.**
  A language server can answer with thousands of completions, and each
  frame laid all of them out to show eight; it now lays out the eight.
  With the language server running and typing paced like a person
  (Backspace and Enter included), 11,000 lines, p50 / p95: Rust 5.89 /
  9.43 -> 1.64 / 2.03 ms, Python 8.15 / 17.7 -> 4.71 / 6.58,
  TypeScript 12.7 / 23.1 -> 5.36 / 7.08.
- Nothing you see changes: the colours, brackets, folds, git marks, what
  the language server is sent and the undo steps are the same as before
  (tests compare every frame against the old way of working them out).

## [8.12.0] — 2026-12-06

### Performance

Typing, measured and cut (`crates/kludge-core/src/typing_perf_tests.rs`,
`#[ignore]`d probes on the scroll probe's pipe: key -> handle -> poll ->
render -> wire -> the client's blit, 200x50, release with debug
assertions, M1 Max; 100 keys each).

- **Typing in the chat no longer slows down as the conversation grows.**
  Every frame of the chat pane turned the whole transcript into lines
  and word-wrapped all of it (ratatui wraps every row above the scroll
  offset to find it), and a key in the chat input draws a frame: key to
  frame p50 0.71 ms on an empty transcript, 23.3 ms at 200 exchanges,
  228 ms at 2,000 - characters came in bursts. The transcript now keeps
  a revision that moves on every change, each session keeps its own
  layout (the lines and each line's exact wrapped height at its width),
  and a frame hands ratatui only the lines on screen: 0.73 ms at 200
  exchanges, 0.73 ms at 2,000 (maximized 0.94 ms), a 2,000-character
  line typed into 0.69 ms. A token streaming in re-wraps only the entry
  it grew: typing while an answer streams, 1.7 ms at 200 exchanges and
  9.7 ms at 2,000 (each frame still rebuilds every entry's lines to
  compare them). The same frame is drawn on any key while the chat pane
  is shown (an Editor key with the chat open paid it too), and the chat
  lock, which every attached session renders through, is held for
  0.15 ms a frame instead of the whole wrap.
- The chat's scroll height is the wrapped height ratatui draws (it was
  a character count, short of the word-wrapped one, so following the
  newest line could leave its last rows below the pane), and a
  transcript taller than 65,535 rows no longer scrolls to the wrong
  place (the scroll offset was cut to 16 bits).
- **A typed key in a big Editor file hashes the file faster.** Each text
  change hashes every row twice (the folds' line hashes, the syntax
  prefix's), and `[char]`'s `Hash` fed SipHash one 4-byte write per
  character - a fifth of the key's frame in a profile. Rows are hashed
  with FNV-1a now (kludge-buffer `syntax::hash_chars`; compared within
  one process only, never stored). Insert-mode typing on the repo's
  11,034-line file: p50 9.4 -> 6.9 ms, p95 15.5 -> 7.4 ms (handle 4.8 ->
  2.9 ms, render 4.4 -> 3.4 ms); 1,405 lines 5.3 -> 4.8 ms; 155 lines
  2.9 -> 2.7 ms.
- Tests: `typing_perf_tests::{a_key_in_the_chat_input_wraps_no_transcript,
  typing_in_a_long_transcript_stays_cheap}`, `chat::transcript_view::tests`
  (the window draws exactly what the whole paragraph draws, at five
  widths and every seventh offset; only the changed entry is wrapped
  again).

## [8.11.2] — 2026-12-06

### Changed

- **The `?` help lists what you can type first.** A **Type** category follows Here, ahead of every key table: the `F4` palette, the chat input (`i` / `<leader> i`) and `!help`, the workspace search (`<leader> f` / `F3`, `<leader> /`) and `/` in the help itself. Its rows are the shell's own table rows (`global_help::TYPE_ROWS`), so they cannot drift from the keys; `/` finds them (`palette`, `command`). The help still opens on Here. `docs/guides/keys.md` is unchanged: Type repeats rows it already has.

## [8.11.1] — 2026-12-06

Upgrading: nothing to run. No protocol or data change: `./scripts/install.sh --upgrade && kludge server restart`, or `./klug update`, which asks the restart question itself.

### Fixed

- **An upgrade never fails for want of an answer.** With sessions on the running server, `install.sh --upgrade` asked `restart now? [y/N]`; away from a terminal without `--yes` it stopped with exit 1 (`install stopped at step 5 (sessions)`), which `./klug update` counted as a failed install, and a "no" did the same. Now it installs the new binary and leaves the running server as it is, exit 0, with one line: `the running kludge server keeps running on the previous binary: restart owed (<why>)` and the way to pay it, `kludge server restart`. At a terminal by hand it still asks first (`y` restarts as before); `--yes` restarts without asking; a server with no session is restarted without a question, since nothing is lost.
- **Under klug the installer asks nothing.** `./klug update` runs it with `KLUG=1`: a server with sessions is left running (`restart owed (klug asks once at the end of its run)`), and klug's one restart question at the end of the run, `Restart kludge now? [y/N]` with what it costs, runs `kludge server restart` on a yes; away from a terminal it is klug's `needs you: kludge: restart owed` line. One question per update instead of two.
- **No store yet: a server that ran runs again.** With a server running and no store (`KLUDGE_DB_PATH` elsewhere, or still empty), the install stopped the server and started none. It now follows the same rule: restarted on the new binary (`restarted the kludge server on the new binary`), or left running with its restart owed; a restart that could not start the new server says so plainly (`run kludge server start`).
- **No server before, none after.** The safe upgrade starts a server to check the new build (`7. the new server answers and the store is encrypted`); when none ran before the install it is stopped again (`stopped the checked server again: none ran before the install`), and the next `kludge` starts one.
- Only a store from before 7.0 (plaintext), which is converted with the server stopped, still stops the install when the restart is not agreed, with the reason and `--yes` as the way through.
- `scripts/test-upgrade-restart.sh` rehearses all of it in a scratch HOME with a scratch server and a detached session (a debug build, the test key): under klug with and without a terminal, by hand with no terminal, `n`, `y` and `--yes`, a server with no session, no server, and no store; it checks the exit code, whether the server's pid changed, and the lines.

## [8.11.0] — 2026-12-05

### Changed

- **Kludge's data dir is always `~/.klugutils/data/kludge`.** It was used only once it existed, with `~/.kludge` as the fallback, which left machines half in one folder and half in the other. Now nothing looks at `~/.kludge` to decide where the store, the socket and the logs are (`KLUDGE_DB_PATH` and `XDG_RUNTIME_DIR` still come first); a machine whose `~/.kludge` was never moved starts on the new, empty folder, and the terminal that starts the server (and the server log) says once `kludge: your files are still in ~/.kludge; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.`.
- **`install.sh --migrate` has ended.** It refuses at once, changing nothing, and says `kludge: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.` Every other mode refuses the same way, changing nothing, while `~/.kludge` is a real folder and `~/.klugutils/data/kludge` is missing (`KLUDGE_DB_PATH` unset): that folder was never moved, and this build would not read it. `scripts/test-migrate.sh` checks the refusals in a scratch HOME in seconds, with no build.

## [8.10.2] — 2026-11-27

### Fixed

- **Linux: a display that never answers no longer hangs the server.** The server held its clipboard (8.10.0) after binding its socket and before its accept loop, and the X connection behind it waits for ever on a display that takes the connection and never answers (an X server stopped or hung, a forwarded display whose far end is gone): the socket was bound, nobody answered on it, and `kludge server start`, `kludge` and every client after them hung. The clipboard is now held from a thread of its own (`kludge-clipboard`), so the server serves whatever the display does; `--standalone` the same. `scripts/display-frozen.sh` (Linux, in a container) proves it on an Xvfb stopped with SIGSTOP: `server start` returns, `server status` answers, SIGTERM ends the server.

## [8.10.1] — 2026-11-25

Upgrading: nothing to run (`./scripts/install.sh --upgrade && kludge server restart`). macOS behaves as before.

### Fixed

- **Linux: kludge never raises the keyring's unlock dialog by itself.** A locked login keyring made the Secret Service show its unlock dialog (gcr-prompter), which grabs the whole keyboard and pointer. The server and headless calls (Pluck) still made the request, so a dialog came up that nobody was there to answer, and each timed-out request left a thread waiting on it (2026-11-25). Now every Secret Service request first reads the default collection's `Locked` property, which never prompts. While the keyring is locked, or there is no default keyring, nothing is asked: the call fails at once with `kludge: the store key is in the Secret Service, which is unavailable here (the login keyring is locked; unlock it, or run in a terminal: kludge db unlock); the store stays closed` (or `there is no default keyring; to make one run in a terminal: kludge db unlock`). `kludge db unlock` run at a terminal is the one call that may ask. After one request that fails or runs out of time, the process asks nothing more and repeats that line. With no Secret Service at all, the line is the same as before.
- `kludge db unlock --no-migrate` reads the key once instead of twice (each read could raise the dialog).
- The server's accept loop no longer spins when `accept` keeps failing (for example, out of file descriptors). It waits longer after each failure in a row, 10 ms doubling to 1 s, and logs at most one line a minute with a count of the failures it left out.
- `scripts/keyring-locked.sh` (Linux) proves this on a D-Bus bus, gnome-keyring and Xvfb of its own. With no default keyring, and with a locked one (headless and at a terminal), calls refuse in milliseconds and no dialog appears, while the server stays up. `db unlock` at a terminal raises the dialog, and the password typed into it unlocks the keyring. An unlocked keyring and no Secret Service behave as before.

## [8.10.0] — 2026-11-24

Upgrading: no protocol or data format change on macOS, where nothing behaves differently: `./scripts/install.sh --upgrade && kludge server restart`. On Linux this is the first release that opens its store: the key lives in the Secret Service. A Linux box on a release before 7.0 (such as 5.5.0, whose store is plain SQLite with no key anywhere) upgrades with `./scripts/install.sh --upgrade` or `--migrate` (what `klug migrate` runs), which takes the safe upgrade's first-upgrade path. Plan: klugutils `docs/plans/linux-wave-1.md`, Design 1 and 2.

### Added

- **Linux: the store key lives in the Secret Service** (gnome-keyring, KeePassXC, ...), under the Keychain item's names: service `dev.dhishumb.kludge`, account `db-key` (a scratch or overridden data dir: `db-key-<hash>`, as on macOS). It is minted for a missing or plaintext store, written, read back, and never written over a key that opens the store. The recovery key (`db-key.age`) works as on macOS. It uses `keyring` 3 over D-Bus, as Ply and Yoink do; building needs `pkg-config` and the D-Bus headers.
- **No Secret Service is one line**: `kludge: no Secret Service (start gnome-keyring); the store stays closed`, exit 1. No key file is written, no store is created, and the store never opens without its key. Other Secret Service failures read `kludge: the store key is in the Secret Service, which is unavailable here (<why>); the store stays closed`. The missing / wrong key lines name `this machine's Secret Service` (`... has no key for it (account <a>)`, `... key does not open the store (account <a>)`).
- **A locked keyring never blocks the server.** The server and headless callers (Pluck) give a Secret Service call 5 s and refuse with the existing `this build cannot read the store key without a prompt (account <a>); run in a terminal: kludge db unlock`. A terminal caller waits up to 120 s, so you can answer the keyring's unlock prompt.
- **`install.sh` on Linux.** A fresh install writes the store key into the Secret Service first (`kludge db unlock --no-migrate`, read back). With no Secret Service it stops and installs nothing. An upgrade takes the macOS safe upgrade's steps, and code signing is skipped with one line. For a pre-7.0 plaintext store (5.5.0) those steps are: a dry run on a copy, the key minted into the Secret Service and read back, an encrypted backup `kludge.db.pre-8.10.0`, the plaintext kept as `kludge.db.rollback-6x` while the store is encrypted, the server started and checked, then the rollback copy dropped. On any failure the plaintext and the old binary go back. An encrypted store whose key the Secret Service does not hold stops at step 3 with nothing changed.
- `kludge db unlock --no-migrate` with no store yet mints the key for the store the first start creates and creates no file: `unlocked: the key is ready for the new store (account <a>)`.
- `scripts/secret-service-proof.sh` (Linux) proves all of this in a scratch HOME on a D-Bus session bus and a gnome-keyring of its own: the round trip, both kinds of no Secret Service, `--upgrade` and `--migrate` over a 5.5.0 store (a row left only in its write-ahead log included), a failed first upgrade undone byte for byte, and an unopenable store left alone.

### Fixed

- **Linux: a copy outlives its key.** On X11 a copy lives only while some process serves it. Every copy site dropped its clipboard handle at once, and with no clipboard manager (bare dwm) the copy vanished. The server, and a `--standalone` process, now hold one handle for their whole life.
- `install.sh --migrate` no longer refuses a plaintext store because of its key's account. The store has no key yet: it is minted after the move, under the new folder's account.
- Tests that failed on Linux: the thread audit (Linux cuts thread names to 15 bytes), the key handoff's closed-fd check (fd numbers are reused at once under parallel tests), Git bisect on git 2.56 (`<sha> is the first 'bad' commit`), a Git amend test in a HOME with no git identity, and an HTTP test that raced the tab's first tree load.

## [8.9.0] — 2026-11-24

Upgrading: protocol 26 (`kludge http flows adopt` goes through the server), so restart the server after the install, as `./scripts/install.sh --upgrade && kludge server restart` does. No data format change: flows are the same `http/entries` rows as before. Plan `docs/plans/kludge-flows-section.md`; Pluck 3.37.0 reads the new verbs.

### Added

- **Flows have their own section**, like Providers. The HTTP sidebar has a Flows block between the providers and the tree: `- flows (3)`, then a row per flow of every collection (`name  collection`). `k` on the tree's first row goes up into it, and on up to the providers. `Enter` on a flow opens the request it fills with the flow applied (FLOWID as a request var, its body, its headers; the tab is marked modified, nothing is saved); a flow that fills both executeflow and previewWorkflow asks which first. `d` deletes a flow (`y` asks).
- **Opening executeflow or previewWorkflow from the tree asks which flow.** When the request has flows, a picker opens at once: `As saved`, then each flow. `Enter` puts the flow into the tab, `Esc` keeps the request as saved. `n` on an open request is as before.
- **`kludge http flows`**: `flows [filter] --json` lists every collection's flows as `[{name, collection, flowid, targets, saved_at}]` (`targets` are the requests a flow fills); `flows show <collection> <name> [--reveal]` gives one whole, with `flowid` and `targets`; `flows targets <collection> <name> --json` gives `[{path, name, method, url}]`; `flows delete <collection> <name>` removes one (`{collection, flow, deleted}`). `http entries` stays for older callers. Shell completion knows the new words.
- **`kludge http flows adopt [--dry-run]`** moves flows that were saved as requests (a URL with the id typed in, `executeFlow/abc123`, in a collection that also has the `executeFlow/{{FLOWID}}` request) into Flows. It takes a store backup first (`kludge.db.pre-flows-<time>`, the same backup `kludge db backup` makes; no older backup is removed), saves each as a flow named after the id (FLOWID = the id, the request's body and headers, never `Authorization` / `Cookie` / `Host` / `Content-Length`), reads it back and compares, and only then deletes the request. A request whose id is already a flow with another body is skipped and named. A second run moves nothing and takes no backup. `--dry-run` lists what would move and changes nothing. The Flows block offers the same with `a` (`3 flows saved as requests: a moves them into Flows`), running on a worker.

### Changed

- **A curl of a flow endpoint is always a flow, never a request.** A URL ending `executeFlow/<id>` or `previewWorkflow/<id>` is saved as a flow of the collection that has that request: the one you asked for when it has one, else the only one that does; with several and none of them asked, nothing is saved and the message names them (`... 2 collections have a executeFlow request: cfaas, other - pick one with --collection`). This holds for `kludge http import --curl`, `kludge http import <file>` (the summary reads `imported flow <name> into <collection> (curl)`), the HTTP tab's curl form and a curl that matches the template only loosely (another host typed out, another method). `--name` still asks for a request.
- After a curl import of a flow in the HTTP tab, the Flows block selects the new flow instead of the tree selecting its request; the status reads `flow <name> saved to Flows of <collection> - Enter there opens it (...)`.
- The providers block's `j` past its last row now goes into the Flows block, not the tree.

## [8.8.0] — 2026-11-20

Upgrading: no protocol or data format change. Kludge now reads its data dir through klugutils' shared `klug-paths`: `~/.klugutils/data/kludge` once that folder exists, else `~/.kludge` as before, so `./scripts/install.sh --upgrade && kludge server restart` changes nothing on a Mac that has not migrated. `klug migrate` moves it with `./scripts/install.sh --migrate`.

### Added

- **`scripts/install.sh --migrate`** moves the data dir from `~/.kludge` to `~/.klugutils/data/kludge` (`$KLUG_HOME/data/kludge`); `klug migrate` runs it in place of `--upgrade`, once per Mac. It builds first, refuses a store whose Keychain account is hashed (it would not open after the move), stops the server, renames the folder in one step (`models/` goes with it, nothing is copied), installs as `--upgrade` does (the dry run, the key prompt, the backup, the restart), then checks that the store opens from the new folder, the socket answers, and the embedder still finds its model. On any failure it stops the new server, renames the folder back (and the model path), puts the previous binary back, starts the old server and exits 1. Run again after a success, or when only the new folder exists, it is `--upgrade`.
- **The model path follows the folder.** When the server starts on a store in one of the two folders, a `[router.embeddings.bundled] model_dir` or `[router.local] path` under the other one that no longer exists is rewritten to the same path in this one, in `config` and every `profile:<name>` overlay. The rest of the document is untouched, the old text stays in its history, and the server log says what moved: `config: config: moved with the data dir: router.embeddings.bundled.model_dir: ~/.kludge/models -> ~/.klugutils/data/kludge/models`. It works in both directions, which is how a failed migrate puts the path back.
- **`install.sh` signs with `SIGN_IDENTITY`**: by default `klugutils-codesign` when that identity exists (made by `klug identity create`), else `kludge-codesign` as before. `KLUDGE_CODESIGN_CERT` still wins.
- **`KLUG_SCRATCH=1`** makes a scratch install for tests: an ad-hoc signature, no certificate created or used, `HOME` and `PREFIX` from the environment. It refuses to run when `HOME` is your real home.
- `scripts/test-migrate.sh` runs `--migrate` in a scratch HOME on debug builds and the test key (no Keychain, no real folder): the old folder made by the previous build with a collection, a fake `models/` and a `model_dir` into it; an injected failure after the rename and after the install (`KLUG_MIGRATE_FAIL_AFTER=rename|install`) each put everything back; then the migrate itself, and a second run that changes nothing.

### Changed

- Every path that was built from `~/.kludge` comes from the data dir: the store, the socket (`run/`, unless `XDG_RUNTIME_DIR` is set), `server.log`, `dap.log`, `draft.log`, `install.json`, `slm/`, `models/` (the bundled embedder's default `model_dir`), and the debugger's `dap/` (debugpy's venv, vscode-js-debug). The debugpy venv is also still found at `~/.kludge/dap/python`, where the install hint puts it. `$KLUDGE_DB_PATH`, `$KLUDGE_MODELS_DIR`, `$KLUDGE_SLM_DIR` and `$XDG_RUNTIME_DIR` still win.
- **The Keychain account** is `db-key` for the real data dir, old or new, under the password database's home, and never while `$KLUDGE_DB_PATH` or `$KLUG_HOME` is set. Any other folder keeps its hashed account, unchanged (`db-key-<12 hex of sha256(the folder)>`). One rule for every product, in `klug-paths`.
- The test key never opens a store in your real data dir, old or new, even when `$KLUDGE_DB_PATH` gives it a hashed account.
- **The recovery recipient** is `$DHISHUMB_RECOVERY_PUB`, then `~/.klugutils/recovery.pub` when it exists, then `~/.config/dhishumb/recovery.pub`.

### Fixed

- A failed `install.sh --upgrade` put the previous binary back by copying it over the installed one in place. macOS then killed it on its first run ("Killed: 9", a stale code signature), so "the previous server is running" never came true. It is now copied beside the installed one and renamed over it.

## [8.7.0] — 2026-11-20

Upgrading: no protocol or data change. Kludge is now built and released from the klugutils monorepo (`products/kludge`, tag `kludge-v8.7.0`); until `klug migrate` exists, install with `./scripts/install.sh --upgrade` from `products/kludge` and `kludge server restart`.

### Changed

- **The help comes from one source.** Every pane's keys are written once, in one table per pane or state, and everything that shows keys is made from those tables: the `?` modal (its Here section included), the which-key sheet, `kludge keys`, the chat's help answers and [`docs/guides/keys.md`](docs/guides/keys.md). Before, a key was written in up to nine places that disagreed with each other. `docs/guides/keys.md` is now generated from the code and is the one place to look up a key: every tab, the global keys, the chat commands, the search modal and the inline terminal.
- **Every key error the help audit found is fixed:** about 90 wrong keys, 50 stale ones, 100 that were missing and 30 places where two help texts disagreed, across all the tabs, the chat and the CLI. Where the help described something the code doesn't do, it now says what the code does.
- **The guides are walkthroughs.** Each guide in `docs/guides/` walks through tasks ("Resolve a merge conflict", "Debug: your first session", "Import a curl as a flow"), links to its tab's section of `keys.md` for the keys, and carries no key tables of its own.
- **The README is an overview:** what kludge is, how to install and upgrade, a short tour and links to the guides. Its key and CLI sections are gone.
- **`kludge --help` lists every verb** of every area.
- **`!help` and the command palette come from one command table**, so they list the same chat commands in the same words.
- The Cloud tab is described with all five of its views (Lambda included) wherever the help lists them.
- The default `keymaps` document says what `terminal.cycle` does: it shows the inline terminal and gives it the keys, and `Esc` hides it again.
- The default `config` document's `[routes]` comment says how rules match and in what order. A key is `kind:value` conditions, all of which must hold, and any other kind never matches, so the old advice to prefix keys with `00-` / `10-` made rules that never fire. To try a narrower rule first, start its key with the condition that sorts first. A config document you have saved keeps its own text.

### Removed

- `docs/guides/keybindings.md` (replaced by the generated `docs/guides/keys.md`), `docs/guides/env.md` (see `docs/guides/profiles.md`) and `docs/USER_GUIDE.md` (see the README and the guides).

### Measured

The help search on the shipped data, with the bundled BGE small model:

| | 8.6.1 | now |
| --- | --- | --- |
| Help recall, dev set | 95.2% (338/355) | 94.4% (335/355) |
| Help recall, dev guide questions | 89.7% (139/155) | 87.7% (136/155) |
| Help recall, held-out eval set | 81.5% (44/54) | 83.3% (45/54) |
| `kludge keys`, top-1 / top-3 / top-5 of 54 | 22 / 40 / 40 | 27 / 41 / 42 |

## [8.6.1] — 2026-11-20

Upgrading: no protocol or data change; `git checkout v8.6.1 && ./scripts/install.sh --upgrade && kludge server restart`.

### Fixed

- No Cargo warnings on Rust 1.100, which adds manifest lints that are on by default:
  - The workspace's unused `repository` field is removed.
  - Unused dependencies are removed: `dirs` (kludge-config), `serde` (kludge-oauth), `shell-words` (kludge-tab-explorer), `thiserror` (aalpaca-sample).
  - sqlite-vec keeps `libsqlite3-sys`, because its build script reads `DEP_SQLITE3_INCLUDE` from it, and now names it in `lib.rs` so the lint sees it used.
  - No behaviour change.
- The guard that keeps every cargo test binary off the real Keychain (and off `~/.config/dhishumb/recovery.pub`) recognises Rust 1.100's new test-binary place, `target/<profile>/build/<pkg>/<hash>/out/`, as well as `target/<profile>/deps/`. On 1.100 it had stopped recognising test binaries: `a_test_binary_never_reaches_the_keychain` caught it. No test reached the Keychain, because test binaries install no Keychain provider. The new test `both_cargo_layouts_are_test_binaries_and_a_final_binary_is_not` checks both places.

## [8.6.0] — 2026-11-18

Upgrading: no protocol or data change; `git checkout v8.6.0 && ./scripts/install.sh --upgrade && kludge server restart`.

### Added

- **The HTTP tab imports a curl as a flow, as Pluck does.** `I` (URL bar, request pane, response pane) opens a curl import form over the clipboard's curl; in the Collections sidebar `I` is now a picker of `1 curl from the clipboard` (preselected when the clipboard holds one) and `2 file or folder`, so the curl import is visible there again, and a file holding a curl given to the path form opens the same form. The form shows the curl's short form in its title (`import curl: POST localhost:8002/api/v1/executeFlow/...`), a collection (the first, in tree order, the curl is a flow of under the tab's HTTP profile; else the open request's or the cursor's; else `curl`; `t` / Left / Right picks another), a name and a replace toggle, and under it the verdict: `flow of cfaas/executeflow - FLOWID=...; 2 headers, body`, `new request in cfaas`, or `new request in cfaas - nearest cfaas/executeflow: segment 3: executeFlow is not executeFlo`. The name starts as the FLOWID (the first captured value) for a flow and `METHOD /path` for a request, and follows the verdict until you type. Enter saves the flow (its vars, its body, its headers - never `Authorization`, which the request's auth sends) and selects the request: `flow <name> saved to cfaas/executeflow - n on the request runs it (body; left out Authorization: the request's auth sends the token)`; or adds the new request and opens it. A taken name keeps the form open (`entry <name> exists in cfaas - another name, or turn on replace`). Run a flow with `n` on the request: Enter sends once with it, `o` fills the tab so a header or the body can be edited before `s`.
- `kludge http import <file>` of a curl file still adds a request to `curl`, and now says how to save it as a flow instead: `to save it as a flow of a collection: kludge http import --curl - --collection <name> < <file>`.

### Changed

- Pasting a curl into the URL field is now the only way to overwrite the open request with a curl (`I` imports instead; nothing is saved by the paste).

## [8.5.0] — 2026-11-17

Upgrading: `git fetch --tags && git checkout v8.5.0 && ./scripts/install.sh --upgrade && kludge server restart` - nothing else (no protocol or data change).

### Changed

- **A curl from another environment still imports as a flow.** A saved request URL that starts with `{{VAR}}` (`{{CFAAS_HOST}}//api/v1/executeFlow/{{FLOW_ID}}`) now takes the curl's host and any leading path segments whether or not the profile resolves the variable, so a curl copied from `localhost:8002` and one from the dev host both become entries of that request (they were new requests whenever the profile set the host to a third one). A URL with its host typed out still has to match the curl's. When two requests match equally, the one whose resolved host is the curl's wins; only a tie that leaves stays exit 1.

### Added

- When a curl matches no request but one nearly does, the import says why: `--json` carries `near: {path, why}` (`null` with a match or nothing close), stderr `http import: not an entry - nearest <path>: <why>`, and `--entry`'s refusal ends `(nearest <path>: <why>)`. Reasons: `segment 3: runFlwo is not runFlow`, `host dev.test is not localhost:8002`, `origin https://h is not http://h`, `4 segments, the curl has 6`, `query <name>: the curl has none` / `the curl's value differs` - the saved request's side first, never a value. Close means a segment agrees and every differing segment is within two letters (any case), so another endpoint is never offered.

## [8.4.0] — 2026-11-16

Upgrading: `git fetch --tags && git checkout v8.4.0 && ./scripts/install.sh --upgrade && kludge server restart` - nothing else (no data change). The client/server protocol is now 25, so restart the server (the install does).

### Added

- **`kludge http providers save <name> -`** saves an edited provider body as that provider's entry (Pluck 3.31's Ctrl+s in its Edit and send form). The body comes from stdin only, never argv; it is stored exactly as the tab's `s` stores it - `{{KEY}}` placeholders as typed, the entry's `security_context` header kept (a new entry has none), one trailing newline dropped. The name must be a provider `kl http providers` lists or one with an entry already (exit 1 `provider <name>: not a provider`); an empty body or a terminal stdin is exit 2. Output `provider <name>: entry saved (N bytes)` / `entry replaced`, `--json` `{name, saved: true, replaced, bytes}`; the body is never printed or logged. With a server running the save goes through it (`HttpProviderSave`), and every open HTTP tab shows the `[x]` on its next frame - no `r`. An entry saved with `s` in one session now shows in the others the same way.

## [8.3.1] — 2026-11-13

Upgrading: `git fetch --tags && git checkout v8.3.1 && ./scripts/install.sh --upgrade && kludge server restart` - nothing else (no protocol or data change).

### Fixed

- `kludge http import --curl` reads the curl Bruno, Postman and Insomnia copy: `--url <URL>` and `--url=<URL>` (it answered "not a curl command kludge reads (it needs a URL)"), `--name=value` for any long flag, combined short flags (`-sSL`), an attached value (`-XPOST`), `--url-query`, `-b` / `--cookie`, `-I` / `--head`, and the no-value flags (`--globoff`, `--http1.1`, ...) that used to swallow the URL after them.

### Changed

- A curl import never keeps a credential: `Authorization` / `Proxy-Authorization` headers (any case), `-u`, `--oauth2-bearer`, `-U` and a URL's `user:pass@` are left out of the request or entry - dry run included - and named in `dropped` (`["Authorization"]`) and on stderr (`http import: left out Authorization (your presets and profiles supply credentials)`). Your token presets supply them. A curl file imported with `kludge http import <file>` or `I` follows the same rule; `auth` in the dry run is now `null`.

## [8.3.0] — 2026-11-13

Upgrading: `git fetch --tags && git checkout v8.3.0 && ./scripts/install.sh --upgrade && kludge server restart` - nothing else. The code index converts itself on the first start (`INDEX_VERSION` 9: files now kept out lose their chunks, every other file is read once, nothing else is embedded). The client/server protocol is now 24, so restart the server (the install does).

The code index follows the repos you edit: opening a file from a repo in the Editor - `<leader> e`, `:e`, a workspace - indexes it; one queue runs one index at a time, the repo just opened first; only changed files are re-embedded, identical bytes never; lock files, bundles, vendored code, virtualenvs, caches and generated files stay out; a pull made while the server was stopped is caught at the next start. The search modal shows its keys (`F6` folder, `F7` filter, `F1` help).

### Fixed

- **Opening a project in the Editor indexes it, by every path.** Only a
  file opened under a new root (`open_path`'s workspace switch) asked
  for an index; the first file of a session with no root yet - the
  explorer sidebar's `l` / `Enter`, `:e`, `gf`: `kl e` in a repo, then
  `<leader> e` and a file - adopted the root and indexed nothing, and so
  did `:wload` / the workspace picker, a restored project and a debug
  set's apps. So code search (Vector / RAG / Ask, `kludge kg search`)
  knew only the few repos reached the one way that worked. Now every
  change of the Editor's project root goes through one check
  (`take_pending_action` -> `note_root_change`): a root that is a project
  (a `.git` / `.kludge` / `.hg` / `.svn` root - re-detected on the root
  itself, so a restored root needs no reason; never a fallback such as
  `~` or `/etc`) is queued once per change, and a debug set queues every
  app's project. `[coder] auto_index = false` and an edit session still
  index nothing; the shell's per-root dedupe and the index's mtime skip
  keep a repeat cheap.

### Changed

- **One index queue, one run at a time.** Every index run - an Editor
  opening a project, `!index`, the search modal's `i`, `kludge kg index`
  through the server, the upgrade pass and git watch, a save watcher's
  batch - goes into one server-wide queue drained by one `kludge-index`
  worker at `UTILITY`. Moving through five repos used to start five runs
  at once against one embedder. The repo just opened in the Editor goes
  to the front; the rest are first in, first out; a root already queued
  is never queued twice, and a root running when a change arrives is
  queued once more. Opening the editor many times in one repo still
  costs one pass. The status row shows `index: api (2 queued)`.
- **File watchers only for repos open in a session.** A repo's watcher
  starts when some session's Editor works in it and stops when the last
  such session leaves or switches project; it used to live for the
  server's lifetime, one per repo ever opened.
- **A save queues its changed paths, not the repo.** A watcher batch
  keeps only the paths a run reads (not `.git/`, ignored, excluded or
  secret files); a rebuild under `target/` or `build/` no longer walks
  the repo. A batch also fires after at most 2 s, so a file written
  without pause can no longer hold back the saves beside it. (The run is
  still the root's pass, which re-cuts only changed files: kludge-kg has
  no path-level run yet.)
- **A pull made while the server was stopped is indexed at the next
  start.** Each run of a git root records the commit it indexed; the
  first check after a start re-indexes a root whose HEAD moved (changed
  files only). Roots indexed by an older build are recorded, not
  re-indexed.

Measured (`probe_index_queue`, release; one shared model modelled as a
mutex around ~1 ms of work per embed, `HashEmbedder` for the big repo):

| What | Before | After |
| --- | --- | --- |
| 5 small repos opened (80 embeds each): last opened ready | 258 ms | 88 ms |
| Same: all five done | 260 ms | 461 ms (walks and writes no longer overlap) |
| Same: peak embeds in flight | 5 | 1 |
| 3,000-file repo, 10 saved sources | full pass, 55 ms | filter 272 us + the same pass, 50 ms |
| 3,000-file repo, 10 files written under `build/` | full pass, 24 ms | filter 40 us, no run |
| 3,000-file repo, a pass with nothing changed (what a path-level run would save per batch) | 21 ms | 21 ms |

- **The code index does only the necessary work.** Each file's meta
  keeps the sha256 of the bytes it was cut from: a file whose mtime
  moved and whose content did not (a branch switched and back, a
  rebase, a `touch`, a `git stash pop`) is not re-cut or re-embedded.
  A binary or generated file is not read again while its mtime holds.
- **Repo noise stays out of the index.** A built-in list
  (`kludge_config::INDEX_DEFAULT_EXCLUDES`) is applied before
  `[coder.index] exclude`: lock files (`*.lock`, `package-lock.json`,
  `pnpm-lock.yaml`, `go.sum`...), `*.min.js` / `*.min.css` /
  `*.bundle.js` / `*.chunk.js` / `*.map`, `vendor/` / `third_party/`,
  `.venv/` / `venv/` / `.tox/` / `.nox/` and the Python caches,
  `coverage/` / `htmlcov/` / `.nyc_output/`, `.next/` / `.nuxt/` /
  `.svelte-kit/` / `.parcel-cache/` / `.turbo/`, `__snapshots__/`,
  `.idea/` / `.vscode/`, `.terraform/`, `.gradle/`. A text file with a
  line over 2,000 characters, or (1 KB and up) lines over 300 on
  average, is skipped as generated (markdown / rst / txt never are).
  Excluded directories are pruned in the walk, never descended (`.git/`
  and `[coder.index] exclude` were walked file by file before).
  `[coder.index] exclude` is gitignore syntax now, like `[search]
  exclude`; a `!pattern` there, in `[search] exclude` or in a repo's
  `.kludge/search-ignore` re-includes a default (`!vendor/`).
- **Index runs say what they kept out.** `kludge kg index` adds a
  `kept out:` line, `--json` a `skipped` object (`excluded_dirs`,
  `excluded_files`, `too_large`, `binary`, `secret`, `generated`) and
  `files_walked` / `files_same_content`; the chat's index lines and the
  server log's upgrade lines end with ` | kept out: ...`.

- **The search modal says how to search another folder.** Files, Text
  and Ask now hint their keys on the footer's right, as RAG and Vector
  do, and every mode's footer names `F1 help` third: Files `F6 folder |
  F7 filter | F1 help | Tab mode | Enter open | Esc close`, Text the
  same with `F2 replace` after `F1 help`, Ask `Enter ask | F2 to chat |
  F1 help | F6 folder | Tab mode | Esc close` (`F2 to chat` once an
  answer is done), Vector `Tab mode | Up / Down select | F1 help | ...`,
  RAG `Down / Up rows | F2 to chat | F1 help | ...`. A tight line drops
  hints from the right and keeps the count / backend / time, down to
  the first three. Over an empty query Files and Text show a short dim
  block at the top of the results - `type to search  (F1 help)`,
  `narrow: in:src/  t:py  g:*.rs  !g:*_test.py`, `F6 another folder  F7
  filter form` - with the file list below it in Files; the first key
  typed takes it away.
- **`F1` in the search modal opens help on that mode's keys.** The `?`
  modal opens over the search on "Workspace search - Files / Text /
  Vector / RAG / Ask" (`?` itself is query text there); `Esc` gives the
  search back as it was. Files, Text and Ask gained their sections; the
  footer hints and the sections come from one table per mode.

## [8.2.1] — 2026-11-12

Upgrading: `git fetch --tags && git checkout v8.2.1 && ./scripts/install.sh --upgrade && kludge server restart` - nothing else (no data change; protocol 23). From 8.1.x this includes all of 8.2.0, whose index conversion runs by itself.

### Performance

- **Language servers run at the macOS `UTILITY` QoS class.** A server
  is spawned as `/usr/sbin/taskpolicy -c utility <server> <args>`
  (resolved on `PATH` first, so a missing one still reads
  `<server> not on PATH`); `taskpolicy` execs it in place (same pid,
  same stdio) and what it starts - rust-analyzer's `cargo check`,
  pyright's workers - inherits the class, so it no longer competes with
  the frame path. With 10 busy default-class processes the Editor's
  key-to-frame p95 was ~88 ms; with the same load at `UTILITY`, ~5 ms.
  The price: diagnostics come slower while the machine is busy. Only
  language servers - DAP adapters, the shell, `!` commands and ACP
  agents keep the default class. `KLUDGE_QOS=off` turns it off; other
  platforms are unchanged (`kludge-lsp` `spawn_qos.rs`).

### Fixed

- **Tests no longer write the real `~/.kludge/dap.log`.** Every App and
  editor test built a `DapManager` on the default `debug` document,
  whose trace defaulted to `~/.kludge/dap.log`, so `cargo test` added
  `kludge-dap manager init` lines to it. A document with no
  `trace_path` now traces to the path the binary's `main` installs
  (`kludge_dap::set_default_trace_path`, still `~/.kludge/dap.log`); a
  test binary installs none and keeps the trace in memory (guard:
  `kludge-dap` `default_trace_tests`).
- `kludge-tab-cloud` `exports_and_overwrite_confirm` matched the confirm's
  text across the box's wrap of a temp path holding the pid; with six-digit
  pids the wrap fell inside `config.json`. It matches the part after the
  path now.

## [8.2.0] — 2026-11-12

Upgrading: `git fetch --tags && git checkout v8.2.0 && ./scripts/install.sh --upgrade && kludge server restart` - nothing else. The code index converts itself (`INDEX_VERSION` 8: on the first start each indexed root is re-run once in the background, a sweep only - nothing re-cut or re-embedded; the status row says `index: upgrading to ...`). The profile var's new `placeholder` field is a serde default (an older row loads and saves unchanged; existing profiles are not back-filled). The protocol stays 23.

Editor scrolling, measured and cut (see Performance); `<leader> <leader> q` quits from anywhere; a new profile key reaches every profile empty; `kludge http export --format hurl`; an index run cut short is finished by the next start.

### Added

- **`kludge http export <collection> --format hurl`**: the collection as a
  [hurl](https://hurl.dev) file, written from the same no-secret copy as
  the Postman and curl exports (a preset `P` as `Bearer {{P_TOKEN}}`, a
  literal credential as `{{KLUDGE_TOKEN}}` / `{{KLUDGE_PASSWORD}}` / ...,
  a secret header / query / JSON field as `{{NAME}}`; every left-out name
  in `secrets_omitted`; no `{{kludge_token}}`-style variable). The head
  names how to run it (`# Variables: hurl --variable BASE=... --secret
  JWT_TOKEN=... file.hurl`); each request is followed by one block per
  entry that applies, its vars in that block's `[Options]` as
  `variable:` lines - renamed `<VAR>_<entry>` (`{{FLOW_ID_nightly}}`),
  because hurl keeps an `[Options]` variable for every later request of
  the file. Bodies, form / multipart / GraphQL, Basic auth, checks and
  captures as `kl http hurl` writes them (`kl http hurl` itself is
  unchanged). Same flags, exits, stderr line and `--json` shape as the
  other formats (`format: "hurl"`); `--format` completes `hurl`.

- **`<leader> <leader> q` quits, from every tab** - an editor buffer
  included, where a bare `q` is vim's and quitting meant going to another
  tab first. The same confirm as `q` (`y` / `q` ends the session, `Esc`
  stays; `--standalone` quits; `[ui] confirm_quit = false` quits at once);
  the tab group's which-key sheet lists `q  quit`. In an edit session
  (`kludge <file>`, kludge as `$EDITOR`) it is `:qa`: refused while a
  buffer is unsaved (the editor's status line says how many), else every
  buffer closes and the session ends with 0. `GlobalChord::Quit` ->
  `TabAction::RequestQuit` (the editor's delegation), keymap action
  `quit` as before.
- **The quit confirm names unsaved editor buffers**, for `q` and the
  chord: `end this session? 2 unsaved buffers (main.rs, lib.rs) - y / q
  to end it, Esc or any other key to stay` (three names, then `+N
  more`). What quitting does is unchanged: nothing is saved; under the
  server a file's unsaved text stays in its shared document store (the
  next open of the path, in any session, finds it, still unsaved) until
  the server stops; a scratch buffer's text, and everything with
  `--standalone`, is gone.
- **A key created in one profile is created in every profile.** Adding a
  key to a profile's `[http]` or `[env]` part - the profile grid in
  Settings or the HTTP sidebar (`a`, a paste, `I`, raw mode, then `w`),
  `kludge profile set` on a new key, `kludge profile import` - adds it to
  the same part of every other profile that lacks it, empty, with the
  same secret flag (`EnvStore::save_edit`, the one place both the grids
  and the CLI / server go through). `shared` is left out both ways.
  Deleting or renaming a key stays in its profile. The grid's status
  line names where it went; `kludge profile set` adds one stderr line,
  `also added KEY (empty) to local, qa, prod` (stdout and the JSON
  unchanged).
- **Such a copy is a placeholder, and means nothing until filled**: drawn
  `(unset)`, dimmed, in the grid; no `{{KEY}}` value (the `shared`
  profile's or a collection var still answers - in the tab and in `kludge
  http`), no unset of an inherited variable for what the session spawns
  (`EnvVar::is_unset`, the rule the empty seeded cloud keys already
  followed), ignored by the cloud credentials. Any edit of the value -
  even one leaving it empty - makes it an ordinary var with today's
  meaning (an empty value substitutes `""` / unsets). `kludge profile
  show --json` adds `"placeholder": true` to its row only; `kludge
  profile export`, the grid's `E` and `Y` write it as `# KEY=` (read back:
  no key, the same meaning), raw mode as `KEY=` (kept a placeholder while
  the line stays empty); a config bundle keeps the flag, and a bundle's
  placeholder never replaces a local value; an HTTP environment import
  fills one.

### Fixed

- **The code index recovers from a run cut short.** A server stop,
  crash or upgrade restart mid-root (the server does not wait for index
  threads) used to leave the root part old, part new with nothing
  flagging it; a never-indexed root's first run left chunks Vector mode
  returned, and nothing re-queued it; a file that shrank before the
  redo kept orphan chunks forever. Now:
  - every run writes a marker (`kg/meta` `indexing:<root>`, beside
    `index_version:<root>`) before its first write and removes it after
    its version is recorded; `Index::interrupted_roots()` is every
    marked root with no run of it going in this process, and
    `stale_roots()` includes them - so the server's first check after a
    start re-queues each one, current or never indexed, in the
    background (`index: finishing an interrupted run - 1 of 2 (api)`,
    then `index: finished 2 interrupted runs (..)`; `server status
    --json` keeps `state: upgrading`). A run that failed (an embed
    error) is retried the same way a minute later.
  - the redo of a marked root sweeps every chunk of the root its meta
    does not list and the symbols / names / edges of every file it does
    not list, and redoes every file's `uses` edges (the names the cut
    run changed are no longer in the redo's `touched` set). Measured on
    the 50k-line fixture (release, `HashEmbedder`): 450 ms.
  - a root whose **first** run has not finished (in progress or cut
    short) is left out of the hybrid search, its text fallback, Vector
    mode (`Index::nearest`, fetched wider meanwhile) and so RAG / Ask /
    the chat's RAG / `kludge kg search` / `kludge ask`, until the run
    ends. A root that was indexed before stays searchable during its
    redo (its rows are a mix of old and new, as during any re-run).
  - re-cutting a file deletes every chunk of that (repo, path): the ids
    its meta lists plus `sha256(repo, path, i)` from the next index on
    while the store has one (a cut's ids have no gap, so one extra read
    per file). The run converting a root to version 8 sweeps it once,
    so stores that already hold orphans (with gaps) are fixed.
  - `Index::audit_root(root) -> RootAudit` (meta vs stored chunks,
    orphans, missing, orphan symbols, the marker) is the check the tests
    use.
  - The search modal's `i` run whose session ended (receiver dropped)
    still finishes, and the root ends whole (test).
  - Measured (`probe_index_and_search_50k_lines`, release, 250 files /
    4,880 chunks, before -> after): first index 2,298 -> 2,270-2,288 ms,
    no-change re-index 4 -> 5 ms (the marker's put and delete), upgrade
    pass from 5 -> 58 -> 129-138 ms (the sweep), conversion 7 -> 8 78 ms,
    hybrid search median 2.66 -> 2.52-2.61 ms.

### Performance

Scrolling: the Editor's key-to-frame through the daemon, measured and
cut (`crates/kludge-core/src/scroll_perf_tests.rs`, `#[ignore]`d probes;
a pty smoke against an isolated daemon). Numbers on an M1 Max, 200x50,
release with debug assertions; files: (a) `kludge-tab-http/src/lib.rs`
11,804 lines, (b) `kludge-buffer/src/pass2.rs` 1,405, (c)
`kludge-buffer/src/block.rs` 155.

- **The client painted a frame up to 16 ms late.** It polled the tty
  for 16 ms between drains of the server's messages, so the frame
  answering a key waited out the poll. It now sleeps in the socket read
  and paints the moment a frame lands; a `kludge-client-input` thread
  writes the keys straight to the server. Real key -> first byte through
  a pty, spaced keys: (a) p50 19.6 -> 9.1 ms, (b) 20.0 -> 8.0, (c) 19.9
  -> 9.1 (p95 21-22 -> 10-13). With the cores already awake (any
  background load) the rest is 2.0 ms p50 / 4 ms p95; the remainder at
  idle is the CPU waking, not kludge.
- **A frame is one write, inside a synchronized update.** The client's
  stdout was std's 1 KiB line buffer (an 8 KB scroll frame went out in 8
  writes a terminal could paint between); it is a 256 KiB buffer now,
  and each frame is wrapped in DEC mode 2026 (ignored by a terminal that
  lacks it).
- **A held key no longer draws a frame per repeat when frames fall
  behind.** The session loop handles keys already waiting before it
  draws (`Frontend::input_pending`; at most 33 ms without a frame). 100
  queued `j`: 101 frames -> 1, drained in 210 -> 16 ms on (a).
- **A motion no longer copies the document.** Every key cloned the
  whole buffer into a `String` and compared it twice to learn whether
  the text changed (1.1 ms per `j` on (a)); the rows are compared with
  a snapshot now (0.12 ms). In-process key -> frame, every stage from
  the key to the client's escape bytes, p95: (a) `j` 3.0 -> 1.9 ms,
  PgDn 3.8 -> 3.1, `G`/`gg` 5.5 -> 4.6, `zz` 3.4 -> 2.5; (b) and (c)
  unchanged within 0.3 ms (they never paid it).
- **A running project index no longer repaints every session.** A
  pending index job counted as chat activity, so every attached session
  redrew at 10 Hz for the whole run (28 frames in 3 idle seconds -> 0).
- **Background work runs at the macOS `UTILITY` QoS class**: the
  project index (and the save watcher's re-index, `!index`, the search
  modal's `i`), the index upgrade and re-embed passes, the bundled
  embedder's thread and ONNX Runtime's pool (`kludge-embed-ort`, now
  made by kludge), the local model's worker. With 20 threads spinning
  at the default class the probe's p95 was 23-78 ms; at `UTILITY` it
  stayed at 1.9 ms. `KLUDGE_QOS=off` turns it off.

Not changed: a default-class load from another process - a language
server's `cargo check` on every core - still competes (pty p95 86-93 ms
with 10 busy processes, before and after); the same load clamped to
`UTILITY` (`taskpolicy -c utility`) left it at the idle numbers. The
local model's CPU path keeps its own pool at the default class (probe
p95 ~5 ms while it drafts; the Metal path, the macOS default, uses
under 10% of a core).

## [8.1.0] — 2026-11-12

Upgrading: `git fetch --tags && git checkout v8.1.0 && ./scripts/install.sh --upgrade` (a data change that needs nothing: the new KV table `http/entries` is written the first time an entry is saved; the client/server protocol is now 23, so restart the server: `kludge server restart`).

HTTP: export from the shell (Postman, curl) and **entries** on a
collection (`docs/plans/http-export-and-entries.md`; the CLI flags, exit
codes, stderr lines and JSON shapes are the contract Pluck builds on).

### Docs

- `docs/guides/local-model-work-setup.md`: the local model at work in four steps (upgrade, install v3 and v4 from `gh`-downloaded tarballs, the agents in role order, check), linked from `local-model.md`.

### Added

- **`kludge http export <collection> [--format postman|curl] [--out <path>|-] [--force] [--profile p] [--json]`**:
  the collection as a file to share, **no secret value in it** - written
  from a safe copy (`kludge_tab_http::export::safe`): `{{KEY}}` kept
  (`${KEY}` in curl), a token preset `P` as Bearer `{{P_TOKEN}}`, a literal
  Bearer / Basic / API key / Digest / NTLM / SigV4 credential as
  `{{KLUDGE_TOKEN}}` / `{{KLUDGE_PASSWORD}}` / `{{KLUDGE_API_KEY}}` /
  `{{KLUDGE_AWS_SECRET}}` / `{{KLUDGE_AWS_SESSION}}`, OAuth 2.0 as Bearer
  `{{KLUDGE_TOKEN}}`, a secret header / query / form value or JSON field as
  `{{NAME}}` (upper-snaked), secret vars with no value; the profile's vars
  only when the file reads them. Postman v2.1 (default; each entry that
  applies to a request is a `response` example marked `"_kludge":
  {"entry", "vars"}`) or a POSIX `sh` script of curl commands (`Needs:`
  the variables, defaults for the known non-secret ones, a block per
  request then per entry; `{{$uuid}}` -> `$(uuidgen)`, `{{$timestamp}}` ->
  `$(date +%s)`). `--out` writes `0644` through a temp file renamed
  (`--force`) or hard-linked into place (an existing file is exit 1:
  `kludge: http export: <path> exists (--force overwrites)`); stderr
  `exported <c>: N requests, F folders, E entries -> <path>`; `--json`
  (needs `--out`, else exit 2) `{collection, format, path, requests,
  folders, entries, vars, secrets_omitted}`. Reads the store directly.
- **Entries** (KV `http/entries`, key `<collection>\x1f<name>`): a named
  set of vars, a body and headers for a collection's requests - one
  applies to a request whose URL holds `{{K}}` for one of its vars, or to
  the request it was made from. Applied: its vars over the profile's and
  the collection's (under `--var`), its body, its headers by name (any
  case); never `Authorization` / `Cookie` / `Host` / `Content-Length`. A
  collection rename moves them, a delete removes them.
  - `kludge http entries <collection|path> [--reveal] [--json]` and
    `kludge http entries delete <collection> <name> [--json]` (through the
    running server when there is one).
  - `kludge http send|show <path> --entry <name>` (`show --json` adds
    `"entry"`; with `--provider` exit 2; one that does not apply is exit 1,
    `... does not apply to flows/x (it sets FLOW_ID)`).
  - `kludge http import <postman file>` reads a kludge export's
    `_kludge` examples back as entries.
- **The HTTP tab's entries picker** (`n` in a request tab's URL bar or
  request pane): `As saved`, then each entry that applies (secrets
  masked); `Enter` sends once with it (the tab unchanged), `o` fills the
  tab (modified, nothing saved), `s` saves the open tab as an entry (a
  name prompt; credential headers left out and named), `d` then `y`
  deletes, `/` filters, `Esc` closes. Its Here table, the request pane's
  `n` row, the help section `HTTP - entries`.

### Changed

- **`kludge http import --curl` matches first**: when `--collection`
  exists and has requests, a curl that is one of them (same method; URL
  segments compared from the right, an unresolved `{{BASE}}` absorbing
  the origin, `{{VAR}}` capturing whole segments, the middle of
  `previewFlow{{FLOW_ID}}`, and `{{VAR}}` query values) becomes an
  **entry** of that collection, not a request: `--entry <name>` (else the
  first captured value; none is exit 2), `--replace`, `--profile`; a tie
  or `--entry` with no match is exit 1; `--dry-run` decides the same and
  saves nothing (exit 0 for any match, the name `null` when there is
  none). `--json` is `{kind, collection, matched, entry, vars, headers,
  dropped, created, updated}` (a request adds `folder, name, path,
  created_collection`; a dry run's request keeps the 7.x preview fields).
- **The HTTP tab's `X` > Postman export writes the safe copy** (with the
  collection's entries and the profile's vars it reads): before 8.1 it
  wrote literal credentials. The Bruno, OpenAPI and hurl exports are
  unchanged.
- **Protocol 23**: `ClientMsg::HttpCurlImport`'s `CurlImport` gains
  `entry` and `profile`; `ServerMsg::HttpCurlImported`'s `CurlImported`
  gains the entry result (`kind`, `matched`, `entry`, `vars`, `headers`,
  `dropped`, `body`, `updated`; its `Debug` names vars, never values);
  new `ClientMsg::HttpEntryDelete { collection, name }` ->
  `ServerMsg::HttpEntryDeleted { collection, entry }` / `Refused`. An
  older server refuses a new client at the handshake: `kludge server
  restart`.

## [8.0.0] — 2026-11-11

Upgrading: `git fetch --tags && git checkout v8.0.0 && ./scripts/install.sh --upgrade` (a data change that needs nothing: the new KV table `editor/debug_sets` is written the first time a debug set opens, and workspace rows gain each buffer's cursor - an older row loads with cursors at the top; the client/server protocol is now 22, so restart the server: `kludge server restart`).

Debug sets: one workspace per app, a debugger attached to each, and a
stop switches workspaces (`docs/plans/debug-sets.md`; the CLI, keys and
header words are the contract Pluck 3.25.0 builds on).

### Added

- **`kludge debug --set <name> [--app <app>=<root>:<port>:<adapter>]...`**:
  a new session with the Editor in front and the set open - one workspace
  per app (`<set>/<app>`: its buffers, splits, cursors, the explorer at
  its root) and one debugger attached to each app already listening on
  `127.0.0.1:<port>` (`debugpy`: `python -m debugpy --listen`; `node`:
  `--inspect`, through vscode-js-debug). `--app` is parsed from the right
  (a root may hold `:`; relative roots against the cwd); a bad value or
  an unknown set is one line `kludge: debug: <why>`, exit 2. Without
  `--app` the remembered apps open (KV `editor/debug_sets`); with them,
  those apps (a remembered app keeps its on / off state, the others are
  left out of the run). `kludge debug --help` lists both forms;
  completions offer the sets and their apps.
- **A stop switches workspaces.** An app stopping while another is in
  front brings its workspace forward at the line, the debug panel on its
  debugger; when the front app is stopped too (or the previous stop was
  under 250 ms ago) the status line reads `also stopped: <app> at
  <file>:<line> - <leader> d g goes there`.
- **Keys:** `<leader> w 1`..`9` (the set's Nth app; outside a set the
  Nth saved workspace by name), `<leader> d d` (this app's debugger off -
  `disconnect` with `terminateDebuggee: false`, the app keeps running,
  breakpoints kept - and on again), `<leader> d g` (the other stopped
  app). On the which-key sheets, the help (`Editor - debug sets`) and the
  Here table.
- **The header:** the buffer bar's row starts with `1 api [attached]  2
  web [stopped]  3 worker [off]` (also `waiting`, `failed`), the front
  app highlighted.
- **Reattach:** an app whose connection drops (it restarted) shows
  `waiting` and is attached again every second, backing off to five,
  with its breakpoints re-sent; `off` never retries.
- **Breakpoints** go to the app whose root holds the file (the longest
  root when they nest), whatever app is in front; a file under no app's
  root keeps its breakpoint (`breakpoint kept: <file> is under no app of
  set <name>`).

### Changed

- **A debugpy attach with `connect` connects to the program directly**
  (F5's `[[launch]]` / launch.json attach configurations too): `debugpy
  --listen` serves DAP on that port itself, as VS Code uses it; kludge
  used to spawn a second debugpy adapter and hand it `connect`, which
  waits for a server that never comes. Nothing listening is now `dap:
  connect 127.0.0.1:<port>: ...` on the status line.
- **A debug session whose connection closes ends** (an adapter that
  died, an attached program that restarted) instead of staying
  `running`: kludge-dap sends `DapEvent::Disconnected` as its last event.
  A refused start also sends `DapEvent::StartFailed` (a debug set shows
  the app `failed`: debugpy takes one client at a time).
- The client/server protocol is 21 (the editor's `debug-set:` target).

## [7.7.0] — 2026-11-11

Upgrading: `git fetch --tags && git checkout v7.7.0 && ./scripts/install.sh --upgrade` (no conversion: the new collection fields `source_url` / `source_base` are serde defaults, empty - and not written - for every existing collection; a request's `source_path` now also holds an imported operation's key, empty for every existing one. The key reference gained the HTTP tab's `w` row, so the `help/keys` table rebuilds itself once on first use, as on any release that changes a key. The IPC protocol moves to 21 (`ClientMsg::HttpUrlImport`): the install's `kludge server restart` is needed before the new CLI talks to the server, as the stale-daemon message says).

For Pluck (pluck-a2): the contract in
`docs/plans/http-import-url-and-edit-auth.md`, built as sent.

### Added

- **`kludge http import <url> [--preset <PREFIX> | --token -] [--profile
  <p>] [--json]`**: an OpenAPI 3 definition from a link - the link itself
  (JSON or YAML), the definition a Swagger UI or ReDoc page names
  (FastAPI's `/docs` and `/redoc`), else the origin's `/openapi.json`,
  `/v3/api-docs`, `/swagger.json`. Fetched in the CLI over the profile's
  connection settings (proxy, TLS keys); Swagger 2.0 is refused, nothing
  found names every URL tried (exit 1). A 401 / 403 is the new **exit 3**
  ("needs auth", in the `cli_out` contract): `kludge: http import: <url>
  answered 401 - retry with --preset <PREFIX> or --token -`. `--preset`
  sends that token preset's token (the cache, else fetched), `--token -`
  one line of stdin (never argv; a terminal stdin is refused), as
  `Bearer` to the given URL's origin only - never saved, logged or in a
  `Debug`. The collection is named after `info.title`, `BASE` = the
  server URL resolved against the definition URL (`{{BASE}}/path`; a
  profile's `BASE` wins), a folder per first tag. **Importing the same
  definition URL again updates that collection**: changed operations
  updated, new ones added, gone ones removed; requests made in kludge, an
  unchanged operation's edits, the vars, auth, headers and folder
  settings kept; `BASE` follows the spec only while you have not changed
  it. Text: `imported <collection> from <definition>: N requests (+a ~u
  -r, k kept)`; `--json` `{collection, source, definition, created,
  requests, added, updated, removed, kept, paths}` (`paths` as `kl http ls
  --json` prints them). With a server running the definition is stored
  through it (`ClientMsg::HttpUrlImport`, protocol 21); the token never
  crosses.
- **`kl http send <path> --edit -` takes `auth`**: `{"auth": {"preset":
  "<PREFIX>"}}` or `{"auth": {"bearer": "<token>"}}` replaces the
  effective auth (inherited included) and any `Authorization` header for
  that send; `null` / omitted = as saved. Another key, both keys, an empty
  value, a bearer holding `********`, a non-object or an unknown preset
  is exit 2 with one line and nothing sent. Nothing is saved; the history
  row records the preset or `Bearer ********`, never the token.
- **`kl http show --json`'s `edit.auth`**: `{type, preset, from, token}`
  - `type` one of `none bearer basic api_key oauth2 digest ntlm awsv4`
  (`Inherit` resolved), `preset` the effective preset, `from` `request` /
  `folder <path>` / `collection <name>`, `token` `********` when a
  literal token is stored (never the value, `--reveal` or not). Output
  only.
- **The HTTP tab's `w`** (URL bar and request pane): a one-shot "send
  with auth..." picker - `as saved (<what that is>)`, each token preset,
  `paste a token...` (a masked line) - that sends once with the choice
  and saves nothing.
- `docs/security.md` lists the new fetch and the one-shot auth.

## [7.6.1] — 2026-11-11

Upgrading: `git fetch --tags && git checkout v7.6.1 && ./scripts/install.sh --upgrade` (no data change; a `help/keys` table a 7.6.0 build left half built with no record of its model is built once more from the start, and from then on a cut-short build resumes).

### Fixed

- **`kludge keys` never finished its table on an HTTP embedder that
  answered late.** The key index's 3152 texts are embedded one request
  each with `[router.embeddings] timeout_ms` (1500 by default) as the
  whole budget. On the owner's aalpaca a long generation on the same GPU
  (a qwen3-30b turn with an 8,886-token prefill, 21:01:06-21:02:25 in
  aalpaca's log) made single embeds take 0.3-1.5 s server side; one
  passed 1.5 s and the build stopped (`error sending request for url
  (...)` - reqwest's top line, the `operation timed out` under it was
  dropped). The rows already written (about 1,400 of them) had no record of
  their model - it was written last - so every later run dropped them,
  started over, and died on its first slow request (1.6-2.5 s a run).
  Now: a failed embed during a build is tried again after 0.5 s and 2 s;
  the model is recorded with the first vector, before any row is written,
  and the rows embedded before a failure (the partial batch too) are
  written, so the next build - the CLI's or the server's - resumes with
  only the texts left (`kludge: keys: resuming the key index: 1758 of
  3152 texts left to embed into help/keys`; the "once per release" line
  only for a fresh build), and the failure says so (`... (1394 of 3152
  key texts embedded; the next build resumes)`). A record left with no
  table starts over instead of failing on the drop.
- **Embedder errors name their cause.** The ollama and openai-compatible
  embedders report the whole error chain (`error sending request for url
  (...): operation timed out`, `kludge_agents::embeddings::error_chain`),
  wherever the line shows: `kludge keys`, `notes search --related`,
  `kg search`, the chat's `rag:` line, `server status`.

## [7.6.0] — 2026-11-11

Upgrading: `git fetch --tags && git checkout v7.6.0 && ./scripts/install.sh --upgrade` (a data change that converts itself: the new vector table `help/keys` is built on first use - the server's first help search, or the first `kludge keys` - a few seconds with the bundled embedder, text matches only meanwhile; nothing else in the store changes. A `kind = "local"` agent with the `help` role now answers help questions with the key search instead of the model; set `help = "retrieved"` on it to keep the model's answers).

Help needs no model: a search over one entry per keybinding and command
answers it. Measured with the bundled BGE small on the 54 kludge items of
`docs/slm/chat-eval.jsonl` (`help_keys::tests::measure_key_search`):
the required key first 43%, in the top 3 74%, in the top 5 74% (text
only: 35% / 57% / 65%); the three trained models were right 59-61%. The
plan's bar was 85% in the top 3.

### Added

- **`kludge keys <query|-> [--tab <t>] [-n 8] [--json]`** (`kl keys`):
  the keybindings and commands that match, best first, as `key  what
  (tab > section)`; `--tab` a tab's name or letter, `global` or `cli`;
  `--json` `[{key, what, tab, section, source, score}]`; `-` the query on
  stdin. The `cli_out` contract (exit 1 when nothing matches, 2 on a
  usage error); completions offer `--tab`'s values.
- **The key search** (`help_keys.rs`): the shipped key reference and
  guides cut to one entry per key line (list lines, backticked table
  rows, commented `kludge ...` lines of fenced blocks) plus every CLI
  verb of the areas' `VERBS` tables (a `config` one is new), the question
  index on each entry of its section; BM25 fused with the embedder's
  cosine of the entries and of the questions (the BGE query prefix for a
  BGE model), an exact key first. The vectors live in the vector table
  `help/keys` (its model recorded like every vector table's, the corpus
  hash in `help/meta`), listed by `kludge server status` / `embeddings
  check` / `db list`, rebuilt by the re-embed pass for another model.
- **`help = "search"`** for `[[agents]]`, the default for `kind = "local"`
  (was `retrieved`): a help question to that agent is answered by the key
  search - the five best entries as `` `key` - what (tab > section) ``
  lines and a `sources:` line - with no model call, so it needs no model
  installed. A turn carrying a selection or file and only general
  programming words ("write unit tests for this") still goes to the
  model. `help = "retrieved"` and `full` are unchanged.
- `docs/guides/keybindings.md`: "Finding a key: `kludge keys`".

### Changed

- `docs/guides/local-model.md`: the local model drafts commits and PRs;
  help is the search. Training for help stops; the help datasets and
  evals stay (`slm eval --set chat` sends a search agent the retrieved
  excerpts, so it still measures the model).
- `kludge db compact`'s usage says it shrinks the database file.

## [7.5.0] — 2026-11-10

Upgrading: `git fetch --tags && git checkout v7.5.0 && ./scripts/install.sh --upgrade` (no data change; nothing changes until you opt in - to have v4 draft PR descriptions and review comments, add the `local-pr` agent below (`kludge config edit`) and run `kludge fetch-models --llm`).

The trained `llama3.2-3b-v4` ships for PR descriptions and review
comments only; the help chat and commit messages stay on
`llama3.2-3b-v3`. Measured: PR drafts grounded in the diff 96% (v3 91%),
help answers correct 59% (v3 61%).

### Added

- **`llama3.2-3b-v4`** on the `models-v4` release (`dhishumb/kludge`,
  private): one asset, `llama3.2-3b-v4.tar.gz` (model.gguf, LICENSE,
  SOURCE), sha256 `7912073b...a0ade0`. `kludge_config::PUBLISHED_LOCAL`
  lists the published local models (v3 and v4: tag, asset, sha256),
  `LOCAL_PR_MODEL` names v4; `[router.local]`'s default model stays v3.
- **`kludge fetch-models --llm`** fetches, after `[router.local]`'s model,
  every published model a `kind = "local"` agent names as its `model`
  and has not installed, each from its own release and checked against
  its own sha256; an agent model nobody publishes is one line saying it
  is not a published model and is skipped, never an error. `--llm --model <name>` fetches that one published model (an
  unknown name: exit 2, naming the published ones). `--llm --from
  llama3.2-3b-v4.tar.gz` installs into v4's own directory with v4's
  sha256 (the file's name says which model); any other file is
  `[router.local]`'s model as before. The private-repo hint after a 404
  names each model's tag and asset. Completions offer the published
  names after `--model`.
- The template's commented "Commit messages and PR comments on the local
  model" example is two agents: `local` (`commit`) and `local-pr`
  (`model = "llama3.2-3b-v4"`, `pr_comment`), with how to install v4. No
  default agent is local.
- `docs/guides/local-model.md`: "Which model drafts what".

### Fixed

- `kludge slm dataset --set chat` defaults to `--n 800` (was 400). `--n`
  counts every item and the file items (now 522) come first, so 400 left
  no key item and a model trained on it lost the kludge key answers; an
  `--n` the files fill now prints `slm dataset: --n <n> leaves no room for
  key items (the files hold <count>); raise --n` (the manifest still says
  `keys: 0`).

## [7.4.0] — 2026-11-09

Upgrading: `git fetch --tags && git checkout v7.4.0 && ./scripts/install.sh --upgrade` (no data change; the client / server protocol moves to 20, so the server must restart - the installer does it, after it asks; until then a 7.4 `kludge` is refused by the old server with `protocol mismatch ... Run kludge server restart`).

"Open in Kludge" for a saved request (Pluck's button): a new session on
the HTTP tab with that request open.

### Added

- **`kludge --tab http --request <collection/folder/name> [--profile
  <p>]`** (`-t h` too) and its sugar **`kl http open <path> [--profile
  <p>]`**: a new session, as `kludge --tab` starts one, with the request
  selected in the tree and open in its request tab - the state `Enter`
  on it gives. The path resolves as `kl http show` resolves it (a name
  may hold `/`). `--profile` pins the tab's HTTP profile for that
  session, as the palette's "Set HTTP profile..." does. Nothing is sent
  or saved.
- A miss still opens the tab; its status line says what: ``open: no
  request `x` in api (there are: ...)`` (`http show`'s candidates) or
  ``open: no profile `x` (there are: ...) - nothing pinned`` (no pin
  set); both are joined with ` | `.
- The shell completions offer the request paths after `--request` and
  `kl http open`, the profiles after `--profile`.

### Changed

- `ClientMsg::OpenTab` carries `targets` (`pin:<p>`, `request:<path>`),
  handed in order to the tab's `Tab::open_target`; protocol 19 -> 20.
- Every `kludge --tab` usage error (no tab, an unknown one, `--request` /
  `--profile` with a tab other than HTTP, a stray word or flag) is one
  `kludge: ...` line and exit 2; it was an error report and exit 1.
  `kl http open` without a path: `http open: missing an argument` and
  its usage, exit 2.

### Security

- **Tests never seal to the owner's recovery recipient.** In a test
  process `recovery::recipient_path()` now ignores `$DHISHUMB_RECOVERY_PUB`
  as well as `$HOME`'s recovery.pub (tests hand their path in), and a
  test that runs the kludge binary removes the variable from the child's
  environment; the `store_key` guard fails on a spawn site that does not.
  Nothing had been sealed this way (the variable is unset at home).

## [7.3.1] — 2026-11-09

Upgrading: `git fetch --tags && git checkout v7.3.1 && ./scripts/install.sh --upgrade` (no data change; the store opens as it is).

### Security

- **rusqlite 0.37 -> 0.41.1** (libsqlite3-sys 0.35 -> 0.39.1) for
  RUSTSEC-2026-0459: SQLite before 3.54.0 can return uninitialized
  page-cache memory when it opens a database with a crafted sibling
  `-wal` file (local; CVE-2026-119375). `cargo audit` is clean again.
  The bundled SQLCipher moves 4.6.1 -> 4.19.0, but libsqlite3-sys
  0.39.1 pins `sqlcipher-src` 419.0.6, whose SQLite is 3.53.4 - still
  affected by the advisory's own text, until a libsqlite3-sys takes
  `sqlcipher-src` 420 (SQLite 3.54.1). The residual exposure is in
  `docs/security.md`: kludge opens a `-wal` only beside the store it
  writes in `~/.kludge` (`0700`, the store `0600`), and beside the file
  `kludge db import` / `export` is pointed at.
- No code change: the API kludge uses compiled unchanged across
  0.38-0.41. `vendor/sqlite-vec` now builds against libsqlite3-sys
  0.39's SQLCipher headers. New packages in Cargo.lock: `sqlcipher-src`
  (the amalgamation, a build dependency), `sqlite-wasm-rs` and
  `rsqlite-vfs` (wasm32 targets only, never built here); `hashlink`
  0.10 -> 0.12 (`hashbrown` 0.15 / `foldhash` 0.1 dropped).

## [7.3.0] — 2026-11-09

Upgrading: `git fetch --tags && git checkout v7.3.0 && ./scripts/install.sh --upgrade` (no data change).

One-shot edits for `kl http send` (Pluck changes a saved request for one
send without saving it).

- **`kl http send <path> --edit -`** reads one JSON object on stdin -
  `{"method", "url", "headers": {"Name": "value" | null}, "body": "..." |
  null, "body_kind"}`, every field optional - and sends the request
  changed by it. Omitted fields keep the saved value; a header named
  like a saved one (any case) is replaced in place and enabled, `null`
  removes it, a new one is appended in the order given; `body: null`
  sends none; `{{KEY}}` in an edited value resolves as usual; with
  `--provider` the provider fills the body first and the edit applies
  on top. Nothing is saved; the history row records what was sent,
  masked as before. Stdin only: `--edit` takes nothing but `-`, and a
  terminal stdin is refused.
- **Masked passthrough.** A header value of `********`, or a header /
  the URL / the body equal to its masked form in `show --json`'s `edit`,
  keeps the saved value, so Pluck edits from `show --json` without
  `--reveal`; a value still holding `********` otherwise is refused.
- **`kl http show <path> --json`** keeps its fields (the wire form,
  `{{KEY}}` resolved) and adds `edit`: `{method, url, headers: [{name,
  value, enabled}], body, body_kind}` unresolved and masked (`body`
  `null` for no body, left out for form / multipart).
- A bad edit (not JSON, not an object, a wrong type, an unknown field, a
  bad method, an empty URL, an unknown body kind, a stray mask) is exit
  2 with one stderr line `kludge: http send --edit: <problem>` naming
  the field, and nothing is sent. `kl http providers --json` / `providers
  show --json` are unchanged; their shapes are now pinned by a test.

## [7.2.0] — 2026-11-05

Upgrading: `git fetch --tags && git checkout v7.2.0 && ./scripts/install.sh --upgrade` (no data change; `[router.local] max_changed_lines` still reads as `max_change_lines`).

Local model v4, pass 1 (docs/plans/local-model-v4.md): the data and the
measurements; no new model yet.

- **Help is scored automatically.** `kludge slm eval --set chat | tools |
  absent` gives every answer one label - `correct`, `wrong_key`,
  `invented`, `refused` - against the item's gold answer, its source
  section and the fixed prompt (key notation normalised: `<leader> f` =
  `Space f`), per agent and per tool, in the table and the eval JSON.
  Every answerable eval item lists its `required` keys (the ones that
  answer the question); the gold's other keys are optional. The blind
  sheet stays, second. 20 new kludge eval items (60 now) and 24 new
  tool items (60).
- **The chat training set never teaches an answerable question to
  refuse** (`--no-refuse-answerable`, the default). New: `--absent-train
  <file>` (80 shipped questions about features no tool has, trained to
  the refusal), the tools' 300 train items (`docs/slm/chat-train-tools.jsonl`,
  with `[[chat.help_docs]]`), `--emit-prompts` / `--gold` for gold answers
  written from the exact prompts, and a line whose target fails the
  automatic check against its own excerpts is never written.
- **A GitHub-comments set.** `kludge slm dataset --set pr` builds PR
  descriptions and review comments with the Git tab's own prompt builders
  over release ranges (the CHANGELOG section as the target) and 3-15
  commit ranges, bucketed small / mid / large, eval held out per bucket
  and never overlapping train, later fix commits recorded as catches.
  `kludge slm eval --set pr` measures grounding (files and identifiers
  the diff lacks), catches and the blind rating, with the Opus reference
  as the `reference` agent.
- **Routing for drafts.** `[router.local] max_change_lines` (400; reads
  the old `max_changed_lines`) replaces the 300 lines / 2500 tokens rule:
  above it the local holder of `commit` / `pr_comment` is passed over for
  the next, and the status line says who and why (`pr: copilot (412 lines
  > 400 local)`). Changed lines are counted with secret files withheld and
  lock / generated files left out. `[router.local] pr_guard` (on): a local
  PR draft naming a file or identifier the diff lacks is drafted once
  more by the next holder.
- `scripts/slm/build-model.sh` mixes the sources with `--mix
  chat=..,commits=..,pr=..,absent=..` (`mix-data.py`) and trains 800
  iterations by default.

## [7.1.1] — 2026-11-05

Upgrading: `git fetch --tags && git checkout v7.1.1 && ./scripts/install.sh --upgrade` (a patch; the server restarts as in 7.1.0, after it asks).

- **Everything in `~/.kludge` is owner-only.** 7.1.0 tightened a fixed
  list, so older entries (`db/`, `dap/`, `draft.log`, config backups,
  the `*.example` folders) stayed `0644` / `0755` inside a `0700`
  directory. The server's (and standalone's) start now walks the whole
  of `~/.kludge`: every directory `0700`, every file `0600` (a file the
  owner could execute keeps that bit: `0755` becomes `0700`, so the
  debugger's `~/.kludge/dap/python` venv still runs), only entries you
  own, symlinks never followed, an entry already owner-only untouched.
  Every other start (a CLI command, the client) tightens the top level
  only - a `0700` directory already shuts what is under it, and the walk
  costs about 14 ms over a 5,000-file venv. With `KLUDGE_DB_PATH` set,
  only the store's own directory and files, as before.
- **Old plaintext files are named.** `kludge db list` and the server log
  (at start) print one line for each plaintext leftover of an older
  kludge, found by its name only - never opened, never deleted: a pre-v2
  sled `db/`, `config.toml.bak.*`, `config.default.*.toml`, `imported/`.
  `legacy: ~/.kludge/db (a pre-v2 sled store) is plaintext from an older
  kludge; remove it when you no longer need it`.
- **Tests no longer write `~/.kludge/dap.log`.** Language servers'
  stderr goes to `dap.log` only when the kludge binary's `main` says so;
  a test binary drains it. A guard test fails if anything else installs
  the path.
- **`install.sh` always builds the checkout.** No more reusing whatever
  `target/release/kludge` is there: unless `KLUDGE_BIN` is set (a release
  tarball), it runs `cargo build --release` (a no-op when current) and
  refuses to install a binary whose `--version` is not the workspace
  version. `SKIP_BUILD=1` without `KLUDGE_BIN` is ignored, with a warning.
  The features come from `--features <list>` / `KLUDGE_FEATURES`, else
  the ones the last install recorded in `~/.kludge/install.json` (now
  written `0600` with `"features": [...]`), else the defaults - printed
  as one `features:` line. `scripts/test-install-lib.sh` tests the choice
  on a scratch home.

## [7.1.0] — 2026-11-05

Upgrading: `git fetch --tags && git checkout v7.1.0 && ./scripts/install.sh --upgrade` (the installer restarts the server itself, after it asks; from 6.x this is the upgrade that encrypts the store, with a rollback copy until the new server is proven).

- **One Keychain prompt per upgrade, at install time.** A rebuilt kludge
  is a new app to the Keychain (a self-signed binary has no team ID, so
  the item trusts the exact build). `install.sh` now runs `kludge db
  unlock` right after signing: macOS asks once whether kludge may read
  its store key - enter your login password and choose Always Allow. If
  you skip it, the server refuses to open the store with one line that
  says to run `kludge db unlock` in a terminal.
- **Logs keep an hour.** The first start trims `server.log`, `dap.log`
  and `draft.log` to their last hour (errors and panics to a day) and
  deletes `draft.log.1`.
- **The safe upgrade.** With a store, `install.sh --upgrade` stages and
  signs the new binary, migrates a copy (`kludge db unlock --dry-run`),
  asks the Keychain once (`--no-migrate`), writes
  `~/.kludge/kludge.db.pre-<version>` (`kludge db backup`), and lists
  running sessions before it restarts the server, asking `restart now?
  [y/N]` (Enter is No; no terminal needs `--yes`). **Save your editor
  buffers first: unsaved buffers are lost on the restart** (kludge
  cannot count them), as are the chat transcript (unless `!save`d), the
  inline terminal and its programs, split layouts and detached
  sessions. Files on disk, each project's open-file list (opening a file
  there reopens it), the HTTP tab's unsaved request edits and everything
  in the store survive. A 6.x plaintext store is encrypted in the
  foreground, keeping `kludge.db.rollback-6x` until the new server
  answers; on a failure the plaintext store and the old binary are put
  back, the old server started, and the kept files named.

### Added

- **Recovery key** (security baseline addendum B, Pluck section 2c).
  With an age recipient in `~/.config/dhishumb/recovery.pub` (or
  `$DHISHUMB_RECOVERY_PUB`), every opener seals the store's key to it as
  `<data dir>/db-key.age` (+ `db-key.age.recipient`, both `0600`),
  resealing when the blob is missing or the recipient changed (`recovery:
  key sealed to <recipient>` in the log; a failure only warns). `kludge
  db seal [--check] [--json]` seals now or reports `sealed` / `stale` /
  `none` (also the last line of `kludge db list`); `kludge db recover
  [--json]` (server stopped) takes the `AGE-SECRET-KEY-1...` secret from
  the terminal with echo off or one stdin line, proves the sealed key
  opens the store and puts it in this Mac's Keychain, replacing an item
  only when that item does not open the store. Moving to a new Mac: copy
  the data dir (`kludge.db` + `db-key.age`) and run `kludge db recover`.
  `db export` never includes the blob. New dependency: `age` 0.11.5 (no
  default features). `scripts/recovery-proof.sh` is the real-Keychain
  proof (run by hand).
- **`kludge db unlock [--json]`**: reads the store key in the
  foreground with Keychain prompts allowed (migrating a plaintext store
  like any opener); `unlocked: this build reads the store key (account
  <account>)`. `scripts/upgrade-proof.sh` proves the prompt flow across
  two builds with different cdhashes (run by hand).
- **`kludge db backup --tag <t> [--keep 2] [--json]`**: the store as
  `kludge.db.pre-<t>` (`0600`, encrypted under the store key - a
  plaintext store's key is minted first), one read snapshot (a running
  server is fine), checked (integrity, per-table rows); the newest
  `--keep` stay. **`kludge db unlock --dry-run`** migrates a copy under a
  throwaway key with no Keychain access and prints `will encrypt N
  tables, M rows; will remove kludge.db-wal, kludge.db-shm and K
  lance.bak-* dirs (<size>)` or `nothing to migrate`; **`--no-migrate`**
  gets or mints the key and never migrates (an older server may keep
  running); **`--keep-rollback`** migrates keeping the checkpointed
  plaintext as `kludge.db.rollback-6x` (`0600`) and the `lance.bak-*`
  dirs; **`--drop-rollback`** removes both (`rollback copy removed`). A
  leftover rollback copy is named by `kludge db list` and the server's
  log, never removed silently.
- **Search text on stdin** (addendum D): `kludge notes search -`,
  `kludge kg search -`, `kg symbol -`, `kg show -` and `kl http history
  -` read the query from stdin (all of it, one newline dropped,
  trimmed), so it is not in argv for `ps` to show. `-` must stand alone;
  an empty query or a terminal stdin is exit 2 (`kludge: - reads the
  query from stdin, which is a terminal`). Completions offer `-`.

### Changed

- **The server never waits on a Keychain prompt.** The daemon, and any
  CLI opener whose stdin and stderr are both non-terminals (Pluck),
  read the Keychain with the UI off, at most 5 s, and refuse with
  `kludge: this build cannot read the store key without a prompt
  (account <account>); run in a terminal: kludge db unlock` - never
  minting a key. `kludge`, `kludge server start` and `restart` resolve
  the key in the foreground (where a prompt can be answered) and hand it
  to the daemon over a pipe (`--key-fd`; never argv or env).
- **Log retention** (addendum C, matching Tatami 1.3.4). Every line of
  `server.log` (the daemon's stdout and stderr, through a stamping
  thread), `dap.log` (the DAP trace, the language servers' stderr) and
  `draft.log` starts with a UTC timestamp and a level; on start and
  every 5 minutes the server trims each in place (the same file, under
  the writers' lock, so an open append handle keeps appending) to the
  last hour, keeping `ERROR` and panic records a day. A panic is
  written as a stamped `ERROR panic: <message> at <location>` record
  first. `draft.log` no longer rotates. Logs are plain text: colour only
  to a terminal (the DAP trace file loses the program's colours; the
  editor's console keeps them). New crate: `kludge-log` (std only).

## [7.0.0] — 2026-11-05

Upgrading: `git fetch --tags && git checkout v7.0.0 && ./scripts/install.sh --upgrade && kludge server restart`.

- **Encryption.** The first start encrypts the store by itself; it
  prints one line, `store encrypted: N tables, M rows`.
- **Signing.** `install.sh` signs the binary with a `kludge-codesign`
  identity. On a Mac without one, it creates it once, asking once for
  your password to trust it. macOS then asks once whether `codesign` may
  use that key: choose Always Allow.
- **Re-indexing.** The server re-indexes every code root and rebuilds
  the HTTP history's full-text index once, in the background, because of
  the new secret-file and masking rules.
- **No way back to 6.x.** An older build cannot read the encrypted store
  or a `kludge db export`.

### Changed

- **The store is SQLCipher 4** (security baseline W2,
  `docs/plans/security-baseline.md`). `~/.kludge/kludge.db` is encrypted
  (AES-256, HMAC-SHA512 per page; the WAL too) with a raw 32-byte key
  kept in the macOS Keychain as a generic password, service
  `dev.dhishumb.kludge`, account `db-key` (any other data dir -
  `KLUDGE_DB_PATH`, a scratch HOME, an isolated daemon - gets
  `db-key-<12 hex of sha256(dir)>`, so it can never read or overwrite
  the real item). rusqlite builds `bundled-sqlcipher` on macOS against
  CommonCrypto (no OpenSSL linked), `bundled-sqlcipher-vendored-openssl`
  elsewhere (CI); vendor/sqlite-vec compiles against libsqlite3-sys's
  SQLCipher `sqlite3.h` (its own copies are gone). The key is minted
  only for a missing store or a plaintext one being converted - written,
  then read back - and an encrypted store whose item is missing, or
  whose item does not open it, is refused with a `kludge db recover` /
  `kludge db import` hint, the item never overwritten. No Keychain (Linux,
  SSH, a locked keychain, a denied prompt): one line, exit 1, the store
  stays closed - never plaintext, never a key file. The item is tried
  first in the data-protection keychain as
  `WhenUnlockedThisDeviceOnly`; a self-signed binary cannot carry the
  entitlement that needs, so it lands in the login keychain (never
  iCloud-synced; its ACL trusts the `kludge-codesign` signature).
- **The migration** (`kludge-storage` `encrypt_migration.rs`) runs in
  every opener - the server, the CLI, the read-only peeks Pluck calls -
  under a `flock` on `kludge.db.lock`; refused while an older server
  holds the store (`... kludge server <version> is still running; run:
  kludge server restart`); `sqlcipher_export` into `kludge.db.enc-tmp`,
  checked with the read-back key (`integrity_check`,
  `cipher_integrity_check`, every table's row count including FTS5 /
  vec0 shadow tables, a KNN and full-text queries answering as on the
  plaintext), fsynced, renamed in; the plaintext's `-wal` / `-shm` and
  every `lance.bak-*` 3.x backup removed. A crash leaves the plaintext
  and the next start retries; a failed key write keeps the plaintext.
- **Owner-only files**: kludge's own files are created `0600` (no
  process umask, which children such as the inline shell and git would
  inherit); every start makes `~/.kludge` and `run/`, `models/`, `slm/`, `imported/`
  `0700` and the store, its WAL, `server.log`, `server.json` `0600`
  (with `KLUDGE_DB_PATH` set: the store's own directory only, nothing in
  `~/.kludge`). The server closes any connection whose peer uid
  (`getpeereid` / `SO_PEERCRED`) is not its own, logging the uid only.
  A server probe no longer creates `~/.kludge/run`.
- `kludge db list` ends with `store: encrypted (SQLCipher 4.6.1
  community, key: Keychain dev.dhishumb.kludge/db-key)`. No `--json`
  and no protocol change.
- The page cache is 64 MiB per connection (was SQLite's 2 MiB): under
  SQLCipher a page read from outside the cache is decrypted and
  HMAC-checked again, and a KNN reads the whole vector table.

### Added

- **`kludge db export <file> [--json]`** / **`kludge db import <file>
  [--replace] [--json]`**: move the store to a new Mac. The Keychain key
  never leaves this one: an export is the store re-encrypted under a
  passphrase (SQLCipher passphrase mode, its default KDF; the
  passphrase only ever a bound parameter), written `0600` as a temp file
  and linked in (an existing `<file>` is refused), checked by reopening
  it with the passphrase; it works while a server runs. Import refuses
  while a server runs, leaves the store byte-identical on a wrong
  passphrase, refuses a store holding user data without `--replace`
  (which keeps it as `kludge.db.before-import-<stamp>`, still encrypted
  under its key; a fresh store a server start made counts as empty) and
  re-encrypts under this Mac's key. The passphrase: prompted on
  `/dev/tty` with echo off (twice for export) when stdin is a terminal,
  else one line of stdin; 12 characters at least (exit 2); never argv,
  env, a log line or a `Debug`.
- `scripts/codesign-lib.sh` (from Pluck): a stable self-signed
  `kludge-codesign` identity, its key usable by `/usr/bin/codesign` only
  (`KLUDGE_SKIP_CODESIGN=1`, `KLUDGE_CODESIGN_CERT=<name>`); `install.sh`
  signs the installed binary and warns when it cannot.
  `scripts/keychain-proof.sh <scratch>`: the real-Keychain scratch proof
  (scratch accounts only, deleted on exit).
- Tests use a fixed test key and never the Keychain: test binaries
  install no key provider (a debug-only `KLUDGE_TEST_DB_KEY=<64 hex>`
  covers a spawned debug binary; release builds ignore it), the Keychain
  code refuses inside a test binary, the test key never opens a store in
  the real `~/.kludge`, and `store_key::tests` fails on a provider
  installed outside `main` or a spawned kludge without the test key.

### Measured

`measure_encryption_cost` (kludge-storage, `#[ignore]`, release, median
of 3, plaintext and encrypted runs interleaved, an idle M-series Mac;
10,000 384-dim vectors, a 24 MB file). With the 64 MiB cache,
plaintext -> encrypted: open 3.5 -> 4.0 ms (+13%), 5,000 KV writes 73 ->
145 ms (+99%; each its own transaction, ~29 us a write), 10,000 vector
inserts 294 -> 392 ms (+33%), 100 KNN 305 -> 182 ms (within noise of
the plaintext; the bar was +25%), 100 FTS 124 -> 127 ms (+2%); a KNN
right after a write (every WAL reader's cache is reset) 3.6 -> 23 ms.
`cipher_memory_security` ON: KNN +94%, FTS +76%, open +127% over
plaintext, so it stays off. With SQLite's default 2 MiB cache encrypted
KNN was +681% and FTS +720% (2.25 s / 2.06 s per 100), hence the
cache.

### Security (W3 of `docs/plans/security-baseline.md`: egress, logs, history)

- `docs/security.md`: the egress inventory - every network call, spawned
  process, clipboard write, listener and file written outside
  `~/.kludge`, what each carries and whether the user asked for it; TLS
  and proxy behaviour; what a chat turn's context holds; logs and
  `Debug`s; the git-history secret scan; the gaps listed, not fixed.
- `scripts/secret-scan.sh`: a pattern scan of `git log -p --all` (AWS
  keys, private-key headers, GitHub / `sk-` / Slack tokens, JWTs,
  `password|secret|token = <literal>`) that prints commit, path and kind,
  never the value. This repo: 22 hits, all fake test values.
- Secret files never reach a model or the index. One rule,
  `kludge_storage::is_secret_path` (`*password*` `*secret*`
  `*credential*`, `.env*`, `*.pem` `*.key` `*.p12` `*.pfx` `*.tfvars`,
  SSH keys, `.npmrc` `.netrc` `.pgpass`, kubeconfig), replaces `kludge
  ask`'s private one: the code index skips those files (`INDEX_VERSION`
  7 - the server's upgrade pass re-indexes every root by itself and the
  old chunks go), a dirty Editor / Files buffer of one goes to chat as
  its path and `(secret file - content withheld)`, `!file` refuses one,
  and the Git commit / PR / ship drafts withhold such a file's hunks
  (its `--stat` line stays).
- The chat's code RAG, `!agent`, `!design` and the search modal's RAG /
  Ask pack what `kludge ask` packs: secret files out, every chunk, note
  and signature masked (`Neighbourhood::for_a_model`, shared).
- The HTTP tab's chat context is masked as `kl http show` masks it:
  credential headers (request and response, `Set-Cookie` included),
  secret query values, a JSON body's secret fields. A Settings row whose
  key is a secret's goes to chat as `********`.
- `mask_text` / `mask_query` / `mask_value` also hide signed-URL and
  OAuth query parameters (`X-Amz-Signature`, `X-Amz-Credential`, `sig`,
  `signature`, `key`, `code`, `access_token`, `id_token`,
  `client_secret`), the JSON fields `private_key`, `aws_access_key_id`,
  `jwt`, `credentials` (whole), bare JWTs and PEM private-key blocks.
  The history full-text index re-derives its URLs once on the next open
  (`FTS_VERSION` 4).
- The Cloud login command's `{password}` is now `"$CLOUD_PASSWORD"` (the
  login already ran with it in its environment): the password is never
  in `sh`'s command line, where `ps` shows it to every process.
- `dap.log` and the editor's protocol view log every `env` object of a
  DAP message (the launch request's child env: the profile's `[env]`
  part) with its values as `********`; `dap.log` and `draft.log` are
  created owner-only.
- A DAP `pre_launch` whose `${...}` variable expands to a value holding a
  shell character (a crafted file or package name) is refused instead of
  run through `sh -c`.
- An imported collection (Bruno, Postman...) never sets a profile's
  connection keys (`_proxy`, `_tls_verify`, the certificate keys): they
  are dropped with a line.
- `[ui] update_remote` is passed to `git ls-remote` after `--` (a value
  starting `-` is refused), and its error line is masked before the
  server log.
- `kludge fetch-models` no longer sends `[network] extra_headers` to
  GitHub, and unpacks the embedder tarball only when its sha256 matches
  the new `[router.embeddings.bundled] release_sha256` (pinned to the
  published `models-v1` asset; empty refuses, naming the key).
  `auto_fetch`'s comment now says what is true: nothing downloads by
  itself.
- `kludge models refresh` and the `azure-oauth` agent refuse to send a
  bearer token over plain `http://` to a host that is not loopback.
- `kludge ask --profile`'s `[env]` part now reaches the agent it spawns
  (a one-shot process; the chat's shared ACP agents still never get it).
- An ACP agent's spawn line in the shared transcript names the program
  only, never its arguments; an agent stderr line that holds a secret is
  replaced by a note.
- Redacting `Debug`s (each with a test): `EnvVar` / `EnvProfile`,
  `NetworkConfig`, `OpenAiCompatEmbedConfig`, `AgentConfig`, the HTTP
  tab's `Refreshed`, and the wire messages `ClientMsg` / `ServerMsg` /
  `ClientOp` / `NoteDraft`.
- The HTTP python shim's `$TMPDIR/kludge-shim` is owner-only (a planted
  module on a shared `/tmp` can no longer run); `kludge config edit`'s
  temp copy is `0600` and never written through a link.
- `.gitignore`: `*.db` (+ `-wal` / `-shm`), `*.sqlite*`, `.env*`, key
  and certificate files (the TLS test fixtures excepted).

## [6.15.1] — 2026-11-05

Upgrading: `git fetch --tags && git checkout v6.15.1 && ./scripts/install.sh --upgrade && kludge server restart` (dependencies only).

### Security

- `cargo update`: `cargo audit` goes from 15 vulnerabilities and 11
  warnings to 0 vulnerabilities (rustls 0.23.46, rustls-webpki
  0.103.16, webpki-roots 1.0.11, quinn-proto 0.11.19, h2,
  crossbeam-epoch, quick-xml 0.42 via plist 1.10; tokio 1.54.1, anyhow,
  memmap2 and the yanked clipboard-win taken up too).
- `scripts/audit.sh` (`cargo audit --deny warnings`) is a release gate.
  The seven warnings left (bincode, number_prefix, paste, rustybuzz,
  ttf-parser, yaml-rust unmaintained; lru 0.16 unsound) are ignored in
  `.cargo/audit.toml`, each with its reason. `ort-sys` stays at rc.9
  (rc.15's build script needs a TLS feature for its download) and
  ratatui at 0.30.0 (0.30.2 deprecates `Cell::skip`, which kludge-ipc
  uses; moving off it lifts the lru ignore).

## [6.15.0] — 2026-11-05

Upgrading: `git fetch --tags && git checkout v6.15.0 && ./scripts/install.sh --upgrade && kludge server restart` (a local agent gets the second look by itself; `second_look = 0` turns it off).

### Added

- The local help chat takes a second look before "not covered"
  (help-accuracy design 7, `docs/plans/help-second-look.md`). When a
  `kind = "local"` agent answers a question that brought help excerpts
  with the fixed "The excerpts I have don't cover that. ..." line, the
  turn is asked once more with only the best `second_look` sections of
  those excerpts (default 3) under an intro that says they hold the
  answer ("These excerpts hold the answer to the question. Answer from
  them: the key or command first, then a sentence."), and the reply may
  not begin with the refusal's first token (masked at the first decode
  step only). That answer is shown unless it refuses again or names a
  backticked key that neither those sections nor the system prompt
  hold, in which case the refusal stands. The refusal is never shown and
  then replaced: while a reply could still be it, its first words are
  held back and released the moment it diverges. Only a refusal pays
  (one more generation); a turn without excerpts (a Git draft, "write
  unit tests for this") is unchanged - commit drafts were byte-identical
  with it on and off - and `second_look = 0` is the old turn exactly. The
  same in the chat and `kludge slm eval --set chat` (both send the help
  excerpts; `kludge ask` sends none, so it never looks twice). New
  per-agent keys (`[[agents]]`; ignored by other kinds): `second_look`
  (3; 0 = off), `second_look_guard` (true) and `second_look_mode`
  (`"force"`, the default; `"insist"`: the same intro, nothing masked;
  `"ask"`: an intro that still allows "the excerpts don't cover it" -
  every such second look refused again when measured). `force` runs the
  key guard whatever `second_look_guard` says. Measured on
  `llama3.2-3b-v3` with the bundled BGE-small embedder, a blind Opus
  rating (share of 2s and 3s; off / insist, 2 sections / force, 2 /
  force, 3): kludge chat (40) 68% / 75% / 75% / 80%, its answerable 34
  62% / 71% / 71% / 76%, its absent 6 100% throughout, other tools (36)
  61% / 67% / 67% / 69%, absent-eval (20) 90% throughout. The bars were
  80% for the kludge chat (met) and 80% for the other tools (not met,
  69%); the absent questions stayed at 90%.
- `vendor/aalpaca-lite`: `GenOpts::ban_first` (KLUDGE-PATCH): token ids
  the first sampled token may not be (their logits -inf at step 0 only).
- `docs/slm/absent-eval.jsonl`: 20 held-out questions about features
  that do not exist (10 kludge, 10 for plyterm / ermine / tatami, the
  tool's name as the kind and no source), for `kludge slm eval --set chat
  --items`; checked against the training guides, the question index and
  the other eval sets for near-duplicates.

### Changed

- `slm dataset --set chat`'s refusal (`NOT_COVERED`) and `slm recall`'s
  whole-key matcher now live in kludge-agents' `local` module, shared
  with the second look (behaviour unchanged).

## [6.14.0] — 2026-11-05

Upgrading: `git fetch --tags && git checkout v6.14.0 && ./scripts/install.sh --upgrade && kludge server restart`; at work also download the new model with `gh release download models-v3 -R dhishumb/kludge -p 'llama3.2-3b-v3.tar.gz' && kludge fetch-models --llm --from llama3.2-3b-v3.tar.gz`; until then the installed v2 keeps running.

### Changed

- The local model's default is `llama3.2-3b-v3` (release `models-v3`,
  one tarball, sha256 `ca7e0381...240c`): `[router.local]`'s `model`,
  `release_tag`, `release_asset` and `sha256`, and the built-in
  `config` document's block. Blind ratings against v2, share of 2s and
  3s: kludge help chat 60% vs 50%, plyterm / ermine / tatami help 72% vs
  53%, commits 77% vs 70%.
- While `~/.kludge/models/llm/llama3.2-3b-v3/model.gguf` is missing, an
  installed `llama3.2-3b-v2` answers the default's turns, and `kludge
  server status` says so: `llm: llama3.2-3b-v2 resident (metal), 2.0 GB
  (llama3.2-3b-v3 not installed: kludge fetch-models --llm)` (the JSON's
  `llm.line` too). Only the default falls back - `model` absent or
  `"llama3.2-3b-v3"`, no `path`; a model or path you named never does.
  With neither installed, a local turn still answers `local: no model
  (kludge fetch-models --llm)`. A local session picks the model per
  turn, so the next turn after `fetch-models` runs on v3.

## [6.13.1] — 2026-11-05

Upgrading: `git fetch --tags && git checkout v6.13.1 && ./scripts/install.sh --upgrade && kludge server restart` (the HTTP history's full-text index is rebuilt once, by itself, on the first start).

### Fixed

- HTTP history drops the query string: a send recorded the request's
  URL without its Params rows (a request whose query came from a curl
  import or a Postman `url.raw` was recorded as `/login` while the
  server got `/login?api_key=...&page=2`). Every history entry - a send
  from the tab or `kl http send` - now keeps the URL exactly as it went
  on the wire (`{{KEY}}` resolved, the Params rows and a query API key
  in it). It is masked when shown: the history overlay's list and
  `loaded ...` line, `kl http history`, `kl http history show` and `kl
  http send --json`'s `url` show `?api_key=********` (`--reveal` on the
  history verbs shows it). The full-text index (`fts_http_history`)
  holds the masked URL only, so a secret query value is never indexed;
  a store's history index is re-derived once on the first start (only
  that index, at most 1024 rows). Older entries keep the URL they had.
- `kl http show <path>` showed a JSON request body's secret fields in
  clear (`"password": "..."`) while `history show` masked them: the body
  now gets `history show`'s rule (secret-named JSON fields in place, a
  form or text body by the free-text rule); `--reveal` shows it. `kl
  http curl` / `kl http code` still print the request with its secrets,
  as `yc` / `yC` copy it.

## [6.13.0] — 2026-11-05

Upgrading: `git fetch --tags && git checkout v6.13.0 && ./scripts/install.sh --upgrade && kludge server restart`.

### Changed

- `kludge slm dataset --set chat` builds v3 training lines on the real
  retrieval (docs/plans/help-accuracy.md design 6). Every line starts
  from the excerpts a live help turn retrieves. An answerable item (a
  key or guide question) whose source retrieval missed no longer always
  gets that source injected: a share of the answerable items keeps the
  miss - the real excerpts, answering "The excerpts I have don't cover
  that..." - and the rest are injected as before. The share is the
  hidden `--keep-miss <0..1>` (default 0.10, the dev miss rate: a miss
  stays a miss in about one item in ten), picked among the misses by
  `--seed`; `--keep-miss 0` injects every miss, `1` keeps every one.
  6.3's deliberate exclusion (one item in ten built without a source
  retrieval had found) is gone for answerable items - the real misses
  teach "not covered" now; absent items are built as before. The summary
  (first line of the output, `summary` in `--json` and `manifest.json`)
  names the answerable items retrieved / injected / kept missing, the
  absent count and the embedder; the manifest adds the retrieval
  parameters (`retrieval.questions`), the corpus hash and each missed
  question.
- The dataset retrieves from an index without the training items' own
  questions: the live index holds every train-guide question as
  retrieval text, so each guide item found its own section (9 misses in
  360). By default (hidden `--questions queries`, as `slm recall
  --questions queries` measures dev) only `help-queries.jsonl`'s
  questions are attached; `--questions all` is the live index and
  builds the earlier lines byte for byte. The live server's index is
  unchanged.
- The generated key questions skip a binding whose description holds
  backticks (as they skipped a key holding one): the editor's text
  objects ("Inside / around: `w` `W` ... `da(`, and in visual mode")
  made a broken question and keys of prose (`, and in visual mode.`).
  The set still fills `--n` from the other bindings.
- A dataset miss is the answer's, not the section's: an answer naming
  backticked keys misses only when one of them does not reach the model
  as a whole key (`slm recall`'s `keys` check, shared: the packed
  excerpts or the fixed prompt), whatever section carries it - every key
  there with the section left out is no miss and keeps its own answer
  (`keys_elsewhere`); one naming no key falls back to the section. The
  manifest reports `section_misses` and `answer_misses` (the ones acted
  on); an injection adds the source part that holds the keys the
  excerpts lack. The shipped set at `--n 400` with nomic: `answerable
  360 (retrieved 327, injected 0, kept missing 33; 33 answer misses (27
  section misses), keep-miss 0.1); absent 40; embedder
  ollama:nomic-embed-text` - under the 36 the 0.10 share asks, so every
  miss keeps it.

## [6.12.0] — 2026-11-04

Upgrading: `git fetch --tags && git checkout v6.12.0 && ./scripts/install.sh --upgrade && kludge server restart`.

### Added

- `kludge ask --dry-run [--json] ["<question>"]`: what an ask would use,
  with no retrieval and no agent call - the agent (name, kind, and
  whether `--agent`, `[search] ask_agent` or the chat's default chose
  it), the embedder (`[router.embeddings]` backend and model), the
  budget and the k per source. `--json` prints one
  `{"type":"plan","agent":{name,kind,source},"embedder":{backend,model},"budget":N,"k":{code,notes,http}}`;
  no agent is exit 1 with the reason. An `[search] ask_agent` naming no
  agent now says so (`no agent `x` in [[agents]] ([search] ask_agent)`)
  instead of `no agent configured`.
- `kludge ask --json`: a code `source` event carries `"root"`, the
  absolute path of its indexed root, after `ref`. Note and http sources
  and the plain `sources:` lines are unchanged.

### Changed

- `kl http history show <id>` masks secrets as `kl http show` does:
  credential and secret-named request / response headers
  (`Authorization: Bearer ********`, `Cookie`, `Set-Cookie`, `X-Api-Key`),
  secret query values in the URL, and a JSON body's secret fields by the
  DB view's rule (replaced in place: the body keeps its layout and key
  order); a non-JSON body gets the free-text rule (`password=********`).
  `kl http history` masks its URLs and search snippets the same way.
  `--reveal` shows everything; the JSON gains `"masked": true|false` (as
  `db get`), and a stderr line says when something was masked.
  `kl http show` now masks a `Cookie` / `Set-Cookie` header too, and no
  longer masks an empty value. The rule is one function,
  `kludge_storage::is_secret_header`, shared with the DB view and `kludge
  ask`.
- `kludge config export <doc>` honours `$KLUDGE_CONFIG_PATH` /
  `$KLUDGE_DEBUG_CONFIG` / `$KLUDGE_RULES_PATH` as the server does: with
  one set, it prints that file's text (a missing file: the built-in
  default) and says `config: from $KLUDGE_CONFIG_PATH <path>` on stderr.

## [6.11.0] — 2026-11-04

### Added

- `kludge server status --json`: the status as one object, the text one
  for one - `{server: {pid, version, protocol}, sessions: {attached,
  detached, list}, embeddings: {backend, model, dim, state,
  last_used_secs}, tables: [{table, rows, dim, model, backend, verdict,
  detail, state, progress}], reembed: {running, table, model, done,
  total, state} | null, index: {state, roots, detail, progress}, llm:
  {state, model, bytes, compute, error, line}, help_docs, store: {path,
  bytes}, threads}`. With no server it prints `{"server": null}` and
  exits 1; an unknown flag on `server status` is a usage error (exit 2;
  it was ignored). Protocol 19 (`ServerStatus::json`).

### Fixed

- `kludge notes search <q> --related` exited 1 whenever the vector side
  failed (the embedder down, the bundled model missing, the notes
  another dimension - `notes/items holds 768-dim embeddings, the query
  has 2048` - or the table busy re-embedding). It now falls back to the
  full-text hits (any word of the query, so a question still hits),
  prints `kludge: vectors unavailable: <reason>; text matches only` on
  stderr and exits 0; the JSON rows carry `"vectors": false`. Exit 1
  only when the text side finds nothing either.
- `kludge kg search` / `kg neighbourhood`, `!search` and chat RAG fell
  back to the text matches only when the query's *embed* failed; a
  failed *vector search* (another dimension, a table being re-embedded,
  any store error) was an error - `kg search` exited 1 with an eyre
  report on top. They now keep the text matches with the store's reason
  (`kludge: vectors unavailable: sqlite search: ... holds 768-dim
  embeddings, the query has 384; text matches only`), exit 0; `kg
  search --json` rows carry `"vectors": false` then. A `kg` failure is
  its one stderr line and exit 1, never an eyre report. The strict
  search (the DB view's `v`) stays loud.
- `kludge embeddings check` ignored a running server: during the
  server's re-embed it said MISMATCH and "start or restart the server".
  It now asks the server first: a table it converts is `reembedding`
  with `progress: {done, total}`, the verdict `reembedding`
  (`verdict: re-embedding by the server: n/m`), no fix, exit 0. With no
  server: MISMATCH and the fix, as before.
- During a code index re-embed `kludge kg search` said `(0 repos left)`
  while `kludge server status` said `index: re-embedding (1/1)`. Both
  now read the store: `index: re-embedding (1/1 repos, 75/302 chunks)`
  (kg search adds `- results may be partial until it ends`).
- The code index's re-embed progress was per repo only, and `embeddings
  check` called `coder/index/chunks` ok with only the rebuilt rows (75
  of 302) - or left it out right after a restart, the reset having
  dropped it. The reset now records the rows there were, who wrote them
  and the roots (`vec/reembed`); until the last root is current again
  the table is `re-embedding 75/302` (never ok) in `embeddings check`,
  `kludge server status` (text and JSON) and `kludge db list`, listed
  with 0 rows while dropped; a restart mid-rebuild resumes the roots
  left, and the record goes when it ends.

### Upgrading

`git fetch --tags && git checkout v6.11.0 && ./scripts/install.sh --upgrade && kludge server restart`
(protocol 19: the restart is needed).

## [6.10.0] — 2026-11-04

Upgrading: `git fetch --tags && git checkout v6.10.0 && ./scripts/install.sh --upgrade && kludge server restart`.

### Added

- `kludge ask "<question>" [--agent <name>] [--profile <p>] [--repo
  <root>] [--k n] [--budget <tokens>] [--json]`: a one-shot answer from
  what the store holds - the search modal's Ask from the shell. It
  retrieves in its own process (the code and notes around the question,
  every root or `--repo`, text matches only when the embed fails; the
  HTTP history's best rows), drops files named like secrets
  (`*password*`, `*secret*`, `*credential*`, `.env*`, `*.pem`, `*.key`),
  masks every secret-looking value (headers, query values, `key =
  value`, bearer tokens) before packing, and streams the agent's answer
  to stdout followed by its sources; `--json` gives JSON lines (`text`,
  `source`, `done` / `error`). `-` reads the question from stdin.
  Read-only; in the completions and `kludge --help`.
- `kludge_storage::mask_text`: the free-text masker behind it.

## [6.9.0] — 2026-11-04

Upgrading: `git fetch --tags && git checkout v6.9.0 && ./scripts/install.sh --upgrade && kludge server restart`.

The local help chat's retrieval, measured and fixed first
(docs/plans/help-accuracy.md, designs 1-5): the section holding the
answer now reaches the local model for 74% (nomic-embed-text) / 79%
(BGE-small) of the 34 eval questions, 41% / 41% before, and 78% / 87% of
the 23 with no near paraphrase in the question index (52% / 48%); no
question goes without excerpts (8 did).

### Added

- `kludge slm recall [--set dev|eval] [--budget 700] [--json]`: builds
  the help index as the server does, with the configured
  `[router.embeddings]`, and reports per set how often a part of each
  question's source section is in the excerpts (`recall`), its rank
  (`mrr@20`), the questions with no excerpt (`empty`) and those whose
  reference answer's keys all reached the model (`keys`), then the misses
  with what came instead. `dev` (the training guide questions plus 200
  generated key questions) is for tuning, `eval` (`chat-eval.jsonl`) is
  held out; no `--set` runs both. Hidden flags sweep the tunables
  (`--vec-weight`, `--chunk-words`, `--max-bindings`, `--max-excerpts`,
  `--max-per-section`, `--section-tokens`, `--floor`, `--questions`,
  `--attach`, comma lists, one row per setting) and `--skip <id,...>`
  adds the eval set without those items.
- A question index: `docs/slm/help-queries.jsonl`, 1,253 questions over
  421 sections in users' words ("fire off a request", "stage just one
  hunk"), plus the training guide questions, attached to every part of
  their sections as retrieval text - their own BM25 field adds a quarter
  of its score to the text's, and a part's cosine is its text's or its
  best question's. Never packed into the
  prompt. A question near an eval one (token Jaccard 0.8) is refused by
  the set check.
- Every local help answer ends with one line naming its excerpts'
  sections, best first, at most three: `sources: Git tab > Review view
  (docs/guides/git.md), Git tab - Preview pane (key reference)`. Copilot
  (full help) gets none.

### Changed

- The local agent's excerpts are no longer 6.3's (its system prompt still
  is, byte for byte - the golden test).
- No relevance floor: a question routed to a help agent always gets
  excerpts ("whats the key for go to definition" and "make the database
  file smaller" got none), except a question of only general programming
  words ("write unit tests for this") with a selection or file attached.
- Smaller chunks (80 words, 6 bindings; were 180 and 25), up to 12
  excerpts with at most two parts of one section, chosen with `slm
  recall` on dev for both embedders.

### Upgrading

Nothing to run: the corpus hash moves (the question index, the chunking),
so the server embeds the help index again on the first retrieved
question after the upgrade (about 1,250 more texts than before; that
turn is lexical only meanwhile).

## [6.8.0] — 2026-11-04

### Added

- `kludge embeddings check [--json]`: builds the embedder from
  `[router.embeddings]`, embeds one probe and compares every vector table
  with it - the embedder (`bundled bge-small-en-v1.5 (384-dim)`), the
  probe's time (a model load included), each table's rows, dimension and
  the model that wrote it, and a verdict. Exit 1 on a failure or a
  mismatch, with the fix in one line (`kludge fetch-models`, a config
  edit, or the server's own re-embed). Read-only; in the completions.
- `kludge server status` names the embedder and why it can't embed:
  `embeddings: bundled bge-small-en-v1.5 (384-dim), resident | unloaded
  | failed: <reason> | disabled: <reason>`, then one line per vector
  table (`notes/items  3 rows  768-dim  nomic-embed-text  MISMATCH -
  re-embedding 2/3` while it converts, `MISMATCH - queued` / `MISMATCH -
  waiting: <reason>` otherwise, `... ok`). `kludge db list` shows each vector table's
  dimension and model.

### Fixed

- Every vector search found nothing on a store written by another
  embedder (notes embedded with `nomic-embed-text`, 768-dim, searched
  with the bundled `bge-small-en-v1.5`, 384-dim: `'notes/items' holds
  768-dim embeddings, the query has 384`), and `kludge notes import` /
  `kludge kg index` skip unchanged items, so nothing ever re-embedded
  them. kludge now records which model wrote each vector table, and the
  server re-embeds a table another model wrote by itself, in the
  background, attached terminals or not - at start, after a config change
  to `[router.embeddings]`, and when the model becomes available: the notes from their text,
  swapped in one transaction (no note is ever lost), the code index root
  by root (`index: re-embedding (1/3)` on the status row). A change
  between two models of the same size (whose searches ran but ranked
  garbage) re-embeds too. Meanwhile a search says `re-embedding for
  <model>: n/m`.
- The server's embedder no longer needs a restart: a saved config that
  changes `[router.embeddings]` (Settings, `!reload`, `kludge config
  import`) swaps it for every tab, the chat and the index; a bundled
  model whose files were missing at start is found within 30 s of
  `kludge fetch-models` (which now says so); a model that failed to load
  is tried again on the next use a minute later.

- The index's upgrade pass and git watch run with no terminal attached
  too (they waited for a session before).

### Upgrading

`git fetch --tags && git checkout v6.8.0 && ./scripts/install.sh --upgrade && kludge server restart`.

- A store whose vectors another embedder wrote re-embeds by itself on
  the first start of this release (the status row and `kludge server
  status` show the progress); nothing to run. Tables written before
  this release carry no record of their model: one whose dimension is
  the active model's is assumed to be its vectors and recorded, not
  re-embedded.

## [6.7.0] — 2026-11-04

Upgrading: `git fetch --tags && git checkout v6.7.0 && ./scripts/install.sh --upgrade && kludge server restart`.

### Added

- **Vector** mode in the workspace search modal (`<leader> f`, then
  `Tab` twice; the order is Files, Text, Vector, RAG, Ask): the query
  by meaning against every indexed root's code chunks - not only the
  current root - and every note, nearest first, one list. Rows read
  `0.62  code  repo:path:start-end  kind symbol` and `0.58  note
  <title>`; the preview is the file at the chunk's line or the note's
  body; `Enter` opens the code in the Editor at that line, or the note
  in the Notes tab. When it cannot answer it says why where the results
  would be: the embedder's reason, the store's error (a dimension
  mismatch names both dimensions), or `nothing indexed yet - i indexes
  this root, kludge notes import adds notes`.

### Fixed

- Notes `s` (vector search) read `search auth (0 hits)` from the first
  key typed - before `Enter` had run anything - and a search that failed
  (the embedder down or timing out, notes embedded at another dimension)
  showed the same `0 hits`. The title now says `(Enter searches)` until
  the query has run, then `(N hits)` or `(failed: <reason>)`, with the
  reason in the status line too. `j` / `k` can be typed into the query
  (`Up` / `Down` move through the hits).
- A note save whose embed failed closed the editor and dropped the
  edit. The editor stays open with the text, still unsaved, and says
  `not saved: embed failed - <reason>; text kept`.
- A chat turn whose RAG found nothing, failed or fitted nothing went out
  without context and said nothing; the transcript now gets one line,
  `rag: skipped - <reason>`.
- When the embedder fails, `kludge kg search`, `kludge kg
  neighbourhood`, `!search`, `!agent`, `!design`, the chat's RAG and the
  search modal's RAG keep the full-text matches instead of failing
  outright, and say `vectors unavailable: <reason>; text matches only`
  (the CLI on stderr, exit 0; exit 1 only when nothing matched either).

## [6.6.2] — 2026-11-04

Upgrading: `git fetch --tags && git checkout v6.6.2 && ./scripts/install.sh --upgrade && kludge server restart`.

### Changed

- Cloud > Valkey: connecting no longer lists every key. A connect reads
  one `SCAN` page (`COUNT 1000`; on a cluster, from the first primary
  with keys - never a walk of every primary) to draw the namespace tree,
  selects its first group and lists that group's keys (`SCAN MATCH
  <group>*`, paged as before). When the sample holds no group (no key
  with a `:`, or an empty keyspace) nothing is listed and the keys pane
  says `pick a group, or * for all keys`. `*  all keys` stays in the left
  pane and lists everything, as before, once you pick it. `Enter` again
  on the connection in use keeps your group when it is still there;
  another connection starts on its own first group. Standalone and
  cluster behave the same; the `one node: topology not readable` footer
  still shows. `kl cloud valkey keys` is unchanged (`*`, `-n 200`).

## [6.6.1] — 2026-11-04

Upgrading: `git fetch --tags && git checkout v6.6.1 && ./scripts/install.sh --upgrade && kludge server restart`.

### Fixed

- HTTP tab: OAuth 2.0 tokens follow the profile's user. With one client
  id and token URL and a different `USERNAME` / `PASSWORD` per profile
  (local / dev / qa), a request sent under dev and then under qa sent
  dev's user's token, saved on the request, until it expired (and could
  refresh qa with dev's refresh token). A request's token now remembers
  the config it was fetched for (the token URL, client, secret, grant,
  scope, user and password as the profile resolves them) and is used only
  under a profile that resolves the same: otherwise the shared token
  cache's token for this profile's user, else a fetch, and the other
  user's refresh token is never sent. Switching back reuses the first
  user's cached token with no fetch; one user in two profiles still
  shares one token. The same holds for `kl http send` / `token` / `show`,
  `yc` / `yC` and the Auth pane (`(no token for this profile yet)`), and
  the Postman export leaves a fetched token out. A token pasted with no
  token URL is sent as before. Token presets were already per user. After
  the upgrade, a saved request's first send per profile does one cache
  lookup or token fetch.

## [6.6.0] — 2026-11-04

The Cloud tab's Valkey client understands Valkey Cluster (an ElastiCache
configuration endpoint): keys on another shard open, and the key list
covers every primary (docs/plans/valkey-cluster.md).

### Fixed

- The Valkey view on an ElastiCache **cluster** (a `clustercfg.*`
  configuration endpoint): a key owned by another shard opened as a
  final `valkey: MOVED 9684 ...` error, and `SCAN` listed only the node
  that took the connection. The in-crate client is cluster-aware now:
  `CLUSTER SLOTS` once per connection (cached 60 s, in memory), every
  keyed read routed to its slot's primary, a pipeline split per node with
  the replies kept in order, `MOVED` / `ASK` followed (at most three a
  command, loops caught; the error says `cluster redirect handling
  exhausted for slot N`), a list and a detail connection per node, and
  `SCAN` across every primary - so the key list, the tree, `R`, the
  watch, the value search, the export, `kl cloud valkey keys` / `get` and
  the HTTP tab's `[http.providers]` reader see the whole cluster. Every
  node authenticates as the endpoint does (password / ACL, or a fresh IAM
  token for the same cache); a cluster with a database other than 0 is
  refused. A standalone server answers `CLUSTER SLOTS` with `cluster
  support disabled` once per connection and is otherwise unchanged. When
  `CLUSTER SLOTS` is refused with `NOPERM` (a restricted ACL user) or as
  an unknown command (a proxy), nothing gets worse than 6.3.1: reads go
  to the endpoint, a `MOVED` / `ASK` is still followed and its slot
  remembered, and the key list covers the one node reached - the status
  line says `cluster topology not readable (NOPERM): listing one node
  only` once and `kl cloud valkey keys` prints it on stderr. Any other
  refusal of `CLUSTER SLOTS` is shown as an error
  (docs/plans/valkey-cluster.md).

### Upgrading

`git fetch --tags && git checkout v6.6.0 && ./scripts/install.sh
--upgrade && kludge server restart`. The protocol is unchanged (v18);
keep the saved `clustercfg.*` endpoint - nothing else to do. A standalone
server behaves as before.

## [6.5.0] — 2026-11-04

The trained local model is the default `[router.local]` model and installs
from a downloaded file; the local help chat can answer for other tools
from their docs (docs/plans/help-other-tools.md); an HTTP request open in
a second window follows a save made in the first.

### Added

- `kludge fetch-models --llm --from <file>...` installs the local model
  from files already on disk - the release asset, or its parts in order -
  through the download's own path: one sha256 over them against
  `[router.local] sha256` (a mismatch installs nothing, exit 1), then
  unpacked into `~/.kludge/models/llm/<model>/`. The files are left where
  they are; `--force` re-installs. Completions offer the flag.
- A `--llm` download that GitHub answers with 404, 401 or 403 adds the
  way round a private release: `the release may be private: download
  llama3.2-3b-v2.tar.gz yourself (gh release download models-v2 -R
  dhishumb/kludge -p 'llama3.2-3b-v2.tar.gz', or the release page) and
  run kludge fetch-models --llm --from llama3.2-3b-v2.tar.gz`.
- `[[chat.help_docs]]` (`name`, `about`, `docs`): a tool whose docs a
  `help = "retrieved"` agent (the local model) also answers from - files,
  or directories whose `*.md` files are taken (`CHANGELOG*`, `CLAUDE.md`
  and dot-files skipped). Absolute or `~/` paths only; a relative path, a
  duplicate or bad name, or `kludge` as a name is refused naming the
  line. The files are read on the chat's prepare worker on the first
  retrieved question and re-read when their size or time changes; a file
  over 256 KB is skipped and a tool stops at 1 MB, both counted. Their
  excerpts are headed with the tool's name (`plyterm > User guide >
  Panes`), and the fixed system prompt names the tools in one paragraph.
- `kludge server status` prints `help docs: plyterm 4 files, ermine 3
  files (1 missing)` when help docs are configured.
- `kludge slm eval --set chat --items <file>` takes items about the
  configured tools (`kind` the tool's name, `source`
  `<tool>:<path>#<heading>`); `slm bench --set chat` measures with the
  config's tools in the corpus and the prompt.

### Changed

- `[router.local]` names the published model by default: `model =
  "llama3.2-3b-v2"`, `release_asset = ["llama3.2-3b-v2.tar.gz"]` and its
  `sha256` (`models-v2` on `dhishumb/kludge`). Nothing loads or downloads
  because of it: the model is read only on a `kind = "local"` agent's
  turn, and no agent is local unless the config says so.
- `docs/guides/local-model.md`: the private-repo route (`gh release
  download` then `--from`), and the home rating of 2026-11-04 (share of
  2s + 3s): commits v2 80% vs vanilla 47% (bar 70%: passes), chat v2 42%
  vs vanilla 50% (bar 80%: not yet). The recommended local roles are
  `commit` / `pr_comment`; `help` is opt-in while retrieval is improved.
- HTTP: unsaved is evident. The request pane's border says ` unsaved -
  S saves ` (yellow) while the tab in front has unsaved edits, a send
  from such a tab says `sent unsaved edits - S saves them for every
  window`, and `S` says `saved - every window has it now`. The request
  pane's `?` Here section leads with what `S` shares. See
  `docs/guides/http.md`, "Saving and other windows".

### Fixed

- HTTP: a request open in a second window kept its old copy after the
  first window saved it, so a send there went out with the old URL,
  headers or body. An open request tab with no unsaved edits now takes
  the saved request as soon as the other window's save lands - the tab
  in front and the ones behind it, response and sub-tab kept. A tab with
  unsaved edits keeps them and is marked `+!` (`saved in another window
  since your edit - S overwrites it`); a request deleted or renamed in
  the other window leaves the tab an unsaved draft.

### Unchanged

- With no `[[chat.help_docs]]` the local agent's system prompt and
  excerpts are byte for byte 6.3's (a golden test), and Copilot's
  (`help = "full"`) prompt never gets the tools' docs.

### Upgrading

`git fetch --tags && git checkout v6.5.0 && ./scripts/install.sh
--upgrade && kludge server restart`. The protocol is unchanged (v18).
A saved `config` document whose `[router.local]` block sets `model =
""`, `release_asset = []`, `sha256 = ""` (the 6.0-6.3 template's lines)
keeps them: delete those three lines in `kludge config edit` to take the
new defaults. Then, where the release download gets a 404: `gh release
download models-v2 -R dhishumb/kludge -p 'llama3.2-3b-v2.tar.gz' &&
kludge fetch-models --llm --from llama3.2-3b-v2.tar.gz`.
To try the help chat for other tools, add a `[[chat.help_docs]]` table per
tool (docs/guides/local-model.md, section 4); removing it is the rollback.

## [6.4.0] — 2026-11-04

### Added

- `kludge http import --curl <cmd|-> [--collection <name>] [--folder
  <a/b>] [--name <request name>] [--replace] [--dry-run] [--json]`: the
  request goes into the collection and folder you name (both made when
  missing; default still the `curl` collection's root) under the name
  you give (default still `METHOD /path`). A `--name` already used in
  that folder exits 1 with one line naming it, nothing written;
  `--replace` overwrites it in place. `--dry-run` parses only - no
  store, no server - and prints the method, URL, name, headers, query,
  a 200-character body preview and the auth kind, every secret value
  masked by the `kludge db get` rule. `--json` prints `{collection,
  folder, name, path, created_collection}`, `path` exactly as `kludge
  http ls` prints it. `kludge http import --help` prints the usage (it
  was `unknown flag --help`).
- `kludge http ls --json` rows add `collection`, `folder` (`null` at the
  root) and `name`: a request name may hold `/` (`POST /v1/items`), so a
  script never needs to split `path`.

### Changed

- `kludge http import --curl` with a server running sends the command
  over the socket (`ClientMsg::HttpCurlImport`) instead of writing it
  to a temp file first; the server saves the request before it replies,
  so a `kludge http ls` started after `import` exits lists it. The
  server's log names the request's path, never the command.
- Shell completion: `kludge http ls` / `hurl` no longer offer a request
  name's `/` as a folder (`curl/POST `); `import --curl` completes
  `--collection` and `--folder`.

### Upgrading

`git fetch --tags && git checkout v6.4.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Protocol 18** (`HttpCurlImport` /
`HttpCurlImported`): the restart is needed; an old server refuses the
new client with that advice. Nothing else to do.

## [6.3.1] — 2026-11-04

### Fixed

- `scripts/slm/build-model.sh` ran only under a newer bash: macOS's
  bash 3.2 stopped at the training step with `resume[@]: unbound
  variable` (an empty array under `set -u`) when no `--resume-adapter`
  was given. The empty array now expands to nothing.

### Changed

- `docs/guides/local-model.md` gives the `chat_budget_tokens` sweep's
  numbers. The default stays 700: on the home M1 Max (Metal, Llama 3.2
  3B) a chat answer's first words come at 1.08 s p50 with 700 and
  1.55 s with 1,000, which leaves no room for a Mac that reads prompts
  up to a third slower.

### Upgrading

`git fetch --tags && git checkout v6.3.1 && ./scripts/install.sh
--upgrade && kludge server restart`. The protocol is unchanged (v17);
nothing else to do.

## [6.3.0] — 2026-11-04

The in-process local model answers chat turns: questions about kludge
and small unit tests (docs/plans/local-chat.md). Nothing changes until a
`kind = "local"` agent holds the `help` role; Copilot's prompt is byte
for byte what it was.

### Added

- `[[agents]] help = "full" | "retrieved"`: how a `help`-role agent gets
  the key reference. `retrieved` (the default for `kind = "local"`) is a
  short fixed system prompt (what kludge is, how to answer, the tabs, the
  global keys - about 1,000 tokens, the same every turn so the model reads
  it once) plus a few excerpts of the key reference and the guides
  retrieved for each question, up to `[router.local] chat_budget_tokens`
  (700). `full` (every other kind's default) is the whole reference, as
  before.
- The reference ships in the binary (`help_reference.md`, kept current by
  a test) with the user guides; the excerpts come from an in-memory index
  (word matching fused with the shared embedder's vectors), built on the
  first such turn on its worker and cached in the database
  (`chat/help_vectors`); a question that is not about kludge gets none.
- A local chat turn whose message would pass `[router.local]
  max_prompt_tokens` goes to `[router] fallback`, saying why (`local:
  4,100-token context > 2,500 - via copilot (send just the function:
  ...)`); a local turn that fails (no model file, a failed load, a prompt
  over the model's window) falls back once, as a timed-out one does.
- `[router.local] chat_rag_tokens` (0): code RAG for a local chat turn,
  off by default.
- The local model counts a prompt with its own tokenizer and refuses one
  that leaves no room for the reply (one notice, never a cut prompt), and
  stops a reply that repeats the same phrase a third time (`local:
  stopped a repeat`, the first copy kept).
- `kludge slm eval --set chat | tests` (over `docs/slm/chat-eval.jsonl` /
  `tests-eval.jsonl`), the chat's own turn run headless; Python tests are
  run with `pytest` for the rater when it is installed.
- `kludge slm dataset --set chat`: training lines built by the same
  functions as a live turn, from the key tables and
  `docs/slm/chat-train-guides.jsonl`, the eval questions held out.
- `kludge slm bench --set chat | tests`: the chat turn's timings per
  excerpt budget, the cold costs.
- `scripts/slm/build-model.sh`: `--data` more than once (the sets
  mixed and shuffled), `SAVE_EVERY` (100) and `--fuse-best` (fuse the
  checkpoint with the lowest validation loss).

### Changed

- A `help`-role `local` agent no longer gets the chat's code RAG (2,000
  tokens) unless `chat_rag_tokens` asks for it.

### Upgrading

`git fetch --tags && git checkout v6.3.0 && ./scripts/install.sh
--upgrade && kludge server restart`. The protocol is unchanged (v17).
Nothing else to do: the help index builds itself on the first local help
turn. To move kludge questions to the local model, add `"help"` to the
`local` agent's roles (docs/guides/local-model.md, section 4); removing
it again is the rollback.

## [6.2.0] — 2026-11-03

**6.2.0** (minor): `kludge db rows` / `db get` (read-only, for the Pluck
app) and one masking rule shared with the DB view, which closes the
view's plain-text profile secrets.

### Added

- `kludge db rows <table> [--prefix <key>] [-n 200] [--after <key>]
  [--json]`: rows in key order as `key  bytes  preview` (the value on one
  line, cut at 120 characters), `next: <key>` while more follow (pass it
  to `--after`). `kludge db get <table> <key> [--reveal] [--json]`: one
  row's value, pretty JSON, else the text, else `(binary, N bytes)`.
  Both read the store read-only (never through the server, no terminal
  needed), follow the quick-access contract (`--json`, exit 1 for a
  missing table / key or a full-text index, exit 2 for a usage error),
  show a vector table's payload without its embedding and a non-text key
  as `hex:<hex>`, and complete in the shell (verbs, flags, table names).
  For the Pluck app.
- One masking rule (`kludge_storage::mask_value`) for `db rows` / `get`
  and the DB view's Detail: every string of `cloud/creds`,
  `cloud/valkey`, `http/oauth_tokens`; any `key` / `value` pair by the
  `profile show` rule (`kludge_profiles::is_masked_var`: flagged secret
  or a secret-looking key) - a profile's vars, an HTTP request's headers
  and params (`X-Api-Key`, `Authorization`, `Cookie` masked, `Accept` shown); any `password` /
  `token` / `api_key`-like field in any JSON row; a profile's cookie
  values (session cookies are credentials). `get --reveal` shows the
  value.

### Fixed

- The DB view showed `env/profiles` secrets (flagged secret vars, an
  `API_TOKEN`, cookie values) and secret request headers / params in
  plain text in the Detail; they are `********` now, `r` reveals them as
  it does a stored token, and the chat gets the masked form.
- An unknown or malformed `kludge db` subcommand exits 2 (a usage
  error), as the other areas do; it exited 1.

### Upgrading

`git fetch --tags && git checkout v6.2.0 && ./scripts/install.sh
--upgrade && kludge server restart`. The protocol is unchanged (v17).

## [6.1.0] — 2026-11-03

**6.1.0** (minor): the two dead legacy stores leave the build: the 3.x LanceDB migrator
(on by default since 4.0, meant to go in 4.1) and the pre-v2 sled
reader (compiled into every build). Nothing a current store uses
changes.

### Removed

- `kludge migrate-lance`, `kludge db restore-lance` and `kludge
  migrate-sled`, their help text and completions. The words now end as
  the unknown-argument error.
- The cargo feature `lance-migrate` (kludge-core, kludge-storage), the
  first-start migration and its `<db>.migrating` wait in the client,
  `StorePaths` / `MigrateOptions` / `open_with` (now `open_at(db)`;
  `OpenedStore` lost its `notes` / `log` and its `Option` around the
  SQLite store), the `SledStore`, and the deprecated
  `KLUDGE_LANCE_PATH` alias (`KLUDGE_DB_PATH` is the one variable).
- The dependencies `lancedb`, `arrow`, `arrow-array`, `arrow-schema`
  and `sled`, plus `futures` / `tokio` in kludge-storage (only the
  migrator used them): Cargo.lock from 865 packages to 655, the release
  `kludge` binary from 81,103,344 bytes to 39,426,096 (macOS arm64).
- `scripts/compare-lance-sqlite.py` (the migration's checker).

### Added

- A refusal instead of an empty database: a home with a live
  `~/.kludge/lance/` (a `lance.bak-*` backup does not count) or a sled
  `~/.kludge/db/` and no `kludge.db` stops the server, `--standalone`,
  the client (before it spawns a server) and every CLI command that
  opens the store, exit 1, with `a 3.x store is at ~/.kludge/lance and
  this build no longer reads it: install v6.0.1 once (git checkout
  v6.0.1 && ./scripts/install.sh --upgrade && kludge server start) to
  convert it, then upgrade - or move it away to start with an empty
  store` (sled: the same, with `kludge migrate-sled`). `install.sh
  --upgrade` warns the same way. `kludge-core` `legacy_store.rs`.
- `kludge-storage` `guard_tests::no_legacy_store_crates`: fails when a
  `lance*` / `arrow*` package or `sled` is back in `Cargo.lock` (it
  replaces the test that kept Lance names inside the migrator's files).

### Upgrading

`git fetch --tags && git checkout v6.1.0 && ./scripts/install.sh
--upgrade && kludge server restart`. Anyone still on 3.x (a
`~/.kludge/lance/` and no `kludge.db`) or on a pre-v2 sled store must
pass through v6.0.1 first: install it, start the server once (sled:
`kludge migrate-sled`), then upgrade. The protocol is unchanged (v17).

## [6.0.1] — 2026-11-03

**6.0.1** (patch): the home-side model build tools. Nothing in the
binary changes.

- `scripts/slm/build-model.sh`: LoRA train (mlx-lm, prompt masked) ->
  fuse -> GGUF -> Q4_K_M -> the tarball `kludge fetch-models --llm`
  installs, split into byte-exact `.part1` / `.part2` over 1.9 GiB, with
  `SHA256SUMS` and the `[router.local]` `release_asset` / `sha256` lines.
  `--no-train` converts a vanilla base; `RESUME_ADAPTER`, `GRAD_ACCUM`
  and `MAX_SEQ` cover a run that crashes or runs short of GPU memory.
- `scripts/slm/rate-drafts.py`: blind-rate a `kludge slm eval --no-rate`
  file later, with the same summary as `slm eval`.
- `scripts/slm/README.md`: one-time setup (venv, llama.cpp's converter
  at the brew bottle's commit, the bases), use, output.

### Upgrading

`git fetch --tags && git checkout v6.0.1 && ./scripts/install.sh
--upgrade && kludge server restart`. The protocol is unchanged (v17).

## [6.0.0] — 2026-11-03

**6.0.0** (major): kludge can run a small language model inside the
server, with no ollama and nothing else to start, for commit messages
and PR text. A major version because it adds a large vendored engine
and changes how the Git tab picks the agent for a draft. With no model
configured (the default), drafts behave exactly as in 5.19.

### Upgrading

`git fetch --tags && git checkout v6.0.0 && ./scripts/install.sh
--upgrade && kludge server restart`. The protocol is unchanged (v17).
Nothing else to run. The first build after the upgrade takes longer: the
engine is about 40,000 lines of vendored Rust plus Metal shaders.

### Added

- **`kind = "local"` agents** (feature `bundled-llm`, on by default): a
  GGUF model run in-process by `vendor/aalpaca-lite`, copied from
  aalpaca 6252f9b. Metal on Apple silicon, with a CPU fallback. Nothing
  loads until the first local turn; the model is dropped after
  `[router.local] idle_unload_minutes` (15) without one. `kludge server
  status` shows whether it is loaded and how much memory it holds.
- **`[router.local]`**: the model, the release it comes from, the
  context window, the reply cap, and the size limits below. Empty by
  default: a local agent with no model says `local: no model (kludge
  fetch-models --llm)` and the next agent drafts.
- **`kludge fetch-models --llm`**: downloads the model release (split
  into parts over GitHub's 2 GiB limit, joined, sha256-checked).
- **`kludge slm dataset | eval --set commits | bench`**: build training
  pairs from a repo's history, rate drafts blind, time the model. See
  `docs/guides/local-model.md`.

### Changed

- **Git drafts try every agent with the role, in config order**, before
  the ollama rescue (they used to try only the first). A `local` agent is
  skipped for a change over `max_changed_lines` (300) or a prompt over
  `max_prompt_tokens` (2500). Identical hunks across files count once,
  and lockfiles and binaries not at all, so a one-line change to 30
  files is small. The status line says why: `drafting via copilot (412
  distinct lines > 300 for local)`. Other agents get the same prompts
  as in 5.19, byte for byte.

## [5.19.1] — 2026-11-03

**5.19.1** (patch): a pull request created from the Git tab now has its
URL copied to the clipboard.

### Upgrading

`git fetch --tags && git checkout v5.19.1 && ./scripts/install.sh
--upgrade && kludge server restart`. Nothing else to run.

### Changed

- **A created PR's URL goes to the clipboard.** After `gh pr create`
  (from the PR editor or the ship pipeline) the status line reads `PR
  #123 created: <url> (copied)`. The copy goes to the clipboard of the
  machine the server runs on, through the same path as the Git tab's
  `y` keys. If it fails, the URL stays on the line with the reason
  (`copy failed: ...`) and the PR still counts as created.

## [5.19.0] — 2026-11-02

**5.19.0** (minor): `kludge profile show`, `set` and `unset`, to read a
profile with its secrets masked, change one key, or remove keys from a
script (Pluck's profile editor), without opening a session.

### Upgrading

`git fetch --tags && git checkout v5.19.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Restart the server**: the
protocol moves to v17 (the new `EnvEdit` message), so a 5.18 server
refuses a 5.19 client until it is restarted. Nothing else to run.

### Added

- **`kludge profile show <name> [--http|--env|--all] [--reveal] [--json]`.**
  One `part  KEY  value` row per variable, in the profile's order (http
  first). Secret values show as `********` unless `--reveal`, by the
  same rule as `kl http show`: flagged secret, or a key that looks like
  one. JSON: `[{part, key, value, secret, masked}]`.
- **`kludge profile set <name> <KEY> [--http|--env] [--secret|--plain]`.**
  The value comes from stdin only, never the command line, so it never
  shows in `ps`. One trailing newline is dropped, and a terminal on
  stdin is refused rather than prompted. It creates or overwrites the
  key, never the profile. Without a flag, a new key's secret flag
  follows the usual rule and an existing key keeps its own.
- **`kludge profile unset <name> <KEY>... [--http|--env]`.** All or
  nothing: one missing key, or a key in both parts with no flag to say
  which, exits 1 with every offender named, and nothing is removed.
- Both edits go through the server when one runs, so every session
  sees the change at once; none of the three verbs ever prints or logs a
  value it was not asked to reveal.

### Changed

- A malformed `kludge profile` command (unknown verb, bad `import` /
  `export` arguments) now exits 2, the usage code the other CLI verbs
  use, instead of 1. The message is unchanged.

## [5.18.0] — 2026-10-30

**5.18.0** (minor): `:wa` saves every buffer in the Editor; the Git tab
shows a file saved elsewhere as soon as you come back to it; a profile
that names its buckets or tables never lists the account's (whichever
key names them); new `kludge cloud login`, `kl http presets` and `kl
http token --preset` for scripts (Pluck's Kludge menu).

### Upgrading

`git fetch --tags && git checkout v5.18.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** The protocol
is unchanged (v16).

### Added

- **`:wa` / `:wall`, `:wqa` / `:xa`, `:qa` / `:qa!` in the Editor.**
  `:wa` writes every changed file the Editor holds, shown in a pane or
  not, through the same save as `:w` (`wrote 3 files`; scratch buffers
  are skipped and counted; one failed write is named and the rest still
  land). `:wqa` writes all, then closes all when every write succeeded;
  `:qa` refuses while anything is unsaved, `:qa!` discards. In an edit
  session (`kludge` as `$GIT_EDITOR`) `:wqa` and `:qa!` end it with 0.
- **`kludge cloud login [profile] [--vault] [--json]`.** The profile's
  credentials only - a stored set while valid, else `CLOUD_LOGIN_CMD`,
  stored - with no AWS call: `logged in: stored, 54m left`; JSON
  `{profile, source, expires_at}`. `--vault` adds Vault's IAM login
  (the lease, never the token). No terminal needed.
- **`kl http presets [--json]`.** The profile's token presets: prefix,
  grant, the token host, a cached token's expiry. Never fetches, no
  secret.
- **`kl http token --preset <PREFIX>`.** A preset's token without a
  request, the same cache and lock as `kl http token <path>`.

### Fixed

- **`:wa` saved nothing.** It was not an editor command: the status line
  said so in red and nothing was written.
- **The Git tab never noticed changes made elsewhere.** It re-read the
  status only on `r` (or a new session), so a file saved in the Editor
  stayed missing from Status no matter how often you came back. Every
  tab switch now tells the tab in front (`Tab::activated`), and so does
  a client reattaching; Git refreshes then (not when one is already
  running), and an open staged / unstaged review reloads too, the
  cursor kept on its file.
- **A profile naming its buckets / tables could still list the
  account's.** `AWS_S3_BUCKET_PREFIXES` and the legacy
  `AWS_DYNAMODB_TABLES` applied only after a refused `ListBuckets` /
  `ListTables`, and `kludge cloud check` ignored the prefixes and called
  `ListBuckets`. Any of `S3_BUCKETS`, `AWS_S3_BUCKET_PREFIXES`,
  `DYNAMODB_TABLES`, `AWS_DYNAMODB_TABLES` now scopes the profile up
  front - the panes, Adapt, `check` (its line names the key), `kl cloud
  s3 ls` / `ddb ls`, completions; only a profile naming none lists.
- **A timed-out login command lost its output.** `CLOUD_LOGIN_CMD`
  waiting on a prompt (an MFA code on the terminal) failed with only
  `timed out after 60s`; the message now carries what it printed
  (redacted), e.g. `...: signing in with ******** | Enter MFA code:`.
- **A Git test raced the clock under the full gate** (it waited for a
  quiet second rather than the Log it checks); it waits on the state.

## [5.17.0] — 2026-10-29

**5.17.0** (minor): mark several files in the Git tab's Status pane
and discard (or stage / unstage) them together; the auto-generated PR
description is written from the diff, with notes for reviewers,
instead of retelling the commit history; the HTTP tab exports hurl
(`X` for a collection, `yC` for the request in front).

### Upgrading

`git fetch --tags && git checkout v5.17.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** The protocol
is unchanged (v16).

### Added

- **Marks in the Git tab's Status pane.** `m` marks the file under the
  cursor and moves down, `*` marks every file (again with all marked:
  clears), `Esc` clears. While anything is marked, `d` discards the
  marked files after one `y/N` (`discard 7 files (2 untracked deleted)
  ?`: tracked files restored in one `git restore`, untracked deleted;
  conflicted ones skipped and said so), and `s` / `u` stage / unstage
  them. A marked row shows `*` before its status; the title counts
  them. Marks survive a refresh and drop files that left the list.
- **hurl from the HTTP tab.** `X` in the Collections tree offers `hurl
  file` beside Bruno / Postman / OpenAPI: the collection as one `.hurl`
  file (`{{KEY}}` kept, no profile value written). `yC` offers `hurl`
  after the five languages: the request in front - an unsaved edit
  included - on the clipboard. What hurl cannot express (scripts,
  Digest / NTLM / SigV4, some checks) is counted on the status line
  with the first one named. Checked against a real hurl 8.1.0: the
  golden file runs green, and `hurlfmt` parses the export of all 48
  saved requests of a real store.

### Changed

- **The auto-generated PR description comes from the diff.** Creating
  a PR (`n`, then `p` in the review) and the ship pipeline's PR step
  used to hand the model only the commit subjects and a stat, and ask
  it to narrate them - so the description retold the commit history.
  The prompt is now a size-capped sample of the diff (80 lines per
  file, ~12 000 characters, lock / generated / binary files named
  instead of shown, the whole prompt under 16 KB for an 8k-token
  context), with the commit subjects last as context only. The model
  writes a title, a summary of what changed and why, the changes by
  area, and a `Notes for reviewers:` list (risky spots, what to test).
  The draft uses the review's own range (merge base to HEAD); merge
  commits - a merge of the base into the branch - are left out of
  both.

### Fixed

- **`d` on a file deleted in the work tree** (` D` in Status) did
  nothing; it restores the file now.
- **Tests wrote the user's `~/.kludge/draft.log`.** The Git tab's
  draft log is off until the server or standalone start turns it on,
  so no test writes it; the file rotates to `draft.log.1` past 1 MB.

## [5.16.2] — 2026-10-29

**5.16.2** (patch): no test in the gate times itself any more. The Git
tab's two load-flaky tests count git processes instead; eight more
speed assertions became correctness checks plus `#[ignore]` probes.
No user-visible change.

### Upgrading

`git fetch --tags && git checkout v5.16.2 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** The protocol
is unchanged (v16).

### Fixed

- **Tests no longer assert on the clock.** Two Git tab tests failed the
  gate under load (`step_overhead_is_a_few_milliseconds` at 55.7 ms of a
  50 ms bound; the 200-file review listing at 338 ms of 250). Each now
  counts instead, through a logging `git` first on the session's `PATH`
  (`ops::testutil::counting_git`): a ship step runs its command once and
  no `git` (`a_step_runs_its_command_once_and_no_git`); a 200-file
  commit lists in one `git diff` and diffs only what is open
  (`two_hundred_files_list_in_one_git_diff_and_diff_lazily`). The
  timings moved to `#[ignore]`d PROBEs (`probe_ship_step_overhead`,
  `probe_two_hundred_file_listing`). The same sweep: the review frame
  with 50 draft markers, `:%s` on 10k lines, the 1 MB markdown layout
  and the 3 MB plain open are PROBEs now (the correctness halves stay in
  the gate); "does not block on the model load" (`begin_load`, `!search`,
  embeddings routing) holds the fake model's load on a gate
  (`EmbeddingClient::with_gated_fake_model`) instead of racing a 900 ms
  sleep; a missing `gh` and a slow `CLOUD_LOGIN_CMD` are proved by their
  messages, with 60 s / 30 s hang-catchers.

## [5.16.1] — 2026-10-29

**5.16.1** (patch): shell completion of names with spaces, quotes,
parentheses and `repo:path#sym`, in zsh and bash; the slim build is
warning-free.

### Upgrading

`git fetch --tags && git checkout v5.16.1 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** The protocol
is unchanged (v16). Open a new shell (or re-source the completion
line) to pick up the new script.

### Fixed

- **Completion of names with spaces, parentheses, `:` or `#`.** Once part
  of a request path such as `cfaas-aws (REAL AWS ...)/start addition
  (StartFlowExecution)` or a note title was typed (`cfaas-aws\ \(REAL`,
  or in quotes), zsh and bash handed `__complete` the word still escaped,
  nothing matched and the shell fell back to file names. zsh now takes
  the quoting off (`(Q)`, an open quote closed first); bash splits the
  line itself, so a word typed with backslashes, `'...'` or `"..."`
  arrives unquoted and `kl kg show repo:path#sym` is one word (bash's
  `COMP_WORDS` broke it at the `:` and the reply doubled the `repo:`).
  The inserted name comes back quoted for where it lands (`printf %q`,
  or inside the open quote); on bash 3.2 an empty answer now falls back
  to file names too (`complete -o default`). fish unescapes its current
  token. `__complete kg show repo:path#sym` / `path#sym` now answers
  `repo:path#qualname` (it answered nothing). Re-source the script
  (`source <(kludge completions zsh)` / `bash`) in open shells.
- The slim build (`--no-default-features`) compiles without the `field
  vec is never read` warning: `Services::vec` exists only where something
  reads it (`tab-notes`, tests).

## [5.16.0] — 2026-10-29

**5.16.0** (minor): the last slice of quick access from the shell (slice 5 of
`docs/plans/cli-quick-access.md`): `kl kg show` and shell completion.

### Added

- **`kl kg show <name|path#name|repo:path#symbol> [--notes]`**: a
  symbol's source - exactly the lines the index holds for it, read from
  disk, ready to pipe (its location goes to stderr). `--notes` appends
  the titles of the notes linking it (`notes/code_links`, as `kg why`
  reads them). Several matches list the candidates and exit 1; `--json`
  carries the location, the source and the notes. It reads the store
  directly - no server, no embedding model.
- **Shell completion for `kludge` and `kl`**: `kludge completions
  zsh|bash|fish` prints a script that completes subcommands, verbs,
  flags and live names from your store - HTTP request and folder paths,
  saved providers, note titles and categories, profiles, Valkey
  connections, the profile's `S3_BUCKETS` / `DYNAMODB_TABLES`, `kg`
  symbols. It reads the store read-only and never the network (the
  Valkey provider listing is not completed; saved provider entries
  are). One script covers both names, since `kl` is the same binary.
  Enable it once:
  - zsh, in `~/.zshrc` after `compinit`: `source <(kludge completions zsh)`
  - bash, in `~/.bashrc`: `source <(kludge completions bash)`
  - fish, in `~/.config/fish/config.fish`: `kludge completions fish | source`

### Upgrading

`git fetch --tags && git checkout v5.16.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** The protocol
is unchanged (v16). For completion, add the line above to your shell's
startup file.

### Measured

`cli_out::probe_cli_latency` (release, 20 runs after a warm-up, a
fixture store of 300 requests, 500 notes and an indexed repo of 2,000
symbols): `kludge --version` 8.2 ms median (the baseline), `kl kg show`
10.6 ms (target < 80), `kl kg symbol` 15.9 ms, `kludge __complete http
send a` 11.6 ms (target < 50), `__complete notes show` 10.8 ms,
`__complete kg show` 11.1 ms; peak RSS 14.6-15.9 MB for the completer
(11.2 MB for `--version`).

## [5.15.0] — 2026-10-29

**5.15.0** (minor): the rest of quick access from the shell, except
`kg show` and completions. `kl notes ls / show / search / daily /
links`; `kl http hurl` exports a request, folder or collection as a
hurl file and `--run`s it; `kl cloud s3 / ddb / valkey / vault` read
the Cloud tab's services (never a write; Vault prints paths only).

### Upgrading

`git fetch --tags && git checkout v5.15.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** The protocol
is unchanged (v16). `kl http hurl --run` needs `hurl` on PATH (`brew
install hurl`).

### Added

- **Quick access to the notes from the shell** (slice 3 of
  `docs/plans/cli-quick-access.md`), read-only, the `cli_out` contract
  (`--json`, exit 0 / 1 / 2): `kl notes ls [--category c] [-n 20]`
  (title, category, updated; newest first), `show <title|id> [--raw]`
  (rendered for the terminal, 80 columns when piped; `--raw` the stored
  markdown; the title matches exactly, then as an id, then in any case,
  then as a unique prefix - an ambiguous one lists the candidates and
  exits 1), `search <query> [--related] [-n 20]` (full text, or the
  vector search, which embeds the query in the CLI process like `kg
  search`), `daily` (today's note, else the `daily` template's text) and
  `links <title>` (backlinks with their lines, and the note's code links).
  No server needed; `kl notes` alone still opens the tab.
- **`kl http hurl <path|collection[/folder]> [-o file] [--run]`** (slice
  2 of `docs/plans/cli-quick-access.md`): a request, folder or collection
  as a [hurl](https://hurl.dev) file, built from the tab's own send jobs
  (inheritance, path params, the token preset). `{{KEY}}` stays a
  variable, so the file holds no profile value; auth becomes
  `Authorization: Bearer {{kludge_token}}` / `[BasicAuth]`; checks map to
  `[Asserts]` (status, duration, header, jsonpath, body) and
  `vars:post-response` to `[Captures]`; scripts, Digest / NTLM / SigV4
  auth and checks hurl has no form for become `#` comments with one
  warning each on stderr. `--run` runs `hurl --test` on it with the
  profile's values and a fresh token in a 0600 variables file (removed
  afterwards; nothing secret in argv). Needs `hurl` on PATH (`brew
  install hurl`).
- **Quick access to the Cloud tab's data from the shell** (slice 4 of
  `docs/plans/cli-quick-access.md`): `kl cloud s3 ls [bucket[/prefix]]
  [--all]`, `s3 get <bucket/key> [-o file]`, `ddb ls`, `ddb scan <table>
  [-n 50] [--raw]`, `ddb get <table> '<key json>' [--raw]`, `valkey keys
  [pattern] [-n 200]`, `valkey get <key>`, `vault ls [path]`. Read-only,
  whatever `[cloud] allow_writes` says; credentials resolve as `kludge
  cloud check` resolves them (a stored login reused). `ddb get` takes a
  plain key (`{"pk": "user#1"}`) or DynamoDB JSON; `s3 get` writes the
  bytes as stored (to a file with `-o`; a binary object is refused on a
  terminal). The Valkey verbs take `--conn` (a stored connection, `aws:
  <cache>`, `profile` or a `redis[s]://` URL, its password never
  printed), default `[http.providers] valkey`, then `profile`. **`vault
  ls` prints paths, never a value.** Every verb has `--json`,
  `--profile` / `--env` and exits 0 / 1 / 2. `kl cloud` alone still
  opens the tab; `kludge cloud valkey list | add | rm` are unchanged.

## [5.14.0] — 2026-10-28

**5.14.0** (minor): kludge's HTTP tab from the shell. `kl http ls`,
`show`, `send`, `token`, `curl`, `code`, `history` and `providers`
run the tab's own requests headless, with one output contract for
every CLI verb (`--json`, exit 0 / 1 / 2).

### Upgrading

`git fetch --tags && git checkout v5.14.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** The protocol
is unchanged (v16).

### Added

- **Quick access to the HTTP tab from the shell** (slice 1 of
  `docs/plans/cli-quick-access.md`): `kl http ls [collection[/folder]]`,
  `show <path> [--reveal]`, `send <path> [-i] [--fail] [--provider
  <name>]`, `token <path>`, `curl <path>`, `code <path> --lang
  py|js|go|rust|httpie`, `history [-n 20] [query]`, `history show <id>`,
  `providers [filter]`, `providers show <name>`. A path is
  `collection/folder/name`. Everything goes through the tab itself,
  headless (`kludge_tab_http::*_headless`): a send is the tab's send
  (inheritance, scripts, the token preset, checks) and lands in the
  history; `token` prints the bearer token a request's preset / OAuth /
  Bearer auth produces, from the shared cache while it is good, for
  `curl -H "Authorization: Bearer $(kl http token api/users)"`; `show`
  masks secret values unless `--reveal`; the providers verbs read Valkey
  as the tab's providers row does. `kl http` alone still opens the tab.
- **One output contract for the CLI** (`kludge-core/src/cli_out.rs`):
  data on stdout, messages on stderr, `--json` on every verb, exit 0 ok /
  1 failed / 2 usage error (with the verb's help), `--profile` / `--env`
  defaulting to `[profiles] active`. `kg` uses its `Out` too.

### Changed

- `kludge http run`'s scripts now get the profile's `[env]` part, as a
  session's do (the headless tab is shared with the new verbs).
- `kludge http --help` lists the quick-access verbs.

## [5.13.0] — 2026-10-28

**5.13.0** (minor): the editor's go-to keys. `gd` opens the definition,
and the help's `<leader> r d` lands even when the language server is
slow; with no server (Jenkinsfile, shell, a missing pyright) the
definition comes from the file itself or the code index. New: `gD`,
`gy`, `gf`, `gx`, `<leader> r t` / `r i`, and the case operators.

### Upgrading

`git fetch --tags && git checkout v5.13.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** The protocol
is unchanged (v16).

### Fixed

- **"When browsing through code `gd` does not open definitions. The
  keybind that is in help did not do anything."** (`kludge-buffer`,
  `kludge-tab-editor`, `kludge-lsp`, `kludge-tab-explorer`). Three
  causes. `gd` was not bound: the vim grammar's `g` level cancelled
  every key it did not know, silently. `<leader> r d` (the key in the
  help) sent the request, but its answer - like hover (`K`),
  completion, signature help, code actions and diagnostics - was
  drained only while the Editor rendered, and the shell renders only
  within 1.5 s of a change: a cold pyright or typescript-language-server,
  or rust-analyzer still indexing, answered later and the jump waited
  for the next keypress. And the outcomes were silent: a `null` answer
  left `go-to-definition...` up forever, an error answer was dropped,
  and a language server whose binary is not on `PATH` failed without a
  word. Every LSP answer now drains in `Tab::poll` (the Files tab's
  inline edit too); no render path drains one.
- A go-to request always ends in a jump, the location picker or one
  line saying why: `no definition for `x`: the server had none` /
  `definition: <error>` / `the server has no definition` / `no language
  server: pyright-langserver not on PATH` / `no language server for this
  file`. `K` with a `null` answer says `no hover information here`.

### Added

- **`gd` go to definition** (as `<leader> r d`), with a fallback when
  the language server has nothing - or there is none (Groovy /
  Jenkinsfile, shell, a missing pyright): the declarations in the
  buffer itself, then the project's code index (an exact-name lookup in
  the store, no embedding). One hit jumps (`definition (code index; no
  language server for this file)`), several open the picker.
- **`gD`** go to declaration (the definition on servers without
  declarations), **`gy`** / **`<leader> r t`** go to the type
  definition, **`<leader> r i`** implementations (one jumps, several
  open the picker). The client now advertises declaration, type
  definition and implementation.
- **`gf`** opens the file named under the cursor (beside the file, then
  in the project; `path:line[:col]` lands on the spot), **`gx`** opens
  the URL under the cursor in the OS opener.
- **Case operators**: `gu` / `gU` / `g~` with any motion or object
  (`gUiw`, `gu3w`), `guu` / `gUU` / `g~~` for lines (`3gUU`), visual
  `u` / `U` / `~`; one undo step each, `.` repeats.
- The which-key sheet has a `g` level listing every `g` key; the `?`
  modal's Here table lists `gd gD gy gr gf gx gu gU K`.
- `kludge_kg::symbols_named(kv, repo, name)`: the exact-name symbol
  lookup over a bare store.

## [5.12.0] — 2026-10-27

**5.12.0** (minor): kludge as `$EDITOR`. `kludge <file>` opens the file
in a new session that ends when it closes, so `git commit`, `crontab
-e` and `gh pr create` can wait on it; and the Editor indexes only
real projects, never a lone file's folder.

### Upgrading

`git fetch --tags && git checkout v5.12.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** To use it:
`export EDITOR=kludge` (or `GIT_EDITOR=kludge`). The client/server
protocol is v16: a client and server from different builds refuse each
other with the usual message until both are restarted.

### Added

- **`kludge <file>[:line[:col]] ...` edit sessions** (`kludge-core`,
  `kludge-ipc`, `kludge-tab-editor`). Every positional argument that
  names an existing file, or a new file with a `/` or `.` in its path
  under an existing directory, is opened in a new session on the
  Editor, relative to the invoking terminal's cwd; `path:12`,
  `path:12:3` and `+12 path` place the cursor. The client exits when
  the last requested file closes (`:q`, `:q!`, `:wq`, `:x`, `ZZ`,
  `ZQ`, `:bd`, the tree's `d`, `:close` on the last pane) with code 0,
  or with code 1 on `:cq` (every buffer discarded), so a commit
  waiting on the editor aborts; a session that panics also exits 1.
  Files opened meanwhile with `:e` do not keep the session alive. An
  edit session restores nothing, writes no session state or
  auto-workspace (the project's own comes back untouched), and indexes
  nothing. `kl <tab>` still opens the tab, unless a file of that exact
  name is in the cwd, which is then edited; `kludge notes` stays the
  subcommand (`kludge ./notes` edits the file). Help: `kludge --help`.
  New `:cq` / `:cquit` ex command; outside an edit session it only
  says so.

### Changed

- **The Editor indexes only projects** (`kludge-tab-editor`). Opening a
  file posts an index of its root only when that root came from a
  `.git` / `.kludge` / `.hg` / `.svn` marker. A fallback root (the
  file's own folder) is never indexed: editing `~/.zshrc` used to
  index the home directory and `/etc/hosts` the `/etc` folder, and
  those roots stayed in the store, got a git watch and were re-run on
  every release's upgrade pass. `[coder] auto_index` (default `true`),
  parsed and ignored since it was added, is honoured: `false` posts no
  index from the Editor (`!index` and `kludge kg index` are
  unaffected).

### Known

- A forced close (`:q!`) outside an edit session still keeps the
  discarded text in the shared document store, so the next open of that
  path in the same server shows it again. Edit sessions drop it; the
  general case is a follow-up.
- Closing the terminal mid-edit leaves the edit session detached like
  any other (`kludge --end-detached` cleans up); the waiting program
  keeps waiting until then.

## [5.11.0] — 2026-10-26

**5.11.0** (minor): the Git tab after a week of daily use. A failed git
write opens an error view with the whole output (a pre-commit hook's
report included); a PR is created from a review of the branch against
its base; the pull form merges or rebases onto the base branch; and
conflicts are resolved in the review view, side by side.

### Upgrading

`git fetch --tags && git checkout v5.11.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** No config
change.

### Changed

- **Git failures open an error view** (`kludge-tab-git`). A git or gh
  write that fails keeps both streams: `git commit failed (exit 1)` on
  the first line, then stdout, then stderr, ANSI stripped. When that is
  more than one line it opens a read-only viewer over the tab (`j k gg
  G / n N v V y Y`, `Esc` / `q` close); a one-line failure stays on the
  footer as before, now with ` (N lines - ge)` when there is more. `g e`
  reopens the last error from any pane. The ship pipeline keeps its own
  output panes.
- **A PR is created from a review** (`kludge-tab-git`). `n` in the PR
  popup or the PRs pane fetches the base (`origin/<default branch>`,
  offline falls back to the local branch), finds the merge base and
  opens the review view on the branch's changes, titled `PR from
  <branch> into <base> (N commits)`. `p` there opens the title / body
  editor with the commits listed as `#` lines; `:wq` runs `gh pr
  create` as before, closes the review and shows the URL. A branch with
  no commits over the base, or a detached HEAD, says so instead.
- **Sync with the base branch** (`kludge-tab-git`). The Branches pane
  title shows HEAD against the base (`vs origin/main: ^2 v5`); the pull
  form (`p`) gains `merge origin/main` and `rebase onto origin/main`
  (fetched first). `Y` / `N` continue or abort whatever is in progress:
  a rebase, a merge, a cherry-pick or a revert.
- **Conflicts are resolved in the review view** (`kludge-tab-git`).
  `Enter` or `M` on a `U/U` row, and a merge / rebase that stops on
  conflicts, open a review of the conflicted files: each conflict block
  is a hunk with ours as the old side and theirs as the new, so `t`
  shows them side by side and the clean lines fold. `r o` / `r t` / `r
  b` take ours / theirs / both for the hunk under the cursor (or the
  whole file from the list), `r u` restores the markers, `o` opens the
  file in the Editor, `s` marks a file with no blocks left resolved
  (`git add`). When the last file is resolved the review closes and
  the footer says `Y continues the merge, N aborts`. The old resolve
  popup is gone.
### Fixed

- **Tests no longer reach a local model** (`kludge-tab-git`,
  `kludge-core`). The Git tab's commit and PR drafts fall back to an
  ollama on `localhost:11434` when no agent carries the `commit` /
  `pr_comment` role, and the test fixtures used the default config, so
  every test that pressed `c` talked to a real ollama when one was
  listening. Every fixture now gives the in-process `echo` agent both
  roles (`test_config()`); a test proves it, and the root CLAUDE.md has
  the rule.

## [5.10.0] — 2026-10-25

**5.10.0** (minor): run without the debugger. `r` in the `F5` picker
runs the selected `[[launch]]` entry (or `.vscode/launch.json`
configuration) as a plain process - same `${..}` substitution, same
`pre_launch`, cwd and env, no adapter - with its output in the debug
panel; `S-F5` stops it and `<leader> d r` runs it again.

### Upgrading

`git fetch --tags && git checkout v5.10.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** No config
change: the entries you debug with are the entries you run.

### Added

- **Run a launch entry without the debugger** (`kludge-dap`,
  `kludge-tab-editor`). `F5` opens the picker as before; `r` runs the
  entry under the cursor instead of debugging it. The command comes from
  the adapter: `debugpy` runs the entry's interpreter (`[launch.extra]
  python`, else the one debugpy would run under, else `python3` from the
  session's `PATH`) with `program` / `-m module` / `-c code` and
  `PYTHONUNBUFFERED=1` so the logs arrive as they are written; `js-debug`
  runs `runtimeExecutable` (default `node`) + `runtimeArgs` + program;
  `delve` runs `go run` / `go test` / the binary by `mode`; `lldb-dap`,
  `codelldb` and any other adapter run `program args`. `pre_launch` runs
  first and a non-zero exit aborts the run. Output lines land in the
  debug panel's Output pane as the debugger's do (`run: $ ...` first,
  `run: exited N in 1.2s` last); the pane title reads `run: <name>`. A
  run and a debug session are mutually exclusive: `F5` or `r` during
  the other says so (`S-F5 stops it`). `S-F5` / `<leader> d s` kill a
  run, `<leader> d r` runs the last run again (killing it first when it
  is still going). An attach row cannot run (`an attach has nothing to
  run`). Stdin is not connected - a program that reads it sees EOF; use
  `!` or the inline terminal for those.

### Known

- A run's output comes through pipes, not a tty: programs that detect a
  terminal print no colours, and a C program's stdout arrives at exit
  unless it flushes.

## [5.9.0] — 2026-10-23

**5.9.0** (minor): the providers checkbox after its first day at work.
`Enter` on a provider fills the body of your one `runprovider` request
in place - no request is created any more - from a saved entry, or from
a sample built out of the provider's JSON Schema; `s` saves the filled
body as that provider's entry, `/` filters the rows, and `valkey =
"profile"` says what it needs when the profile has no Valkey keys.

### Upgrading

`git fetch --tags && git checkout v5.9.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** A config
document that still sets `[http.providers] url` parses; the key is
ignored. The requests v5.8.x saved into a `providers` collection stay
as they are (delete them from the tree if you do not want them).

### Changed

- **HTTP providers fill the runprovider request in place**
  (`kludge-tab-http`, `kludge-config`, `kludge-core`). The target is the
  request whose URL ends in `/runprovider`: the tab in front, else
  another open tab, else the first such request in the `[http.providers]
  collection` collection, else in any collection (opened in a tab). With
  none: `provider <name>: no runprovider request open or in a
  collection - make one first (POST {{BASE}}/runprovider)`, and nothing
  is read. `Enter` / `l` / `o` on a provider sets that request's body:
  the provider's **saved entry** when one exists (no Valkey read), else
  a sample built from the `schema` field; the request's collection gets
  the `security_context: {{security_context}}` header and the variable
  (any collection, not only `providers`), and the tab is marked
  modified as a hand edit would. Nothing else on the request changes.
  `s` on a provider row saves the request's current body (and its own
  `security_context` header, when it sets one) as that provider's entry
  in the new `http/providers` table; the row reads `[x]`. `d` deletes
  the entry after `y`. `/` filters the rows (the checkbox row shows
  `[x] providers  2 of 30  /rep`; `Enter` keeps it, `Esc` clears it);
  `r` lists again. `[http.providers] url` is gone. `kludge http run` and
  the runner fill the variable for every collection carrying the header.
- **A sample from the JSON Schema** (`providers/schema.rs`). The
  `schema` field is a JSON Schema, not a sample body: the sample takes
  `default`, else `examples[0]` / `example`, else `const`, else
  `enum[0]`; local `$ref`s (`#/definitions/..`, `#/$defs/..`, any
  pointer) resolve against the root; `allOf` merges, `oneOf` / `anyOf`
  take the first; a `type` list takes its first non-null; an object
  lists every property in the schema's order, an array holds one sample
  of `items`, strings are `""`, numbers `0`, booleans `false`; depth is
  capped at 12. A field that is a plain sample object (no schema keys
  with schema-shaped values) is still blanked as before; a schema that
  describes the whole body (`properties.input`) is unwrapped. Property
  order survives (an order-keeping JSON type of its own; serde_json's
  `preserve_order` is not switched on).
- **The `profile` alias says what it needs** (`kludge-core`). `valkey =
  "profile"` means the profile's own `VALKEY_URL` / `VALKEY_HOST` - not
  the Cloud tab's current connection. With neither set the status reads
  `valkey profile: the profile sets no VALKEY_URL / VALKEY_HOST; its
  [aws] caches are: <names> - name one of those in [http.providers]
  valkey` (the `[aws]` row's short name, from the active and `shared`
  profiles' `ELASTICACHE_CACHES`); an unknown alias lists the stored
  aliases and the cache names.

### Known

- A runprovider tab whose URL was edited away still counts through its
  saved request. A tab switch while a schema read is in flight fills
  the target found when the read lands.
- The ElastiCache IAM path through the HTTP tab is still untested
  against a real cache (the credentials and the pooled connection are
  the Cloud tab's).

## [5.8.2] — 2026-10-22

**5.8.2** (patch): `kludge server stop` / `restart` and the install
script's automatic stop refused a server that `kl` had auto-started.

### Upgrading

`git fetch --tags && git checkout v5.8.2 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** If you are on
5.4-5.8.1 and attached through `kl`, the upgrade's automatic stop
printed `couldn't stop the running server automatically`: the old
daemon is still serving. Once, by hand: `kill $(jq .pid
~/.kludge/run/server.json)` (or `pkill -f 'kl server --daemonize'`),
then `kludge` starts a new one on the new binary.

### Fixed

- **A `kl`-started server could not be stopped** (`kludge-core`). The
  stop guard proves the pid in `server.json` is kludge's before sending
  SIGTERM by its process name, and accepted only `kludge*`. A daemon
  auto-started through the second installed name runs as `kl server
  --daemonize`, so `kludge server stop` / `restart` answered
  `server.json names pid N but that isn't a kludge process` and
  `install.sh --upgrade` left the old server up (its warning was easy to
  miss under the `kludge upgraded.` line). `kl` now counts
  (`client::comm_is_kludge`; test `the_stop_guard_knows_both_installed_names`).

## [5.8.1] — 2026-10-22

**5.8.1** (patch): the providers checkbox no longer needs the
`runprovider` URL repeated in config - a new provider request takes it
from the request already in your collection.

### Upgrading

`git fetch --tags && git checkout v5.8.1 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.**

### Changed

- **HTTP providers: the URL comes from the collection**
  (`kludge-tab-http`, `kludge-config`). `[http.providers] url` is
  optional; only `valkey` and `prefix` are required (the row reads `[ ]
  providers (set [http.providers] valkey, prefix)`). With `url` empty a
  new provider request copies the URL of the collection's template
  request - the first whose URL's last path segment is `runprovider`
  (any case; a trailing `/`, query and fragment ignored), else the first
  whose name contains `runprovider`, else the first request with a URL -
  so a `{{BASE}}/runprovider` request keeps following the profile. A set
  `url` still wins. With neither, `Enter` reads and saves nothing:
  `provider <name>: no URL - set [http.providers] url, or put the
  runprovider request in the <collection> collection first`. A new
  provider request's auth is now `Inherit` (it was `None`, which took no
  collection or folder token). `kludge http run` and the runner were
  already URL-free.

## [5.8.0] — 2026-10-22

**5.8.0** (minor): the second work bug round. The markdown viewer runs
on your terminal (it was started on the server with no tty, so `mdx`
never showed), the editor's explorer keeps the keys when the last buffer
closes, a token preset on an HTTP folder or collection reaches the
requests inheriting auth, the Valkey `R` refreshes one level and keeps
your place, and the bottom-of-screen text inputs always give the keys
back on `Esc`.

### Upgrading

`git fetch --tags && git checkout v5.8.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.**

### Fixed

- **Markdown viewer** (`kludge-buffer`, Editor `:preview!` / `<leader>
  m o`, Files `O`, Notes `O`): `[ui] markdown_viewer` (default `mdx`, a
  terminal viewer) was spawned detached on the server with null stdio -
  nothing could draw, while the status said `opened x.md in mdx`. A
  terminal viewer now runs through `TabAction::SuspendAndRun`: the TUI
  steps aside, the viewer takes your terminal, kludge comes back when it
  exits (`<viewer> exited with an error` when it did). The OS opener
  (an empty value, the fallback when the viewer is not on PATH, or a
  viewer whose first word is `open` / `xdg-open`, e.g. `open -a Typora`)
  still starts detached. `markdown::resolve_viewer` / `open_external`
  replace `launch_external`; the Notes temp file is written on the key
  press.
- **Editor explorer** (`kludge-tab-editor`): closing the last buffer
  (`:q`, `:bd`, `:wq`, their `!` forms, `:close`, the tree's `d`) with
  the explorer open left the tab with the explorer drawn and nothing
  holding the keys - only `<leader> e` twice recovered. With no buffer
  open the explorer now takes the keys (`explorer_takes_empty`); `Esc`
  and `<leader> l` keep them there, `<leader> h` focuses it, `Enter`
  opens a file as before. Here: `explorer sidebar (no buffer open)`.
  Tests: `explorer_focus_tests.rs`.
- **HTTP token presets on a folder / collection** (`kludge-tab-http`):
  three gaps. A request with `Inherit` auth took the folder's auth but
  the send job read the request's own (empty) preset, so no token was
  fetched or sent; a preset-only auth (`None` + preset) did not count as
  set (`Auth::is_unset`), so it was dropped on save and skipped by the
  inheritance walk; the `e` settings text could not express one. Now
  `job_for` takes the preset of the effective auth (the tab's send, the
  runner and `kludge http run` all go through it), a preset is an auth,
  the settings text carries `kludge:oauth_preset: <PREFIX>` inside its
  `auth` block (Bruno import / export keep it; Bruno reads only `mode`),
  the Postman export still writes no auth for a preset-only level. The
  Auth tab's `Inherit` view shows `inherits token preset JWT from folder
  flow`; `f` / `o` fetch / clear the inherited preset's token, the
  status names the origin (`preset JWT from folder flow: token fetched
  (exp in 59m)`); the request's own preset still wins. Measured: an
  inheriting request's poll 8.1 us (own preset 6.2 us, unchanged).

### Added

- **HTTP providers** (`kludge-tab-http`, `kludge-tab-api`, `kludge-core`,
  `kludge-config`): the `runprovider` APIs as saved requests. A
  `[ ] providers` checkbox block sits above the collections tree (`k`
  from the tree's first row reaches it); `m` / `Enter` toggles it on
  and lists the providers from Valkey - `SCAN <prefix>*` over the
  connection `[http.providers] valkey` names (a Cloud Valkey connection
  alias, or a `redis[s]://` URL) - one row per name (the text after the
  prefix up to the next `:` / `/`), `[x]` when a request of that name
  is already in the `providers` collection, `[ ]` when not. `Enter` on
  an unsaved one reads its schema (the `schema` field of the provider's
  hash, else the `<key>:schema` / `<key>/schema` string key), saves a
  `POST <url>` request with the body `{"input": <sample with every
  string blanked>, "providername": "<name>"}` (keys and order kept, the
  sample itself in the request's Docs) and opens it; a saved one opens
  with no Valkey read. `r` lists again. Every request in the collection
  carries the header `security_context: {{security_context}}` through
  the collection's headers; the variable's value is `[http.providers]
  security_context` (a `'''` multi-line literal in the config document,
  synced into the collection on each config change and toggle), and a
  request overrides it by setting the header on itself. `kludge http
  run providers` resolves the variable from the config too. The HTTP
  crate reaches Valkey through `kludge_tab_api::ValkeyReader`,
  implemented in kludge-core over the Cloud hub's pool (the slim build
  says `needs the Cloud addon`). Config:
  ```toml
  [http.providers]
  url = "https://.../runprovider"
  valkey = "dev-cache"
  prefix = "adaptv2:dev:"
  security_context = '''
  {...}'''
  ```
  Measured (release): a 200 KB `security_context` parses in 0.7 ms, the
  Settings grid opens on it in 1.4 ms (the row cut with `...`), the HTTP
  tab renders with it in 0.4 ms; the 20 kept config versions cost up to
  4 MB of history for such a value.

### Changed

- **Valkey `R` keeps your place** (`kludge-tab-cloud`). The reset he
  saw: a connection picked from the profile's `[aws]` rows is never in
  the stored `cloud/valkey` list, so every connection re-read (`R` on
  the left pane, or a CLI / other-session write moving the generation)
  took it for gone, reconnected to the profile's own connection and
  reset the whole view (`merge_conns`). Fixed, and `R` now refreshes
  one level and never moves the focus, a cursor, `top`, a filter, the
  pattern, the expanded nodes or the open value:
  - keys pane: the pattern SCANned again, badges marked stale and kept
    drawn until re-read (no blanking), the cursor back on its key by
    name, value-search hits carried over by key, the open value re-read
    in place; the tree follows the listing (gone keys leave `seen` and
    the counts once the listing is complete; a cursor on a gone node
    goes to the row it merged into, else its parent);
  - detail: the value re-read in place with the `.` path filter, the
    row filter, a zoomed row (by field / index / id / member), the
    search, cursor, folds, selection and full size re-applied; a gone
    row says `<field>: gone from the value`, a gone path keeps the
    filter and says so, a gone key titles `(key gone)`. No `loading`
    detail ever replaces a shown value;
  - left pane: connections and profile re-read, then the keys level; an
    unchanged read does nothing else.
  The watch tick runs the same two levels. Here tables and
  `docs/guides/cloud.md` ("Refreshing") say so. Measured: the tree
  following a 10k-key re-listing with 1000 gone / 1000 new costs
  3.7 ms (was 2.8 ms without the pruning).

- **Esc always gives the keys back to something on screen**
  (`kludge-core`, `kludge-tab-git`, `kludge-buffer`). A sweep of
  `Space` + every key from every tab state (8,932 sequences,
  `app_escape_tests.rs`) found the state he killed the process over,
  and two more:
  - `Space !` (any tab not typing; also after `Space Space` or with the
    which-key sheet open) suspended kludge to `$SHELL` on the normal
    screen: a prompt at the bottom that took text and no kludge key.
    After a non-chord key the shell replayed the leader to the tab and
    then ran its own built-in for the key (`! q ~ \ `` ` `` Tab`). Now a
    non-chord key goes to the tab only, as the sheet's footer says. The
    real `!` prints `kludge is suspended: this is a shell. Type exit (or
    press Ctrl-D) to go back to kludge.` first.
  - `Esc` in a maximized chat left the keys on the hidden tab beneath
    it; the chat never closed. `App::normalize_focus` runs before and
    after every event: a chat / terminal focus on a pane not drawn is
    dropped, a maximized chat or terminal without the keys collapses /
    hides, so whatever has the keys is on screen. Showing the terminal
    drops a maximized chat to normal size.
  - Git popups (commit / amend / PR editors, forms, dropdowns) were laid
    out against the whole frame, so with the chat shown the commit
    editor's footer (`:q! abort`) sat behind the chat pane. They lay out
    inside the tab's area now.
  - A crash, not a stuck state: `F2`, `F6`-`F8`, `F12`, `S-Tab` or
    `Insert` reaching a vim buffer hit an `unimplemented!()` in edtui
    and ended the session. Such keys are ignored (`edtui_knows`).
  Guard: the sweep runs every App test session on a sandboxed `PATH`
  (`test_support::sandboxed_ctx`: whitelisted tools only, no-op
  `EDITOR` / `VISUAL` / `SHELL`), so no test reaches `open`, an editor
  or `mdx` - the Files tab's `o` (open with the OS) now applies the
  child env instead of the process `PATH`, which is what had put the
  tests' files in TextEdit windows.

### Known

- WebSocket sends apply no auth (own, inherited or preset) - predates
  this release.
- The HTTP `e` settings editor writes a folder's own OAuth2 auth back as
  `none` (`bru_mode`); a preset survives it.
- An inherited preset cannot be switched off for one request except by
  changing that request's auth kind.
- Valkey `R` and the watch re-list the first SCAN page (1000 keys) and
  the first 200 rows of a typed value: a cursor further down lands on
  the last row re-read, and the tree prunes only once the listing is
  complete (page to the end). `R` with a page in flight does not wait
  for it (as before). Removing the `[aws]` row in use shows `no longer
  listed` rather than falling back (as before).

## [5.7.0] — 2026-10-21

**5.7.0** (minor): what you look at follows what changes under it. A
dirty editor buffer takes the disk's changes when they do not touch
the lines you edited (one undo step; an overlap keeps your edits and
says so), the Files tab's listing and preview follow their directory
and file, and the Valkey view can watch its keys (`w`, every `[cloud]
valkey_watch_secs`). All of it on the editor's one-stat-a-second model:
no watcher threads, nothing in `render`.

### Upgrading

`git fetch --tags && git checkout v5.7.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** `[cloud]
valkey_watch_secs` has a default.

### Changed

- **Editor** (`kludge-buffer`, `kludge-tab-editor`): a dirty buffer
  whose file another program rewrote (Copilot, another kludge) used to
  keep its edits and warn - a warning the long path hid until 5.6.0.
  Now `check_disk` runs a line-level three-way merge (`merge3.rs`, the
  `similar` crate already in the tree): base = the text as read, ours
  = the buffer, theirs = the disk. Every disk hunk clear of your edits
  (one untouched line between them; touching or two inserts at one
  point conflict; the same edit on both sides is taken once) is folded
  in, all or nothing: the modeline says `merged N change(s) from disk
  into <name> (u undoes)`, one undo step, the cursor follows its line,
  `dirty` now means "differs from the new disk", and the shared store
  carries the merge base so a second session takes it once. A conflict
  keeps your edits and the old warning; a clean buffer reloads as
  before. Bare `:e` / `:edit` reloads a clean buffer and refuses a
  dirty one (`:e!` / `:w`), vim's behaviour.
- **Files tab** (`kludge-tab-explorer`): the listing follows its
  directory and the preview its file. Once a second `poll` stats the
  current directory, its parent and the previewed path (about 5 us when
  nothing moved); a changed directory re-reads the listing (sort and
  filter re-applied, the cursor kept by name, a deleted entry under the
  cursor clamps and previews the next), a changed parent only the
  parent pane, a changed file the preview with its cursor, top and
  scroll kept and clamped - a markdown preview returns to the same
  source line, a directory preview follows its directory too. Held
  while the inline edit, the bulk rename or a prompt is open, and the
  preview waits while its viewer is mid-key or has a selection; the
  first check after catches up. `R` still re-reads by hand. A file's
  content changing does not re-sort a size / mtime sort until `R`.
- **Valkey** (`kludge-tab-cloud`, `kludge-config`): `w` in the Keys
  pane watches the connection - every `[cloud] valkey_watch_secs` (5;
  `0` turns the toggle off) the SCAN runs again with the same pattern
  and filter, the cursor stays on its key by name (the same row when
  the key is gone), the type / TTL badges are re-read without blanking,
  and the open value is re-read in place with its line, scroll, filter
  and search kept. Per session, on the view; stops on leaving the view
  or switching connection; a tick is skipped while a request is in
  flight, held while the detail has a `.` filter, a zoom, a selection
  or a half-typed key, and runs only while the tab is in front (one
  tick owed after a pause, not a backlog). The Keys title reads `watch
  5s`. `R` in the Keys pane now re-reads the open value too. Only the
  first SCAN page is re-read, as `R` does.

### Fixed

- **An HTTP import's selection survived an early reload** only by luck:
  a collections reload another writer had started before the import's
  write could land after it and use up the "select the new collection"
  request. `adopt_collections` keeps the request until the reload the
  import asked for arrives.
- **Five tests stopped racing the process**: the SSE redraw count, the
  stored-credentials restart (cloud), the second session's stored
  login (core), the preset expiry row and the background import now
  assert on counters and state they control, never on the process-wide
  generation counters other tests bump; each ran 20 times alone and 10
  times in its crate, green.

### Measured

Release build. Editor: `check_disk_changes` over 20 open unchanged
buffers 55 us per check (once a second); `merge3` on a 10k-line file
with 3 hunks a side 3.5-4.9 ms, the cursor map 2.4 ms - paid only when a
dirty buffer's file changes. Files tab, a 2000-entry directory: 4.8 us
per due poll when nothing moved (three stats), 4.8-5.3 ms for a
re-read. Valkey: a tick is one SCAN page plus the badge and value reads `R`
already did, on the pool.

## [5.6.1] — 2026-10-21

**5.6.1** (patch): expired OAuth tokens leave the store. A stale
`http/oauth_tokens` row is deleted - or, when it carries a refresh
token, kept with the expired access token wiped - at server start,
every five minutes while an HTTP tab is open, and the moment a send or
`f` finds it stale.

### Upgrading

`git fetch --tags && git checkout v5.6.1 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** The first
start sweeps the rows 5.5 and earlier left behind.

### Fixed

- **Expired tokens are not persisted** (`kludge-tab-http`): a row whose
  token is past its margin (`expires_at - 30 s`, or 60 s after fetch
  for one with no expiry) is removed; one with a refresh token keeps
  only that - a manual authorization-code config can get a new access
  token from it alone, and the next send does. The sweep
  (`oauth::prune_expired`) runs in `startup_services` (one log line
  when anything went), from the HTTP tab's `poll` at most once per five
  minutes per process, and on the row itself before a fetch replaces
  it, so a failed fetch leaves no expired token behind (a row whose
  fetch is in flight is skipped; a row that cannot be parsed goes too).
  The store is compacted after a delete. A stale manual row lends its
  refresh token to the send only when the request has none of its own.
- **The Auth row's cached expiry after a restart** (5.6.0) was filled
  on the poll before the profile landed, so a restored request showed
  no expiry until something else re-read the profile - and the test for
  it failed alone every time. The memo now fills right after the
  profile merges, and when the request strip is restored.

## [5.6.0] — 2026-10-21

**5.6.0** (minor): ACP agents (Copilot, claude-code-acp, aider) speak
newline-delimited JSON-RPC, as the protocol says - the old
`Content-Length` framing left `initialize` hanging on both sides. OAuth
preset tokens are reused on `f` too, and the Auth row shows the cached
token's expiry after a restart. The DB view reveals a masked row (`r`)
so a stored token can be read and copied. Opening the chat gives it
the keys, the editor's `gcc` / `gc{motion}` know every file type the
owner works in, and stage all works from the Git review view.

### Upgrading

`git fetch --tags && git checkout v5.6.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** No store, index
or config change; a token cached by 5.5 is reused as it is.

### Fixed

- **ACP transport** (`kludge-agents`): each JSON-RPC message is one
  compact JSON value and a `\n`, in both directions; blank lines and
  lines that are not JSON on the agent's stdout (a startup banner) are
  skipped instead of ending the session. `copilot --acp` (CLI 1.0.101)
  completes `initialize` and `session/new` with it; the old LSP-style
  `Content-Length` framing never did. `docs/AGENTS.md` and the config
  guide say so.
- **OAuth preset tokens are reused on `f` too** (`kludge-tab-http`): a
  send, a runner run, `kludge http run` and a second session already
  took the cached token while it had more than 30 s left; `f` did not -
  it minted a new one on every press. Now `f` says `preset X: token
  cached (exp in 52m)` and fetches only past the margin; `o` then `f`
  forces a new one. The Auth preset row and the Headers `Authorization`
  row read the expiry from the store when this session has not fetched
  yet (one KV read per token generation, about 15 us), so a token
  cached before a restart shows as cached instead of as nothing.
- **Opening the chat gives it the keys** (`kludge-core`): `<leader> c`
  from an editor buffer showed the pane and left the keys in the
  buffer, and its title said `chat (i)` - insert mode there. Now
  showing the chat (`<leader> c`, `\` where the tab is not typing, the
  palette, keymap `chat.cycle`) focuses its input, Normal and
  Maximized alike; collapsing gives the keys back, so does `Esc`. The
  unfocused title names the chord that works everywhere: `chat (Space
  i)`. `<leader> i`, a user `F2 = chat.focus` from insert mode and the
  prompt after a finished turn were already right.
- **Comments in the editor** (`kludge-buffer`, `kludge-tab-editor`):
  `gcc` / `3gcc` / `gc{motion}` / visual `gc` were right for Python,
  JS, Rust, YAML, TOML and shell at every level (buffer, tab, shell);
  what failed was the file type. Groovy (`.groovy`, `.gradle`,
  `Jenkinsfile`), `.env`, `.gitignore`, `Containerfile`, C++, Kotlin,
  PowerShell, CMake, Julia, GraphQL, JSON5 and more had no comment
  style, so nothing happened - and the `no comment syntax` message sat
  behind the path on the modeline, cut off under the daemon's long
  absolute paths. Now `comment::style_for_path` resolves the grammar's
  scope (case-insensitive, prefix at a `.`), then the extension, then
  the file name (`Jenkinsfile*` `//`; `Dockerfile*`, `Makefile`,
  `.env*`, `.bashrc`... `#`); the status reads `no comment syntax for
  <name>`; and a modeline wider than the pane shortens its path from
  the left (`...tail`) so the status stays visible.
- **Stage all in the Git tab** (`kludge-tab-git`): the Status pane's
  `+` / `U` were right through every shell layer, with or without a
  SHIFT tag. What had no stage-all was the full-tab review view
  (`Enter` on a Status file), which staged hunk by hunk only: now its
  file list takes `s` / `u` for the whole file under the cursor and
  `+` / `U` stage / unstage everything from either column, the review
  re-lists on the same file and the Status pane refreshes; a review
  over a commit, range, stash or PR says `staging works on work-tree
  reviews only`. `U` in a repo with no commit yet failed (`restore
  --staged` and `reset HEAD` need a HEAD) - `rm --cached` is the third
  fallback. `+` reports `staged all (N files)`; a `=` arriving with
  SHIFT counts as `+`.

### Changed

- **DB view** (`kludge-tab-db`): a masked table's row (`cloud/creds`,
  `cloud/valkey`, `http/oauth_tokens`) shows its JSON with every string
  `********` and the timestamps explained (`// exp in 52m`, `// 7m
  ago`); `r` reveals the values and re-masks, from the entries list
  too, for as long as that detail is open, so `y` / `Y` copy the token.
  The title says `masked` / `revealed`; the chat context stays masked;
  editing stays refused.

## [5.5.0] — 2026-10-17

**5.5.0** (minor): the workspace search modal's Semantic mode becomes
the **RAG** mode: `<leader> f`, `Tab` to RAG, type a question, and the
rows are the knowledge-graph neighbourhood exactly as the chat would
send it, under a token budget you can nudge. `Enter` opens, `w` asks
why, `d` designs, `F2` hands it to the chat. Ask mode retrieves through
the same neighbourhood.

### Upgrading

`git fetch --tags && git checkout v5.5.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** No store, index
or protocol change; `[search] rag_budget_tokens` has a default (`0` =
`[chat] rag_budget_tokens`).

### Changed

- **The search modal's Semantic mode is now RAG.** The rows are the
  packed neighbourhood in pack order - decision notes, notes, the
  `--- definitions ---` block, repo hubs, then chunks - each a tagged
  header row (`[decision]`, `[note]`, `[def] definitions`, `[hub]`,
  `[chunk] api/src/client.py:40-71 method Client.get`) with up to six
  body lines under it; the preview pane shows the anchored file or the
  note. The footer is the chat's summary line plus `~T tokens of B, L
  left out`. Every printable key is still query text, so `Down` / `Up`
  move focus to the rows (the query dims); there `j` / `k` move by
  section, `=` / `-` move the budget by 500 (per open, not saved), `w`
  runs `!why` on that symbol or file (the string the editor's `<leader>
  t w` builds), `d` runs `!design <question>`, `Esc` returns to the
  query. `Enter` opens a chunk or the definitions block in the Editor
  (a hub opens its manifest) and `F2` hands the packed text to the chat
  as the next turn's context, from either focus. `i` still indexes the
  root, `F6` / `F7` still pick root and filters, and the filters prune
  what only the dropped hits brought (`Neighbourhood::retain_hits`).
- **Ask mode retrieves through the neighbourhood**, packed to the same
  budget; its numbered sources are the sections, so an Ask and a chat
  question about the same code see the same context.
- `[search] rag_budget_tokens = 0` (new).
- `kludge-kg`: `Section.anchor` (repo, path, line, symbol; not in `--json`),
  `Neighbourhood::retain_hits`. Ask no longer reads `[coder]
  multihop_retrieval` (ignored since 5.0).
- `.claude/worktrees/` is ignored by git.

### Measured

Release build, a 69-chunk root, ollama `nomic-embed-text`: RAG query
mean 25.7 ms (16.8-32.0), pack mean 40.6 us (the cost of a `=` / `-`).

## [5.4.0] — 2026-10-17

**5.4.0** (minor): `kludge mcp` is gone. The owner cannot use MCP, so
the transport does not need to exist; everything it exposed stays
reachable through `kludge kg` and the chat.

### Upgrading

`git fetch --tags && git checkout v5.4.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** No store,
index, protocol or config change. A `claude mcp add kludge` or
`.vscode/mcp.json` entry pointing at `kludge mcp` should be removed; it
would now fail with `unknown argument "mcp"`.

### Removed

- **`kludge mcp`** (added in 5.2.0): the stdio JSON-RPC server and its
  seven tools. `kludge kg search / symbol / neighbourhood / why / hub /
  deps` with `--json` and the Notes tab's decision notes (`kludge notes
  add`) are the same data from the shell; the chat's `!design` /
  `!why` are unchanged.

## [5.3.0] — 2026-10-17

**5.3.0** (minor): `kl`, a second name for the binary that lands a new
session on a tab (`kl e`, `kl http`); the status row loses the
tab-group hint; an OAuth token preset can extend another, so one
endpoint serves several service accounts (`B2B_ADMIN_OAUTH_EXTENDS =
B2B`).

### Upgrading

`git fetch --tags && git checkout v5.3.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** The install
script now puts `kl` beside `kludge` (a symlink). No store, index,
protocol or config shape change; profiles that define no `_OAUTH_EXTENDS`
key resolve exactly as before.

### Added

- **`kl [tab]`.** The same binary under a second name, installed as a
  symlink by `install.sh`. `kl` attaches like `kludge`; `kl e` / `kl
  editor`, `kl g`, `kl h`, `kl c`, `kl n`, `kl s`, `kl f` (the letters of
  `<leader> <leader>`, or the tab's name) start a new session with that
  tab in front, through the `OpenTab` route `kludge config edit` already
  used. Under `kl` one argument that is a tab wins over a subcommand
  (`kl notes` is the Notes tab; `kludge notes` stays the importer);
  anything else is passed on, so `kl --list` and `kl server status`
  work. `kludge --tab <tab>` (`-t`) is the long form.
- **Service accounts per profile: a preset extends another.**
  `<PREFIX>_OAUTH_EXTENDS = <BASE>` makes `<PREFIX>` a preset that takes
  every key it does not set from `<BASE>` (chains allowed, eight deep;
  a cycle or a non-prefix target is an error naming the `EXTENDS` key).
  Three service accounts on one endpoint are three short presets:

  ```
  B2B_OAUTH_URL       = https://login.example/oauth2/token
  B2B_OAUTH_CLIENT_ID = app
  B2B_ADMIN_OAUTH_EXTENDS  = B2B
  B2B_ADMIN_OAUTH_USERNAME = svc-admin
  B2B_ADMIN_OAUTH_PASSWORD = ...
  B2B_READER_OAUTH_EXTENDS = B2B
  ...
  ```

  The HTTP tab's preset picker lists `B2B Admin` and `B2B Reader`
  (`NAME` / `ORDER` are the one preset's own, never inherited); picking
  the account is picking the preset, so requests, the runner, `kludge
  http run` and the token cache (one token per resolved credential set)
  needed no change. A base that only holds the shared keys and does not
  resolve on its own is hidden from the picker. An inherited `EXTRA`
  with `{{B2B_OAUTH_USERNAME}}` means the resolving preset's username.
  A missing key names the key to set on the preset asked for
  (`set B2B_ADMIN_OAUTH_PASSWORD in the HTTP profile`).

### Changed

- **The status row no longer lists the tab letters.** Its left part is
  `Space ? keys`; the tab group is still `<leader> <leader>` and the
  which-key sheet shows the letters when the chord pauses.

## [5.2.0] — 2026-10-17

**5.2.0** (minor): knowledge graph slice 3 - the chat retrieves along
the graph under token budgets, `!design` and `!why`, `kludge kg
neighbourhood` / `why`, the `kludge mcp` server for issei and other MCP
clients, and the K2 leftovers. The KG line (K1 5.0, K2 5.1, K3 5.2) is
complete. Plan: `docs/plans/kg-slice-3.md`.

### Upgrading

`git fetch --tags && git checkout v5.2.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing to run.** No index
shape change (`INDEX_VERSION` stays 6), no store or protocol change
(protocol 15); the new config keys have defaults. The chat's RAG and
`!agent` prompts change shape (notes and signatures before chunks), so
the first answers after the upgrade read differently - that is the
feature, not a conversion.

### Added

- **The graph neighbourhood** (`kludge-kg` `neighbourhood.rs`).
  `Index::neighbourhood(query, opts)`: one embed serves the code search
  and the notes search; then the symbols the hits hold, one hop of
  `uses` edges both ways, the decision notes linking those symbols (and
  their files), the notes near the question (vectors fused with
  `fts_notes`), and the hub of each repo touched. Ranking: a linked
  decision note +0.30, a hit whose symbol has an edge to another hit's
  symbol +0.01 (the plan said +0.10; fused scores top out near 0.033,
  so that put connected-but-unrelated chunks above the relevant one).
  `pack(budget)` lays it out cheapest first - decision notes, other
  notes, one `--- definitions ---` block of signatures, the repo hubs,
  then the chunks cut at 60 lines - and stops at the first section that
  would pass the budget (`est_tokens` = chars x 2 / 7, rounded up, now
  one function for every caller). `Packed::summary()` is the one line
  the chat shows: `N snippets (api 3, web 2), K decision notes, H hubs,
  ~T tokens, L left out`.
- **Chat RAG and `!agent` retrieve along the graph.** The RAG
  attachment is the neighbourhood of the turn packed to `[chat]
  rag_budget_tokens` (label `RAG (N of M hits, K notes, B-token budget,
  for: ...)`); the `!agent` planner gets `[coder] plan_budget_tokens`
  (2500) and each step `[coder] step_budget_tokens` (1500), with a
  `context | <summary>` row in the run table. The planner's repo layout
  is the repo's hub (package, entry points, layout), not the raw
  directory map. Everything stays inside an 8k window.
- **`!design <question>`.** Builds the neighbourhood of the question,
  packs it to `[chat] design_budget_tokens` (4000) and asks before
  sending: `design: <counts> -> y to send, anything else cancels` -
  counts only, never the text. `y` sends it with a design framing (a
  system prompt for that one send, `AgentManager::prompt_framed`) to
  `[chat] design_agent` (else this view's pin, else the rules). When
  the answer lands: `design: save as decision note? y / n` - `y` writes
  a `Decision: <question>` note with the context, the answer, the links
  of every symbol in the context, tags `decision` and `repo:<name>`.
- **`!why <symbol | path> [--explain]`** and the editor's **`<leader> t
  w`**: a card with the decision notes linking the symbol (then its
  file), the notes naming it, who uses it and what it uses, and the
  last eight commits that added or removed its name (`git log -S`).
  `--explain` packs the card, the linked decisions' bodies and the
  symbol's source to `[chat] why_explain_budget_tokens` (2000) and asks
  the agent why it is the way it is. The card is the one `kludge kg
  why` prints.
- **`kludge kg neighbourhood <text> [--budget n] [--k n] [--repo r]
  [--json]`** (the packed sections, then `-- N left out, per repo: ...
  (~T tokens of B)`) and **`kludge kg why <symbol|path#sym|repo:path#sym>
  [--repo r] [--json]`** (the card; several matches list the candidates
  and exit 1).
- **`kludge mcp`**: an MCP server over stdio for issei, Claude Code
  (`claude mcp add kludge -- kludge mcp`) and Copilot in VS Code
  (`.vscode/mcp.json`; `kludge mcp --help` prints the snippets).
  Newline-delimited JSON-RPC 2.0 (no `Content-Length`), `initialize` /
  `ping` / `tools/list` / `tools/call`, tools `search_code`, `symbol`,
  `neighbourhood`, `why`, `hub`, `deps`, `add_decision` - each answers
  with what the CLI prints as text and the `--json` value as
  `structuredContent`. `add_decision` writes through the running server
  when there is one. The index opens on the first tool that needs it,
  so `initialize` is instant; stdout is reserved for the protocol (fd 1
  is pointed at stderr for everything else).
- **Config**: `[chat] design_budget_tokens = 4000`,
  `why_explain_budget_tokens = 2000`, `design_agent = ""`; `[coder]
  plan_budget_tokens = 2500`, `step_budget_tokens = 1500`.

### Fixed (what K2 left)

- **Every linked definition gets its own `N notes` marker**
  (`Buffer::set_eol_notes`), not the first one plus `+N more linked
  here`; blame still owns the slot while it is on.
- **A method inside a short class shows its own lines**
  (`Hit.symbol_lines`: `method UserRepo.find  users.py:8-13`), in
  `!search`, `kg search` and the search modal.
- **`kg search` and `!search` rows start with the fused score** (three
  decimals, the order the list is in); `--json` keeps `score` (cosine)
  and `fused`.
- **Saving a manifest refreshes the repo hub note.** The save watcher
  tells the re-index whether a `Cargo.toml` / `pyproject.toml` /
  `package.json` / `go.mod` / `requirements*.txt` changed and runs the
  hub hook only then.
- `kludge --help` lists `mcp`, `kg neighbourhood` and `kg why`;
  `kludge notes add --help` / `import --help` print the help instead of
  `unknown argument`.

### Measured

Release build, the 50,680-line fixture plus 200 notes (every tenth a
decision, 20 linked), 20 queries, default options: hybrid search median
2.20 ms (2.46 ms before); `neighbourhood` build median 3.55 ms, max
6.44 ms; `pack` 0.016 ms; `pack(2000)` median 1,626 tokens, max 1,916
(never over); per query 7.7 symbols, 15.2 `uses` edges, 6 notes.

### Known limits

- `!design` / `!why` and the editor's `t w` were verified through tests
  and the glyph guard's screen dumps, not by eye (no tmux at home); the
  CLI and MCP paths were driven on an isolated daemon (two fixture
  repos, a decision note, `kg neighbourhood` / `why` / `search`, the
  MCP tools including `add_decision` through the running server, a
  malformed line and an unknown method).
- A plain `!why <path>` (a file) is the chat's only; `kg why` takes a
  symbol.
- `uses` edges are name-based (K1): a call through an attribute
  (`self.client.get(..)`) makes no edge when the name is short (`get`)
  or ambiguous, so a `why` card's `uses:` can read `-` for a method
  that plainly calls out; cross-repo edges need a unique name of six
  characters or more.
- The `per repo:` part of `kg neighbourhood`'s footer counts the chunks
  sent, so at a budget that leaves every chunk out it reads `none`
  beside a non-zero `left out`.
- `[coder] multihop_retrieval` is still parsed and ignored.

## [5.1.0] — 2026-10-16

**5.1.0** (minor): knowledge graph slice 2 - the index upgrades itself,
decision notes linked to code, repo hubs with their dependencies, the
graph view's code nodes, `kludge notes add` for the agent, and the
two K1 gaps closed. Plan: `docs/plans/kg-slice-2.md`.

### Upgrading

`git fetch --tags && git checkout v5.1.0 && ./scripts/install.sh
--upgrade && kludge server restart`. **Nothing else to run.** The index
format moved (`INDEX_VERSION` 5 -> 6); the server notices on its first
start, re-cuts every stale root on a worker and shows `index:
upgrading to 5.1 - N of M repos (<name>)` on the status row until it
is done (then `index upgraded to 5.1 (N repos, Ns)`). Searches while it
runs say so instead of answering with stale rows. This is the rule from
here on: a release never asks for a rebuild or migration step
(`CLAUDE.md`, working agreements). Protocol 14 -> 15: clients and
server restart together, as `install.sh --upgrade` does.

### Added

- **The index upgrades itself.** `Index::stale_roots()` and the
  server's `IndexUpgrade` pass (`kludge-core/src/index_upgrade.rs`, one
  `kludge-index-upgrade` worker): started at server start and checked
  from every session's poll, one root at a time, a status-row line
  while it runs (the update notice wins the slot when both are due).
  `kludge server status` prints the same line (`index: up to date (N
  roots)` otherwise). The old `index from 4.x: run !index --reset` line
  is gone; `!search` / `!index` / `kludge kg search` say `index:
  upgrading in the background (N repos left)` instead.
- **Re-index on a branch change.** `[coder.index] watch_git = true`
  watches each indexed root's `.git/HEAD` (worktrees followed) every
  30 s and queues the root 5 s after a change: `index: re-indexing
  <name> (branch changed)`.
- **Decision notes.** `n` in the Notes tab opens the template picker
  (`(blank)` first, so `n Enter` is the old blank note) with a built-in
  `decision` template: `## Context / ## Decision / ## Consequences /
  ## Links`. Links take a repo: `[[repo:path#symbol]]` (and
  `[[repo:path]]`); a symbol resolves through the code index first,
  the workspace walk second; `[[file#` autocompletes the file's
  symbols. `[notes] decisions_category = "decisions"`.
- **Editor `<leader> t d` / `<leader> t n`.** `t d` starts a decision
  note on the symbol under the cursor (the enclosing method, class or
  function; the file when none) in the Notes tab, link and tags filled
  in; `t n` lists the notes linking the symbol or the file and `Enter`
  opens one at its line. `[editor] note_links = true` adds an
  end-of-line `N notes` marker on the first linked definition in a
  buffer (off by default; one marker per buffer, the rest counted as
  `+N more linked here`). The table behind both is `notes/code_links`
  (`kludge_tab_api::code_links`), rebuilt by the Notes tab whenever its
  backlinks are.
- **Repo hubs.** Every indexed root gets a `kg/repos` row: package
  name, languages with file and line counts, layout (hidden entries
  such as `.git/` left out), entry points
  (`main`, `app = FastAPI()`, `[[bin]]`, `scripts.start`...), and the
  dependencies read from `Cargo.toml`, `pyproject.toml`,
  `requirements*.txt`, `package.json`, `go.mod` (`kludge_kg::manifests`),
  with `dep` / `depends` edges between indexed roots that name each
  other. The Notes tab materialises each as a generated `repo: <name>`
  note (`@` in the list, `generated: true` in the vault) after every
  index run; its `## Notes` section is yours and survives, the rest is
  rewritten. `kludge kg hub [<root>|--all] [--json]` and `kludge kg deps
  [--json]` print them.
- **The link graph knows code.** `G` rows now carry `* -> <- @ # ?`
  (note, link, backlink, hub, code, missing); a `#` row shows the
  symbol's line and its `uses` / `used by` neighbours (10 each),
  `Enter` on it opens the Editor there, `1` / `2` / `3` set the depth.
- **`kludge notes add --title <t> [--template decision] [--link
  <l>]... [--tag <t>]... [--category <c>] [--body-file <f>|-]`** for
  the agent: through the server when one runs (`ClientMsg::NotesAdd`,
  `ServerMsg::NoteAdded`), else the store directly. **`kludge kg links
  <repo:path#sym> [--json]`** lists the notes linking a symbol or file.
- **Debug console: a progress bar is one row.** Output that ends
  without a newline is logged at once (trace mark `+`), and output that
  starts with `\r` replaces that row instead of adding one (mark `<`),
  so a `tqdm` / `rich` progress bar redraws in place as it does in a
  terminal. `JsonDoc::truncate_lines` in kludge-buffer.

### Fixed

- **A method inside a short class is found by name** (K1 gap): a
  class chunk that holds a named method whole gets the identifier boost
  and reports `method Class.name`, not the class.
- **A new symbol gets `uses` edges from unchanged files** (K1 gap): an
  incremental run looks the names it added or removed up in the chunk
  full-text index and re-runs the edge pass on the files that mention
  them (every file over 50 names). 100 such files: 6 ms -> 140 ms, the
  edges present.
- An unmounted indexed root no longer holds the whole index at the old
  version.
- The hub row and the hub note are not rewritten when nothing in them
  changed, so a save does not churn `indexed_at` or the vault file.

### Measured

Release build, 50,680-line fixture, hash embedder (`cargo test -p
kludge-kg --release -- --ignored probe_ --nocapture`): full index 1,290
-> 1,302 ms; unchanged re-index 3 ms both; hub 181 us; upgrade pass
5 -> 6 over the fixture 51 ms with 0 files re-cut; hybrid search median
2.17 -> 2.35 ms.

### Known limits

- One end-of-line note per buffer, not recomputed on edits until the
  next rebuild (a `Vec` slot in kludge-buffer is the follow-up).
- The Notes tab's hub refresh and the chat's save-watcher re-index do
  not call the hub hook; the upgrade pass, the git watch, `!index` and
  `kludge kg index` do.

## [5.0.2] — 2026-10-16

**5.0.2** (patch): the debug console keeps the program's colours, and
the debugger's housekeeping leaves it.

### Upgrading

`git fetch --tags && git checkout v5.0.2 && ./scripts/install.sh
--upgrade && kludge server restart`. No store or config change.

### Added

- **The debug console shows the program's colours.** ANSI colour codes
  (the 16 named colours, the 256 palette, true colour, bold / dim /
  italic / underline / reverse) become cell styles over the row's own
  colour, as VS Code's Debug Console does: a coloured banner, a log
  level in yellow, a `rich` table. A colour left open across lines, or
  across two output events, carries. Cursor moves, titles and other
  escapes are still dropped, and no pane cell ever holds an escape
  (`kludge_dap::ansi`: `clean_output` keeps SGR only, `sgr_segments`
  turns a line into plain text plus styled ranges). The trace file keeps
  the colour bytes (`less -R`). Plain rows cost nothing extra; coloured
  rows about 1% (PROBE 314-317 us per line vs 311-314).
- **`!! debug` trace lines**: the manager's and the editor's bookkeeping
  (`session start`, `initialize sent`, `kludge-dap manager init`,
  `flushing N breakpoint(s)`, `dispatching configurationDone`) are
  housekeeping now - the protocol view shows them, the console does not.
  The console is the program's output, the run notes, the REPL and
  errors.
- A failed start says why in the console: no adapter output to read a
  listen address from, the adapter stopping before printing it, or a
  refused `initialize` / `launch` / `attach` (`dap: launch failed:
  <message>`).

### Fixed

- Output of one category that was still waiting for its newline when
  another category's output arrived was logged with its escapes intact
  (5.0.1); it is cleaned like every other line now.
- A line started over by a carriage return kept no colour; the colour
  in force is put back.

## [5.0.1] — 2026-10-16

**5.0.1** (patch): the first day on the debugger at work, folded back
in. The debug Output pane is a console you can read, with the raw
protocol trace one key away; a clean buffer follows its file on disk;
`/` takes capitals and is smart-case. Everything ships on `main` as one
version (`release/4.8` is parked).

### Upgrading

`git fetch --tags && git checkout v5.0.1 && ./scripts/install.sh
--upgrade && kludge server restart`. No store or config change.

### Added

- **The debug Output pane is a console.** The program's stdout as it
  printed it, its stderr in red, the adapter's own messages in magenta,
  kludge's run notes dimmed with a `--` lead (`-- launched api
  (app.py)`, `-- stopped: breakpoint at app.py:42`, `-- exited with
  code 1`, `-- terminated`), the REPL exchange (`> expr` in cyan, the
  answer plain), errors with a `!!` lead - what VS Code's Debug Console
  shows. Before, a log line reached only the status line, and the pane
  showed every protocol message as one JSON blob. `t` in the focused
  pane switches to the **protocol** view (the raw stamped trace) and
  back; the title names the view in front and the key. Both views wrap
  long lines, follow the tail, search with `/`, copy with `v y` / `Y`.
  The console keeps 5000 lines; the trace ring grew from 500 to 4000 so
  a startup burst is not lost. Output lines are put back together: an
  adapter forwards the program's pipe in chunks, and Python's `print`
  sends its newline as a separate event, so a piece without a newline
  waits up to 150 ms for the rest of its line (`DapTrace::log_output`).
  Every `DapEvent::Output` the manager sends now also lands in the trace
  file as `.. <category>` lines. A banner's block and box glyphs reach
  the console as printed; ANSI escapes (colours, cursor moves) are
  dropped, and a progress bar's carriage returns leave its last state
  (`kludge_dap::clean_output`), so a coloured line can never leak an
  escape into an attached terminal. The status line shows an output
  event's last line.
- **`Home` / `End`** move to the start / end of the line in every
  read-only viewer (the debug panes, the DB and Notes detail, the Files
  preview, the HTTP response, the Git review), as `0` / `$`.
- **`DocView::wrap`** (off by default, so every other viewer draws as
  before): long lines take as many screen rows as they need, the cursor's
  row stays on screen, `zz` counts screen rows.
- **A clean buffer follows the file on disk.** Edit a file in VS Code
  (or `git checkout`) while it is open in kludge and the buffer reloads
  within a second, cursor kept: `reloaded .env (changed on disk)`; other
  sessions on the same file follow through the shared store. A buffer
  with unsaved edits keeps them and says `<name> changed on disk: :e!
  reloads (your edits go), :w overwrites`; a deleted file says so once
  and keeps its text. One `stat` a second per open file, no read while
  the time and size are unchanged (`Buffer::check_disk`).
- **`:e!` / `:edit!`** reload the file from disk, dropping unsaved
  edits, as in vim. `:open` still saves and hands off to `$EDITOR`.

### Fixed

- **Hiding the debug panel left its pane holding the keys.** `<leader>
  o` and `<leader> d p` hid the panel without dropping the focused pane,
  so `/` opened a search prompt you could not see and `j` / `k` scrolled
  nothing - "it wont type anything". Both routes go through one
  `dap_hide_panel` now, and a pane that is not on screen never gets a
  key.
- **`/PORT` typed nothing.** edtui's search prompt took only characters
  with no modifier, and a terminal reports a capital as Shift+letter,
  so every capital was dropped. Shift+character is text in the prompt
  now, as in insert mode.
- **`/` is smart-case**, as the viewers already were: a pattern with no
  capital matches any case (`/port` finds `PORT=`), one with a capital
  is exact (`/Port` no longer matches `PORT`; jagged's `match_indices`
  folded case always).

### Changed

- `*` / `#` (the word under the cursor) match exactly; they used to
  fold case. vim's `smartcase` leaves `*` alone too.
- The debug panel's announce line and the Output pane's Here table name
  `t` (console / protocol), `Home` / `End` and the wrap. The focused
  title under 70 columns of pane reads `debug | stopped :42 | console |
  t protocol`, so it fits the two-column layout at 80 terminal columns.
- REPL answers are logged as `!! value` trace lines (plain in the
  console; they used to be notes).
- `:e!` in the Git commit modal reloads the message file instead of
  being refused as an `$EDITOR` hand-off.

## [5.0.0] — 2026-10-15

**5.0.0** (major): the first knowledge-graph slice. The code index gains
symbols, item-shaped chunks, hybrid search and `uses` edges in a new
`kludge-kg` crate, a `kludge kg` command line, and defaults sized for an
8k-token agent window. The debugger line continues on `release/4.8`
(4.8.x) and merges forward.

### Upgrading

`git fetch --tags && git checkout v5.0.0 && ./scripts/install.sh
--upgrade && kludge server restart`, then **once** `!index --reset` in
the chat (or `kludge kg index --all`) to re-cut the index - a few
minutes on the bundled model for repos of a few MB. No store migration;
the new tables appear on first use. Settings: `[chat] rag_top_k` 3 and
`rag_budget_tokens` 2000, `[coder] top_k` 6 / `step_top_k` 3,
`[coder.index] max_dir_map_lines` 150 are the new defaults for keys you
never set. Debugger fixes ship from `release/4.8` as 4.8.x.

**Breaking.** The code index is cut and searched differently, so an
index built by 4.x is **rebuilt once**: run `!index --reset` in the chat
or `kludge kg index --all` (until then `!search`, `!index` and `kludge
kg` say `index from 4.x: run !index --reset (or kludge kg index
--all)`, and search answers over the old windows). The index moved from
`kludge-agents` to the new `kludge-kg` crate; `kludge_agents::index` /
`kludge_agents::walk` still re-export it, but `Index::new` now takes an
`Arc<dyn kludge_kg::Embedder>` (`kludge_agents::embeddings::KgEmbedder`)
instead of an `EmbeddingClient` and a runtime handle. `[coder]
multihop_retrieval` is still read and ignored: every search is hybrid.
`PROTOCOL_VERSION` is 14 (`kludge server restart` after the upgrade).

### Added

- **Symbols and item-shaped chunks.** Indexing scans each file's
  declarations (Python, TypeScript / JavaScript, Rust, Go, Groovy /
  Jenkinsfile stages, shell, SQL) into `kg/symbols` (full-text indexed)
  and cuts one chunk per declaration - a long class becomes a header
  chunk plus one per method - with windows only for what no symbol
  covers. The embedded text carries `repo/path | kind qualname
  signature`.
- **Hybrid search.** Vectors and the chunks' full text (`fts_kg_chunks`)
  fused by reciprocal rank, and the chunks of a symbol the query names
  exactly lifted to the top: on a generated 50k-line repo every one of
  20 symbol-naming queries got its definition first, at a median 2.3 ms
  a search. Used by `!search`, chat RAG, `!agent`, the search modal's
  Semantic / Ask and the DB view.
- **`uses` edges** between symbols (`kg/edges`, both directions), from
  each changed file's identifiers; the read side (graph view,
  neighbourhood retrieval) comes in later slices.
- **`kludge kg`**: `search <query> [--repo <root>] [--k n] [--json]`,
  `symbol <name|path#name> [--repo] [--json]`, `index [<path>|--all]
  [--reset] [--json]` (through the running server, `ClientMsg::KgIndex`,
  else in the CLI process) and `roots`.
- **`[coder.index] roots`** (default `[]`): roots `!index --all` /
  `kludge kg index --all` cover besides the indexed ones. `!index --all`
  is new too.
- **`[chat] rag_budget_tokens`** (default 2000, `0` = no cap): the chat's
  RAG attachment stops before the chunk that would pass it (estimated
  as characters / 3.5, headers included).

### Changed

- **Defaults for an 8k-token agent window**, now that a chunk is a whole
  declaration: `[chat] rag_top_k` 5 -> 3, `[coder] top_k` 8 -> 6,
  `step_top_k` 4 -> 3, `[coder.index] max_dir_map_lines` 0 (unlimited)
  -> 150. A config document that sets them keeps its values.
- **Rows show symbols.** `!search` reads `score  repo/path:start-end
  kind qualname`; Notes' Related code, the DB view's vector results, the
  search modal's Semantic / Ask lists and the `!agent` retrieval lines
  read `kind qualname  path:start-end` (the old text for a chunk that is
  no symbol). The RAG attachment's headers read `--- repo/path:start-end
  kind qualname ---`.
- **Hybrid order is kept.** The chat RAG ranks by the fused score with
  the recency boost on top (it used to re-sort by cosine, which sank
  full-text-only hits), and the search modal's root filter sorts by the
  fused score.
- `!index` runs on a worker instead of under the chat lock (every
  attached terminal used to freeze for the run) and reports symbols and
  edges; a relative `!index <path>` resolves against the session's
  directory, not the server's.
- `kludge db clear-index` also empties the `kg/*` tables.

## [4.8.0] — 2026-10-14

**4.8.0** (minor): the second debugger slice from the VS Code comparison -
variables expand into their children, a value can be set in place, and a
`[[launch]]` entry (or a launch.json configuration) can attach to a
running program.

### Upgrading

`git fetch --tags && git checkout v4.8.0 && ./scripts/install.sh
--upgrade && kludge server restart`. No store change, no new config key.
In the Variables pane `l` / `Enter` expands a row with children and `h`
collapses it (or goes to the parent), `c` sets the row's value when the
adapter allows it, `a` makes it a watch. A `[[launch]]` entry with
`request = "attach"` (debugpy `connect` / `listen` through
`[launch.extra]`) attaches instead of launching; stopping such a session
disconnects and leaves the program running. The launch.json import no
longer skips `request: "attach"` configurations.

### Added

- **Expandable variables.** The debug panel's Variables pane is a tree:
  `l` / `Enter` on a structured value (`+` in front) shows its children
  indented below it (`-` in front; 200 at most, then a `... N more`
  row), `Enter` on an open one or `h` closes it, `h` on a child goes to
  its parent. A new stop, a scope switch (`s`) or another frame starts
  it closed again. `a` adds the variable as a watch - the adapter's
  `evaluateName` (`d['k1']`), else its name.
- **Set a value: `c` in the Variables pane.** A prompt on the pane's
  bottom row holds the value; `Enter` sends `setVariable`, the row shows
  what the program now has (an open row closes: its children are
  stale) and the watches are evaluated again; `Esc` cancels. An error is
  the status line and an `!! error` line in the debug output. Adapters
  without `supportsSetVariable` answer `c` with one status line (`dap:
  this adapter cannot set variables`) and the title drops `c set`.
- **Attach configurations.** A `[[launch]]` entry with `request =
  "attach"` connects to a program that is already running (no `program`
  needed); `pre_launch` still runs first:

  ```toml
  [[launch]]
  name    = "uvicorn (attach)"
  adapter = "debugpy"
  request = "attach"            # default "launch"
  [launch.extra]
  connect = { host = "localhost", port = 5678 }
  justMyCode = false
  ```

  (debugpy: `connect` to a program started with `python -m debugpy
  --listen 5678 ...`, or `listen` for one started with `--connect`.)
  **Stopping an attach session disconnects and leaves the program
  running** (`terminateDebuggee: false`, VS Code's default); a launch
  still ends its program. `<leader> d r` disconnects and attaches again.
  The panel reads `attaching...` until the adapter is up, and the F5
  picker tags the row `attach`.

### Changed

- The `.vscode/launch.json` import converts `"request": "attach"`
  configurations (with no `program` default) instead of skipping them;
  only an attach that asks VS Code to pick the process
  (`${command:pickProcess}`) is still skipped, with the reason. `kludge
  debug vscode` prints `request = "attach"` on those entries.

## [4.7.0] — 2026-10-13

**4.7.0** (minor): the first debugger slice from the VS Code comparison -
evaluate at the cursor, a REPL line in the output, pause and restart,
exception text, run to cursor.

### Upgrading

`git fetch --tags && git checkout v4.7.0 && ./scripts/install.sh
--upgrade && kludge server restart`. No store change, no new config.
While stopped: `<leader> d e` evaluates the word (or selection) under
the cursor, `<leader> d a` makes it a watch, `<leader> d u` runs to the
cursor line, `<leader> d r` restarts the session; `<leader> d h` pauses
a running program. In the output pane `:` opens the REPL line (`Enter`
evaluates, `Up` / `Down` history, `Esc`). An exception stop shows the
exception's text in the title and the output.

### Added

- **Evaluate at the cursor: `<leader> d e`.** While stopped, the visual
  selection (else the name under the cursor with its `.` / `->` chain,
  `self.user.name`) is evaluated in the stopped frame: `expr = value
  (type)` on the status line and the full value in the debug output.
  `<leader> d a` adds the same expression as a watch.
- **A REPL line in the debug output: `:`.** With the Output pane
  focused, `:` opens a one-line prompt at its bottom; `Enter` evaluates
  (`repl` context), `> expr` and the value (or the error) append to the
  output, `Up` / `Down` walk the session's last 50 lines, `Esc` closes
  it.
- **Pause and restart: `<leader> d h`, `<leader> d r`.** `h` pauses a
  running program (the stop arrives as any stop); `r` ends the session
  and launches the same config again once the old one has ended, the
  panel staying open.
- **Exception stops name the exception.** The panel title reads
  `stopped (exception: <text>)` and the output gets the event's text,
  plus the adapter's `exceptionInfo` (id, description, stack trace)
  when it supports one.
- **Run to cursor: `<leader> d u`.** While stopped, a one-shot
  breakpoint on the cursor line (never saved, not in the gutter), then
  continue; the next stop removes it. On a line with a breakpoint it
  just continues.

## [4.6.0] — 2026-10-13

**4.6.0** (minor): a debug panel you can read - the output is a full
read-only vim viewer, the panel fits narrow terminals and resizes, and
every key is on screen; indent guides are a shade under the dots.

### Upgrading

`git fetch --tags && git checkout v4.6.0 && ./scripts/install.sh
--upgrade && kludge server restart`. New `[editor] debug_panel_height`
(14). In the debug panel: `<leader> d t` focuses the output, then the
viewer keys (`/` search, `v` / `V` + `y` copy, `Y` all), `f` zooms, `=`
/ `-` change the height, `Tab` cycles panes, `q` leaves; `<leader> o`
hides it. `docs/plans/debugger-vs-vscode.md` is the feature-by-feature
comparison with VS Code's debugger and the two slices that follow.

### Fixed

- **Indent guides are back as light shading, under the dots.** 4.5.0
  let the whitespace dot win the guide column, so the dim guide bars
  that shaded the indent region disappeared and indented code looked
  like the rest. A guide is now a shaded column - the ruler's
  `Indexed(235)` background, `Indexed(237)` on the cursor's own block -
  under whatever the cell shows: the dots still count the spaces, and
  the `│` stays only where no dot is drawn. The cursor band wins on its
  row.

### Changed

- **The debug panel is readable.** Its Output pane is a read-only vim
  view of the trace, like the HTTP response: `h j k l w b e`, `gg` /
  `G`, counts, `PgUp` / `PgDn`, `/` `?` `n` `N`, `v` / `V` then `y`,
  `yy`, `Y` for everything, with the colours per line kept. It follows
  new output while the cursor is on the last line; move up and it stays
  put, `G` follows again. New lines are appended in the poll, not
  re-read every frame; the pane keeps the last 2000 lines (the trace's
  in-memory ring is 500). `f` zooms it (`z` is the viewer's `zz` /
  `za` prefix there; the other panes keep `z`), `y` is vim's operator
  (`yy`) - `Y` copies the whole output, as `y` did before.
- **The panel fits the terminal.** 140 columns and up: Stack | Output |
  Watches | Variables as before; 80 to 139: the output and the focused
  side pane (Variables when none), `Tab` brings the others in; under
  80: the focused pane alone.
- **Nothing about it is hidden.** A launch that opens the panel says on
  the status line how to focus, read, copy, zoom, resize and hide it;
  the titles name the keys (`<leader> d t focus | <leader> o hide`
  unfocused); `?` (`F1` / `<leader> ?`) inside the panel opens on the
  pane's keys (`Here: debug output` / `call stack` / `variables` /
  `watches`). The leader works from a focused pane (`<leader> o` hides
  the panel). `<leader> d t` is "focus debug output".

### Added

- **`[editor] debug_panel_height`** (14, at least 6): the rows the debug
  panel opens with. **`=` / `-`** in a focused panel pane grow / shrink
  it by 2 rows for the session (kept at 6 .. the body less 4).

## [4.5.0] — 2026-10-13

**4.5.0** (minor): Python debugging finds debugpy the way VS Code does
(the extension's bundled copy counts) and installs it when nothing has
it; whitespace dots count the spaces.

### Upgrading

`git fetch --tags && git checkout v4.5.0 && ./scripts/install.sh
--upgrade && kludge server restart`. No store change, no new keys. If
`F5` on a Python launch finds no debugpy it suspends to the shell and
runs `uv tool install debugpy` (or pipx, or a venv under
`~/.kludge/dap/python`), then launches again.

### Fixed

- **debugpy is found the way VS Code finds it, and installed when it
  isn't.** After `$KLUDGE_DEBUGPY_PYTHON`, kludge's venv, pipx and uv,
  the editor's `F5` now tries the launch's own interpreter (a project
  venv with debugpy) and then the copy VS Code's Python Debugger
  extension (`ms-python.debugpy`) ships, newest version, run by path as
  VS Code runs it. With none, the launch no longer stops at "couldn't
  find debugpy": the debug output lists the installs and `F5` runs `uv
  tool install debugpy` (else `pipx`, else a venv at
  `~/.kludge/dap/python`) and launches again. `kludge debug vscode`
  prints `# debugpy: <where>` per Python configuration.
- **Whitespace dots count the spaces, as VS Code's do.** An indent
  guide no longer replaces a space's `.`: with the default `boundary`
  whitespace and guides on, a two-space indent shows `..`, not `│.`.
  The guide column's dot takes the guide's colour (brighter on the
  cursor's block); the `│` stays where no dot is drawn (whitespace
  glyphs off, a blank line inside a block).

## [4.4.0] — 2026-10-12

**4.4.0** (minor): no capital-letter keybindings, as a rule; the
editor's chords go lowercase (`<leader> d` is debug); a source guard
stops new ones and lists the old ones as a shrinking debt.

### Upgrading

`git fetch --tags && git checkout v4.4.0 && ./scripts/install.sh
--upgrade && kludge server restart`. No store change. Relearn in the
editor: `<leader> d <x>` debug (was `D`), `<leader> r d` go to
definition (was `<leader> d`), `<leader> r l` diagnostics list (was
`r d`), `<leader> b` previous pane (was `N`), `<leader> r w` workspace
symbols (was `r S`), `<leader> g l` toggle line blame (was `g B`),
`<leader> t f` comment the file (was `t C`), `<leader> t p` ship
through a PR (was `t S`, undocumented); the debug call stack's previous
thread is `[` (was `T`, `]` is next too); the explorer sidebar's refresh
is `u` (was `R`). `<leader> P` is gone - `<leader> p` is the profile
picker in every tab. The other tabs' capitals are unchanged in this
release.

### Changed

- **Rule: nothing kludge invents is a shifted letter** - a tab command,
  a popup key, a leader chord. Lowercase letters, two-key lowercase
  chords, F-keys. vim's own vocabulary in a buffer or a viewer (`G`,
  `V`, `Y`, `N`, ...) and a courtesy alias beside its lowercase (`y |
  Y`) are not kludge's to rename. Root `CLAUDE.md`, next to the
  no-Alt/Ctrl rule; the plan and the remaining inventory are
  `docs/plans/no-capital-keybinds.md`.
- **The editor's chords are lowercase** - the table above. The
  which-key sheet, the `?` help, the Here tables, the status hints,
  the guides and the crate guides all say the new keys.

### Added

- **`key_scan::no_capital_bindings`** (kludge-core): reads every key
  pattern in `crates/*/src` and fails on a capital letter, with
  `file:line: text` and the rule. Exempt: `G` (last row), a line that
  binds the same letter lowercase, and the `CAPITAL_ALLOW` list, each
  entry tagged `vim` (stays) or `pending` (a remap still owed) and
  each excusing exactly one line that must still exist
  (`every_capital_allow_entry_still_matches_a_line`). The list holds
  137 entries today: 4 `vim`, 133 `pending` (Git 49, HTTP 37, Files
  11, Notes 11, Settings 8, the profile grid 6, Cloud 5, DB 4, the
  shell 2); the editor owes none.
- Tests: `debug_chord_is_lowercase_d` (`<leader> D` arms nothing;
  `<leader> d c` with no buffer opens the launch picker),
  `leader_r_d_requests_definition_and_r_l_lists_diagnostics`,
  `shifted_p_is_not_a_chord`.

## [4.3.1] — 2026-10-12

**4.3.1** (patch): `F5` says why it did nothing; the empty-editor
launch flow has a shell-level test; the guide names the one case the
picker cannot open (the terminal keeps the key).

### Upgrading

`git fetch --tags && git checkout v4.3.1 && ./scripts/install.sh --upgrade
&& kludge server restart`. No store change.

### Fixed

- `F5` while a debug launch is still initializing or a session is
  running was a silent no-op; it now puts `dap: a launch is still
  initializing - S-F5 (or <leader> D s) stops it` (or `a debug session
  is running`) on the status line. A session outlives its terminal, so
  a launch stuck since yesterday made every later `F5` look dead.

### Added

- `app::f5_empty_state_tests`: the owner's daily shape through the
  shell - a workspace restored, no buffer open, the project's
  `.vscode/launch.json` with `module` entries - `F5` opens the picker
  with the imported rows and it stays open across idle loops.
- `docs/guides/editor.md`: when `F5` only "flashes", the terminal
  kept the key (VS Code's integrated terminal binds F5 to Start
  Debugging; some multiplexers too); `<leader> D c` opens the same
  picker, and `kludge debug vscode` prints what it would list.

## [4.3.0] — 2026-10-12

**4.3.0** (minor): ElastiCache discovery removed (the `[aws]` section is
`ELASTICACHE_CACHES`), the Git review opens one file at a time, the
Files hidden-file toggle is findable, zero build warnings.

### Upgrading

`git fetch --tags && git checkout v4.3.0 && ./scripts/install.sh --upgrade
&& kludge server restart`. No store change (the obsolete
`cloud/valkey_aws` rows are cleared on the first connection read). If a
profile relied on discovery, name the caches in its `ELASTICACHE_CACHES`
(`[name=]host[:port]`, comma separated) and the IAM user in
`VALKEY_USER`.

### Removed

- ElastiCache discovery: the Valkey view's `[aws]` section no longer
  calls `DescribeServerlessCaches` / `DescribeReplicationGroups` /
  `DescribeUsers` (the accounts it was for never allow
  `elasticache:Describe*`). Gone with it: the `cloud/valkey_aws` cache
  (its rows are cleared once on the first connection read), the
  IAM-user pick prompt, the read-only discovered rows, the
  `ELASTICACHE_ENDPOINT` profile key and the `elasticache` line of
  `kludge cloud check`.

### Changed

- The Valkey view's `[aws]` section is the profile's
  `ELASTICACHE_CACHES` (`[name=]host[:port]`, comma separated) plus the
  `shared` profile's, as `S3_BUCKETS` / `DYNAMODB_TABLES` /
  `LAMBDA_FUNCTIONS` name theirs. The header is `[aws]  N` (or `[aws]
  none`; the no-connection screen and `?` name the key and the entry
  format). `Enter` signs the IAM token as `VALKEY_USER`
  (the profile's, else `shared`'s) and says so when neither is set; `R`
  re-reads the profile.
- The Git review opens with only the selected file expanded (the first
  one, or the Status file it was opened on); the others are their
  `[+]` headers. Going to a file - `Enter` / `l` on the list, `]f` /
  `[f`, `m` - expands it, the file left behind stays as it is; `R`
  keeps each file's fold state, `zR` still opens all. A collapsed file
  is diffed when it opens.

### Fixed

- Files: `.` (show / hide hidden files) was hard to find. It now says
  `hidden files: shown` / `hidden` on the status line, the current
  directory's title ends in ` +hidden` while they are shown, its `?`
  Here row sits right after filter / sort ("Show / hide dotfiles and
  dot-directories (hidden files)"), and it is in the tab's most-used
  keys.
- Every compiler warning in the workspace build is gone (test-only
  items in the update checker, an unused helper in the editor), and
  the release gate now counts warnings: a non-zero count stops it. The
  macOS linker's `__eh_frame` note on dev builds is the 3.x migrator's
  debug info and goes with it in the next minor.

## [4.2.0] — 2026-10-11

**4.2.0** (minor): the launch picker reads `.vscode/launch.json`.

### Upgrading

`git fetch --tags && git checkout v4.2.0 && ./scripts/install.sh --upgrade
&& kludge server restart`. No store change. Nothing to configure: open
a project with `.vscode/launch.json`, press `F5`.

### Added

- The editor's `F5` launch picker reads `.vscode/launch.json`: after
  the `debug` document's `[[launch]]` entries come the project's VS
  Code configurations, tagged `.vscode` (`debugpy` / `python` ->
  debugpy, `node` / `pwa-node` -> js-debug, `go` -> delve, `lldb` ->
  codelldb, `lldb-dap` / `cppdbg` -> lldb-dap; other keys pass through
  to the adapter). A Python configuration runs under the project's
  interpreter (`python.defaultInterpreterPath`, `$VIRTUAL_ENV`,
  `.venv`, `venv`, pyenv's `.python-version`); `envFile` is read;
  `console: integratedTerminal` goes to the debug output. `attach`,
  browser types and compounds are skipped - the footer counts them and
  `?` lists why. `kludge debug vscode [dir]` prints the same
  conversion as `[[launch]]` TOML.
- Launch variables `${relativeFile}`, `${relativeFileDirname}`,
  `${fileExtname}` and `${workspaceFolderBasename}`.

### Fixed

- The `F5` picker drew nothing with no buffer open (the keys still
  went to it); it draws now.
- An empty `program` is no longer sent in the `launch` request
  (debugpy refuses one next to `module`).
- The session-switcher server test asserted the old session detached
  the instant the new one attached; it waits for both now (it failed
  about one run in four under load).

## [4.1.1] — 2026-10-11

**4.1.1** (patch): the idle cost of 4.1.0's background polling,
measured.

### Upgrading

`git fetch --tags && git checkout v4.1.1 && ./scripts/install.sh --upgrade
&& kludge server restart`. No behaviour change.

### Changed

- `measure_idle_cpu_with_every_tab_built` (kludge-core, ignored): the
  session loop idle for 10 s in five configurations, process CPU time
  and redraw count. On this repo, release build: one built tab 0.25 %
  CPU and 83 ns per poll; every tab built with HTTP in front 0.29 %
  and 185 ns - the six background tabs cost about 100 ns a loop and no
  redraws. A file open in the Editor measures 2-3 % with a redraw every
  loop: that is the project index job the open starts (the chat pane
  reports it as activity until it finishes), present before 4.1.0 and
  over once the project is indexed; not the polling.

## [4.1.0] — 2026-10-11

**4.1.0** (minor): a debugger stop reaches you from any tab; every
built tab keeps working behind the one in front; the DB view pages 100
keys.

### Upgrading

`git fetch --tags && git checkout v4.1.0 && ./scripts/install.sh --upgrade
&& kludge server restart`. No store change. The 3.x migrator
(`lance-migrate`) is still default-on in this release; it goes in the
next minor once every machine has started on 4.x.

### Fixed

- A debugger stop while another tab is in front brings the Editor
  forward: debug an endpoint from the HTTP tab and the breakpoint hit
  puts you in the Editor on the line, with the debug panel and the
  variables up. Before, the stop sat unseen until you switched back.
- Every built tab keeps draining its async work while not in front: an
  HTTP response arriving while you are in the Editor is there when you
  come back, and a Git op, a Notes vault sync or a DB view page lands
  the same way. Only the tab in front asks for redraws, so an idle
  debug session behind the HTTP tab costs no repaints. The Cloud tab
  still runs its login and listing only while in front.

### Changed

- The Notes tab's DB view loads 100 keys per page (was 200); `M` loads
  the next 100. The notes table's `/` full-text search returns up to
  100 hits (was 200).

## [4.0.3] — 2026-10-10

**4.0.3** (patch): popups on the terminal palette by default.

### Upgrading

`git fetch --tags && git checkout v4.0.3 && ./scripts/install.sh --upgrade
&& kludge server restart`. No store change. Every popup (help, palette,
search, pickers, which-key, Git modals, HTTP / Notes popups) now sits on
the terminal's own background. To keep the old dark fill, set `[ui]
overlay_background = "#141620"` in the Settings tab; a saved config
that already sets the key is untouched.

### Changed

- `[ui] overlay_background` defaults to `"none"`: overlays inherit the
  terminal palette like the tabs and the editors, instead of a painted
  `#141620`. The fill stays available for transparent terminals, where
  a popup over the window behind is hard to read.

## [4.0.2] — 2026-10-10

**4.0.2** (patch): mid-paragraph editing in wrapped buffers; popup
editors on the terminal palette.

### Upgrading

`git fetch --tags && git checkout v4.0.2 && ./scripts/install.sh --upgrade
&& kludge server restart`. No store change. `j` / `k` in a wrapped
buffer now step by screen row (`gj` / `gk` are the explicit aliases);
nothing changes with `[editor] wrap = false`.

### Fixed

- In a soft-wrapped buffer (the Notes editor, the Git commit / PR body,
  the HTTP body, Settings raw, the DB row editor, the Files inline edit,
  the Editor with `wrap` on) `j` / `k` / `Down` / `Up` (insert mode
  too) move by screen row, like vim's `gj` / `gk`, with a sticky
  column, so the middle of a wrapped paragraph can be reached and
  edited. `gj` / `gk` are explicit aliases. Operators stay logical
  (`dj` deletes two lines); with `wrap` off nothing changes.
- The Notes editor takes the whole tab body, and it and the Git commit
  / PR body editor sit on the terminal's own background like the
  Editor tab instead of the dark `[ui] overlay_background` fill.

## [4.0.1] — 2026-10-10

**4.0.1** (patch): the 4.0 migration checked again, from outside.

### Upgrading

`git fetch --tags && git checkout v4.0.1 && ./scripts/install.sh --upgrade
&& kludge server restart`. Nothing changes in the store. If you upgraded
to 4.0.0 already and want the proof on your own data, run
`scripts/compare-lance-sqlite.py` (header has the one-liner) against
`~/.kludge/lance.bak-<stamp>` and `~/.kludge/kludge.db`: it reads both
with readers kludge does not share and prints a line per table.

### Changed

- The migrator refuses to go on when the old store's own row count
  (its manifest) differs from what the scan returned - before, a scan
  that dropped a batch would have verified fine against itself.
- `scripts/compare-lance-sqlite.py`: an out-of-process check of a
  migrated store (pylance + sqlite3 + sqlite-vec, via `uv run`),
  every row compared; a manifest as an optional third source.
- `migrate::tests::stress::build_stress_fixture` (ignored): writes a
  work-scale 3.x store with history (20k HTTP entries and bodies up to
  6 MB, 30k 384-d vectors re-indexed and partly deleted, 2k notes,
  overwritten / cleared / dropped tables, binary and NUL keys) plus the
  manifest of what it should hold, for the script above. Run today
  against it and against a copy of the owner's real store: every row
  the same, 0 differences.

## [4.0.0] — 2026-10-10

**4.0.0** (major): the store is one SQLite file (`~/.kludge/kludge.db`, with
sqlite-vec for the vectors and FTS5 for full text) instead of the
LanceDB directory (`~/.kludge/lance/`). The first start moves your data
across, verifies every row, and keeps the old directory as a backup.

### Upgrading

`git fetch --tags && git checkout v4.0.0 && ./scripts/install.sh --upgrade`,
then `kludge` (the server restarts on the new binary; protocol bump). On
that first start - the server, `--standalone` or any CLI command that
opens the store, whichever comes first:

1. every table of `~/.kludge/lance/` is copied into `kludge.db`: KV rows
   byte for byte, vector rows with their embeddings and payloads, in one
   transaction; the new full-text indexes are built from the same rows;
2. the copy is **verified** before anything moves: each table's row
   count, every row read back and compared (embeddings bit for bit), and
   20 vector searches per vector table must find the same nearest row in
   both stores;
3. `~/.kludge/lance/` is renamed **`~/.kludge/lance.bak-<YYYYMMDD-HHMMSS>/`**
   (UTC) - your backup - and the server log and the chat pane say
   `migrated N tables (R rows), V vectors from Lance; backup at
   ~/.kludge/lance.bak-...`.

If a check fails, nothing changes: the partial copy is removed, the old
directory stays, kludge keeps running on it and says `migration failed:
<why>; still on Lance, run kludge migrate-lance`. The failure stands
(later starts stay on the old store) until `kludge migrate-lance` - run
it with the server stopped; `--verify-only` copies into memory and only
reports - succeeds. If anything looks wrong after a migration, `kludge db
restore-lance` lists the backups and `kludge db restore-lance
lance.bak-<time>` moves `kludge.db` aside (kept as
`kludge.db.bak-<time>`) and puts the backup back for the next start to
migrate again. Delete the backup by hand once you're happy.
`$KLUDGE_LANCE_PATH` still works for 4.0.x (the database goes to
`<its parent>/kludge.db`, with a deprecation line); use
`$KLUDGE_DB_PATH=<file>` from now on. The migrator itself (the
`lance-migrate` cargo feature, on by default) goes away in 4.1.

### Changed

- **One SQLite file replaces LanceDB.** `kludge-storage`'s new
  `SqliteStore` implements the same `KvStore` / `VectorStore` traits
  (every caller unchanged) plus a new `TextSearch`. KV tables are rows
  of one `kv(tbl, key, value)` table; each vector table is a sqlite-vec
  `vec0` table (exact cosine KNN, `distance_metric=cosine`); WAL,
  `synchronous=NORMAL`, one writer connection plus three readers,
  `busy_timeout` 5 s, `secure_delete` on (a deleted secret is
  overwritten in the file), `auto_vacuum=INCREMENTAL`; the file is
  owner-only (`0600`). No tokio runtime underneath any more: a
  row-at-a-time call is microseconds (a profile-sized get 4 us, a put
  6 us, release build). Schema in
  `crates/kludge-storage/CLAUDE.md`.
- **Builds lost the arrow / datafusion / lance stack** outside the
  migrator: a cold dev build of the default binary without
  `lance-migrate` takes 46 s (619 crates in the graph) against 277 s
  (902) before, with a 198 MiB debug binary instead of 558 MiB; with
  the migrator (the 4.0.x default) it is still the old size (4.1 drops
  it). `cargo
  check --no-default-features -p kludge-core` and `--features tab-http`
  have no lancedb in their graph.
- **`kludge db` over SQLite.** `compact <table>` hands free pages back
  (`PRAGMA incremental_vacuum`), `compact` alone is a `VACUUM`; `list`
  adds the full-text indexes and the file's size; `vacuum` removes
  leftovers of dropped vector tables. The DB view (Notes `2`) lists the
  rows of vector tables too (`notes/items`, `coder/index/chunks`: the
  id, the payload in the Detail).
- **`kludge server status`** prints `store: <path> (<n> bytes)`.

### Added

- **Full-text search.** Notes `/` is full text over titles, bodies and
  tags (ranked - a title match first - with a ` ~ snippet` on each row;
  every word must match, each as a prefix). The HTTP history's `/` also
  finds words in the kept **response bodies** (a body match shows its
  snippet). The DB view's `/` on `notes/items` is the same full-text
  search. The store keeps both indexes (`fts_notes`, `fts_http_history`,
  porter + unicode61) in step with every write itself, whoever writes.
- **`kludge migrate-lance [--from <dir>] [--to <file>] [--verify-only]
  [--force]`** and **`kludge db restore-lance [<backup>]`** (above).

### Fixed

- `kludge-tab-http` used `tokio::fs` without declaring tokio's `fs`
  feature (the LanceDB stack had been turning it on); every crate now
  checks on its own.

### Dependencies

- New: `rusqlite` 0.37 (`bundled`: SQLite with FTS5 compiled in) and
  `sqlite-vec` 0.1.10-alpha.4, **vendored** under `vendor/sqlite-vec`
  (the crates.io package `#include`s two C files it does not ship;
  built with its DiskANN and rescore index types off - kludge uses the
  flat KNN). `lancedb` / `arrow` are now optional (feature
  `lance-migrate`). `flate2`, `tar`, `bincode`, `md-5` and `chrono`
  no longer come free with the LanceDB stack (they are small on their
  own).

### Measured

| | 3.34.1 (LanceDB) | 4.0 (SQLite) |
| --- | --- | --- |
| Cold `cargo build -p kludge-core`, dev, `debug = 0` | 277 s, 4.7 GiB `target/`, 558 MiB binary, 902 crates | without `lance-migrate`: 46 s, 2.6 GiB, 198 MiB, 619 crates; with it (4.0.x default): 203 s, 4.8 GiB, 561 MiB, 908 crates |
| KV get / put of a 2 KiB row (release) | - | 4 us / 6 us median (12 us / 9 us p99); 50-row scan 0.03 ms |
| Top-10 cosine over 10,000 x 384 (release) | 2.4 ms | 2.8 - 3.3 ms (vec0, NEON on aarch64); top-4000 15 ms |
| Migration of the test fixture (2,006 KV rows, 503 vectors, every row verified, 23 searches compared) | - | 41 ms release, 215 ms debug |

Build times are one cold run each on a 10-core M-series Mac with other
work running; read them as orders of magnitude.

## [3.34.1] — 2026-10-10

### Fixed

- v3.34.0 did not build in release mode (a test-only import used by
  the which-key sheet). Use this tag instead.

## [3.34.0] — 2026-10-10

### Upgrading

`git pull && git checkout v3.34.0 && ./scripts/install.sh --upgrade`, then
`kludge server restart` (protocol bump for the session switcher). Six
passes in one release: editor pass 2 (every editable buffer is a full
vim buffer), Git pass 2, Files pass + session switcher + update check,
HTTP pass 2 (a `kludge-sigv4` crate now shared with Cloud), Cloud Lambda
view (`5`), Notes vault / import / links. Keys that moved are listed
under each section below.

### Added

- **Git tab, second lazygit pass.** Log pane: `C` cherry-picks the
  commit (`V` marks a range, picked oldest first), `v` reverts it
  (`--no-edit`, y/N), `g` resets HEAD to it with a soft / mixed / hard
  popup (hard needs `hard` typed), `t` tags it (a message makes it
  annotated), `T` lists tags (`d` delete, `p` push, `y` copy). Conflicts
  from a pick or revert open the resolve popup (`Y` / `N`; the header
  says `CHERRY-PICK` / `REVERT in progress`).
- **Reflog undo.** `Z` in the Log pane shows HEAD's reflog in the Log's
  place (`HEAD@{n}  sha  action  subject`): `Enter` reviews an entry,
  `g` resets to it (the same popup), `Esc` goes back. Drawn windowed:
  only the visible rows are built, whatever the reflog's length.
- **Bisect.** `B` in the Log pane starts `git bisect` with the cursor
  commit bad and a prompted good one; the Log title says `bisect:
  testing <sha> (N steps left)`, the cursor follows the commit under
  test, `g` / `b` / `s` mark good / bad / skip and `R` resets.
- **Worktrees and submodules.** `w` in Branches lists worktrees (`Enter`
  switches the tab's repo to one, `a` adds - branch + path, the branch
  created if new -, `d` removes); `M` lists submodules (`u` runs
  `submodule update --init`, `Enter` opens one as the tab's repo).
- **PR checkout and merge.** In the PRs pane `c` runs `gh pr checkout`,
  `m` `gh pr merge` with a merge / squash / rebase popup and the PR
  number typed to confirm.
- **Custom commands.** `[[git.commands]]` (`key`, `name`, `command`,
  `confirm`) binds a plain key to `sh -c` with `{sha}` / `{branch}` /
  `{file}` from the Log / Branches / Status cursors, live in the panes
  those name; the output opens in a read-only vim viewer. Keys are
  checked against the built-ins at load: a collision is reported in the
  status line and skipped.

### Changed

- Git Log pane: top is `Home` only - `g` is now reset (lazygit's key).
  In the Log pane `B` is bisect and `Z` the reflog (they focus Branches
  / Stashes everywhere else); while a bisect runs `g` / `b` / `s` / `R`
  are good / bad / skip / reset.
- The Git tab's submodule list is `M` in Branches, not the plan's `m`:
  `m` already merges the cursor branch there.

Upgrading: nothing to do; `[git] commands` is optional (empty by
default).

- **Cloud: a Lambda view (`5 Lambda`).** The account's functions and one
  function read, strictly read-only (no invoke, no write), with the
  credentials the tab already resolves. Left: the functions - name,
  runtime, memory, timeout, last modified; `/` filters by name or
  runtime; `LAMBDA_FUNCTIONS` (comma / newline separated names or ARNs)
  lists them without `ListFunctions`, as `S3_BUCKETS` does for buckets.
  `Enter` opens one: its seven sections load at once - `Config`,
  `Environment`, `Tags`, `Versions`, `Aliases`, `Policy`, `Logs` -
  Config first, the rest as their reads land (`...` loading, `!`
  failed, `-` not permitted / none). The detail is the read-only viewer:
  JSON for Config / Tags / Versions / Aliases / Policy with every
  environment value masked (the code location's presigned query hidden),
  a `key | value` table for Environment with each value `********` until
  `v` (the row) / `V` (all) reveals it - masked again once you leave the
  section; `yy` copies a revealed value, `Y` is refused while anything is
  masked - and the last log lines (`[cloud] lambda_log_lines`, 200;
  CloudWatch Logs `FilterLogEvents` on `/aws/lambda/<name>`, from a
  window that widens 5m -> 1h -> 1d -> 7d until it holds them) with `R`
  to read them again and `/` to search. A refused `GetPolicy` or log read
  is a note naming the permission; a function that never logged says so.
  `s` exports the function list or the section as shown (the environment
  masked unless revealed). REST JSON over SigV4 (`lambda`, the path
  signed double-encoded so an ARN works; `logs` for the log reads);
  `AWS_LAMBDA_REGION` overrides the region for both, `LAMBDA_ENDPOINT` /
  `LOGS_ENDPOINT` the hosts (LocalStack). The function list is shared
  through the `CloudHub` list cache (60 s, `R` re-lists); cursors and
  reveals are per terminal; nothing is written to disk. `kludge cloud
  check` prints a `lambda` line: `ListFunctions: N functions`, or with
  `LAMBDA_FUNCTIONS` each named function's `GetFunction`; a refused list
  is a skip.

Upgrading: nothing to do. `5` in the Cloud tab is its Lambda view now
(it used to jump to tab 5 from there; `<leader> 5` still does). New
optional profile keys: `LAMBDA_FUNCTIONS`, `AWS_LAMBDA_REGION`,
`LAMBDA_ENDPOINT`, `LOGS_ENDPOINT`; new config key `[cloud]
lambda_log_lines = 200`.

- **Notes: import a folder.** `kludge notes import <dir>
  [--category-from-path] [--dry-run]` and `I` in the Notes list (a path
  prompt; category from the folder path): every `.md` / `.markdown` /
  `.txt` becomes a note - title from front matter, else the first `# `
  heading, else the file name; tags / category / pinned from front
  matter; relative images attached (`kludge://image/<id>`); `[[links]]`
  kept; created / updated from the file times. A re-import updates the
  notes from the same files (`source_path`), never duplicates, skips
  unchanged ones. A per-file report (`+` added, `~` updated, `-` skipped
  with the reason, `!` a warning) and a summary line.
- **Notes: the vault folder.** `[notes] vault = "~/notes"` keeps every
  note as `<vault>/<category>/<slug>.md` with front matter (`id`,
  `title`, `tags`, `category`, `updated`), synced both ways on one worker
  thread per folder (none until a vault is set): a save writes the file,
  an edit on disk updates the note, both changed keeps both (the disk
  text as `<title> (disk)`, flagged `!`), a rename / category change
  moves the file, a deleted file trashes the note, a note deleted in
  kludge moves its file to `<vault>/.trash/`.
- **Notes: links.** `[[Title#Heading]]`, `[[Title|alias]]` and code links
  `[[path/to/file.rs]]` / `[[file.rs#fn_name]]` (the Editor at the
  declaring line). `f` in the detail (and `gf`) follows the link under
  the cursor, not the first. Typing `[[` in the note editor autocompletes
  note titles and workspace files (`Tab` / `Down`, `Enter`, `Esc`).
- **Notes: the Links section** under the detail (`b` from the list):
  backlinks with the linking line (`Alpha  L12: ...`) and **Related** -
  the 8 nearest notes and 8 nearest code chunks by embedding, refreshed
  on a worker only while the embedder is resident (`L` loads it);
  `Enter` opens.
- **Notes: the graph** (`G`): the note's neighbourhood two levels deep,
  links out `->` and in `<-` with counts; `Enter` jumps, `/` filters.
- **Notes: trash** - `d` moves a note to the trash (no confirm), `T`
  lists it (`r` restore, `x` purge); `[notes] trash_days = 30` purges
  on start.
- **Notes: templates and the daily note** - `[notes] templates =
  "templates"`: `n` offers that category's notes (`{{date}}`,
  `{{time}}`, `{{title}}` expand); `<leader> d` opens today's note
  `Daily/YYYY-MM-DD` (from the `daily` template). `Tab::leader_rows`
  puts a tab's own leader chords on the which-key sheet.

### Changed

- Notes: `d` trashes instead of deleting (with `y/N`); `G` in the list
  is the graph (`End` goes to the bottom); the backlinks footer became
  the Links section. The list
  reads up to 100,000 notes (was 1,024). Vector search (`s`) runs on the
  blocking pool (it panicked inside an async task over LanceDB).

Upgrading: nothing to do; `[notes]` defaults apply (no vault, 30-day
trash, `templates` category). Deleted notes now go to the trash: `T`
restores them.

### Upgrading

Protocol v12 (`ClientMsg::Switch` / `ServerMsg::SwitchTo`): `kludge
server restart` after the upgrade. In the Files tab two keys moved:

| Was | Now |
| --- | --- |
| `g` top of the listing | `gg` (`g` starts `g.` / `gh` / `gg`; `Home` still works) |
| `f` fzf file jump | `f` filters the listing; `<leader> f` / `F3` is the file finder |
| `dd` deletes for good | `dd` / `D` move to the trash (`[files] trash = false` restores the old delete); `X` deletes for good |

Re-run `./scripts/install.sh` once so it records the checkout for the
update check (`~/.kludge/install.json`), or set `[ui] update_remote`.

### Added

- **Files tab: marks drive every bulk op.** `dd` / `D` on marked entries
  trash them all after one confirm naming the count (`trash  3 items ?
  (y/n)`); `r` with marks opens **bulk rename** - the names in a scratch
  vim buffer, one per line, `:wq` renames every changed line (a deleted
  line, an empty or duplicate name and a name that already exists are
  refused before anything moves; swaps work), `:q!` cancels; `z` counts
  sizes of all of them.
- **Files tab: trash instead of delete.** `dd` / `D` move to the OS
  trash - macOS `~/.Trash` (the `trash` command when on `PATH`), the XDG
  trash with its `.trashinfo` elsewhere; `X` deletes for good after you
  type `yes`. `[files] trash = true`.
- **Files tab: filter, sort, bookmarks, jumps.** `f` filters the listing
  live (`Enter` keeps, `Esc` clears; 10k entries: 0.2 ms a keystroke);
  `s` cycles the sort name / modified / size / extension, `S` reverses
  (directories stay first; shown on the listing's bottom border; `[files]
  sort = "name"`); `b{a-z}` bookmarks a directory, `'` lists the
  bookmarks and `'{a-z}` jumps - stored in `files/bookmarks`, shared by
  every session; `-` the previous directory, `gh` home, `g.` the repo
  root.
- **Files tab: sizes and symlinks.** `z` counts the size of the entry
  (or the marked ones) on a worker with a running total in the row; `Esc`
  stops it. A symlink shows `@` after its name and `-> target` in the
  preview's title; `L` follows it.
- **Session switcher** (`<leader> <leader> <leader>`, F4 > "Switch
  session...", keymap `session.switch`): the server's sessions - id, the
  tab in front, cwd, attached / detached, age. `Enter` moves this
  terminal to a detached session (the one you leave keeps running
  detached, as after closing the terminal), `n` starts a new session in
  this one's directory, `d` ends a detached one (`y`), `Esc` closes.
  `--standalone` lists its one session and says switching needs the
  server. Not yet from inside an editor buffer (the editor's own leader
  keeps the tab group on a third press).
- **Update check**: once a day the server runs `git ls-remote --tags`
  against the checkout you installed from (recorded by
  `scripts/install.sh` in `~/.kludge/install.json`, or `[ui]
  update_remote`) and, when a newer `vX.Y.Z` exists, shows `vX.Y.Z
  available: git fetch --tags && git checkout vX.Y.Z &&
  ./scripts/install.sh --upgrade` on the status row until dismissed (F4 >
  "Dismiss update notice", keymap `update.dismiss`). No network: nothing
  shown. `kludge --check-update` asks now; `[ui] update_check = false`
  turns it off.

- **HTTP tab: the Cookies view.** `C` in the Collections tree (or `H` /
  `L`, which now walk Collections | Profiles | Cookies) shows the HTTP
  profile's cookie jar: domain, name, the cookie under the cursor with
  path, value (masked until `v`), expiry and flags. `e` / `Enter` edits
  one in a form (name, value, domain, path, expires, secure, http only),
  `n` adds one, `d` deletes it, `D` clears its domain, `X` the jar (`y`
  confirms). The next send uses the jar as edited.
- **HTTP tab: client certificates and a private CA.** Profile `[http]`
  keys `_client_cert` (a PEM with the certificate and key), `_client_key`
  (the key in its own file) and `_ca_cert` (PEM roots, added to the
  built-in ones) give mutual TLS; paths are relative to the session's
  directory. The Settings sub-tab says what is in force; `yc` adds
  `--cert` / `--key` / `--cacert`. A PKCS#12 file (`.p12`, or
  `_client_cert_password`) is refused with the `openssl pkcs12` line that
  converts it.
- **HTTP tab: Digest, NTLM and AWS SigV4 auth.** `t` on the Auth sub-tab
  now cycles through Digest (RFC 7616: MD5 / SHA-256, `qop=auth`, the
  401 challenge answered once), NTLM (NTLMv2: type 1 -> the server's
  type 2 -> type 3) and AWS SigV4 (access key, secret, session token,
  region, service; the request signed after its headers and body). Bruno
  `auth:digest` / `auth:ntlm` / `auth:awsv4`, Postman and Insomnia read
  and write them; `yc` uses curl's `--digest` / `--ntlm` / `--aws-sigv4`.
- **HTTP tab: a searchable history that keeps the response.** In `'`:
  `/` searches method, URL, status, date, request and collection (live),
  `f` shows one collection's sends, `Enter` loads the request and its
  response, `d` deletes, `X` clears (`y`). Each entry keeps the request
  as sent and the response body up to `[http] history_body_kb` (256 KB).
- **HTTP tab: diff two responses.** `D` on the response opens a picker
  of the request's last 20 responses (the history) and its examples; the
  diff's `D` swaps the sides, `<` / `>` walk the list.
- **HTTP tab: runner options and reports.** `o` on the run question opens
  iterations, a data file (CSV with a header, or a JSON array of objects:
  each row's columns become `{{vars}}` for one iteration), a delay
  between requests and bail-on-failure. `s` in the run view saves the
  report as JUnit XML (`.xml`) or JSON (`.json`). `kludge http run
  <collection[/folder]> [--data f] [--env p] [--report out.xml]
  [--iterations n] [--delay ms] [--bail]` runs it headless and exits 1
  when a step failed.
- **HTTP tab: more formats.** `I` / `kludge http import` read Insomnia v4
  exports and HAR 1.2 files (the recorded response as an example); `X`
  exports a collection as a Bruno folder, a Postman v2.1 collection or
  an OpenAPI 3 document (a picker, then the path).
- **HTTP tab: copy as code.** `yC` opens a picker - fetch, Python
  requests, HTTPie, Go net/http, Rust reqwest - and copies the request
  rendered as a send would put it on the wire (`yc` stays curl).

### Changed

- `kludge-sigv4`: AWS SigV4 moved out of the Cloud tab into its own
  crate (the Cloud tab re-exports it), shared with the HTTP tab.
- HTTP `D` on the response opens the picker instead of diffing the
  newest example at once; the diff's `D` swaps the sides (`q` / `Esc`
  close it).

### Upgrading

- Nothing to do. History entries written before this version have only
  a method and URL, which is what `Enter` loads; new sends keep the
  request and the response (`[http] history_body_kb = 0` keeps no body).

## [3.33.0] — 2026-10-10

### Added

- **Git tab: the ship pipeline** (`W` in the Git tab, `!ship --commit` /
  `!ship --pr` in chat, `<leader> t S` in the editor). One view runs
  `tests` -> `format` -> `pre-commit` -> `stage` -> `commit` -> `push` ->
  `PR` over the modified files (or the files `!ship` named), each step a
  row (`pending` / `running` / `ok 1.2s` / `failed` / `skipped`) with
  its output in a read-only vim viewer beside it. The commands come from
  the repo's `ProjectProfile` (cache -> `[coder.ship]` -> Justfile /
  Makefile / package.json -> markers) and run with the session's child
  env, output streamed. `Enter` runs the next step, `a` runs all, `r`
  re-runs the failed one, `f` hands its output to the agent, `s` skips,
  `Esc` leaves (the pipeline keeps its state). Every write stops first:
  `stage` shows `git status` and asks y/N (`git add -u`, or the named
  files); `commit` opens the commit editor on the agent's draft (the
  staged diff capped at 400 lines, the branch, the last 5 subjects;
  `[coder.ship] draft_agent`, else the default agent) - `:wq` commits,
  `:q` aborts; `push` shows the remote and branch (`-u` on a new
  branch); `PR` opens the PR editor on a drafted title + body ending in
  a `## Testing` section with the pipeline's results, `:wq` runs `gh pr
  create` and `y` copies the URL. No agent configured: the editors open
  empty. `--commit` stops after the commit. The Git tab's `S` still
  focuses Status (the plan's `S` is `W`).
- **Git review view: PR reviews are complete.** In a PR review `R`
  requests changes, `C` comments, `A` approves (`gh pr review
  --request-changes|--comment|--approve --body-file`); `c` writes an
  inline comment on the line under the cursor or the `V` selection
  (`start_line`), `s` a suggestion prefilled with the selected new-side
  lines in a ```suggestion fence. Comments are drafts (`[draft]` on
  their rows, kept per PR for the session, `d` drops one) until `A` /
  `R` / `C` sends them as one review (`gh api .../pulls/<n>/reviews
  --input`); `send: now` in the editor posts one alone (`gh api
  .../pulls/<n>/comments -f path= -F line= -f side= -f commit_id=`).
  In the PR popup's threads `x` resolves / unresolves the selected
  thread (`gh api graphql`, resolved ones dimmed), and `o` opens the PR
  in the browser from the PR list, the threads and the PRs pane. Every
  `gh` call runs on the tab's worker; errors show verbatim.
- `[coder.ship] draft_agent`: the agent that drafts the pipeline's
  commit message and PR text.

### Added

- **Editor pass 2** (`docs/plans/editor-pass-2.md`):
  - **Git in the editor.** Gutter signs `+` added / `~` changed / `_`
    deleted below - the buffer (unsaved edits included) against the
    index, on a `kludge-editor-git` worker, 300 ms after typing settles,
    on save and when the index changes. `]c` / `[c` walk hunks;
    `<leader> g s` stages the hunk, `g r` resets it (asks), `g p`
    previews it in a popup, `g b` blames the line (`author  date
    summary  sha`), `g B` toggles the cursor line's blame as text after
    it. `[editor] git_signs`.
  - **Snippets**: a completion with `insertTextFormat = 2` (`$1`,
    `${1:placeholder}`, `${1|a,b|}`, `$0`, nested, mirrors, `\$`) puts
    you on the first placeholder; typing replaces it, `Tab` / `S-Tab`
    walk the stops, `$0` / `Esc` end.
  - **Inlay hints** (`textDocument/inlayHint`, the visible lines, after
    edits settle and on scroll) drawn dim after the line - never inside
    it, so columns never shift. `<leader> r h`; `[editor] inlay_hints`.
    A server without them is never asked.
  - **Diagnostics you can read**: the line's first diagnostic dim after
    it (`<leader> r v`, `[editor] diagnostic_text = "eol" | "off"`);
    `gl` / `<leader> r e` show every diagnostic of the line in full in a
    read-only popup.
  - **Buffer picker** `<leader> ,` (last used first) and the project's
    **recent files** `<leader> r m` (last 50, kept with the workspace).
  - **File tree edits** in the `<leader> e` sidebar: `a` new file (a
    trailing `/`: a directory), `r` rename (open buffers follow), `d`
    delete (asks; `trash` when on `PATH`; its buffers close), `y` copy
    the path.
  - **Vim staples**: `gv`, `gi`, `g;` / `g,` (changelist, 100 entries),
    `:g/pat/cmd` / `:g!` / `:v` with `d`, `s`, `norm`, `:norm[al]
    {keys}` over a range, `:sort[!] [u] [n] [i]`, `<leader> =` /
    `<leader> -` increment / decrement with counts (`5 <leader> =`;
    decimal, `-n`, `0x`, `0b`, leading zeros kept), `%` on quotes,
    `:set so=N` (`[editor] scrolloff = 4`), `:set cuc`, trim trailing
    whitespace on save (`[editor] trim_trailing`, `:set tt`), and
    breakindent for wrapped lines (`[editor] breakindent`, `:set bri`).
  - **Large-file guard**: a file over `[editor] large_file_kb` (2048)
    opens plain - no syntax, LSP, inlay hints, git signs, folds or
    bracket colours; the modeline says `large file (N MB): plain mode`;
    `:set lsp` turns them back on.
  - **Colour schemes**: `[editor] theme` = `dracula` / `github-dark` /
    `github-light` / `solarized-dark` / `solarized-light` /
    `gruvbox-dark` / any bat theme name / a `.tmTheme` path, for syntax
    only (the UI keeps the terminal palette); `:colorscheme <name>` for
    the session.
  - **`.editorconfig`** (a small in-crate parser): `indent_style`,
    `indent_size`, `tab_width`, `end_of_line`, `insert_final_newline`,
    `trim_trailing_whitespace`, from the file's directory up to
    `root = true`. `[editor] editorconfig`.
  - **Auto comments**: `<leader> t c` asks the agent (Ask's: `[search]
    ask_agent`) for doc comments on the function / type at the cursor
    or the selection, `<leader> t C` for every undocumented public item
    of the file; the reply is a diff popup - `y` applies (one undo), `n`
    discards. Never the chat lock.
  - **Send selection**: visual `<leader> t a` queues the selection for
    the next chat turn, `<leader> t t` pastes it into the inline
    terminal. The leader now arms in visual mode too.
- **Every editable box is a full vim box**: `%` on brackets and quotes,
  auto-pairs by the box's syntax, auto-indent, surround, the text
  objects, `>` `<` `=` (reindent: `==`, `=ip`, `gg=G`, visual `=`) `gq`
  (reflow to `[editor] textwidth = 80`: `gqq`, `gqip`, visual `gq`) `J`
  `gJ`, `.`, `u` / `U` - in the Editor, the Files inline edit, the Git
  commit / PR editors, Notes, the HTTP body / script / settings editors,
  the Settings raw modes and the DB row editor (`BufferOpts::vim_full`,
  what every `Buffer` constructor starts with; a table test runs every
  key in every host's buffer).
- `TabAction::AttachToChat` / `TabAction::SendToTerminal`, and
  `kludge_tab_api::OneShotAgent` (a one-shot agent answer for a tab;
  kludge-core's `RegistryAgent` over the shared registry).

### Changed

- LSP text sync is incremental for servers that advertise it (the
  changed range per keystroke); full text otherwise, as before. The
  client advertises inlay hints.
- Auto-pairs and auto-indent are on in every editable box (they were
  Editor-only); the Editor still follows `[editor] auto_pairs` /
  `auto_indent`.
- In visual mode `Space` is the leader in the Editor (it moved the
  cursor right).
- The gutter gains a git column when `[editor] git_signs` is on.
- `vendor/edtui`: `KLUDGE-PATCH: breakindent` (wrapped continuation
  rows start at the line's indent; the screen map, the cursor and mouse
  follow).

## [3.32.0] — 2026-10-10

### Upgrading

Protocol v11 (`SessionInfo.built_tabs`): `kludge server restart` after
the upgrade. No chord moved - every `<leader>` chord, digit and alias
does what it did. What changed under your fingers:

| Was | Now |
| --- | --- |
| tab bar across the top | gone; a status row at the very bottom (`profile:<name>`, `N name`). `[ui] tab_bar = true` brings the bar back |
| `<leader> <leader>` (stayed armed) | opens the tab group: `<leader> <leader> e` Editor, `g` Git, `h` HTTP, `c` Cloud, `n` Notes, `s` Settings, `f` Files |
| (none) | `ctrl+e` / `ctrl+g` / `ctrl+h` / `ctrl+l` / `ctrl+n` / `ctrl+t` / `ctrl+y` jump to Editor / Git / HTTP / Cloud / Notes / Settings / Files - user bindings in the built-in `keymaps` document, active only where no `keymaps` document is saved |

A store that already has a `keymaps` document keeps it untouched; to
get the Ctrl jumps, add to its `[global]` table (`kludge config edit
keymaps`):

```toml
"ctrl+e" = "tab.editor"
"ctrl+g" = "tab.git"
"ctrl+h" = "tab.http"
"ctrl+l" = "tab.cloud"
"ctrl+n" = "tab.notes"
"ctrl+t" = "tab.settings"
"ctrl+y" = "tab.files"
```

Under zellij (which owns Ctrl) delete that block from a fresh store's
document instead. A terminal that sends `^H` for Backspace turns
Backspace into `ctrl+h`: bind HTTP to another key there.

### Changed

- **Tabs are built on first visit.** A session builds only the tab it
  starts on; every other tab is constructed the first time a chord, a
  digit, `Tab`, the palette, `kludge config edit` or another tab's
  request (Files opening a file in the Editor) reaches it, with the
  config current then and the session's profile. Reloads, profile
  switches, polls, cache sheds and the end-of-session checkpoint touch
  only built tabs. `kludge server status` lists each session's built
  tabs. A fresh session costs +4.8 MiB resident instead of +12.7 MiB
  (-62%) and builds in ~1.5 ms instead of ~140 ms (unoptimized test
  build, `diet_tests::measure_fresh_session`, A/B in one binary); it
  started no threads before or after.
- **No top bar.** The row goes to the tab body; a one-line status row
  at the bottom (below chat / terminal) shows the tab-group hint, the
  profile and the tab in front. The which-key sheet and the `?` modal
  name the tab and the profile in their titles. `[ui] tab_bar = true`
  restores the old bar.
- **`<leader> <leader>` is the tab group**, in every tab and inside an
  editor buffer: `e g h c n s f`; the second press shows the letters on
  the which-key sheet (a `+tab` row on the first level).
- **Keymap actions `tab.<name>`** (`tab.editor`, `tab.git`, `tab.http`,
  `tab.cloud`, `tab.notes`, `tab.settings`, `tab.files`), and the
  built-in `keymaps` document binds `ctrl+e g h l n t y` to them. They
  are user bindings: kludge's own keys stay Ctrl-free, and a focused
  chat input or inline terminal still gets every Ctrl key.

### Changed

- **Cloud: Valkey's `[aws]` section lists ElastiCache itself.** No more
  typing an AWS endpoint into a form: the section is what the active
  profile's credentials can describe - `DescribeServerlessCaches`,
  `DescribeReplicationGroups` (configuration endpoint in cluster mode,
  else the primary) and `DescribeUsers`, read-only, SigV4 for
  `elasticache`, every page - as `name  host:port  serverless|cluster
  engine  status`, plus the caches the profile names in the new key
  **`ELASTICACHE_CACHES`** (`[name=]host[:port]`, comma / newline
  separated like `S3_BUCKETS`, not seeded; tagged `(profile)`, or
  `(shared)` from the `shared` profile; one row per endpoint, a
  discovered one first). `Enter` connects with IAM auth: the token is
  signed for the serverless cache name / replication group id (an
  entry's `name=`, else the name its host implies: `my-cache-x1y2z3.
  serverless...` is `my-cache`, `clustercfg.orders...` is `orders`),
  serverless from the API / the host, TLS on, as `VALKEY_USER` (the
  `shared` profile's when the active one has none), else the cache's
  first IAM user, else a prompt listing the IAM users. The list is
  cached per profile, credentials and region for 24 h (memory for every
  terminal, and the new `cloud/valkey_aws` table - nothing else from
  the cloud is stored), so it shows at once and offline with `(cached
  3h)`; `R` asks again. A role refused `elasticache:Describe*` reads
  `[aws] discovery denied: AccessDenied - n adds one` and lists its
  `ELASTICACHE_CACHES`. `n` in `[aws]` appends `alias=host:port` to the
  profile's `ELASTICACHE_CACHES` (`e` / `d` edit / remove an entry;
  discovered rows are read-only); `[manual]` (user / password, stored)
  is unchanged. `kludge cloud check` adds an `elasticache` line (the
  three describes' counts; all refused is a skip) and probes the
  profile's entries as Valkey connections (`--valkey <cache>`); `kludge
  cloud valkey add --aws --iam` writes the profile key, `--aws` with a
  password stores a `[manual]` TLS row. `ELASTICACHE_ENDPOINT`
  overrides the Query API endpoint (LocalStack).
- **Typed `[aws]` connections convert once.** On the first read of the
  Valkey connections (or the first `kludge cloud valkey` command with
  no server running), each stored IAM `[aws]` row becomes an
  `ELASTICACHE_CACHES` entry of the `shared` profile (its cache name
  kept as `name=` when the host implies another; its user `shared`'s
  `VALKEY_USER` when unset, else dropped and named), each password
  `[aws]` row a `[manual]` row with TLS on; the status row says
  `valkey: converted N aws connection(s) into ELASTICACHE_CACHES
  (shared), M into [manual]`. A `valkey_aws_converted_v1` row in
  `cloud/valkey` keeps it to once.

## [3.31.0] — 2026-10-09

### Upgrading

`git pull && git checkout v3.31.0 && ./scripts/install.sh --upgrade`. Set
`VAULT_ADDRESS` in the profile to use `4 Vault`; nothing else.

### Added

- **Cloud: a Vault view (`4 Vault`).** HashiCorp Vault KV v2 secrets,
  strictly read-only, logged into with the AWS credentials the tab
  already resolves (static keys, the login command or Ping SSO) through
  Vault's AWS IAM auth: kludge signs an STS `GetCallerIdentity` (SigV4,
  the session token and an optional `X-Vault-AWS-IAM-Server-ID`
  included) and posts it to `auth/<mount>/login`; Vault replays it. One
  profile key, `VAULT_ADDRESS`; the role is `<account>_<role>` from
  `CLOUD_ROLE` / `CLOUD_ACCOUNT` (`VAULT_ROLE`, `VAULT_MOUNT`,
  `VAULT_KV_MOUNT`, `VAULT_IAM_SERVER_ID`, `VAULT_NAMESPACE`,
  `VAULT_CACERT`, `AWS_STS_REGION` override for odd deployments). Left:
  the applications you type (`a`, an ap number; `d` forgets one) and,
  under `--- all ---`, the top level when the policy may list it (else
  `(top-level list not permitted; type an ap number)`). Middle: the tree,
  one `LIST` per opened folder. Right: the secret as a `key | value`
  table, every value `********` until `v` (the row) or `V` (all) reveals
  it - masked again once you leave the secret; `yy` copies the revealed
  row's real value, `Y` is refused while anything is masked, `[` / `]`
  step versions, `m` shows the metadata. No writes, no export. The token
  is shared by every terminal on the server, held to a minute before its
  lease ends, renewed or logged in again, and never written to disk;
  errors are Vault's own `errors`, with the status, request and role.
  `kludge cloud check` prints a `vault` line (the login and a top-level
  `LIST`, never a secret read) when `VAULT_ADDRESS` is set.

## [3.30.0] — 2026-10-09

### Changed

- **Cloud: the Adapt view is about one provider (revision 2).** Select
  a provider's Valkey hash (`<ns>:<env>:<ProviderName>`) and press `A`:
  the view opens titled `Adapt: <ProviderName> (<env>)` and joins, by
  the hash's `metadata.provider_id`, the provider store (every version,
  `LATEST` first, `mappings` folded, `d` diffs a version against
  `LATEST`), the RBAC store (roles with their users), the install store
  (newest first, by whom, `errorMessage` first; the registry's install
  ids by `GetItem` even when the index has no page), the runtime
  registry (LIVE / STAGING with their install record) and the **user
  store** (People: every user id met, with where; `apiKey` masked and the
  session token shown only as its claims), plus the hash itself (Cache,
  the README rendered) and seven Health flags. Three panes: sections |
  items | detail. Any other key: `A: not an Adapt provider hash (no
  metadata.provider_id)`. Every read is a Query or a GetItem; the
  export masks what the screen masks. The provider list, its columns and
  sort are gone.
- **Cloud: Adapt's tables are discovered, not configured.** Each store
  is the DynamoDB table ending `-adapt-provider-store`,
  `-adapt-rbac-store`, `-adapt-provider-install-store`,
  `-adapt-runtime-registry` or `-adapt-user-store` (from
  `DYNAMODB_TABLES`, else `ListTables`); with two deployments the one
  holding the most stores wins and the status line names it; a store
  with no table says so in its section. `ADAPT_<ROLE>_TABLE` still
  overrides when set. `ADAPT_LIVE_PREFIX`, `ADAPT_VALKEY` and
  `ADAPT_EXTRA_TABLES` are gone.
- **Cloud state is per server, not per terminal.** One `CloudHub` on
  the server holds the credential cache, the Valkey connection pool, the
  HTTP client and the bucket / table lists (a minute; `R` re-reads):
  two terminals on one profile log in once, share one Valkey connection
  and one listing. Each terminal keeps its own profile, connection
  pick, cursors, filters and forms.

### Fixed

- **Cloud: Valkey namespaces cover every `:` segment.** The left pane
  is a tree (`adaptv2:` > `dev:` > ...): `Enter` / `l` expands a node or
  lists the keys under its whole prefix (`SCAN MATCH <prefix>*`), `h`
  collapses, `/` searches every node, a one-child chain is one row. It
  grouped by the first segment only.
- **Cloud: a Valkey hash's detail no longer waits behind the key list.**
  Commands are pipelined: a screenful's type / TTL badges are one round
  trip (and remembered while the list lives - scrolling back reads
  nothing), a detail two (`TYPE TTL OBJECT ENCODING MEMORY USAGE`, then
  the length and the value) on its own connection; a refused `OBJECT
  ENCODING` / `MEMORY USAGE` is not asked again. Moving the cursor shows
  the key after 120 ms of rest, an older answer is dropped, and pending
  badge batches are cancelled. Measured against a fake at 20 ms per
  round trip: a 40-row screen plus a detail went from 1981 ms to 45 ms.

### Upgrading

The seven empty `ADAPT_*` keys v3.29 added to every profile are removed
once at startup (`cloud_keys_v5`; a value you set is kept, and an
`ADAPT_<ROLE>_TABLE` you set still overrides the discovery).

## [3.29.1] — 2026-10-09

### Changed

- **`mdx` is the default markdown viewer.** `[ui] markdown_viewer`
  defaults to `"mdx"` (`O` in Files / Notes, `:preview!` in the
  Editor). A viewer that is not on `PATH` (looked up through the
  session's profile env) falls back to the OS opener (`open` /
  `xdg-open`) and the status line says so - `mdx not found: opened with
  open`; neither found is an error naming both. An explicitly empty
  value still means "the OS opener only".
- **Cloud: the Adapt view is reached only through `A`.** It no longer
  has a digit: the tab keeps `1`..`3` (`4` jumps tabs again) and the
  view row shows `1 Valkey  2 S3  3 DynamoDB`, appending ` Adapt ` only
  while it is open. `A` opens it from the Valkey keys only - on that
  provider for a key under `ADAPT_LIVE_PREFIX`, on the provider list for
  any other key (or none); the DynamoDB items no longer take `A`.
  Inside, `Esc` on the list with nothing to close and `[` from the list
  go back to the view it was opened from.

## [3.29.0] — 2026-10-09

### Upgrading

`git pull && git checkout v3.29.0 && ./scripts/install.sh --upgrade`. Every
profile gains the empty `ADAPT_*` keys once; the Cloud tab has a fourth
view (`4 Adapt`, `A` on a provider key in Valkey). Markdown renders in
the Files preview, `:preview` in the Editor and the Notes detail (`r`
for raw); set `[ui] markdown_viewer = "mdx"` for `O` / `:preview!`.

### Added

- **Cloud: the Adapt view (`4`).** One provider of a template-based API
  gateway across its stores, read-only: the provider list is every
  `$LATEST` record (`provider-version-index`, `version =
  9007199254740991`, every page, without `mappings`) joined by name with
  the `SCAN MATCH <prefix>*` Valkey keys - a Valkey-only provider shows
  `no row`, a record without a hash `missing` - with runtime (`LIVE v3`,
  the registry read once over `segment-index`), last install
  (`COMPLETED 2h` / `FAILED 3d`, `provider-id-index`, `Limit 1`) and
  cache (`ok` / `missing` / `stale` against `metadata.version`) filled in
  per visible row. `/` filters by name / id / change group, `s` sorts by
  name / updated / last install. `Enter` opens the provider's sections:
  Overview (at once, from the list's record), Access (RBAC roles -> users
  / AD groups), Versions (`Enter`: a unified diff of the version's
  mappings against `$LATEST`), Installs (`Enter`: `errorMessage` and the
  whole record), Runtime (LIVE / STAGING), Cache (the hash's fields and
  sizes), Mappings (each one in the viewer; README as text), Health
  (`$LATEST` newer than LIVE, LIVE != the last COMPLETED install, cache
  missing / stale, no RBAC record, disabled with a LIVE runtime),
  Artifact (the `<id>/<version>.zip` path) and one section per
  `ADAPT_EXTRA_TABLES` entry. Every store is its own job; a failed one
  says so in its section while the others render. `A` on a Valkey key
  under the prefix or a provider-store item in the DynamoDB view opens
  that provider; `s` exports the combined provider JSON or the section.
  Every read is a `Query` by key or index, never a `Scan`; nothing is
  written to disk but an export. Profile keys `ADAPT_PROVIDER_TABLE`,
  `ADAPT_RBAC_TABLE`, `ADAPT_INSTALL_TABLE`, `ADAPT_RUNTIME_TABLE`,
  `ADAPT_LIVE_PREFIX`, `ADAPT_VALKEY` (the connection; default: the
  Valkey view's), `ADAPT_EXTRA_TABLES` (`label:table:keyattr[:gsi],...`),
  seeded empty into every profile once (`cloud_keys_v4`), and
  `ADAPT_INDEX_VERSION` / `_NAME` / `_INSTALL` / `_SEGMENT` overrides.
  See `docs/guides/cloud.md` (Adapt).

### Fixed

- **The Git tab opens on the repo you launched kludge in.** It used to
  show the first `[git] repos` entry until a file was opened. The
  session's cwd is walked up to the nearest `.git` (a linked worktree
  or a submodule resolves to that checkout); that repo is selected and,
  when `[git] repos` doesn't list it, added first in the dropdown,
  marked `(cwd)`. Outside any repo the first configured entry is shown
  and the status line says `not a git repo: <cwd>; showing <name>`. A
  repo picked from the dropdown sticks for the session (a config reload
  doesn't move back); switching to Git from the Editor / Files still
  follows their repo.

### Added

- **Rendered markdown preview.** One shared renderer
  (`kludge_buffer::markdown`, no new dependency): headings, wrapped
  paragraphs, nested bullet / numbered lists with `[ ]` / `[x]` boxes,
  block quotes, fenced code highlighted by the fence language, inline
  code / bold / italic / strike, links as `text (url)`, images as
  `[image: alt]`, `[[wiki links]]`, tables as aligned columns, rules -
  ASCII plus box drawing, re-wrapped on resize. It is a read-only vim
  viewer, so motions, `/` and `V y` work on the rendered text.
  - **Files:** `.md` / `.markdown` / `README` previews render; `r` in
    the focused preview (`]`) toggles raw / rendered.
  - **Editor:** `:preview` (`<leader> m p`) opens the buffer's rendered
    markdown in a split at the right that follows edits and the cursor's
    heading; `<leader> l` gives it the keys, `:q` there closes it.
  - **Notes:** the detail pane renders the note; `r` toggles raw.
- **`[ui] markdown_viewer`** (empty by default; e.g. `"mdx"`): `O` in
  Files on a markdown file, `O` in Notes (the note exported to a temp
  `.md`) and `:preview!` / `<leader> m o` in the Editor run `<viewer>
  <path>` detached, with the session's profile env. Unset, they use the
  OS opener (`open` / `xdg-open`); a viewer not on `PATH` says so on the
  status line.

Upgrading: nothing to do. Set `[ui] markdown_viewer = "mdx"` (or any
viewer command) with `kludge config edit` to use an external viewer.

## [3.28.1] — 2026-10-08

### Fixed

- **Inline terminal froze during long-running commands.** Output from
  the pty did not count as a change, so the pane stopped repainting
  1.5 s after the keystroke that started a command (`uv sync` looked
  hung while it had finished). Output now keeps the pane painting.

## [3.28.0] — 2026-10-07

### Changed

- **Token presets come from the profile alone.** The compiled preset
  table (`crates/kludge-oauth/src/presets.rs`, `PRESETS`) is gone: a
  preset is a key prefix in the HTTP profile. Every `<PREFIX>` with a
  non-empty `<PREFIX>_OAUTH_CLIENT_ID`, `_OAUTH_URL` or `_OAUTH_HOST` is
  offered (`kludge_oauth::discover`), ordered by `_OAUTH_ORDER` then
  name, drawn as `_OAUTH_NAME` or the prefix title-cased (`AZURE` ->
  `Azure`; `B2B`, `JWT` stay). Every former table column is an optional
  key: `_OAUTH_TOKEN_PATH` (default `/oauth2/token`), `_OAUTH_GRANT`
  (`client_credentials` / `password`; default `password` when USERNAME
  and PASSWORD are set), `_OAUTH_PAYLOAD` (`form` / `json`),
  `_OAUTH_SCOPE`, `_OAUTH_AUDIENCE`, `_OAUTH_EXTRA` (`k=v,k2=v2`, `\,`
  a comma, `{{KEY}}` another key), `_OAUTH_TTL_SECS` (default 3600). A
  host that already has a scheme is used as is. A bad GRANT / PAYLOAD /
  EXTRA / TTL names its key (`set X_OAUTH_GRANT to client_credentials or
  password in the HTTP profile`). The cache key covers every resolved
  key, `EXTRA` included.
- **The Auth tab's Preset token row is one line**: `Preset token  off
  [Azure] B2B DX ESG Saifr Xtrac JWT`, the choice in brackets; `Enter` /
  `e` / `Right` next, `Left` previous; the list under the row is gone. A
  preset missing a key can be chosen (red) and the status line says what
  to set; many presets scroll (`<` / `>`); none reads `none - add
  <PREFIX>_OAUTH_CLIENT_ID to the HTTP profile`. The Headers virtual
  row lists the discovered presets.

### Upgrading

- The `presets.rs` overlay is gone. Move its values into the `shared`
  profile as keys (`kludge profile import shared presets.env --http`, or
  `p` on the profile grid): `default_host` -> `<PREFIX>_OAUTH_HOST`,
  `default_token_path` -> `_TOKEN_PATH`, `default_scope` -> `_SCOPE`,
  `grant` -> `_GRANT`, `payload` -> `_PAYLOAD`, `extra_fields` ->
  `_EXTRA`, `fallback_ttl_secs` -> `_TTL_SECS`, `name` -> `_NAME` (only
  when it isn't the prefix title-cased). `docs/guides/http.md` "Token
  presets" has a full example. Requests keep their stored preset (the
  old names were the prefixes; any case resolves). The default token
  path is now `/oauth2/token` (the home `JWT` entry's was
  `/oauth/token`): set `JWT_OAUTH_TOKEN_PATH=/oauth/token` if you relied
  on it. The home `Password` preset (prefix `PWD`, default scope
  `openid`) is now just `PWD_OAUTH_*` keys: add `PWD_OAUTH_SCOPE=openid`
  to keep its scope (and `PWD_OAUTH_TTL_SECS=900` for its old TTL); a
  request stored on `Password` now names prefix `PASSWORD`, so pick
  `PWD` again on its Auth row.

## [3.27.2] — 2026-10-07

Test-only release: no behaviour change.

### Internal

- Three load-flaky tests made deterministic (20/20 sequential and 20
  concurrent copies at load ~50 during a release build, each):
  `a_slow_chunked_body_streams_then_lays_out` (the fake server trickles
  whitespace until the test has seen `Streaming`, then sends the rest;
  the HTTP tests' `settle` bound is 60 s, a hang-catcher; the
  `_timeout_ms` test's server waits on a channel instead of a 3 s sleep
  and its `took < 2.5 s` bound is gone - the `timed out after 200 ms`
  message proves it; the Assert test's check is `time < 60s`),
  `stash_pane_keys_act_on_the_cursor_entry` (settles before each op:
  the refresh's `git status` held `index.lock`, "could not write
  index") and `thread_audit_one_session_one_file` (counts the
  `kludge-*` / `tokio-*` threads it gained, not macOS's unnamed
  libdispatch ones, which multiply under load). Tests only.

## [3.27.1] — 2026-10-07

### Changed

- `q` asks before it leaves: a one-line confirm over the bottom row of
  the tab (`end this session? y / q to end it, Esc or any other key to
  stay`; `quit kludge? ...` with `--standalone`). `y` or a second `q`
  confirms; `Esc` or any other key stays and is not acted on, so a
  stray `q` then `j` no longer ends the session or moves the cursor.
  The keymap's `quit` action asks too. `Q` is untouched.

### Upgrading

- To keep the immediate quit, set `[ui] confirm_quit = false` (Settings
  tab, or `kludge config edit`).

## [3.27.0] — 2026-10-07

Keys moved (see the Upgrading table below): bare `Space` is the leader
everywhere; row toggles are `m` (HTTP) / `t` (forms); `<leader> p` and
`<leader> P` open the profile picker; the editor's previous pane is
`<leader> N`; the HTTP tree starts collapsed (`zR` opens all,
`[http] tree_start = "open"` restores the old start). Valkey serverless is
a toggle on the connection (`--serverless`); `VALKEY_SERVERLESS=true` in
the profile still works.

### Upgrading

`Space` is the leader in every tab now and nothing else, so a few keys
moved (the `?` modal's Here section lists them):

| Where | Was | Now |
| --- | --- | --- |
| Files | `Space` mark | `m` (and `M` marks every entry) |
| HTTP URL bar | `Space` / `m` method | `m`, or `Enter` on the method |
| HTTP Headers / Params / Form body / Multipart | `Space` toggles the row | `m` |
| HTTP Headers, token-preset row | `Space` cycles | `t` / `Enter` |
| HTTP Settings, Follow redirects | `Space` | `t` / `Enter` |
| HTTP Auth: API key placement, OAuth grant / preset / PKCE | `Space` | `Enter` / `e` (`t` stays the auth kind) |
| Every form (Git, Cloud, Settings...) toggle / choice | `Space` / `Left` / `Right` | `t` / `Left` / `Right` (`y` / `n` unchanged) |
| Cloud export choices | `Space` / `Right` | `t` / `Right` |
| Editor | `<leader> p` previous pane | `<leader> N` (`<leader> p` is the profile picker) |
| Editor DAP exception filters | `Space` / `Enter` | `t` / `Enter` |
| Search modal replace review | `Space` excludes a hit | `t` |

The HTTP collections tree starts collapsed; `[http] tree_start =
"open"` brings back the old start, `"remember"` keeps it as you left it.

### Changed

- **One leader, the same chords in every tab.** `<leader> f` / `/`
  search, `c` / `s` chat / terminal, `i` focus chat, `p` / `P` the
  profile picker, `?` help, `1`..`9` a tab - from a list, the Git review,
  a full-size Cloud detail or HTTP response, the HTTP runner, the
  Settings history, an editor buffer. A tab's bare key stays its own
  (`f` fetches a token in HTTP Auth, `p` pulls in Git); `<leader> p` in
  Git used to replay the leader and pull. One table and state machine,
  `kludge_tab_api::leader` (`Leader`, `GlobalChord`,
  `GLOBAL_LEADER_TREE`); `Tab::allows_leader` lets a tab that captures
  keys without typing take the chords; the editor delegates them. `Esc`
  after the leader always cancels. The which-key sheet lists the same
  chords in every tab (the editor's explorer sidebar too).
- **No tab binds a bare `Space`** (table above). The rule is in
  `CLAUDE.md`; `key_scan::no_bare_space_bindings` enforces it.

### Added

- **HTTP tree starts collapsed**, with `zR` / `zM` (open / close every
  collection and folder) and `za` (fold the row) in the tree, and
  `[http] tree_start = "collapsed" | "open" | "remember"` (`remember`:
  per collection, in `http/ui`).
- Files: `M` marks every entry in the directory (again: unmarks).

### Added

- **DynamoDB queries.** `Q` in a table's items opens a query form built
  from `DescribeTable`: the table or any GSI / LSI, the partition key's
  value (typed by the attribute's declared type; `"..."` forces a
  string), a sort-key condition (`= < <= > >= begins_with between`), a
  filter, `limit` (100), `asc` / `desc`, consistent read (table and
  LSIs). The results replace the scan (`orders (query)`), the pane's
  bottom border and the status row say the condition and `Count` /
  `ScannedCount`; `n` loads the next page (`LastEvaluatedKey`), `Q`
  reopens the form as left, `Esc` goes back to the scan, `s` exports
  what the query returns.
- **Filter expressions typed with literals** (`filter_expr.rs`): `status
  = "active" AND age > 30 AND contains(tags, "x")` - comparisons,
  `BETWEEN`, `IN`, `AND` / `OR` / `NOT`, parentheses, `attribute_exists`
  / `attribute_not_exists` / `attribute_type` / `begins_with` /
  `contains` / `size`, dotted paths and `[n]`, string / number / bool /
  null literals - parsed and sent as the placeholder form with every
  name aliased (reserved words just work) and typed values; errors name
  the column. In the query form's `filter`, and on `/` in the items
  pane: text that parses scans with it as a `FilterExpression`
  (`orders (filter)`), other text stays the local text filter and the
  status row says it is not an expression.
- **Typed Valkey values.** The detail shows a key in its shape: a hash
  as `field | value`, a list / set as `index | value` and a sorted set
  as `score | member` (200 at a time, `m` more: `LRANGE` / `SSCAN` /
  `ZRANGE`), a stream's last 100 entries as `id | fields`
  (`XREVRANGE`), a string as stored (pretty JSON). `Enter` on a row
  opens its value full size, `.` filters the rows by field. The header
  line adds the encoding, memory and length (each skipped when the
  server refuses it); the key list shows a type badge (`str hash list
  set zset strm`) and the TTL.
- **Valkey `serverless` per connection**: an `[aws]` + IAM connection
  has a `serverless` toggle (form; `kludge cloud valkey add ... --iam
  --serverless`; row field `"serverless"`) that signs the IAM token
  with `ResourceType=ServerlessCache`. The profile's
  `VALKEY_SERVERLESS` still counts for a connection without it, and a
  new form starts with it on when the profile sets it.

### Changed

- The DynamoDB items pane's bottom border shows the counts and what is
  listed (`250/250 scanned  scan`). `TableStore::scan` takes the filter;
  `QuerySpec` carries names, the filter, the order, consistent read and
  the page size.

## [3.26.0] — 2026-10-06

Supersedes the work-side 3.25.1-3.25.5 (see `work/PORTED.md`): at work,
check out this tag and re-apply only the `crates/kludge-oauth/src/presets.rs`
overlay from the stash.

### Upgrading

Nothing to do. Requests without a token preset send exactly as before;
a preset is off until you pick one, and only presets whose profile keys
are set are offered.

### Added

- **OAuth token presets** (ported from the work clone, v3.25.2-v3.25.5).
  A named token endpoint configured from the HTTP profile
  (`JWT_OAUTH_URL` or `JWT_OAUTH_HOST` + `JWT_OAUTH_TOKEN_PATH`,
  `_CLIENT_ID`, `_CLIENT_SECRET`, `_SCOPE`, `_USERNAME`, `_PASSWORD`)
  instead of the Auth form. Pick one on **Auth -> OAuth 2.0 -> Preset
  token** or on the new masked virtual `Authorization` row at the top of
  **Headers** (`Space` cycles off / each configured preset; the others
  are listed greyed with the key they miss). A send fetches a missing or
  expiring token on the worker (one fetch per configuration) and sends
  it as `Bearer`; `f` fetches, `o` clears. The token lives only in the
  shared cache `http/oauth_tokens` (masked in the DB browser), keyed by
  a hash of every resolved input; the request stores just the preset's
  name, which a Bruno export writes as `kludge:oauth_preset` in `meta`
  and an import reads back. The engine and a neutral table (`JWT`,
  `Password`) are the new `kludge-oauth` crate; a deployment's own
  presets are one overlay file, `crates/kludge-oauth/src/presets.rs`
  (see `docs/guides/http.md`, Token presets).
- Manual OAuth 2.0 configs share refreshed tokens through the same cache
  (keyed by a config hash), so a second tab or terminal with the same
  config takes the token instead of fetching again.

### Internal

- New workspace crate `kludge-oauth` (deps `serde`, `serde_json`,
  `sha2` - all already in the tree; no new crate downloaded).
  `kludge_storage::HTTP_OAUTH_TOKENS_TABLE` joins `MASKED_TABLES`.

Nothing to run. Profiles that predate them get two empty cloud keys,
`S3_BUCKETS` and `DYNAMODB_TABLES`, once at startup (`cloud_keys_v3`).
Muscle memory that moved with the read-only viewer rule: the HTTP
response's "save as example" is `+` (was `e`), the Git review's "mark
viewed" is `m` in the diff (was `v`; the list keeps `v`), the DB
detail and the Notes detail edit with `Enter` (`e` is a motion there),
Notes' detach is `a` from the list (was `da` in the detail), and the
Git Preview's `B` is a motion (`h` at column 0 leaves the pane). In a
focused viewer digits are counts: leave it (`h` at column 0, `Esc`,
`[`) before a digit switches the Cloud / Notes view or the tab.

### Added

- **Resource-scoped AWS browsing** (work port v3.25.2-v3.25.5).
  `S3_BUCKETS` / `DYNAMODB_TABLES` (comma or newline separated;
  `s3://` and a trailing `/` dropped) list those buckets / tables
  without `ListBuckets` / `ListTables`, titled `(configured)`; without
  them an `AccessDenied` listing falls back to `AWS_S3_BUCKET_PREFIXES`
  (`<prefix>-<AWS_S3_ACCOUNT | AWS_SAML_ACCOUNT | CLOUD_ACCOUNT>-<AWS_S3_REGION
  | us-east-1>`) / `AWS_DYNAMODB_TABLES`; any other failure is shown as
  is. A configured bucket / table that then fails to open shows the AWS
  error code and request id and a one-line hint naming the permission
  (`s3:ListBucket`, `s3:GetObject`, `dynamodb:Scan`). `kludge cloud
  check` probes the first configured bucket (`ListObjectsV2` max-keys
  1) / table (`DescribeTable`) instead of the account-wide list and says
  so.
- **Regions per service**: `AWS_S3_REGION` / `AWS_DYNAMODB_REGION`
  override `AWS_REGION` (or its alias `AWS_DEFAULT_REGION`) for the
  endpoint and the signature.
- **Valkey IAM cache name** (work port v3.25.1): an aws + IAM connection
  takes a `cache name` (the form, `kludge cloud valkey add ... --iam
  --cache <name>`, shown by `list`), signed as `VALKEY_CACHE` into the
  ElastiCache token; rows without one keep using the endpoint's first
  hostname label.
- **Every text pane is a vim viewer** (the new root `CLAUDE.md` rule).
  The Cloud detail (also over the `.` filtered doc and a `?`
  value-search hit), the HTTP response body, the Git Preview and review
  diffs, the DB view's detail, the Notes detail and the Files preview
  (`]`) answer the same read-only vocabulary: `h j k l w b e W B E 0 ^
  $ gg G { } %`, counts, `PgUp` / `PgDn` / `zz`, `/` `?` `n` `N`, `v` /
  `V` + `y`, `yy`, `y` + a motion, `Y` (the whole text), `"a` registers
  where a pane yanks into the editor's registers, `Esc`; the edit keys
  do nothing and the title says `read-only`. One key machine
  (`kludge_buffer::viewer`) behind `DocView` / `ViewerPane` and the Git
  views; read-only editor buffers (`Buffer::readonly`) now allow `v` /
  `V` / `y`, `Y` copies the whole text and the modeline says
  `read-only` (was `[RO]`). `?` (search backward) works in every editor
  buffer too, and `/` starts after the cursor as in vim.

### Changed

- The DB detail scrolls (it was a wrapped paragraph); the Files preview
  scrolls sideways instead of wrapping; a Notes note with images keeps
  its inline images until the detail is focused.
- The Git Preview's `Ctrl-d` / `Ctrl-u` / `Ctrl-f` / `Ctrl-b` are gone
  (no Ctrl built-ins): `PgDn` / `PgUp` / `zz`.
- A refused `DescribeTable` no longer stops a DynamoDB table from
  opening: the scan runs with an unknown key schema.

## [3.25.0] — 2026-10-05

### Upgrading

`git pull && git checkout v3.25.0 && ./scripts/install.sh --upgrade`. Auto-indent
and auto-pairs are on by default in the Editor (`[editor] auto_indent` /
`auto_pairs = false` to turn them off); `[editor] format_on_save` is off
until you set it. Project-wide replace is `F2` in the search modal's Text
mode; the jump list is `<leader> [` / `<leader> ]`.

### Upgrading

Nothing to do. Two `[editor]` keys default on - `auto_indent` and
`auto_pairs` (set them `false` to type as before) - and
`format_on_save = false` is new (`true` or `["rs", "py"]` to turn it
on). The jump list walks with `<leader> [` / `<leader> ]`, not the
`<leader> o` / `<leader> i` the plan named: those stay the debug panel
and focus-chat.

### Added

- **Editor daily-driver pass.** Insert mode: auto-indent on `Enter` /
  `o` / `O` (copy the indent, one level more after `{ ( [` or a Python /
  YAML `:`, `{|}` splits into three lines, tabs kept in a tab-indented
  file) and auto-pairs for `( [ { " ' `` ` ``` (type over the closer,
  `Backspace` removes an empty pair; `'` alone after a letter and in
  Rust, Markdown pairs backticks only). Editor only; host editors keep
  their behaviour.
- **Comments, surround, objects, substitute** in every vim box: `gcc` /
  `gc{motion}` / visual `gc` (comment syntax from the grammar's scope;
  HTML / CSS wrap per line); vim-surround `ys{motion}{char}`,
  `yss{char}`, `cs{old}{new}`, `ds{char}`, visual `S{char}` (tags with
  `t` / `<`); text objects `ip` / `ap`, `it` / `at`, `ia` / `aa`;
  `:s/pat/rep/[gci]` with `%`, `'<,'>` (from visual `:`), `N,M` ranges,
  `&` / `\1` captures and a `y/n/a/q/l` confirm. Each one undoes in one
  step.
- **Registers, macros, marks, jumps, visual block**: `"a` / `"A` /
  `"0` / `"_` / `"+` (the default stays the system clipboard), `:reg`;
  `q{a-z}` ... `q` and `@{a-z}` / `@@` (`recording @a` in the
  modeline); `m{a-z}`, global `m{A-Z}` kept in the workspace, `'x` /
  `` `x `` / `''`; a per-tab jump list (`G` `gg` searches `%` `]d` `:N`
  go-to-def references) on `<leader> [` / `<leader> ]`; visual block on
  `<leader> v` (`I` `A` `d` `c` `y` `$`).
- **LSP**: `<leader> r n` rename across files (unopened files written,
  open buffers one undo each), `<leader> r r` / `gr` references,
  `<leader> r f` format (`[editor] format_on_save`), `<leader> r s` /
  `<leader> r S` document / workspace symbols, `<leader> r d`
  diagnostics list, `]d` / `[d`. Results open in a filterable picker; a
  server without the capability says so on the status line.
- **Project replace** in the search modal's Text mode: `F2`, type the
  replacement, `Enter` previews `old -> new` per hit, `Space` excludes a
  hit, `Enter` applies through the Editor (`N files, M replacements`).

### Internal

- edtui patches (`KLUDGE-PATCH: daily-driver`): `EditorState::capture_undo`,
  `Target::Span`, `pub use Selection`.
- `regex` is now a direct dependency of kludge-buffer (already in the
  tree via kludge-core / ignore - no new crate); `lsp-types` of
  kludge-tab-editor (already in the tree).

## [3.24.0] — 2026-10-05

### Upgrading

Nothing to do. Two Git keys moved: stage-all is `+` (was `A`, now
amend --no-edit) and the rebase planner runs on `Enter` (`x` adds an
exec line).

### Added

- **Git tab: lazygit parity.** Amend (`a` edits HEAD's message, `A`
  keeps it; a pushed HEAD asks first) and reword (`r` in Log: HEAD by
  `--amend --only`, an older commit by a scripted `rebase -i`); the
  rebase planner gains `e` (edit) and `x` (an exec line). Branches: `n`
  new from the cursor, `d` / `D` delete (`-D` needs the name typed),
  `R` rename, `m` merge (`--no-ff` toggle), `b` rebase onto, `f` fetch
  `--all --prune`, `u` set upstream, remote branches under a `remotes/`
  fold (`Enter` checks one out as a tracking branch), `^ahead v behind`
  on every row. `P` / `p` open push (plain / `--force-with-lease` with
  the name typed / `-u origin <branch>`, preselected without an
  upstream) and pull (ff-only / rebase / merge) popups. The Log is
  `git log --graph --all --decorate` in ASCII, paged by 200 (`G`),
  merges included (`M` hides them), `/` searches (`--grep`, `s/` for
  `-S`, `a/` for the author), `f` filters by a path (`--follow`), `y` /
  `Y` copy the SHA, `c` checks a commit out detached. Stashes act on the
  cursor entry (`a` / `p` / `d`), `n` pushes with a message and
  `--keep-index` / `--include-untracked` / `--staged`, `r` renames (drop
  + store). `d` in the Preview or the unstaged review discards the hunk,
  `V` ... `d` the selected lines, from the work tree only. `y` copies a
  branch name / path / SHA. A merge, rebase or pull that stops on
  conflicts opens the resolve popup; `Y` / `N` continue / abort a merge
  as well as a rebase, and the header says what is in progress.

### Changed

- Git tab keys that moved: stage all is `+` (`A` amends in Status); the
  rebase planner executes on `Enter` (`x` adds an exec line). Pane keys
  shadow tab-wide ones in that pane only: `R` renames in Branches, `D`
  force-deletes there, `r` rewords in Log and renames in Stashes, `c`
  checks out a commit in Log, `p` pops in Stashes, `M` toggles merges in
  Log. The stash popup's `p` pops the selected stash, not `stash@{0}`,
  and `d` asks first. The Log lists every branch with merges (it was
  HEAD's first 50 non-merge commits).
- A Git refresh lands branches + status and the Log page separately,
  so a slow graph never holds the Status pane back.

## [3.23.0] — 2026-10-05

### Upgrading

Nothing to do. Scripts now run through a Bruno shim in front of the
`node` / `python3` you already have; a script that prints its own
`{"set_vars": ...}` line works as before. Bruno collections imported
before this release keep their `tests` / `assert` / `vars:*` /
`params:path` blocks in the request notes: re-import (or `R` on a
linked one) to get them into the new fields.

### Added

- **HTTP: Bruno scripts run.** Pre / post scripts and a new **tests**
  block (Scripts sub-tab: `j` / `k` move between pre, post and tests)
  run with Bruno's API: `bru.setVar` / `getVar` / `setEnvVar` /
  `getEnvVar` / `getProcessEnv` / `interpolate` / `setNextRequest` /
  `sleep` / `cwd`, `req.getUrl` / `setUrl` / `getMethod` / `setMethod`
  / `getHeader(s)` / `setHeader` / `deleteHeader` / `getBody` /
  `setBody` / `getName` / `getTimeout` / `setTimeout`, `res.getStatus` /
  `getHeader(s)` / `getBody` / `getResponseTime` / `status` / `body` /
  `headers`, `test(name, fn)` and a chai-style `expect` (`to.equal`,
  `eql`, `be.a`, `have.property`, `include`, `match`, `be.oneOf`,
  `above` / `below`, `.true` / `.false` / `.null` / `.undefined`,
  `not`, ...). Still external processes (no embedded engine): a prelude
  is put in front of the script, about 1-2 ms over the interpreter's
  own start (~30 ms node, ~15 ms python3). The Python prelude has the
  same names in camelCase and snake_case. A Bruno call kludge doesn't cover fails naming it
  (`bru.runRequest is not supported by kludge's Bruno shim`). Test
  results show in the Assert sub-tab under the checks, count in the
  status line's `checks n/m` and fail a runner step.
- **HTTP: collection and folder scripts.** `collection.bru` /
  `folder.bru`'s `script:pre-request`, `script:post-response` and
  `tests` run around every request inside, in Bruno's order: collection
  pre, folder pre, request pre, the request, request post, folder post,
  collection post, then the tests the same way. `e` on a collection or
  folder in the tree edits them with its other settings. Scripts of one
  language in a row share one process.
- **HTTP: Bruno import completeness.** `assert` blocks become Assert
  lines in Bruno's own grammar (`res.status: eq 200`), which the Assert
  sub-tab now understands with every Bruno operator (`eq neq gt gte lt
  lte in notIn contains notContains length matches notMatches
  startsWith endsWith between isEmpty isNull isUndefined isDefined
  isTruthy isFalsy isJson isNumber isString isBoolean isArray`);
  `vars:pre-request` / `vars:post-response` land in a new **Vars**
  sub-tab (post-response values like `res.body.token` are set into the
  profile after the response - no script needed); `params:path` become
  `:id` Params rows that fill the URL's `/:id` segment; `tests` land in
  the tests block; `docs` in a new **Docs** sub-tab (`e` edits). All of
  them export back to `.bru`.
- **HTTP: OAuth 2.0 tokens refresh themselves.** A send whose token is
  missing or within 30 s of expiry gets a new one first: the
  `refresh_token` grant when there is a refresh token, else client
  credentials / password run again (authorization code still asks).
  One refresh is in flight per auth config, so two tabs or a runner
  share it. The status says `token refreshed`. A new **Refresh token**
  grant takes a refresh token you already have.
- **HTTP: dynamic variables.** `{{$timestamp}}`, `{{$isoTimestamp}}`,
  `{{$uuid}}` / `{{$guid}}` / `{{$randomUUID}}`, `{{$randomInt}}` /
  `{{$randomInt(1,6)}}`, `{{$randomString(n)}}`, `{{$randomEmail}}`,
  `{{$randomName}}` - a fresh value per send.
- **HTTP runner:** `bru.setNextRequest("name")` jumps, `null` (or
  `bru.runner.stopExecution()`) ends the run.

### Fixed

- **HTTP:** `S` on a request now saves its Assert checks too (they were
  only kept by the request strip).
- **HTTP docs:** the response pane's `?` no longer lists a Timeline
  sub-tab (there is none), and the crate guide's OAuth grant list
  matches the code (it named a `refresh_token` grant that did not
  exist; it does now).

## [3.22.0] — 2026-10-05

### Upgrading

`git pull && git checkout v3.22.0 && ./scripts/install.sh --upgrade`. An
`[aws]` Valkey connection now authenticates with its own user/password
over TLS; one saved before 3.22 with a user and no password keeps the
IAM token path (`IAM auth [x]` in `e`). The DB view (Notes, `2`) edits
rows with `e`; it shows stored values in full, secrets included.

### Added

- **DB view: `e` edits a row.** In the Notes tab's DB view, `e` on the
  selected row (Entries or Detail) opens its value in the vim editor
  over the three columns, titled `edit <table> / <key>`: JSON
  pretty-printed (2 spaces, key order kept), other text as is
  (`config/docs` with TOML highlighting). `:w` saves, `:wq` / `:x` save
  and close, `Esc` / `:q` close a clean buffer (a dirty one stays and
  says so), `:q!` discards. A save is checked and written by the
  table's owner: `config/docs` through the config store (the real
  parsers, history kept, every session reloads), `env/profiles` through
  the profile store (history, every session follows), `cloud/valkey`
  through the Cloud tab's connection store; any other table must still
  be JSON if it was (stored compact, key order kept). A rejected text
  shows `not saved: <reason>` and nothing is written; a save says
  `saved <table>/<key> (N bytes)`. Not edited here, with the reason:
  binary values (`not text (N bytes)`), the coder index (`re-run
  !index`), notes (`edit in the Notes view (1)`), stored cloud
  credentials. The Detail column now shows plain text (a TOML document)
  as text instead of a hex dump.

### Changed

- **Cloud: `[aws]` Valkey connections authenticate with a password;
  IAM is opt-in.** ElastiCache clusters with an `AUTH` password (an
  auth token) now just work: the `[aws]` form has a masked **password**
  (optional), an optional **user**, TLS always on, and a new **IAM auth
  `[ ]`** toggle, off by default. Off: kludge connects over `rediss://`
  with `AUTH [user] password` (no `AUTH` when both are empty) and needs
  no AWS credentials - the profile's session token stays for S3 /
  DynamoDB. On: the previous behaviour - the password field reads `-
  IAM token -`, the user is required, and the token is signed with the
  profile's cloud credentials. In `[manual]` the row reads `manual:
  n/a`. List rows add ` iam` after `tls`.
- **CLI:** `kludge cloud valkey add <name> --aws --host <h> [--user u]
  [--password-stdin] [--iam]` (`--password-stdin` now works with
  `--aws`; `--iam` is aws only and takes no password); `list` has an
  `iam` column.
- **Stored rows:** `cloud/valkey` `aws` rows gain `"iam"`. A v2 row
  without it reads as a password connection; a v1 (url) `aws` row with
  a user and no password - the shape that minted an IAM token before -
  reads as `iam: true`, so existing IAM connections keep connecting the
  same way.
- **Fix:** a Valkey connection with a user and no password no longer
  sends the user name as the password (`redis://u@h` is a bare
  password in a URL; it is written `u:@` now, and an empty password in
  a URL means no `AUTH`).
- **Tests:** `a_short_token_does_not_loop_the_login` (Cloud) is
  deterministic: the process-wide logout counter, bumped by other tests
  removing stored credentials, could void the login's hold between its
  login and its polls and start a second one under load; the login
  tests now give their credential caches their own counter.

## [3.21.0] — 2026-10-02

### Upgrading

`git pull && git checkout v3.21.0 && ./scripts/install.sh --upgrade`. Stored
Valkey connections keep working: URL-style rows are read into the new
fields and rewritten on their next save. An `[aws]` connection is now
always TLS. The default connection timeout is 5 s (was 15 s).

### Changed

- **Cloud: Valkey connections are entered field by field**, like the
  Redis VS Code extension: `n` / `e` open a form with **alias, section
  (aws | manual), host, port (6379), user, password (masked), timeout
  ms (5000), TLS `[x]`** - no URL string. In `[aws]` the password is the
  IAM token kludge signs (`- token -`) and TLS is always on; in
  `[manual]` both are yours. `e` shows a stored password as `********`
  and keeps it unless changed. Errors (alias empty or taken, host, port
  1..65535, timeout 100..120000) show in the form, which stays open.
  List rows read `alias  host:port [tls]`.
- **The stored shape is migrated.** `cloud/valkey` rows are now
  `{v: 2, name, auth: "aws"|"manual", host, port, user?, password?, tls,
  timeout_ms, db?}`; a v1 row (`url`) is read by parsing its url and
  written in the new shape on its next save, so existing connections
  keep working. An `aws` connection saved with `redis://` now uses TLS
  (IAM auth needs it).
- **The connection timeout is real.** A connection's timeout (and a
  profile's `VALKEY_TIMEOUT_MS`) bounds the TCP connect, the TLS
  handshake and every read; the default drops from a fixed 15 s to 5 s.
- **CLI:** `kludge cloud valkey add <name> --aws|--manual --host <h>
  [--port <p>] [--user <u>] [--password-stdin] [--tls|--no-tls]
  [--timeout <ms>] [--db <n>]`; `add <name> <url> [--aws|--manual]`
  still works (the url is parsed into the fields). `list` prints alias,
  section, `host:port`, tls and user - never the password.

### Added

- `kludge_tab_api::Form` gains a toggle field (`Form::toggle`, `[x]` /
  `[ ]`), a choice field (`Form::choice`), disabled fields
  (`set_disabled`, skipped by `Tab`) and a status line (`set_status`).

## [3.20.0] — 2026-10-02

### Upgrading

`git pull && git checkout v3.20.0 && ./scripts/install.sh --upgrade`. Every
profile gains an empty `CLOUD_LOGIN_URL` key once. At work set it to
your Ping SSO start URL (with `CLOUD_USER`, `CLOUD_PASSWORD`,
`CLOUD_ROLE`, `CLOUD_ACCOUNT`, `AWS_REGION`) and leave `CLOUD_LOGIN_CMD`
empty; at home static keys keep working. `kludge cloud check <profile>`
reports the source as `ping (CLOUD_LOGIN_URL)`. New dependency in
`kludge-tab-cloud`: `base64 0.22` (already in the tree via kludge-core).

### Added

- **Cloud: the Ping SSO login, in-crate.** A profile with
  `CLOUD_LOGIN_URL` (your PingFederate start URL) + `CLOUD_USER` +
  `CLOUD_PASSWORD` (+ `CLOUD_ROLE` / `CLOUD_ACCOUNT` to pick the role,
  `AWS_REGION`) logs in without an external command: the Ping login
  form is filled and followed (cookies kept by hand, redirects and
  pass-through pages followed), the SAML assertion's roles are read and
  one picked, and STS `AssumeRoleWithSAML` gives the temporary keys -
  cached and stored like any login. Precedence: static keys >
  `CLOUD_LOGIN_CMD` > `CLOUD_LOGIN_URL`. Failures say what happened
  (a rejected login, a second-factor page by its fields, an unknown
  page by its title and fields, the offered roles, STS's error code),
  never the password or the assertion. `kludge cloud check` names it
  `ping (CLOUD_LOGIN_URL)`; `STS_ENDPOINT` overrides the STS URL.
  Unverified against a real Ping until first use: second factors are
  refused, not handled.
- `CLOUD_LOGIN_URL` is a seeded profile key: new profiles carry it
  empty, and existing ones get it once at the next server start
  (`cloud_keys_v2`; values and keys you deleted are left alone).

## [3.19.0] — 2026-10-02

### Upgrading

`git pull && git checkout v3.19.0 && ./scripts/install.sh --upgrade`. No
config changes needed. On first server start a leftover `<name>.example`
profile is folded into `<name>` (missing http keys added, nothing
overwritten) and removed. The terminal cursor is now the real one: if
your terminal hides or does not blink its cursor, that is a terminal
setting.

### Added

- **A real terminal cursor in every text input.** Inputs used to paint
  a reversed cell (or a `_` / bar glyph); the terminal's own, blinking
  cursor now sits where you type: form fields (masked ones after the
  last `*`), chat, the search / palette / help / `~` queries, the
  HTTP URL bar, header / param / multipart / auth / settings cells, the
  name prompts, response filter and WebSocket input, Git stash message
  and review search, Notes filters and prompts, Cloud filters, searches
  and the export path, Files create / rename, the Settings filter, the
  DB filters, the editor's `:` line and watch prompt, and the inline
  terminal. Vim buffers (Editor, raw TOML / `.env`, Notes, commit / PR
  body, HTTP body, Files inline edit) show it in insert mode and on
  the `:` / `/` line (the modeline now shows the `/` pattern being
  typed); normal and visual mode keep the block cell. Only what has the
  keys shows one: the tab's cursor is off while chat, the terminal or
  an overlay has them.

### Fixed

- **Paste in a vim buffer's normal mode lands after the cursor**, like
  vim's `p`: on `CLOUD_USER=` with the cursor on `=` a paste now gives
  `CLOUD_USER=value`, not `CLOUD_USERvalue=` (column 0 on an empty
  line). The cursor ends on the last pasted character, and `u` undoes
  the paste in one step - checked through raw TOML / `.env` mode, the
  HTTP body editor and the Notes editor.
- **Leftover `*.example` profiles are folded into their base, once.**
  A 3.18.0 Bruno import created `sandbox.example` next to `sandbox`; on
  the first server start the keys `sandbox` lacks are copied in (never
  overwriting, secrets kept, a history version) and `sandbox.example`
  is removed. The server log says `profiles: folded sandbox.example
  into sandbox (+N http keys), removed`.

### Changed

- **Cloud says why it is not configured.** Instead of one generic
  sentence, the "not configured" screen, the login status and `kludge
  cloud check` name the case: the account fields (`CLOUD_USER` ...) are
  set but `CLOUD_LOGIN_CMD` is empty (and what that command is), a key
  id without its secret, or no `AWS_REGION` - and where the keys go
  (the `[env]` part of the active app profile). Never a value.
  `docs/guides/cloud.md` has a "home (static keys) vs work (login
  command)" paragraph.

## [3.18.1] — 2026-10-01

### Upgrading

`git pull && git checkout v3.18.1 && ./scripts/install.sh --upgrade`. No
config changes needed. On first server start an empty `VALKEY_URL` row
is removed from each profile (a set value stays); add Valkey
connections with `n` in the Cloud tab or `kludge cloud valkey add`.
If a `sandbox.example` profile exists from 3.18.0, delete it in
Settings (`D`) - its keys now live in `sandbox`.

### Fixed

- **Pasting from the terminal works everywhere.** The client enables
  bracketed paste, but the shell dropped every non-key event before any
  tab saw it, so a paste went nowhere - secrets, `.env` blocks, URLs
  alike. A paste now reaches whatever has the keys (never a built-in: a
  pasted `q` is text). Single-line inputs take its first line (form
  fields, masked secret fields too, the URL / header / auth fields, name
  prompts, filters, the search / palette / help queries); multi-line
  ones take it whole (raw `.env` and config raw mode, the body and
  script editors, editor buffers, Notes, the commit / PR body, chat
  input, the inline terminal - bracketed when the program asks). The
  vim buffer inserts a paste in normal or insert mode at the cursor as
  one undo step, and no longer touches the yank register.
- **Bulk paste into a profile.** On the profile grid (Settings and the
  HTTP Profiles view, `[http]` and `[env]` alike), a terminal paste of
  `KEY=value` lines merges like `p` (`added N, replaced M`); while a
  value is being edited, the paste goes into the value.

### Changed

- **Valkey connections are UI-managed.** `VALKEY_URL` is no longer a
  seeded profile key; a one-time cleanup removes the empty one 3.18
  seeded (a set value is never touched). The Valkey view lists
  connections in two sections - `[aws]` (host only, the token signed
  with the profile's cloud credentials) and `[manual]` (credentials in
  the URL); `n` asks which (prefilled from the cursor, inferred from
  the URL when left empty). The legacy `profile` entry shows only when
  the profile sets `VALKEY_URL` / `VALKEY_HOST`, under its section. The
  "not configured" screen and `kludge cloud check` point at `n` /
  `kludge cloud valkey add <name> <url> --aws|--manual` (`--url` kept
  as an alias; no flag = the URL decides).
- **Bruno template environments fold into their base profile.**
  `environments/sandbox.example.bru` (and `-example` / `_example`) no
  longer makes a `sandbox.example` profile: it fills `sandbox`'s
  `[http]` part with the keys it lacks (empty values too), never
  overwriting one, after the real environment - `profile sandbox
  [http]: +N from sandbox.example (template)`. Existing
  `*.example` profiles are left alone.

## [3.18.0] — 2026-10-01

### Added

- **`?` opens on "Here".** The keybinding modal's first category,
  selected on open, is the focused pane / state's keys with a full
  description each - `Here: Profiles list`, `Here:
  insert mode`, `Here: Status pane`, `Here: Valkey keys` -
  for every tab and its main states (Editor normal / insert / visual /
  explorer, Git panes and the review view, HTTP sidebar / request /
  response / body editor, Cloud per pane, Notes and DB, Settings,
  Files). Tabs keep one table per state (`Tab::hint_row` /
  `Tab::help_here`). There is still no hint bar.
- **Profile picker: `<leader> P` from any tab** (in an editor buffer
  too): `@` marks this terminal's app profile, `Enter` sets it. The
  palette has "Set app profile..." and, in the HTTP tab, "Set HTTP
  profile..." (pins one for `{{KEY}}` there). Keymap action
  `profile.pick`.
- **Valkey connections managed in the app** (`cloud/valkey`): the
  Valkey view's left pane lists the profile's own connection, then the
  stored ones (`n` add - name, url, auth `url` or `aws` -, `e` edit, `d`
  remove; `Enter` connects this terminal, the status row says
  `valkey:<name>`); `aws` connections sign the AUTH token with the
  profile's credentials. `kludge cloud valkey list | add | rm`;
  `kludge cloud check --valkey <name> | --all-valkey`.
- **Cloud "not configured" screens: `e`** opens the profile in the
  Settings tab (`TabAction::OpenTabAt`); the Valkey one also takes `n`.
- **Every profile carries the cloud keys** (`AWS_REGION`, `CLOUD_USER`,
  `CLOUD_PASSWORD`, `CLOUD_ROLE`, `CLOUD_ACCOUNT`, `CLOUD_LOGIN_CMD`,
  `VALKEY_URL`) in its `[env]` part, empty: the five defaults, `n` / `C`
  new ones, and - once, at startup - existing profiles.

### Changed

- **Notes | DB switch like the Cloud tab:** `1` Notes, `2` DB, `]` / `[`
  cycle, while nothing is typed (`3`..`9` still jump tabs). The header
  reads `1 Notes | 2 DB`.
- **Profile names are case-insensitive**, stored lowercase: create,
  import (a Bruno `QA` merges into `qa`), lookups, `kludge profile`,
  `[profiles] active`. At startup, profiles that differ only by case are
  merged into the lowercase one (gaps filled, nothing overwritten,
  cookies merged, history kept, one log line each).
- An empty seeded cloud key means "not set here": it is not exported to
  what a terminal spawns (the inherited variable stays) and does not
  substitute in `{{KEY}}`.

### Fixed

- **`H` / `L` never switched Notes | DB** in a real terminal (it sends
  `L` with Shift; the check wanted no modifier) - replaced by the digit
  keys above.

### Upgrading

Pull, check out `v3.18.0`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`. The first start lowercases
profile names (merging `QA` into `qa` and the like) and adds the empty
cloud keys to every profile; a profile using `CLOUD_LOGIN_CMD` logs in
once more because its inputs changed.

## [3.17.1] — 2026-10-01

### Added

- **Cloud: `kludge cloud logout [profile] | --all`** removes the stored
  temporary credentials of the profile (default: the active one) or of
  every profile and compacts the table; through the server when one
  runs, so every terminal drops its in-memory copy.

### Changed

- **Cloud: the login is automatic.** Entering the Cloud tab (or
  changing its profile) starts the credential fetch on a worker when no
  valid set is held; the status row reads `logging in (CLOUD_LOGIN_CMD)...`,
  then `token 54m left`, `token 54m left (stored)`, `static` or
  `login failed` with the error, and the views' first listing waits for
  it instead of failing. While the tab is in front the login runs again
  by itself once under five minutes remain. Nothing runs while the tab
  is not in front; a failed login waits for `R`.
- **Cloud: generated credentials persist until they expire.** A login
  command's temporary credentials are stored in the new `cloud/creds`
  table (one row per profile, bound to the login inputs by a salted
  PBKDF2 hash) and reused by every terminal and after a restart - like
  the AWS CLI's `~/.aws/cli/cache`. Static keys are never written.
  Expired rows are removed at startup. The DB browser shows the table's
  values as `********`. `kludge cloud check` uses a stored set while
  valid (`stored, 54m left`), else logs in and stores it.
- **The LanceDB directory is kept `0700`** (created so; an older `0755`
  one is tightened on open): it holds profile secrets and stored cloud
  credentials.

### Upgrading

Pull, check out `v3.17.1`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`.

## [3.17.0] — 2026-10-01

### Added

- **Cloud: three panes per view.** Left the top-level list (Valkey
  namespaces such as `user:*`, gathered from the keys seen; S3
  buckets; DynamoDB tables), middle the drill-down (keys with type and
  TTL; prefixes and objects; items), right the detail. `[` / `]` move
  between panes (they no longer switch views - `1` / `2` / `3` do),
  `Enter` drills in, `h` / `Backspace` steps back up, and each pane
  keeps its cursor and scroll.
- **Cloud: `/` filters every level live** - names, S3 prefixes and
  objects, DynamoDB items by any attribute's text, Valkey keys (with
  `Enter` also running `SCAN MATCH`, the local filter kept on top).
- **Cloud: Valkey value search** - `?` reads the values of the listed
  keys (at most `[cloud] value_search_max_keys = 2000`) on a worker and
  keeps the keys that contain the text; progress in the status row,
  `Esc` cancels. `F1` / `<leader> ?` still open help there
  (`Tab::claims_help_key`).
- **Cloud: the detail is the HTTP response viewer** - folds, `/` with
  `n` / `N`, `V` + `y` / `Y`, `f` full size, `.` JSON path filter;
  DynamoDB items unwrapped from `{"S": ..}` (`r` shows them raw); Valkey
  collections as JSON; S3 text and JSON directly, binary as headers and
  size, objects over 1 MB read in 1 MB ranges (`m`).
- **Cloud: export with `s`** - an object's body; the selected item or
  every item of the scan as JSON lines or CSV (a small chooser); the
  listed Valkey keys as JSON `{key, type, ttl, value}` or one key's
  value; a prefix listing as CSV. On a worker with progress, `Esc`
  cancels, and an existing file is only overwritten after `y`.
- **Cloud: pagination** - SCAN cursors, S3 continuation tokens and
  DynamoDB `LastEvaluatedKey` load the next page at the end of the
  middle list; `G` keeps loading (`Esc` stops); counts read
  `1000 of ?` until the end.

### Changed

- The HTTP tab's response model and JSON helpers moved to
  `kludge-buffer` (`json`, `json_view`), shared with the Cloud tab's
  detail. No behaviour change.

### Upgrading

Pull, check out `v3.17.0`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`.

## [3.16.0] — 2026-09-30

### Changed

- **HTTP: only `]` / `[` move between the sidebar, the request and the
  response.** Arrows and `h` / `j` / `k` / `l` now move inside the area
  you are in and never out of it: rows in the lists; in the request
  pane `Left` / `Right` (and `h` / `l`) switch sub-tabs; in the Params /
  Headers / Form tables `Left` / `Right` move between the key and value
  columns (`e` / `Enter` edit that cell); in the response body they
  scroll sideways; in the tree `l` / `Right` fold or open and `h` /
  `Left` fold or go to the parent. The URL bar stays the request
  area's top row (`k`). Fields being edited keep every key.
- **HTTP Profiles view: `Enter` sets the app profile.** `s` pins a
  profile for the HTTP tab only (marked `*`; the app profile is `@`),
  `=` follows the app profile again, `Esc` returns to Collections, and
  a permanent footer lists the keys: `Enter app profile  s http only  =
  follow app  n new  l edit  [ ] leave`. (Was: `Enter` pinned the HTTP
  profile, `p` set the app one.)
- **DB: a footer row names the keys** for the pane in front (`j/k move
  Enter open  d delete  D drop  C compact  / filter  ? help`; prompts
  say `F1 help`, since `?` is typed there), `Enter` opens a table's
  entries / an entry's detail, and the help lists every DB key.
- **Tab order: Editor, Git, HTTP, Cloud, Notes, Settings, Files** - and
  configurable with `[ui] tabs = ["editor", "git", "http", "cloud",
  "notes", "settings", "files"]` (case-insensitive; unknown names are
  ignored with a load warning; unlisted tabs follow in the default
  order; tabs missing from the build are skipped). The digit keys follow
  the configured order; every cross-tab route goes by role or name.
- **The DB browser moved inside the Notes tab** as its second view:
  `Notes | DB` across the top, `H` / `L` switch. There is no separate DB
  tab any more; the `tab-db` feature gates the view and now implies
  `tab-notes`.

### Fixed

- **The slim test build compiles again.** `cargo check
  --no-default-features -p kludge-core --tests` failed on the glyph
  guard's uncfg'd `HttpTab` downcasts; that block is now behind
  `tab-http`, and two helpers only HTTP / Settings tests use are gated
  likewise (no dead-code warnings in the slim build).
- **Semantic search from the Editor returned nothing.** Two causes. The
  coder index kept one meta row for every root, so indexing a second
  root swept the first root's chunks as stale; each root now keeps its
  own meta (`repo_meta:<root>`, the old shared row is adopted once by
  the root it belonged to) and indexing one root never touches
  another's. And the modal kept a hit only when its stored `repo_root`
  equalled the root string exactly, so a symlinked root, a `/var` vs
  `/private/var` spelling, a trailing slash or an Editor project root
  inside the indexed repo dropped every hit; both sides are now
  canonical and compared by path components (a subfolder keeps its own
  hits). The vector search widens until enough hits under the root
  pass, so a small root in a store holding big ones still fills its
  page.
- **Semantic / Ask now say why they are empty**: `no index for <root>
  (press i to index it)`, `embeddings: loading model...`, `embeddings
  unavailable: <reason>` (missing model files name `kludge
  fetch-models`), or `no matches under <root> [for this filter]`.

### Added

- **Cloud: the account login is a credential process.**
  `CLOUD_LOGIN_CMD` is a command template (`{user}` `{password}`
  `{region}` `{role}` `{account}` filled, shell-quoted, from
  `CLOUD_USER` / `CLOUD_PASSWORD` / `AWS_REGION` / `CLOUD_ROLE` /
  `CLOUD_ACCOUNT`) run with `sh -c` on a worker, the profile's env part
  exported, 60 s at most. It prints AWS `credential_process` JSON
  (`AccessKeyId`, `SecretAccessKey`, `SessionToken`, `Expiration`;
  lowercase, `aws_access_key_id`-style and `aws sts assume-role` shapes
  accepted; no `Expiration` = `CLOUD_TOKEN_TTL_MIN`, default 55). The
  existing cache refreshes it five minutes before expiry. stdout is
  never shown; a failure shows stderr with the password masked. A
  placeholder with no value is named before anything runs. Replaces the
  `CLOUD_USER` stub (`account login flow not specified yet`).
- **`kludge cloud check [profile]`** - resolve a profile's credentials
  (source and expiry, never values) and probe S3 `ListBuckets`,
  DynamoDB `ListTables`, Valkey `PING` + `INFO server`: `ok` / `fail:
  <error>` / `skip` per service with timings, exit 1 when a configured
  service fails or nothing is configured. Reads the store directly; no
  server needed, nothing written.

- **`i` in Semantic / Ask indexes the root** when the results say there
  is no index (the `!index` equivalent, on a worker): the footer shows
  `indexing 120/400 files`, then the query (or the question) re-runs.
  Anywhere else `i` is just a character.
- **Search any folder.** `F6` in the search modal opens a root form: an
  absolute path, `~/...`, or a path relative to the current root
  (`..` works); `Up` / `Down` walk this session's last 8 roots; `Enter`
  sets the root for every mode and re-runs, `Esc` cancels. The header
  shows `F6 <root>`. `:grep --root <dir> <pattern>` opens Text mode
  over `<dir>`.
- **Exclusions.** `[search] exclude = [...]` (gitignore syntax, empty by
  default; the shipped config shows `["target/", "*.lock",
  "node_modules/"]` commented) and a per-repo `.kludge/search-ignore`
  keep paths out of Files, Text (`rg --ignore-file` / `--glob !`, plus
  the in-process walk) and `!index`.
- **Include filters.** Query tokens `t:py` / `t:rs` (rg's type names via
  `rg --type-list`, else a built-in map of ~35), `g:services/billing/**`
  (repeatable), `!g:*_test.py` and `in:src/` narrow every mode (Files,
  Text, Semantic, Ask) and show as chips in the header (`t:x?` for an
  unknown type). `F7` opens a filter form (types, include globs, exclude
  globs, path prefix) remembered for the session; a query's tokens
  override its fields one by one.
- **Fold hopping.** `zj` / `zk` jump to the next / previous fold header,
  open or closed (only headers on screen, so after `zM` one hop per
  fold); `zJ` / `zK` the same for closed folds only; `]z` / `[z` go to
  the last line / header of the open fold around the cursor (the old
  `zj` / `zk` edge moves); `zv` opens the fold(s) under the cursor.

### Upgrading

Pull, check out `v3.16.0`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`. Tabs are reordered
(Editor, Git, HTTP, Cloud, Notes, Settings, Files; `[ui] tabs` to
change) and the DB browser now lives inside Notes (`L`).

## [3.15.1] — 2026-09-30

### Added

- **Copy / paste config tables (Settings tab).** `y` on a table row
  yanks the whole table - its sub-tables and `[[x]]` entries too - as
  TOML with its headers; `p` on a table row merges a TOML fragment into
  it (keys overwrite, new keys and tables are added, sub-tables merge;
  `pasted: N keys (M replaced)`), leaving the grid dirty until `w`. A
  fragment that doesn't parse is refused with its line. `P` replaces
  the whole document from the clipboard after validating it with the
  document's real parser (`y`/`n` showing the line delta; history
  kept).
- **Copy / paste whole profiles.** In a profile, `Y` yanks both parts
  as `.env` text under `# [http]` / `# [env]` markers (real values);
  `P` replaces the profile's vars from such text (`y`/`n` with the
  counts; saved with history). `V` + `y` and `p` are unchanged.
- **`kludge config bundle export <file|-> [--http]` / `import <file|->
  [--merge|--replace] [--only config|profiles|http]`**: every config
  document, overlay and profile (secrets in plain text - the header says
  so; a file is written `0600`) and optionally the HTTP collections in
  one TOML file. Import validates everything first (one bad document
  imports nothing and names its line), merges by default (documents in
  the bundle replace, profiles merge key by key, collections by name)
  or `--replace`s (also removes what the bundle lacks), keeps history,
  and prints what changed. Through the running server when there is one.
- **`kludge db`**: `list` (tables, rows, size on disk, total), `delete
  <table> <key> [--prefix]`, `drop <table> [--force]`, `compact
  [table]`, `clear-history [config|profiles|http] [--keep N]` (default
  5), `clear-index`, `vacuum`. Destructive commands print what they will
  do and need a typed `y` (a terminal) or `--yes` (a script); a `drop`
  of a table with rows needs its name typed; `config/docs` and
  `env/profiles` are never dropped without `--force`. Through the
  running server when there is one.
- **Compaction.** `KvStore` gains `tables_with_stats`, `delete_row`,
  `delete_where_prefix`, `drop_table`, `compact` / `compact_all` and
  `orphans` / `vacuum_orphans`; on LanceDB `compact` is `optimize`
  (compaction) plus pruning every old version - deletes alone free no
  space, compaction does (a test table went from 277 594 to 1 332
  bytes).
- **DB tab writes.** `d` deletes the selected row (confirm), `D` drops
  the focused table (type its name; the config and profile tables are
  refused), `C` compacts it; the table list shows each table's size.
  All off the render path.
- IPC protocol v10: `ClientMsg::BundleImport` / `ClientMsg::DbOp` and
  their replies (a running v9 server is refused with the usual
  restart message).

### Upgrading

Pull, check out `v3.15.1`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`. Wire protocol v10: the
installer restarts a running server.

## [3.15.0] — 2026-09-30

### Added

- **Cloud tab (tab 8): Valkey, S3 and DynamoDB.** Three views (`1` /
  `2` / `3`, `]` / `[`), each a list and a detail: Valkey keys from
  `SCAN` (`/` sets the `MATCH` pattern) with type, TTL and value;
  S3 buckets, prefixes (`Enter` descends, `h` goes up) and objects
  (metadata + the first 1 MB); DynamoDB tables, paged scans (`m`) and
  items as JSON. A status row shows the profile, region, credential
  state and the last error; a view without the keys it needs lists
  them. Credentials come from the active profile's env part
  (`AWS_REGION` + `AWS_ACCESS_KEY_ID` / `AWS_SECRET_ACCESS_KEY` /
  `AWS_SESSION_TOKEN`, or `CLOUD_USER` / `CLOUD_PASSWORD` - that
  account-login flow is a stub until it is specified), cached in
  memory per terminal and refreshed before expiry. Valkey takes
  `VALKEY_URL` (`redis://` / `rediss://`) or host / port / user with an
  ElastiCache IAM token. No AWS SDK: SigV4 (checked against the AWS
  test-suite vectors) and a RESP client are built in; no new crate.
  Addon feature `tab-cloud`, default-on.
- **`[cloud] allow_writes`** (default `false`): the Cloud tab's `D` /
  `P` (delete / put an S3 object or a DynamoDB item) are refused until
  it is on, and confirm even then.
- **`Tab::claims_digit_key`**: a tab can take plain `1`..`9` for itself
  (the Cloud tab's views); `<leader> N` still jumps tabs.

### Upgrading

Pull, check out `v3.15.0`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`.

## [3.14.0] — 2026-09-30

### Added

- **HTTP tab: cURL both ways.** `yc` copies the request as a `curl`
  command - what a send puts on the wire: `{{KEY}}` and secrets
  resolved, inherited headers and auth, the jar's cookies, the profile's
  connection keys (`-k`, `-x`, `--max-time`). A `curl ...` pasted into
  the URL field fills the whole request (`-F` parts now read too);
  `kludge http import --curl '<cmd>'` (or `--curl -`, or a file holding
  one) adds it to a `curl` collection, named `METHOD /path`.
- **HTTP tab: inheritance.** A collection and each folder carry auth,
  headers and vars. A request's new `Inherit` auth uses the innermost
  folder's, else the collection's; inherited headers are sent unless the
  request sets the name; vars resolve collection < folders (outer to
  inner) < `shared` < the active profile. The request pane shows them
  dimmed `(from <folder>)`. `e` on a collection / folder row edits them
  as `.bru` text. The Bruno import reads `collection.bru` /
  `folder.bru` (auth, headers, vars) and `auth: inherit`, which pass 1
  only logged; export writes them back.
- **HTTP tab: assertions and the runner.** An `Assert` sub-tab: one
  check per line (`subject op [value]`: `status`, `time`, `size`,
  `body`, `body.path`, `headers.<name>`; `==` `!=` `<` `<=` `>` `>=`
  `contains` `!contains` `matches` `!matches` `exists` `!exists`), run
  on the send worker; each line shows ok / FAIL and the status line
  `checks n/m`. `Enter` on a folder or collection in the tree (then `y`;
  `l` / `o` still fold) runs its requests in tree order on a worker - a
  script's `set_vars` reach the next step - with a pass / fail table and
  the total time; `Esc` cancels, `H` / `L` walk the kept runs (20 per
  session), `gr` reopens, `Enter` opens a step's request.
- **HTTP tab: response tools.** `.` a JSON path filter line
  (`.data.items[0]`, source key order kept, laid out on a worker); `x`
  extracts the JSON value on the line into a profile var (form: key,
  value, http / env); `e` saves the response as a named example on the
  request (up to 2 MB); `D` diffs the response against the newest
  example (a unified diff with hunks, `n` / `N`, `<` / `>` other
  examples) on a worker.
- **HTTP tab: streaming.** A `text/event-stream` body, or a chunked one
  still arriving after 300 ms, renders as it arrives with an elapsed
  counter, bytes and SSE event count; the cursor follows the tail. `Esc`
  stops it and keeps what arrived. An event stream has no body deadline.
- **HTTP tab: per-profile connection settings.** `_timeout_ms`,
  `_redirects` (`true` / `false` / N), `_proxy` and `_tls_verify` in a
  profile's `[http]` part (the active one, else `shared`) override every
  request's Settings; the Settings sub-tab says what the profile sets.

### Changed

- **HTTP tab:** one reqwest client per connection setting, reused
  across sends (it used to be built per send: ~0.1 s in a debug build,
  seconds the first time - the TLS root store). The timeout now bounds
  the headers and the body from when the request goes out, not the
  client build; an SSE body has no deadline.
- **HTTP tab:** `Enter` on a collection or folder in the tree runs it
  (after `y`); `l` / `o` fold as before. The auth kinds cycle `None ->
  Inherit -> Bearer -> ...`; new requests (`n`) still start at `None`
  unless imported with `inherit`.

### Upgrading

Pull, check out `v3.14.0`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`.

## [3.13.0] — 2026-09-30

### Added

- **HTTP tab: request tabs.** `Enter` / `o` / `l` on a request in the
  sidebar opens it in a tab in the strip above the URL bar - the tab
  that already has it, the active one when blank, else a new one (at
  most 12). `gt` / `gT` (and `}` / `{`) switch, `x` closes (asking first
  when the tab has unsaved edits, marked `+`). Each tab keeps its own
  response, response view and sub-tabs; a send that finishes in a tab
  you left is merged in the background. The strip is saved per session
  directory (`http/tabs`: the requests, their order, the active one, each
  dirty tab's working copy) when it changes, two seconds after typing
  stops and when the session ends, and a new session in that directory
  opens with it.
- **HTTP tab: navigation.** `Right` / `Left` (and `l` / `h` in the request
  and response panes) move between the sidebar, the request and the
  response, like `]` / `[` without wrapping; `k` at the top of the
  request pane goes up to the URL bar and `j` comes back; `Tab` / `S-Tab`
  switch the request / response sub-tabs (the shell leaves `Tab` to a
  tab that claims it: `Tab::claims_tab_key`; `Alt+Tab` still cycles).
  Fields being edited keep every key.
- **HTTP tab: the body editor.** The body, GraphQL query and variables
  and the pre / post scripts open in the shared vim `Buffer`, the size of
  the request pane, with the grammar by content (JSON, GraphQL, JS,
  Python, or a Raw body's `Content-Type`). `=` re-indents JSON at 2
  spaces keeping key order, a paste lands intact, `:w` / `:wq` apply to
  the request, `q` / `Esc` / `:q` close when clean, `:q!` discards. A JSON
  field that doesn't parse is still applied and the status gives the
  line and column of the first error.
- **HTTP tab: the response view.** `f` gives the response the whole tab
  (`f` / `q` back). JSON is pretty-printed at 2 spaces with its key order
  (it used to be re-sorted) and folds with `za` / `zo` / `zc` / `zM` /
  `zR` (the editor's fold model); `/` searches the whole body (smart
  case, `n` / `N`, `/query 3/17` in the title); `V` selects lines, `y`
  copies them or the line, `Y` the body, `yh` the headers; `zh` / `zl`
  scroll sideways; `o` opens the body in the Editor tab as a scratch
  buffer (`TabAction::OpenScratch`); `s` saves it to a new file (a path
  form; never overwrites). The view is windowed - each frame lays out
  only its rows - and bodies up to 16 MB are kept (was 256 KB). Release
  probe on a 2.1 MB JSON (386k lines): open full size 17 ms, a scroll
  frame 0.46 ms, a search 4.6 ms.

### Changed

- HTTP tab: `]` / `[` cycle three areas (sidebar, request, response); the
  URL bar is reached with `k` from the top of the request pane. `g` is a
  prefix (`gt` / `gT`); `gg` does what `g` did. In the response pane
  `h` / `l` move panes (the sub-tabs are `Tab` / `H` / `L`), and `y`,
  `Y`, `s` and `o` are the view's. In key / value and multipart tables `l`
  / `Right` no longer start editing (`e` / `Enter` do). A new request
  made with `n` opens in its own request tab.

### Fixed

- HTTP tab: `v` in a GraphQL body edits the variables (the global `v`,
  new profile, used to take it). A new request tab starts with the
  request defaults (30 s timeout, redirects followed) instead of none.

### Upgrading

Pull, check out `v3.13.0`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`.

## [3.12.0] — 2026-09-29

### Added

- **HTTP tab: import collections.** `I` in the Collections sidebar (a
  compact form: path, link y/n) or `kludge http import <path>
  [--link]` imports a Bruno collection folder (`bruno.json`, `.bru`
  requests with params / headers / bodies / bearer, basic and API-key
  auth / scripts / docs, `folder.bru` order, `collection.bru` vars), a
  Postman v2.1 export or an OpenAPI 3 file (YAML or JSON; one request per
  operation, `{{baseUrl}}` from the first server, examples as bodies),
  detected by content. Bruno `environments/<name>.bru` go into the
  `[http]` part of the same-named profile (created when missing; keys the
  profile already has are kept, and the import says how many). Blocks
  kludge does not map are kept in the request's notes. With a server
  running, the CLI imports through it (`ClientMsg::HttpImport`, protocol
  9) and every session's HTTP tab re-reads its collections.
- **Linked Bruno folders.** Imported with link, a collection remembers
  its folder and each request its file and hash: `R` re-reads it (a
  changed file updates its request, keeping its timeout / redirect
  settings and OAuth tokens; new files add, removed files remove;
  requests made in kludge and the request history stay) and says
  `refreshed <name>: +a ~u -d`. `[http] watch_linked = true` watches the
  linked folders and refreshes without a key. kludge never writes into a
  linked folder; `X` exports a collection to a new Bruno folder
  (import -> export -> import gives the same collection).
- **HTTP tab: folders and tree operations.** Collections hold nested
  folders. In the sidebar: `n` / `N` new request / folder, `c` clone
  (`<name> copy`), `r` rename (collection, folder or request), `m` move
  a request to another folder or collection (a picker), `d` delete (a
  folder with its requests, after `y/n`), `J` / `K` reorder among
  siblings, `y` / `p` copy a request into any collection. Names are
  asked for in the compact form. Open requests keep pointing at the
  right one through every change (and through another session's).
- **HTTP tab: collection vars in the sidebar.** The request pane's Vars
  sub-tab is gone; on a collection row (or after `v` from any row in
  it) the sidebar shows the collection's vars in the shared grid, one
  `[vars]` section (`a` / `Enter` / `d` / `y` / `p` / `V` / `S`, `w`
  save, `r` revert).
- **HTTP tab: the HTTP profile can differ from the app profile.** The
  HTTP profile (`{{KEY}}`, cookies) follows the terminal's app profile
  by default; in the sidebar's Profiles list `Enter` pins another one
  for this terminal (`*`; the tab bar reads `profile:dev http:qa`, the
  sidebar title `Profiles (http: qa)`), `p` sets the app profile (`@`),
  `=` follows again. Per session, not saved across restarts.
- `kludge_tab_api::ProfileGrid::single` (one section under its own
  label) and `Tab::profile_note` (a tab's addition to the tab bar's
  `profile:<name>`).

### Upgrading

Pull, check out `v3.12.0`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`. Wire protocol v9: the
installer restarts a running server.

## [3.11.0] — 2026-09-29

### Added

- **A profile has two parts: `[http]` and `[env]`.** `[http]` is what
  the HTTP tab's `{{KEY}}` resolves (first); `[env]` is exported as
  environment to what the terminal's session spawns - the inline
  terminal's `$SHELL`, `!` and installer runs, chat `!sh` and `!apply`
  run steps, the coder loop's test command, debug launches (adapter,
  `pre_launch` and the launch request's `env`), the Git tab's `git` /
  `gh`, the HTTP tab's scripts - on top of kludge's own; an empty value
  unsets the variable. Not LSP servers or chat agents (shared by every
  terminal). `{{KEY}}` order: active `[http]`, active `[env]`, `shared`
  `[http]`, `shared` `[env]`, collection vars. Per session like the
  active profile; `SessionCtx::child_env` in `kludge-tab-api`,
  refreshed on a profile switch and whenever the store changes.
- **HTTP tab: the sidebar's Profiles view.** The sidebar has
  `Collections | Profiles` across its top (`H` / `L` in the sidebar;
  `E` from any pane jumps there): the profiles as a list (`*` = this
  terminal's, `Enter` uses one) above the selected profile's vars in the
  same grid the Settings tab uses (`l` to enter, `h` / `Esc` back, `w`
  save, `r` revert, `R` raw `.env`, `a` / `Enter` / `d` / `y` / `p` /
  `V` / `S` / `v` / `I` / `E` / `C` / `n` / `D`).
- **Compact forms.** Adding a property (`a`, a `key` + `value` form
  that names the table: `add property under [editor]`), a table (`A`),
  editing a value (`Enter`), adding a profile var and naming a profile
  are small 4-5 row popups - typing inserts, `Tab` changes field,
  `Enter` adds, `Esc` changes nothing - instead of a full-height edit
  buffer.
- The profile grid shows `[http]` and `[env]` as foldable sections
  (`zc` / `zo`); `a` adds under the cursor's section; `I` asks for the
  part (`env` by default, `http` when the file name says so; `# [http]`
  / `# [env]` markers in the file win); `E` exports `http`, `env` or
  `all`; raw `R` mode shows both parts under markers; `y` on a range
  spanning both yanks marked lines; `c` copies into the same part.
- `kludge profile import <name> <file|-> [--http|--env]` (default
  `--env`) and `kludge profile export <name> [--http|--env|--all]`.
- `kludge-profiles`: the pure profile model, split out of
  `kludge-storage` (which re-exports it) so the shared grid can live in
  `kludge-tab-api` (`profile_grid`, next to the new `form`).

### Changed

- **Naming: "profile" means only the `KEY=value` sets.** The tab bar
  shows `profile:<name>` (was `env:<name>`); the Settings tree's
  Environments branch is **Profiles**; the config overlays
  (`[profile] active`, stored as `profile:<name>`, unchanged in the
  store) are shown as **Overlays** / `overlay:<name>`; `[env] active`
  is `[profiles] active` (`[env]` still loads, with a warning);
  `kludge env ...` is `kludge profile ...` (`env` kept as a hidden
  alias, with a note, for one release); `docs/guides/env.md` is
  `docs/guides/profiles.md`. In the API: `TabAction::SetEnv` ->
  `SetProfile`, `Tab::env_changed` -> `profile_changed`,
  `Config::env` -> `Config::profiles` (`ProfilesConfig`).
- **The HTTP tab's `E` picker and the Vars sub-tab's Env scope are
  gone**: profiles live in the sidebar's Profiles view; the Vars sub-tab
  is the collection's vars.
- **The legacy `http/envs` rows are deleted** once merged into the
  profiles (`removed N legacy http env rows` in the server log); a store
  that already migrated on v3.10 loses its leftovers on the next start.
  Disabled vars in those rows were never migrated and go with them.
- Stored profiles keep their JSON shape (`vars` is the `[http]` part;
  `env` is new and defaults empty) - no data migration.
- Wire protocol v8 (`EnvPut.section`; `env` on
  `ClientOp::{ShellSuspend, SuspendAndRun}`) - run `kludge server
  restart` after upgrading.
- `kludge-tab-http` depends on `kludge-buffer` (the raw `.env` mode);
  `kludge-tab-api` on `kludge-profiles`.

### Upgrading

Pull, check out `v3.11.0`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`. Rename `[env]` to
`[profiles]` in config when convenient (the old name still loads with a
warning). Wire protocol v8: the installer restarts a running server.

## [3.10.0] — 2026-09-29

### Added

- **Environment profiles.** Named `KEY=value` sets (base URLs,
  connection strings, tokens) in LanceDB (`env/profiles`, last 20
  versions each in `env/history`), seeded with `local`, `dev`, `qa`,
  `prod`, `sandbox`. The HTTP tab's `{{KEY}}` resolves from the
  terminal's **active** profile, falling back to a `shared` profile when
  there is one. The active profile is per session — switching in one
  terminal leaves the others alone — and shows in the tab bar as
  `env:<name>`; a new session starts on `[env] active` (`"local"`).
- **Settings tab: Environments.** A profile opens as a `KEY  value
  [secret]` grid: `a` add, `Enter` edit, `d` delete, `y` yank (the real
  value), `p` paste (one line into the value; `.env` lines add every
  pair — `added N, replaced M`), `V` range select (then `y` as `.env`
  lines, `d`, `S`, `v`, `c`), `S` toggle secret, `v` reveal / hide, `c`
  copy to another profile, `C` clone, `n` new, `D` delete, `s` use it in
  this terminal, `I` / `E` import / export a `.env` file, `R` raw `.env`
  mode in the vim buffer (`:w` parses every line and reports a bad one
  by number, saving nothing; a secret left as `********` keeps its
  value), `u` history, `w` save.
- **Secrets are masked.** A var is secret when marked, or when it
  arrives with a key like `*TOKEN*`, `*PASSWORD*`, `API_KEY`, `DSN`,
  `*CONNECTION_STRING*`; it draws as `********` in the Settings grid,
  raw mode, history, the HTTP tab's Vars view and its `{{KEY}}` hint,
  and never in the tab bar or a status line. Stored as plain rows — no
  encryption at rest.
- **`kludge env list | import <profile> <file|-> | export <profile>`.**
  With a server running, `import` saves through it
  (`ClientMsg::EnvPut`) and every session re-reads the profile.
- **HTTP environment picker.** `E` in the HTTP tab lists every profile
  and sets this terminal's (`TabAction::SetEnv`); `v` creates one.
- `[env] active` in the `config` document; `Tab::env_changed` and
  `TabAction::SetEnv` in `kludge-tab-api`.

### Changed

- **The HTTP tab's environments moved into the profiles.** On the first
  start, each `http/envs` env merges into the same-named profile (the
  HTTP value wins a conflict; the server log says which) or becomes a
  new one; disabled vars are skipped (logged). The old rows stay put.
  The HTTP tab no longer remembers a server-wide active env (`http/meta`
  `active_env`): the active profile is per session. `Space` on a profile
  var no longer disables it (profiles have no disabled vars).
- The HTTP tab reads the profiles off-thread, the first time it is in
  front, and follows writes from other sessions.
- Wire protocol v7 (`EnvPut` / `EnvPutOk`) — run `kludge server
  restart` after upgrading.

### Upgrading

Pull, check out `v3.10.0`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`. The first start seeds the
five profiles and migrates the HTTP tab's environments. Wire protocol
v7: the installer restarts a running server.

## [3.9.0] — 2026-09-29

### Added

- **Settings tab (tab 7).** The config documents (`config`, `keymaps`,
  `debug`, `rules`, `profile:<name>`) edited in place: a tree of
  documents; a property grid over `toml_edit` with a type per row
  (`str int float bool arr tbl date`), foldable tables (`zc` / `zo` /
  `za`), inline edit (`Enter`), add property / table (`a` / `A`, the
  value parsed as TOML), delete with confirm (`d`), yank / paste a value
  (`y` / `p`), yank the document (`Y`) and a key-and-value filter (`/`)
  — comments and layout survive every edit; raw TOML mode (`R`) in the
  vim buffer, where `:w` validates with the document's real parser and
  reports `line N: <error>` without saving; history (`u`) with `+a -d`
  counts, a diff and restore. `w` saves (history kept) and reloads
  every attached terminal; the status line says what applied live.
  Environment profiles are listed as placeholders for the next phase.
  Addon feature `tab-settings`, default-on.
- **`kludge config edit` opens the Settings tab** when a server is
  running (a new session, via `ClientMsg::OpenTab`); without a server it
  still opens `$VISUAL` / `$EDITOR`. Protocol v6 — run `kludge server
  restart` after upgrading.

### Upgrading

Pull, check out `v3.9.0`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`. Wire protocol v6: the
installer restarts a running server.

## [3.8.0] — 2026-09-29

### Changed

- **Config lives in the database.** `~/.kludge/` is no longer a config
  directory: the documents `config`, `keymaps`, `debug`, `rules` and
  `profile:<name>` are TOML text in LanceDB (`config/docs`), stored
  verbatim so comments survive, each with its last 20 versions
  (`config/history`). The server reads them once at start; `!reload`
  re-reads them, and every attached terminal follows: the editor
  re-applies `[editor]` decorations, the Git tab rescans `[git] repos`,
  keymaps / launch configs / rules / the overlay colour update in place.
- **`kludge config list | export [doc] | import <doc> <file> | edit
  [doc]`.** Import and edit validate with the document's real parser
  (nothing is saved on an error); with a server running they save
  through it and it reloads at once.
- **`kludge init` saves store rows** (`config`, `profile:<name>`) and
  writes no file; `--force` keeps the previous text in history instead
  of a `.bak`.
- **The thin client reads no config.** The server sends the image
  protocol setting in `Welcome`; the handshake is now Hello -> Welcome
  -> Caps -> Attached (protocol v5).
- **`install.sh` seeds nothing** and `examples/` is gone from the repo:
  the agent / routing samples are in `docs/guides/agents.md`, the rules
  samples in `docs/guides/rules.md`, and `kludge config export` prints
  the default config.

### Upgrading

The first start of the new server imports `~/.kludge/{config,keymaps,
debug,rules}.toml` and `~/.kludge/profiles/*.toml` once and moves the
files to `~/.kludge/imported/` (never deletes them); after that, edit
with `kludge config edit`. A repo's `<repo>/.kludge/rules.toml` stays
a file. The protocol changed, so run `kludge server restart` (the
installer does it for you). `$KLUDGE_CONFIG_PATH`,
`$KLUDGE_DEBUG_CONFIG` and `$KLUDGE_RULES_PATH` still name override
files that win over the database — for tests and isolated daemons.

### Upgrading

Pull, check out `v3.8.0`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`. The first server start
imports `~/.kludge/{config,keymaps,debug,rules}.toml` into the
database and moves them to `~/.kludge/imported/`. Wire protocol v5:
the installer restarts a running server.

## [3.7.3] — 2026-09-28

### Changed

- **Even spacing in the Git columns.** Every column now starts with
  equal shares for its panes (Branches / Log halves; Status / Stashes /
  PRs thirds; fifths in the two-column layout) and bends toward the
  panes with more items than rows: a pane that needs less gives rows
  away, but never below its own `items + 2`, 25% of the column or 4
  rows. With nothing to feed, shares stay equal — an empty Stashes gets
  its third, not 3 rows, and PRs no longer take most of the middle
  column. In two columns the 25% floor is above a fifth, so the five
  panes stay even.
- **The review footer names the current file.** Its left side shows the
  full repo-relative path of the highlighted file (list focus) or of the
  section under the cursor (diff focus), `old -> new` for renames; the
  key hints move to the right and drop from the right on a narrow row
  before the path loses directories from the left.

### Upgrading

Pull, check out `v3.7.3`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`.

## [3.7.2] — 2026-09-28

### Changed

- **Status moves to the middle column on a wide Git tab.** From 180
  columns column 1 is Branches / Log (Branches up to 30% of the height)
  and column 2 is Status / Stashes / PRs: Status sized to its files up
  to 40% of the height and never under 4 rows, Stashes up to 25%, PRs
  the rest; rows PRs don't need go back to Status, then Stashes. `j` /
  `k` follow the new columns (Branches > Log; Status > Stashes > PRs).
  Under 180 columns nothing changes.
- **The review file list shows file names.** Rows read `M  name  +a -d
  [x]`; two files with the same name get a dim hint naming the nearest
  directory that tells them apart (`lib.rs  (core)` / `lib.rs
  (tab-git)`). The full path from the repo root is the file's sticky
  header above the diff; a path too wide for the column loses
  directories from the left, never the file name. The list is 36
  columns wide (was 32) to fit the hints.

### Upgrading

Pull, check out `v3.7.2`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`.

## [3.7.1] — 2026-09-28

### Changed

- **Three columns on a wide Git tab.** From 180 columns the Git tab
  lays out Status / Branches / Log in one column (30%, at least 34),
  Stashes / PRs in a second (22%, at least 34; Stashes up to 40% of the
  height, PRs take the rest) and the Preview in the rest — on 250
  columns that is 75 / 55 / 120 instead of a 60-column strip and a
  190-column preview. Under 180 columns the two-column layout is
  unchanged, except that Log stops at 60% of the column while Stashes /
  PRs have more entries than rows; they get the surplus.
- **Arrow and `j` / `k` navigation across Git panes.** `j` / `Down` on
  a pane's last row moves to the pane below (Status > Branches > Log >
  Stashes > PRs), landing on its first row; `k` / `Up` on the first row
  moves to the pane above, landing on its last row. Empty Stashes / PRs
  are entered too. With three columns `j` / `k` stay in their column
  and `h` / `l` / `Left` / `Right` move column 1 <-> column 2 <->
  Preview, landing on the pane level with the cursor. The `S B L O Z`
  letters still work.

### Fixed

- **The Git preview no longer sits on `Loading...`.** It shows the
  Status file or Log commit selected last, loads the head commit when a
  repo opens (or the focused Status file), and keeps showing it while
  Branches / Stashes / PRs are focused. An in-flight load says `loading
  <file|sha>...`; a repo with no commits and a clean tree says `nothing
  to preview` (the log of an unborn HEAD is now empty rather than an
  error); a failed load shows git's error.

### Upgrading

Pull, check out `v3.7.1`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`.

## [3.7.0] — 2026-09-28

### Added

- **Side-by-side review (`t`).** The Git review view toggles between
  unified and split: old side on the left, new side on the right, each
  with its own line numbers, a `|` divider between them. Changed runs
  are paired row by row the same way the word-level highlights pair
  them (a removal with no partner gets a blank right half, and vice
  versa); unchanged lines show on both sides; file headers, folds and
  notes span the full width. Folds, `x` / `X`, `zc` / `zo`, `J` / `K`,
  `]f` / `[f`, search, viewed marks, `o`, `y` and `s` / `u` / `V`
  staging work the same in both (staging from split produces the same
  patch), and toggling keeps the cursor on the same line. The choice is
  remembered for the rest of the session and shown in the footer
  (`unified` / `split`).
- **Split needs a 120-column diff pane.** Narrower, the review falls
  back to unified by itself and the footer says `split (needs 120
  cols)`; widen the terminal and split comes back.
- **`h` / `l` scroll split halves.** In split layout they scroll both
  halves sideways together (8 columns a step, up to the longest line on
  screen), with `<` / `>` marking text cut at a half's edge; `h` at the
  left edge still moves to the file list. Unified is unchanged.
- **`[ui] overlay_background`** (default `"#141620"`). Every popup and
  overlay — help, palette, which-key sheet, search, process view,
  completion / hover / signature / code-action popups, DAP pickers, Git
  modals and the review view, HTTP history, Notes popups — now fills its
  area with this colour instead of the terminal's default background,
  which in a transparent terminal let whatever sits behind the window
  bleed through the text. `"none"` keeps the old behaviour. All of them
  go through `kludge_tab_api::overlay::clear`; a source scan fails on
  any bare `render_widget(Clear, ..)`.
- **Ending sessions.** `kludge --end <id>` ends one session for good
  (its App, debug session and open documents are dropped; an attached
  client is told to quit), `kludge --end-detached` ends every session
  no terminal is attached to. Also the palette entry **End this
  session** / keymap action `session.end`, which asks for a second
  `Enter` / `y` first.
- **Richer `kludge --list` / `kludge server status`.** The list gains
  STATE, BUFFERS and AGE columns; status adds attached/detached counts,
  whether the bundled embedding model is resident and when it was last
  used, and the server's thread count. Protocol v4 (run
  `kludge server restart` after upgrading).

### Changed

- **The bundled embedding model loads lazily and unloads when idle.**
  With `[router.embeddings] backend = "bundled"` the server no longer
  loads the ONNX model at startup (it idled at 20 threads / 241 MB with
  no session attached; now 9 threads / 8 MB). The first semantic query
  loads it on a worker thread — never under the chat lock, so no
  terminal freezes; the chat shows `embeddings: loading model...` — and
  it is dropped after `idle_unload_minutes` (default 5, `0` = keep).
  Embeddings-mode routing, chat RAG and `!agent`'s retrievals now run
  on workers too. The help modal's semantic pass only runs while the
  model is already resident.
- **ONNX Runtime threads capped.** New `[router.embeddings] threads`
  (default 4) sizes ORT's intra-op pool instead of one thread per core
  (a loaded model now adds 4 threads to the server, not cores); the
  batch pool is a single thread owned by the model. ORT's pool is
  process-wide, so its 3 workers stay parked after an unload.

- **Git tab layout follows lazygit.** A left column stacks Status,
  Branches, Log, Stashes and PRs, each as tall as its content (Status up
  to 35% of the column, Branches 25%, Stashes 6 rows, PRs 8) with Log
  taking the rest; the Preview is the full-height main pane on the
  right. The column is `max(34, 38%)` of the tab wide, at most 60. On a
  short terminal unfocused panes shrink first. `l` from any left pane
  focuses the Preview, `h` returns to the left pane you were in.
- **An open file costs memory per screen, not per line.** The syntax
  cache keeps parser checkpoints every 32 rows plus one hash per row,
  and materialises token spans only for the rows on and near the screen
  (`Buffer::syntax_span_rows()` is the check); a jump re-parses from the
  nearest checkpoint. Before, spans were kept for every row from the
  top to the furthest one scrolled to. The bracket table packs each
  row's scanner state into 4 bytes and, after an edit, resumes from the
  first changed row instead of rescanning the file. Cursor motions no
  longer invalidate either cache (only text changes do), which took a
  `j` on a 10k-line file from ~2.8 ms to ~1 ms key-to-frame.
- **Detached sessions shed their caches.** After `[editor]
  detached_shed_minutes` (default 5, `0` = never) with no terminal
  attached, a session drops its editor buffers' syntax spans, bracket
  tables, screen rows and unused fold ranges, the Files preview and the
  search modal. Text, cursors, modes and closed folds stay; everything
  rebuilds on the first frame after `kludge --attach`.
- **The `~` sampler only runs while someone looks.** The system monitor
  no longer refreshes the process table every second from server start:
  it samples while at least one attached session has the `~` popup open
  (sessions ref-count it; a detached session lets go), once when the
  popup opens, and once for a chat `@p`, which now attaches the
  snapshot on the tick the fresh sample lands.
- **Idle language servers stop.** A `(language, root)` server with no
  open file for `[lsp] idle_shutdown_minutes` (default 10, `0` = never)
  gets `shutdown` / `exit` and is reaped; the next open starts it again.
- **Every thread kludge starts is named** (`kludge-search-*` for the
  search modal's workers joined the existing `kludge-*` names).
- **Editor: the idle hint is gone.** The empty editor's status row no
  longer says ``press `:` to open the command line``; the row still
  carries the `:` command line, status messages and the leader-pending
  text.

### Upgrading

Pull, check out `v3.7.0`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`. Wire protocol v4: a
running server must be restarted (the installer does it; otherwise
`kludge server restart`).

## [3.6.0] — 2026-09-28

### Added

- **Git review view.** `Enter` on a Status file, a Log commit, a PR or
  a stash opens a full-tab review: the changed files on the left with
  status letter, `+added -deleted` and a `[x]` / `[ ]` viewed mark, and
  on the right every file's diff as a collapsible section with old and
  new line numbers, word-level highlights (only the changed tokens of a
  paired `-` / `+` line are brightened), syntax colour, and unchanged
  stretches folded to `... N unchanged lines` (`x` shows 20 more lines
  each side, `X` unfolds the file). The current file's header stays
  pinned at the top. Keys: `j`/`k`, `J`/`K` hunk, `]f`/`[f` file,
  `zc`/`zo`/`za`/`zM`/`zR`, `/` + `n`/`N`, `v` viewed-and-next, `o`
  open in the Editor at that line, `y` yank, `s`/`u` stage / unstage
  the hunk or a `V` line selection (work-tree reviews), `q` close.
  Diffs are computed in-process with `similar` from the two blobs (one
  `git diff --raw --numstat` lists the files, one `git cat-file
  --batch` reads the blobs), only for the selected file, its
  neighbours and whatever scrolls into view; rows are drawn from a
  windowed section model, and diffs / highlights sit in 64-entry
  caches. Viewed marks persist in KV (`git/review/viewed`) per repo,
  target and path. PR reviews diff the merge base against the PR head,
  fetching `pull/<n>/head` when the head commit isn't local.
- **Git default view: PRs, Stashes and a Preview.** The mostly-empty
  Diff pane is now three panes: open PRs with check status (`gh pr
  list`, refreshed with the tab at most once a minute or on `R`; a
  missing `gh` is one line in the pane), the stash list, and a Preview
  of the first screenful of the diff under the Status / Log cursor
  (unfolded; `D` still focuses it and its old keys still work). `O` /
  `Z` focus the PR / stash panes. The Status title now reads `staged N
  | unstaged M | untracked K` plus `ahead A behind B` with an upstream.

### Changed

- **Git: `Enter` on a Status file or a Log commit opens the review
  view** instead of loading the Diff pane and focusing it; the Preview
  pane already shows that diff as the cursor moves.

### Upgrading

Pull, check out `v3.6.0`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`.

## [3.5.0] — 2026-09-27

### Added

- **kludge measures your terminal's glyph widths at attach and
  normalizes what it draws to match.** Right after the alternate screen
  comes up, the client prints one or two representatives of each
  ambiguous-width group (Latin-1 letters and symbols, General
  Punctuation, letterlike, arrows, math, misc technical, geometric
  shapes, misc symbols, dingbats; box-drawing and block elements too)
  with a cursor-position request after each, reads the replies within
  400 ms and drains the tty. Groups the terminal advances two cells for
  ride up in `TermCaps.glyph_widths`, and the session substitutes those
  characters with same-width ASCII stand-ins as frames are drawn
  (`…` -> `.`, `—` -> `-`, `→` -> `>`, `é` -> `e`, anything else `?`),
  so a file, diff or HTTP body containing them no longer shifts its row
  and breaks the pane border. It runs per attach (a re-attach from a
  different terminal re-measures) and in `--standalone` too; a terminal
  that draws everything narrow — or doesn't answer — gets untouched
  frames, so a file's `…` shows as `.` only on terminals that widen it.
  Borders are measured but never substituted. The server log records
  the result per session (`glyph widths: none` /
  `2 wide groups: punctuation, arrows`); `scripts/termprobe.py` remains
  the per-glyph diagnostic. Protocol v3: restart a running server after
  upgrading.

### Fixed

- **Loaded files no longer push the editor's right border out.** The
  whitespace glyphs `·` (space) and `→` (tab) — drawn on every indented
  row of every open file — are ambiguous-width, and terminals that give
  them two cells shifted each such row one column right, so an empty
  pane looked fine and a loaded one didn't. They're ASCII now (`.` /
  `>`); `[editor] unicode_whitespace_glyphs = true` restores the old
  look for terminals that draw them narrow.
- `scripts/termprobe.py` measures how *your* terminal advances the
  cursor for each glyph kludge draws, so a width disagreement can be
  seen rather than guessed at.
- **Git diff / status no longer sticks on Loading... until a keypress.**
  The Git tab merged its async results only while rendering, so one
  that arrived after the idle-window settle period was never shown. DB,
  HTTP and Notes had the same shape; all four now merge async results
  every tick in `Tab::poll`, and `render` is pure.
- **Loaded panes no longer push their border out, on any tab.** The
  3.4.2 sweep only fixed what an empty screen showed; once data loaded,
  pane titles (Git `git: {repo} | branch {b} | {n} changed`,
  `commit | main`, `Blame | ... | loading...`, `Stashes (n) | ...`,
  `PRs | loading...`, HTTP's dirty `*` and `HTTP | ...` summary, Notes'
  `Notes | ...` and pin `*`, DB's `| n entries`, the editor's debug
  panes), overlay footers (resolve `[x] ours`, rebase, stash, PR
  threads `-> @user | date`), status messages (`refreshing...`,
  `pushing...`, `drafting via ...`, `hover...`), `?` help titles
  (`Git tab - navigation`), hint rows (`h/l Left/Right`, `w / Enter`,
  `j/k g/G PgDn/PgUp`), chat system notes (`router > ...`,
  `sum 12.3k in`, `ok exit 0`) and the search spinner (`|/-\` instead
  of braille) still carried `· — … → ← ↑ ↓ ⏎ ✓ ▸ ● 📌 ↩ ∑` and friends.
  Every string kludge draws is ASCII now, across Files, HTTP, Editor,
  Git, DB, Notes, chat, help, search and the buffer modeline; only
  box-drawing and block elements remain.
- **A source-scan glyph guard covers the states no test renders.**
  `glyph_scan::every_literal_is_ascii_or_box_drawing` (kludge-core)
  reads every string and char literal under `crates/*/src` (comments,
  `#[cfg(test)]` code and `dlog(..)` calls skipped; `\u{..}` escapes
  decoded) and fails on anything outside ASCII + U+2500..U+259F, naming
  `file:line`. A seven-entry allowlist keeps the opt-in whitespace
  glyphs and the parsers that read `•` bullets out of model output. The
  render guard now also draws with default config (decorations on), a
  Git repo with staged / unstaged / untracked files, the Log + `git
  show` diff, the commit editor, an HTTP request with URL and JSON body,
  Notes with a pinned, backlinked note and its editor, and DB entries.

### Upgrading

Pull, check out `v3.5.0`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`. The wire protocol is
v3: the installer stops a running server so the new binary takes over.

## [3.4.2] — 2026-09-25

### Fixed

- **The right-hand border no longer shifts on rows with symbols.** Some
  terminals draw `⎇ — · … › ▶ → ↑↓ ⏎ ▾ ▲` wider than one cell, which
  pushed the pane border out on any row carrying one — most visibly the
  Editor modeline's branch (`⎇ main`). Rendered UI text now uses ASCII:
  the branch reads `git:main`; `—` is `-`; `·` separators are `|`
  (`Files | Text | Semantic | Ask`); `…` is `...`; the `›` prompts and
  the palette's `▶` are `>`; `→` is `->`; key hints spell `Left/Right`,
  `Up/Down` and `Enter`; the HTTP method dropdown shows `v` and the Git
  tab's warning `!`. The Git tab's status columns show `.` for a blank
  and `*` for the change count. Covered by the HTTP, Editor, Git and
  Notes empty states, the `?` help modal, the palette, the search and
  process popups and the chat pane.
- The same fix for row markers and truncation outside the audited
  screens: the which-key sheet's `key → action` is `key - action`, the
  Git diff's hunk fold markers are `+` / `-`, the HTTP sidebar tree uses
  `+` / `-` and `*` / `>` for the current request, HTTP row cursors are
  `>`, masked secrets show `*`, and every truncation marker is `...`
  (cut on character boundaries).
- **The buffer bar sits above the editor panes again**, not across the
  explorer sidebar; the cell above the sidebar stays blank and the
  status line still spans the full width.

### Changed

- **The Git tab follows the repo you came from.** Switching to it (by
  digit, `<leader> N`, `Tab` / `S-Tab`, the palette or a tab action)
  selects the git work tree of the previous tab's workspace — the
  Editor's project root, or the Files tab's directory — adding it for
  this session when it isn't in `[git] repos` (the config is not
  written). Outside a repo nothing changes.
- The search popup's footer drops its `S-Up/Down scroll` hint when the
  spelled-out hints don't fit beside the stats, rather than hiding all
  of them.

### Upgrading

Pull, check out `v3.4.2`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`.

## [3.4.1] — 2026-09-25

### Fixed

- **Editor borders and line numbers no longer shift.** 3.4.0's fold
  markers (`▸` / `▾`) and debugger markers (`●` / `▶`) could render wider
  than one cell in some terminals and fonts (under zellij too), pushing
  the number, the pane border and the text right on every marked row.
  The Editor now uses ASCII: `+` / `-` for closed / open folds, `*` for a
  breakpoint, `>` for the debugger's current line, `... N lines` for a
  closed fold's tail, `+` / `-` in the explorer sidebar tree, ` +` for
  a dirty buffer in the buffer list, and plain `RUNNING` / `STOPPED`
  / `bp N` in the modeline.

- **Explorer sidebar lines up with the editor.** Its top and bottom
  borders now sit level with the panes; the buffer bar and status line
  span the full width above and below it. The sidebar footer drops its
  `📁` emoji (two cells wide, it pushed the border out).
- Shortened paths (the editor sidebar footer, the Files tab's pane
  titles) start with `...` instead of `…`, which some terminals draw two
  cells wide; they're also cut on character boundaries now, so a long
  path with non-ASCII folder names can't crash the tab.

### Removed

- The `chat collapsed — <leader>c cycles …` hint line at the bottom of
  every tab. Collapsed chat now takes no row; `i` / `<leader> c` still
  bring it back, and the `?` modal lists both.

### Upgrading

Pull, check out `v3.4.1`, run `cargo build --release`, then
`SKIP_BUILD=1 ./scripts/install.sh --upgrade`.

## [3.4.0] — 2026-09-24

### Added

- **Code folding in the Editor.** `za` toggles the fold at the cursor,
  `zo` / `zc` open / close it, `zR` / `zM` open / close them all, and
  `zj` / `zk` jump to the next fold's start / the previous one's end.
  A closed fold is one line ending in a dim `··· N lines`, `j` / `k`
  (and counts) step over it as one line, and `▸` / `▾` markers sit
  left of the line numbers (`[editor] fold_gutter = false` hides
  them).
  - Folds come from the language server when it offers
    `textDocument/foldingRange` (rust-analyzer, pyright, gopls,
    typescript-language-server), otherwise from indentation, and from
    headings in Markdown. The modeline shows which: `fold:lsp`,
    `fold:indent`, `fold:md`.
  - Landing inside a closed fold opens it: `/` search, `n` / `N`,
    `*` / `#`, `:N`, go-to-definition, workspace-search hits and
    debugger stops. Any edit that touches a closed fold — typing on its
    first line, `dd`, a paste, another terminal changing that text —
    opens it first, so nothing changes out of sight.
  - Folds are per terminal, like the cursor: two terminals on one file
    fold independently. The Git, Notes and Files inline editors don't
    fold.
- **Everyday vim motions**, in every vim-style box (Editor, Files
  inline edit, Git commit / PR, Notes), all bare keys — no Ctrl, no
  Alt:
  - counts on any motion or operator (`5j`, `3w`, `2dd`, `4x`, `3>>`),
    `{n}G` / `{n}gg` to go to a line; a counted command undoes in one
    step;
  - `f` / `t` / `F` / `T` + a character, with `;` / `,`;
  - `W` / `B` / `E`, `ge`, `^`, and `H` / `M` / `L`; `zz` / `zt` /
    `zb` scroll the cursor line to the centre / top / bottom;
  - `d` / `c` / `y` with any motion (`dw`, `de`, `db`, `d$`, `d0`,
    `dG`, `dgg`, `dj`, `dk`, `dt)`, `cf,` …), `cc`, and `C` / `s` /
    `S` / `Y` / `D`;
  - text objects `i` / `a` + `w` `W` `"` `'` `` ` `` `(` `)` `b` `{` `}` `B`
    `[` `]` `<` `>` after an operator or in visual mode (`diw`, `ci"`, `da(`, `yi{`),
    multi-line blocks included;
  - `.` repeats the last change, inserted text included (`3.` sets a
    new count);
  - `*` / `#` search the whole word under the cursor, `n` / `N`
    continue;
  - `>>` / `<<`, visual `>` / `<` (a tab in tab-indented files);
  - `r{c}`, `~`, `P` (put before), `J` / `gJ`.
- **`U` redoes** — the Ctrl-free redo (Helix-style). `Ctrl+R` still
  works where the terminal passes it through.

### Changed

- **edtui is vendored** in `vendor/edtui` (0.11.3, MIT) with small,
  tagged `KLUDGE-PATCH` hunks: hidden rows for folding, and the new vim
  actions. It builds from the repo like every other crate.
- `w` / `b` / `e` treat `_` and non-ASCII letters as word characters,
  as vim does (edtui stopped at `_`). `J` joins with a single space and
  drops the next line's indent, as vim does; `gJ` joins without.
- `Y` is vim's `yy` and `P` is put-before. The Editor's old `Y`
  (newline-less copy) and `P` (paste at cursor) are gone — the yank
  register is the system clipboard already, so `yy` / `p` cover them.
- `f<Space>`, `r<Space>` and the like no longer arm the leader: a
  pending count, operator or find owns the next key.

### Fixed

- The Editor's line numbers follow the view: they used to count from 1
  at the top of the pane however far it had scrolled.
- A host editor's first keystroke (Notes, commit box) no longer counts
  as a text change on its own.

### Upgrading

Pull, check out `v3.4.0`, and run `./scripts/install.sh --upgrade`
(build a fresh `cargo build --release` first — the script reuses an
existing `target/release/kludge`).

## [3.3.0] — 2026-09-22

### Added

- **Workspace search.** One panel over any tab — `F3`, `<leader> f`,
  `<leader> /`, the palette, or `:grep <pat>` — searching the active
  tab's workspace (the editor's project, the Files tab's directory,
  the Git tab's repo). `Tab` / `S-Tab` cycle four modes and keep the
  query:
  - **Files** — fuzzy path match on every keystroke, matched
    characters highlighted.
  - **Text** — `rg` when on `$PATH`, in-process otherwise; a query
    that isn't a valid regex is searched literally.
  - **Semantic** — the coder index, filtered to this workspace.
  - **Ask** — retrieves snippets and asks your agent
    (`[search] ask_agent`, else the chat default). The answer streams
    into the preview, cited sources fill the list, and it never enters
    the shared chat unless you press `F2`, which queues question,
    answer and sources as context for your next chat message.

  Results on the left, a highlighted preview on the right (stacked
  in narrow windows); `Enter` opens the selection in the Editor at its
  line. Everything runs off the render path; an idle panel draws
  nothing.
- **Syntax highlighting for many more languages.** bat's grammar set
  (via `two-face`) adds TOML, TypeScript, Dockerfile and more, and
  files without an extension resolve by name or shebang (`Makefile`,
  `.bashrc`, `#!/usr/bin/env bash`). Notes highlight as Markdown.
- `<leader> 1`–`9` jumps to a tab from every tab, not just the editor.
- `Esc` in normal mode closes a clean buffer in the Files tab's inline
  editor and the Notes editor; with unsaved changes it stays open and
  says `:wq` / `:q!`.

### Changed

- **Highlighting keeps state across lines**, so Python docstrings,
  block comments, multi-line strings and fenced Markdown code no
  longer lose their colour after the first line. `**bold**` and
  `*italic*` render as such.
- Diagnostic, breakpoint and decoration highlights now layer over the
  token colour instead of replacing it.
- The Files tab preview uses the editor's dracula theme.
- `:grep` opens the workspace search in Text mode; the editor's old
  grep overlay is gone.
- Command palette moves to `F4`.
- Leaving an untouched note (`Esc`, `:q` or `:wq`) no longer re-saves
  it, so it keeps its place in the list and `n` then `Esc` doesn't
  create an "Untitled" note.
- `Space` followed by `f`, `/` or a digit on the Files tab is now the
  leader chord (search / jump tab) rather than "mark, then key".

### Removed

- **All built-in Alt shortcuts** — `Alt+?`, `Alt+/`, `Alt+P`,
  `Alt+1`–`9`, `Alt+Tab`, `Alt+S-Tab` — because Alt combos collide
  with tiling window managers (AeroSpace). Use `F1`, `F4`,
  `<leader> 1`–`9`, or `Esc` then `Tab` / a digit. Alt keys typed into
  the inline terminal still reach your shell, and `alt+` bindings in
  `~/.kludge/keymaps.toml` still work.

### Upgrading

Pull, check out `v3.3.0`, and run `./scripts/install.sh --upgrade`.

## [3.2.0] — 2026-09-19

### Added

- **Which-key sheet.** Pause with a chord prefix pending — `<leader>`
  in the shell, or the editor's `<leader> w` / `<leader> D` /
  `<leader> t` groups — and a sheet opens over the bottom of the tab
  listing every key that means something from there, `key → what it
  does`, with group keys spelled doom-style (`D → +debug`). It follows
  you deeper, closes when the chord resolves, and nothing under it
  relayouts. Typed at speed, it never appears. The `?` modal is
  unchanged: `?` answers "I know what I want, not where it is", the
  sheet answers "I know the noun, not the letter."
  - `[editor] which_key_delay_ms` (default 300, `0` = open at once).
  - Palette word `keys` / keymaps action `which_key.pin` pins the
    sheet; `Esc` or `keys` again closes it.
  - `Esc` while the sheet is up cancels the pending leader instead of
    replaying it to the tab. With the sheet hidden (fast typing), the
    old replay behaviour is unchanged.
  - Idle cost is zero: the event loop only shortens its poll timeout
    while a chord is actually pending.
  - New `Tab::which_key` reports a tab's pending level; tabs that
    capture input own `<leader>` themselves, so the shell can't see it
    any other way. `Tab::which_key_pin` is the matching hook for the
    `keys` action, so it arms the *tab's* prefix there rather than a
    shell leader that could never resolve.
  - A leader the `keys` action armed is dropped, not replayed, when the
    next key isn't a chord — the user never pressed one, so pressing
    `j` on the Files tab just moves the cursor.

- **Editor decorations.** The Editor tab draws VS Code's reading aids:
  spaces as a faint `·` and tabs as `→` (VS Code's `renderWhitespace`
  modes, default `boundary`), `│` indent guides through leading
  whitespace with the cursor's own block brighter, a banded cursor
  line, a dark-red tint on trailing whitespace, `()[]{}` coloured by
  nesting depth with the pair under the cursor bold + underlined
  (the scanner skips strings, char literals, line comments, block
  comments and Python docstrings, per language, carrying that state
  across lines so a `(` in a docstring doesn't recolour the rest of
  the file),
  tinted ruler columns (default `[100]`), and a configurable tab width
  (`tab_width`, default 2). All configurable under `[editor]` and
  toggleable at runtime with `:set list` / `nolist`, `cul` / `nocul`,
  `ig` / `noig`, `tws` / `notws`, `bp` / `nobp`, `cc=80,120`, `cc=`,
  `ts=N`, `ws=<mode>`, `wrap` / `nowrap`.

  The background tints assume a **dark terminal**; a `[editor.colors]`
  table is a follow-up. Other `Buffer` hosts — the Git commit box, the
  PR body editor, the Notes editor — are untouched: they render with
  every decoration off, pinned by a snapshot test.

### Changed

- **The `?` help modal navigates like vim.** It used to key its mode off
  whether the query was empty, so every letter typed itself into the
  filter: `j`/`k`/`h`/`l` couldn't move and `q` couldn't close. It now
  opens in **browse** mode — `j`/`k` (`↓`/`↑`) move, `h`/`l`
  (`←`/`→`, `Tab`/`S-Tab`) switch category, `g`/`G` jump to the ends,
  `q`/`Esc` close, and anything else is ignored rather than typed.
  `/` opens the **search** prompt, which has moved from a permanent
  header above both panes to the bottom line, where a prompt belongs.
  `Enter` leaves search but keeps the query, so the hits stay up and
  `j`/`k` walk them; `Esc` clears the query first, then closes on the
  next press. (The palette went the other way in this release on
  purpose: it's a launcher you type a name into, the help modal is a
  reference you read.)
- **`[editor] rulers` now defaults to `[]`** — no ruler columns unless
  you ask for them. The column tint is opt-in; set e.g.
  `rulers = [80, 100]` to get the old behaviour.

### Fixed

- **The `?` modal is reachable from a tab that captures input.** Inside
  an editor buffer (or an HTTP field, or the notes editor) a bare `?`
  is text, so the keybinding reference was unreachable from exactly the
  places you need it. Three new routes open the same modal: **`F1`**
  from anywhere, **`Alt+?`** (`Alt+/` too — `?` is Shift-`/` on most
  layouts), and **`<leader> ?`**, which the shell and the editor both
  answer. The which-key sheet lists the chord in both trees. Bare `?`
  on a non-capturing tab is unchanged.
- **The `?` modal's rows line up again, and long text wraps.** The key
  column was a fixed 18 characters, so any wider key —
  `<leader> o · <leader> D p`, `:tn / :tabn / :tabnext` — started its
  description at a different column from every other row; and a long
  description was clipped mid-word at the pane edge with nothing to say
  it continued. The key column is now measured from the rows on screen
  (clamped to 8–24, over-long keys truncated with `…`), and
  descriptions word-wrap into a hanging indent under the description
  column, up to three visual lines. Fuzzy-match highlights survive the
  wrap, the `~related` / category tag stays on the row's last line, and
  the cursor marker only marks the row's first line.

- **The command palette no longer eats `j` and `k`.** They navigated
  instead of filtering while the query was empty — which is exactly
  when you type the first letter of `jump` or `keys`. Every printable
  key now filters; arrows / PageUp / PageDown / Home / End navigate.
- `CLAUDE.md` still documented `Tab::reserves_key`, removed in v3.0
  when the leader became speculative. Replaced with the rule that
  actually holds.

## [3.1.0] — 2026-09-17

Fixes from testing the daemon on a real workload.

### Fixed

- **Idle windows no longer burn CPU.** The event loop redrew every
  session at 10 Hz unconditionally, so each attached window re-ran the
  editor's syntax highlighting continuously — three windows on a
  large file pegged the machine and made input lag. Rendering is now
  conditional: a window draws only when something changed or changed
  within the last ~1.5s, so an idle window renders zero frames a
  second. Measured with three windows idle on a 5k-line file: ~18% CPU
  and climbing → ~0%. Async state (LSP, DAP, grep, cross-session edits)
  still advances every loop via the new `Tab::poll`, independent of
  drawing, so nothing goes stale.

- **A new terminal opens in its own directory, not the last project's.**
  Every session was replaying a shared `session/v1` blob and reopening
  whichever project some other terminal quit on — so a fresh terminal
  in repo B showed repo A. A new session now starts on the Explorer,
  rooted at the directory it was launched from, with no buffers open;
  open a file or `:wload` to establish a project for that terminal.
  "Come back where you left off" is served by the session outliving its
  client (`kludge --attach`), not by replaying a blob into a new one.
- **Startup no longer pegs the CPU on a large repo.** That auto-reopen
  spawned a language server against the last project's files on every
  new terminal — rust-analyzer indexing a big monorepo is what melted
  the machine. Dropping the auto-reopen removes the trigger; a language
  server now starts only when you actually open a file.
- **The chat/terminal toggle works on every tab, including Files.** It
  had ridden on a Space-leader chord that the Files tab stole for its
  "mark" binding, so it did nothing on the tab you land on. The leader
  is now speculative and deferred: pressing it waits for the next key;
  `c`/`s` cycle chat/terminal; anything else (including a lone Space to
  mark) replays the leader to the tab and carries on. The resolution is
  a pure, unit-tested function — the interactive path is too exposed to
  terminal quirks to test reliably. `\` and `` ` `` remain as direct
  aliases, and `Tab::reserves_key` is gone.

### Removed

- The cross-restart `session/v1` blob and its module. Superseded by
  live-session reattach under the daemon.

## [3.0.0] — 2026-09-16

Major: kludge is now a daemon plus thin terminal clients. Typing
`kludge` no longer starts a self-contained process — it attaches to a
server, starting one if none is running. Nothing about your config
changes, and `kludge --standalone` preserves the old behaviour, but
"what happens when I type kludge" is different enough to warrant the
major bump.

### Changed

- **The `?` help is a searchable modal; the bottom hint bar is gone.**
  Enough bindings had accumulated that the hint bar stopped being a
  reference and became wallpaper, so its row goes back to the tab. The
  modal is shaped after plyterm's: a category sidebar with per-category
  counts, rows on the right, a query line on top. Empty query browses
  one category at a time (`←→`/`Tab` to switch); typing fuzzy-ranks
  every binding across every category (nucleo, fzf-style) and
  highlights the matched characters, with the sidebar turning into a
  histogram of where the hits landed. The active tab's short list leads
  as "<Tab> — most used". `Esc` clears the query, then closes.
- **Semantic suggestions in the help modal.** Binding text is embedded
  through the shared `EmbeddingClient` and the query is cosine-ranked
  against it, so bindings fuzzy *missed* are appended as `~related` —
  "close the window" can surface `:q` with no substring in common.
  Best-effort: it runs in the background, kicks in at three characters,
  and is a silent no-op when the embedding backend is off or
  unreachable. New dependency: `nucleo-matcher` (the matcher plyterm
  uses; it hands back match indices, which is what the highlighting
  needs).
- **Chat starts collapsed.** The inline terminal was already hidden, so
  a fresh session is now all tab. `<leader> c` (or `\`) brings chat up.
- **`<leader> c` / `<leader> s` cycle the chat pane and the inline
  terminal**, from any tab. `<leader>` is `[editor] leader` (space by
  default) — the same prefix the editor already uses, so there's one
  key to learn. The shell owns the chord for tabs that don't capture
  input; the editor owns it when buffers are open and posts
  `TabAction::CycleChat` / `CycleTerminal` back. `\` and `` ` `` still
  work as aliases.
- New `Tab::reserves_key`, so a tab can keep a key the shell would
  otherwise hold as a chord prefix. The Files tab reserves `Space`,
  which marks the entry under the cursor and has to act on the press —
  so the leader chord doesn't apply there and the aliases are the way in.

### Fixed

Findings from a high-effort review of the daemon work, all fixed before
the cut:

- **Re-opening a file no longer shows stale text.** The shared document
  store cached file contents with no refresh, so a file rewritten on
  disk (checkout, formatter) re-opened with the old text and `:w`
  clobbered the new one. A *clean* cached document is now just a cache
  — disk wins; only a *dirty* one is authoritative.
- **The explorer's inline edit joins the shared document** instead of
  opening a private copy, so a file can't be live as two divergent
  writable buffers.
- **Space works in the HTTP tab again.** The global `<leader>` chord
  was swallowing its six bare-Space bindings (toggle header, cycle
  method, …) and dropping the next key too. HTTP now reserves Space,
  as Files already did.
- **`!grep` / `!sh` results reach the terminal that asked.** Context
  jobs lived on the shared chat pane and were drained by whichever
  session ticked first; they're per-view now.
- **Project `rules.toml` is per terminal.** The shared pane loaded
  rules once from the server's cwd, so every repo got the first
  repo's lints and `!rules reload` rebound them for everyone. Each
  session loads its own; a coder run snapshots the rules it started
  with.
- **`:wload` refuses again on dirty *scratch* buffers.** Relaxing the
  guard was right for file buffers (their text survives in the store)
  and wrong for scratch ones, which have no store entry and were being
  silently dropped.
- **A bare SIGTERM stops the daemon.** The handler set a flag, but
  `accept()` retries `EINTR` internally so the loop never woke; a
  watcher thread now nudges it. Previously only `kludge server stop`
  worked, and only because its liveness probe happened to connect.
- **`server stop` can't signal a recycled pid.** It now requires the
  socket to answer and the pid's command name to be kludge before
  `kill`, and clears a stale `server.json` instead. `install.sh` runs
  this automatically, which is why it mattered.
- **A panic in one session no longer strands the daemon.** Shared
  mutexes are locked poison-tolerantly; before, one poisoned lock made
  every other session and every new client panic while the server
  stayed up serving no one.
- **Attach can't leave a client hung**: the session is registered
  before `Welcome` is written.
- The help modal's embedded corpus is cached across opens (it was
  re-embedding every binding on each `?`), and its fuzzy pass runs
  once per frame.

- **Inline images render on daemon clients.** ratatui's diff drops
  `skip` cells (the area an image covers) before they reach the
  backend, so the client painted blanks over them. The server now
  scans the rendered buffer for skip cells and sends them as a
  `Frame.skip` map (protocol v2); the client marks its mirror so its
  own diff drops them the same way a local terminal does. Set
  `[explorer] image_protocol` back to `auto` if you'd forced
  `halfblocks` to work around this.
- **`!file` and `!search` no longer freeze other terminals.** Both ran
  synchronous work — a file read, a query embed — under the chat lock
  shared by every attached session. They're async context jobs now,
  like `!grep`, drained per view.

Known, deferred: `!ship` (git resolution) and embeddings-mode prompt
routing still run blocking work under the chat lock. Both are the
harder conversions — `!ship` continues after resolving and routing
consumes per-turn overrides at dispatch — and both are milliseconds
for you unless `router.mode = "embeddings"`, which you don't run.

- A daemon that dies during startup now reports **why**, inline. It runs
  detached, so its failure went to `~/.kludge/server.log` while the user
  saw only "timed out waiting for the kludge server to start". The
  client now quotes the last error from the log — e.g. `lance open:
  ... Not a directory` — with the log path for the full story.
- A socket path too long for a Unix socket fails immediately with the
  byte count, the limit and the fix, instead of the above timeout.
  `sockaddr_un.sun_path` caps at 104 bytes (108 on Linux), which a long
  `$HOME` or `XDG_RUNTIME_DIR` can exceed.

### Removed

- **Toonsmith and Yoink tabs.** Both were addon tabs depending on
  sibling repos by path (`../../../toonsmith/`,
  `../../../pwdmanager/yoink/`), so kludge only built on a machine that
  happened to have those checked out next to it — and it stopped
  building entirely when toonsmith replaced its storage crate upstream.
  kludge now has **no cross-repo path dependencies** and builds anywhere
  it is cloned. Their config sections (`[yoink]`, `[toonsmith]`) and
  cargo features (`tab-yoink`, `tab-toonsmith`) are gone; an existing
  `config.toml` carrying them still parses, the keys are just ignored.

### Added — Emacs-style client/server

kludge is no longer one process per terminal. A long-lived **server**
owns the state; each terminal runs a thin **client** attached over a
Unix socket, with its own independent view — like Emacs frames.

- `kludge` attaches to the server, spawning a detached one if none is
  running (`emacsclient -a ''` behaviour). `kludge --list`,
  `kludge --attach <id>`, and `kludge server start|stop|status|restart`
  round out the surface. `kludge --standalone` keeps the old
  single-process build as an escape hatch.
- **Sessions outlive their terminal.** Close or crash a terminal and the
  session keeps running; `kludge --attach <id>` picks it back up with
  tab state intact.
- **One of everything, not N.** Ten terminals now share one LanceDB
  handle, one language server per (language, project), one in-process
  embedding model, and one set of agent child processes.
- **One chat conversation**, shared and streamed to every attached
  client, while each keeps its own input line, scroll position and
  queued context.
- New `kludge-ipc` crate: the wire protocol plus `WireBackend`, a
  ratatui backend that streams cell diffs instead of writing to a tty.
  Only new dependency is `bincode`, already present via the lance stack.

### Added — shared editor state

Workspaces and buffer text are now shared across sessions, which is
what the server was for: open kludge in two terminals and they're two
views of one editor, Emacs-style.

- **Buffer text is shared per path.** A file open in several sessions
  has one text behind it — edits in one terminal show up in the others
  within a tick, saved or not. Each view keeps its **own cursor, mode
  and selection**, so they behave like Emacs frames rather than mirrored
  screens.
- **Joining a file picks up unsaved work.** Opening a path another
  session is editing shows *its* text, not the stale copy on disk —
  otherwise saving would silently clobber their edits.
- **Auto-workspaces stay fresh.** They're re-persisted whenever the
  buffer list changes, not only on project switch and quit, so another
  terminal switching to that project opens the current file set.
- `:wload` no longer refuses when buffers are dirty. Unsaved work lives
  in the shared store and outlives the view, so the guard only got in
  the way; it warns instead.
- `:e` adopts the file's project root when none is set, so a session
  that only ever uses `:e` still forms an auto-workspace other
  terminals can find.

Known limits: whole-text sync means two sessions editing the *same*
file at once is last-writer-wins rather than a merge (sequential
handoff is exact); adopting a remote change costs the local undo
history for those edits; and the store is memory-only, so unsaved work
still dies with the server.

### Fixed

- `LspManager` now refcounts open documents per URI. Two views of the
  same file previously each sent their own `didOpen` and ran their own
  `didChange` version counter against one language server, which
  desyncs it. Diagnostics now fan out to every view of a document, and
  only the last one to close sends `didClose`.
- Chat background results no longer stall while the chat pane is hidden.
  The six result channels were drained inside `ChatPane::render`, so
  collapsing chat (or maximizing the inline terminal) quietly froze
  agent replies, indexing progress and apply steps until it was shown
  again. Draining now happens in `tick`, once per loop iteration.
- A terminal reporting a `0x0` size no longer renders a blank screen;
  it falls back to 80x24.

### Changed

- The Toonsmith tab (an optional addon) is **parked**. Its cross-repo
  dependency `toonsmith-storage-redb` was replaced upstream by
  `toonsmith-storage-lancedb`, whose `AgentRepository` is now
  `#[async_trait]`. Because a missing path-dep fails at manifest load,
  the dead dependency was taking the whole workspace build down with it.
  The crate is excluded from the workspace and its `#[cfg]` blocks are
  left in place, so restoring it later is a manifest revert plus an
  async port.
- Anything that needs "where am I" now takes a `SessionCtx` instead of
  reading the process cwd / `$SHELL`, which under the daemon belong to
  the server rather than to any user.

## [2.0.1] — 2026-05-24

Patch release: point the bundled-embedder defaults at the published
[`models-v1`](https://github.com/dhishumb/kludge/releases/tag/models-v1)
release so `kludge fetch-models` works against a fresh config without
forcing the user to pass `--tag`. v2.0 binary unchanged otherwise.

### Fixed

- `[router.embeddings.bundled]` defaults set `release_tag = "models-v1"`
  and `release_asset = "kludge-models-bge-small-en-v1.5.tar.gz"`.
  Pre-2.0.1 both were empty strings → `fetch-models` errored with
  "needs both release_tag and release_asset" until the user hand-edited
  `~/.kludge/config.toml` or invoked `kludge fetch-models --tag models-v1`.

## [2.0.0] — 2026-05-24

Completeness + polish release. Closes the "almost there" gaps vs.
vim / lazygit / Bruno / yazi: project-wide search in the editor, a
cross-app command palette, persistent session state, a first-run
wizard, notes backlinks, and HTTP GraphQL + WebSocket support. No
breaking changes to existing on-disk data — old configs / sled or
lance stores / notes / collections load and round-trip cleanly.

### Added

- **Editor `:grep <pattern>`** — project-wide search overlay. Hybrid
  backend: `rg` on `$PATH` is preferred (faster, gitignore-aware);
  the in-process fallback uses `ignore` + `regex` so kludge still
  works on machines without ripgrep. Streams results into a scrollable
  popup; `Enter` opens the file and seeks the cursor.
- **Command palette (`Alt+P`)** — cross-app fuzzy launcher. Lists
  every app action (help, focus chat, cycle terminal, quit, …),
  every tab (jump to N), and every chat slash-command (`!index`,
  `!agent`, `!ship`, …). Picking a chat command pre-fills `!<cmd> `
  into the chat input + focuses chat so you can complete arguments.
  Works from anywhere — including inside an editor buffer — same
  intercept pattern as `Alt+1..9`.
- **Session restore.** Persists active tab, chat viewport, and the
  editor's last project root across restarts in a single JSON blob
  at KV table `session/v1`. The editor's existing auto-workspace
  machinery (`.proj<absolute-path>` in `editor/workspaces`) carries
  the buffer set + split layout + cursors; the session blob just
  remembers which project to re-enter. App also flushes the current
  auto-workspace before quit so the latest edits make it to disk.
- **`kludge init`** — interactive first-run wizard. Walks profile
  name → embedding backend → optional `fetch-models`. Writes
  `~/.kludge/config.toml` (mutates `DEFAULT_TOML` in place so the
  commented examples stay intact). Refuses by default if the config
  exists; `--force` moves it to `<path>.bak` first.
- **Notes backlinks.** Detail pane shows an `↩ backlinks (N)` footer
  listing every note that references the focused one via `[[link]]`.
  Built in the same `reload()` pass that populates `details`; keys
  are lowercased to match the case-insensitive `follow_link`
  resolution. Underlined cyan entries make the cross-refs scannable.
- **HTTP GraphQL.** New `BodyKind::GraphQL`. Body pane splits into
  query (top 2/3) + variables JSON (bottom 1/3); `q`/`Enter` edits
  query, `v` edits variables. Send auto-forces POST +
  `application/json` and wraps as `{"query":..., "variables":...}`.
  Method-picker selection is preserved (the override is per-send),
  so flipping body kind doesn't clobber it. `{{var}}` interpolation
  runs over both query and variables.
- **HTTP WebSocket.** `WS` method opens a streaming session via
  `tokio-tungstenite` (rustls). Response pane becomes a transcript:
  `> sent` / `< received` / `· system` lines. Bottom input bar (`i`
  to enter, `Enter` to send, `Esc` to leave input mode); `x` closes
  the socket. Single session per tab — opening a new connection
  closes the previous one.

### Changed

- **Root `CLAUDE.md`.** Added Tab 8 (Toonsmith) to the Goal list and
  the Workspace layout tree (pre-v2 drift fix). Per-crate guide
  list now covers every crate in the workspace, not just the
  originally-doc'd subset.
- **Per-crate `CLAUDE.md`.** Wrote the seven missing files:
  `kludge-buffer`, `kludge-config`, `kludge-tab-api`,
  `kludge-tab-http`, `kludge-tab-yoink`, `kludge-tab-toonsmith`,
  `kludge-agent-azure-oauth`. New users (and AI contributors) can
  now find docs at every crate boundary.
- **`Tab` trait.** Added optional `as_any_mut() -> Option<&mut dyn
  Any>` hook (default `None`). Lets the app shell downcast to
  concrete tab types for cross-cutting work (used by session
  restore). Backwards-compatible — addon tabs don't need to touch
  the impl unless they want the hook.

### Notes

- New cargo dep: `tokio-tungstenite = "0.24"` (rustls-tls-webpki-
  roots) + `futures-util = "0.3"` — both gated under
  `kludge-tab-http` so the slim build (no `tab-http`) doesn't pay
  for them.
- DAP watch expressions: already shipped in v1.x; the original v2
  plan listed them as deferred but that memory was stale.

## [1.4.0] — 2026-05-23

Cloud-or-corp story: kludge now boots without ollama, learns about
new agents through addon crates instead of hard-coded `match` arms,
and treats per-agent models as a first-class catalog with cost
metadata so multi-tier providers (Copilot / Azure) can be used with
guardrails. Designed around the "ollama at home, Azure gateway at
work" split: the same binary covers both via swappable profiles.

### Added

- **Profile overlays.** `[profile] active = "work"` (or
  `$KLUDGE_PROFILE=work`) deep-merges `~/.kludge/profiles/work.toml`
  on top of the base config at load time. Keeps the home / work
  splits out of one another's sync paths and lets a single binary
  serve both environments.
- **Pluggable embeddings.** `[router.embeddings] backend = "..."`
  picks the embedder implementation:
    - `ollama` (default) — preserves prior behavior.
    - `openai_compat` — Azure APIM / OpenAI / Voyage / vLLM; deployment
      + api-version URL shape; bearer or `api-key` auth via env var.
    - `bundled` — in-process ONNX via fastembed (~33MB BGE-small).
      No network. Default-on; opt out with `--no-default-features` on
      kludge-core to drop the ~50MB ORT native lib.
    - `disabled` — degrade silently; chat still works, vector search
      no-ops.
- **`kludge fetch-models`** — downloads the bundled-embedder asset
  from a tagged GitHub release into `$KLUDGE_MODELS_DIR`
  (default `~/.kludge/models/`). Optional SHA-256 pin. Honors
  `[network]` proxy / ca_bundle / extra_headers for corp setups.
  Failure mode prints the manual-fallback hint.
- **`[network]` config block.** Shared HTTP plumbing — `proxy`,
  `ca_bundle`, `timeout_ms`, `extra_headers` — for every component
  that hits a remote endpoint. Header values may reference env vars
  as `${VAR}` (handy for `X-User-Email`-style corp gateway headers).
  Per-embedder / per-agent blocks override the top-level one.
- **AgentFactory + registry.** `kludge-agents` exposes an
  `AgentFactory` trait and `AgentRegistry` so new agent kinds plug
  in without touching the agents crate. Built-ins (`echo`, `acp`,
  `ollama`) register automatically; addons append their factories at
  `App::new` time behind cargo features.
- **`kludge-agent-azure-oauth` addon** — Azure OpenAI (via APIM) chat
  agent. Speaks OpenAI-compat against
  `{endpoint}/deployments/{deployment}/chat/completions?api-version={v}`.
  Stage-2 token source is `$AZURE_GW_TOKEN`
  (override via `env.AZURE_TOKEN_ENV` in the agent config);
  `env.AZURE_HEADER_*` entries become literal HTTP headers. Real
  OAuth flows (device code, interactive, client credentials, managed
  identity) land behind a sub-feature once work crates are wired in.
  Opt in with `cargo build --features agent-azure` — default-off so
  the home build never pulls Azure SDK code paths.
- **Cost-aware model catalog.** Each `[[agents]]` block can now carry:
    - `models = [{ id, multiplier, tier, aliases, confirm }, ...]`
    - `default_model` / `fallback_model`
    - `[agents.<name>.policy] max_multiplier / prefer_free /
      warn_above / daily_budget_units`
  Plus a top-level `[policy.roles.<role>] agent / model / confirm`
  for role-keyed routing overrides. The chat now parses
  `!claude opus "..."` (alias resolution) and `!claude @claude-opus-4-7 "..."`
  (explicit id); the policy gate refuses sends whose multiplier
  exceeds `max_multiplier` (raise the cap to override).
- **`kludge models`** subcommand. `list` pretty-prints every agent's
  configured models / defaults / policy; `refresh <agent>` queries
  the agent endpoint (`ollama /api/tags`,
  `azure-oauth /models?api-version=...`) and prints a paste-ready
  TOML `models = [...]` block. Multipliers / tiers / aliases stay
  manual — they're billing knowledge, not API fields.

### Changed

- **`AgentManager::prompt_with_model`** new method on top of the
  existing `prompt`. Cached sessions get respawned when the model
  override changes, so switching models mid-chat (`!claude opus`
  then `!claude sonnet`) routes to a fresh session of the right
  model rather than reusing the wrong one.
- **Embedding consumers degrade rather than crash** when the
  configured backend can't initialize (missing files / unset API
  key / bad gateway). `EmbeddingClient::is_enabled()` lets callers
  short-circuit before issuing queries.

### Internal

- `crates/kludge-agents/src/embeddings.rs` split into
  `embeddings/{mod,bundled}.rs` to feature-gate the ONNX backend.
- `kludge-core` carries new optional deps on `kludge-agent-azure-oauth`,
  `flate2`, `tar` (the latter two pulled in transitively by lance, so
  zero added bytes).
- Workspace `cargo test` ↑ to 162 passing (added 5 config tests for
  profile merge / network overlay / env interpolation / model
  resolution / policy round-trip).

## [1.3.0] — 2026-05-22

Files-tab image previews work everywhere now — including inside
Zellij and other multiplexers that block the kitty / sixel / iTerm2
capability probes. The previous build silently showed an "image
preview not supported" placeholder whenever detection fell back to
halfblocks; this release renders the image regardless of protocol
and routes through `chafa` (when installed) for sharper symbol-based
cell rendering than ratatui-image's built-in halfblocks.

### Added

- **`[explorer] image_protocol`** config option in `~/.kludge/config.toml`.
  `"auto"` (default) probes the terminal at startup; `"kitty"`,
  `"sixel"`, `"iterm2"`, or `"halfblocks"` forces a specific protocol
  for setups where detection misfires (Zellij+Ghostty being the
  recurring case).
- **`chafa` integration** for the cell-based render path. When the
  picker resolves to halfblocks mode and `chafa` is on `$PATH`, the
  Files tab shells out to `chafa --format=symbols` and parses the
  ANSI-colored output into ratatui spans for ~4× the apparent
  resolution of plain halfblocks. SVGs route through chafa directly
  (chafa has its own SVG loader, so resvg rasterization is skipped
  on that path). Cached by (path, pane cols, pane rows) so resizing
  re-renders but idle frames are free.

### Fixed

- **Image preview placeholder bypass.** The `Halfblocks` short-circuit
  in `load_image` / `load_svg` is gone; the explorer now renders an
  actual preview in every detected protocol mode. The
  `Preview::ImageUnsupported` variant and its long-form "recommended
  terminals" message have been removed.
- **Garbage in shell scrollback on kludge exit.** The kitty graphics
  capability query (`\x1b_Gi=…,a=q,…;AAAA\x1b\\`) emitted by
  `ratatui-image`'s `Picker::from_query_stdio()` would leak its
  payload into the primary scrollback when a multiplexer ate only
  the APC introducer. The picker call is now wrapped in
  `\x1b7` (DECSC) + `\x1b8\x1b[J` (DECRC + erase-to-end) so any
  partially-consumed query bytes get wiped before kludge enters
  the alternate screen. Setting `image_protocol = "halfblocks"`
  skips the probe entirely.

## [1.2.1] — 2026-05-17

Wordmark follow-up — the chat pane's startup line was still printing
the literal "kludge". Brought it in line with the rest of the v1.2.0
rebrand.

### Changed

- **Chat startup line** — `kludge chat ready · …` is now
  `:(){:k|:l|:u|:d|:g|:e&};: chat ready · …`. The per-message
  `kludgebot(<agent>)` label is intentionally left alone — it's a
  brand-bearing identifier, not a wordmark instance, and the
  25-char sigil would dominate every assistant turn.

## [1.2.0] — 2026-05-16

Wordmark: the displayed brand mark is now the fork-bomb-shaped
sigil `:(){:k|:l|:u|:d|:g|:e&};:`. It looks like a working fork
bomb but the inner `:k`/`:l`/… calls reference undefined functions,
so it doesn't actually fork-bomb anything if pasted.

### Changed

- **Tab bar** — right-aligned wordmark on the tab-bar row when the
  terminal is wide enough; clipped silently on narrow terminals.
- **`--help` / `--version`** — title line uses the new wordmark in
  place of the literal "kludge".
- **README header** — H1 is now the wordmark itself (rendered as
  inline code inside the heading) instead of the plain word "kludge",
  sitting directly under the existing branching-tree ASCII.

Crate names, the binary name (`kludge`), config paths
(`~/.kludge/…`), URLs, and prose mentions remain as the word —
only the wordmark changes.

## [1.1.0] — 2026-05-16

Test + ship workflow: a `<leader> t s` chord in the Editor and a
matching `!ship` chat command that drive an agent-pass to generate
or update unit tests, format the code, and run pre-commit hooks
— all using per-repo command detection so non-standard tooling
(Justfile recipes, Makefile targets, package.json scripts,
`.pre-commit-config.yaml`) works out of the box.

### Added

- **Editor chord `<leader> t s`** — hands the active buffer's
  path to chat as `!ship <path>`. Two-stage chord that mirrors the
  existing `<leader> w` / `<leader> D` patterns.
- **New `TabAction::RunChatCommand(String)`** + `Chat::run_command_external` — generic plumbing
  for any tab to submit a `!`-prefixed command. The app shell
  auto-expands chat so the user sees the resulting transcript.
- **`!ship`** chat command, with single-file and batch forms:
  - `!ship <path…>` — explicit list (mixing repos errors out).
  - `!ship --modified` — working-tree changes (`git diff --name-only`).
  - `!ship --staged` — staged for the next commit.
  - `!ship --since <ref>` — everything new on the branch.
  - `!ship --last <N>` — files touched in the last N commits.
  - Hard cap of 20 files per batch; warn + truncate beyond.
  - One `ProjectProfile` lookup + one composed utterance →
    one planner call regardless of batch size (cost-sensitive).
- **`ProjectProfile`** (`kludge-agents/src/coder/profile.rs`) —
  per-repo cache of `test` / `format` / `pre_commit` commands.
  Priority chain:
  1. `coder/project_profiles` KV cache (invalidated on every
     successful `!index`).
  2. `[coder.ship]` config overrides.
  3. Heuristic scan — parses Justfile / Makefile recipes and
     package.json scripts for `fmt|format|test|tests|
     precommit|pre-commit|pre_commit`; presence of
     `.pre-commit-config.yaml` implies pre-commit run.
  4. (Seam) LLM-derived fallback — gated behind
     `[coder.ship] llm_derive_profile`, off by default.
  5. `FORMATTER_TABLE` marker fallback (Cargo.toml → cargo fmt,
     etc.) parallel to the existing test `MARKER_TABLE`.
- **`[coder.ship]` config block** — `test` / `format` /
  `pre_commit` overrides, `mode` (`fast` | `balanced` | `thorough`),
  `llm_derive_profile`, `llm_derive_timeout_ms`,
  `prompt_template`. Documented in `docs/guides/coder.md`.
- **18 new unit tests** — 6 for the profile parser
  (Justfile / Makefile / package.json / heuristic-first-match-wins
  / config-override), 12 for the `!ship` arg parser (all four git
  flags, error paths, mutual-exclusion guards).

### Changed

- README, `docs/guides/coder.md`, `docs/guides/keybindings.md`
  pick up the new chord + command surface. `git checkout v1.1.0`
  is the new recommended pin.

## [1.0.0] — 2026-05-15

First proper release. The terminal workbench is feature-complete
across its v1 surface: file explorer, HTTP client, modal editor with
LSP + DAP, lazygit-flavored git tab, embedded DB browser,
markdown-with-images notes, the read-only Yoink vault viewer, the
Toonsmith runner, and the always-on chat agent that can drive any
tab.

### Tabs

- **Files** — yazi-style three-pane explorer (parent · current ·
  preview). Text / image / SVG previews; `f` and `/` fuzzy search;
  `Y` copies paths.
- **HTTP** — Bruno-style request builder: collections + envs in the
  sidebar; method / URL / params / headers / body / auth / scripts
  tabs; response pane with status / headers / cookies / logs.
  Multi-slot via swap-on-switch; `Y` / `y{h,p,q,y}` yank URL or
  pieces.
- **Editor** — vim-modal text editor (edtui) with syntect
  highlighting. LSP completion / hover / go-to-def / diagnostics /
  code actions / signature help. DAP step-debug (breakpoints,
  multi-thread, multi-session via vscode-js-debug parent/child).
  Splits, multiple buffers, workspaces.
- **Git** — repos discovered under `[git] repos`, with empty-`.git`
  directories filtered out. Branches / Status / Log / colored Diff
  pane with folding. Hunk-level stage/unstage. Stash management,
  blame popup (`gb`), conflict resolve (`M`), interactive rebase
  (`I`), full `gh` PR flow including review threads + replies
  (`t` / `r`).
- **DB** — embedded LanceDB browser plus vector search over the
  coder index.
- **Notes** — markdown notes with front-matter (title / tags /
  pinned / category). Vector search via the shared embedder.
  Per-note image attachments stored in a sibling `notes/images` KV
  table; rendered inline at the position the markdown declares
  (`![alt](kludge://image/<id>)`). Category filter via `C`; bulk
  export via `E`.
- **Yoink** — read-only viewer over the yoink password vault
  (master-password unlock, grouped browse + search, tap to copy).
  Compile with `tab-yoink` (default on).
- **Toonsmith** — viewer over the toonsmith agent store + remote-
  control runner via the desktop API. `tab-toonsmith` (default on).

### Chat agent

- ACP, ollama, echo, copilot, aider, claude — pluggable backends
  via `[[agents]]`.
- Routing: rules / embeddings / role-aware tiebreak.
- `@`-picker for ad-hoc context attachments; `~` system / process
  monitor popup.
- `!agent <utterance>` coding-agent loop: decompose → confirm →
  per-step generate → apply → test → review.
- Multi-hop retrieval (mines symbols from first hits, re-embeds,
  merges) — wired into the `!agent` paths.
- Resumable runs — checkpoints written between steps; `!resume`
  rebuilds from the last checkpoint after a restart.
- AST-based lints for Rust via `syn` (`rust/unwrap-call`,
  `rust/panic-macro`).
- Step-DAG analysis for parallelism-eligible groups (`!plan-deps`
  + plan-render annotations).

### Install

- `./scripts/install.sh` builds the release binary, installs to
  `~/.local/bin/kludge`, and seeds `~/.kludge/` with
  `config.toml` (preserved if already present) plus reference
  `agents.example/`, `routing.example/`, and `rules.example/`
  directories. Re-running is safe — live config is left alone.
- New `kludge --version` / `-V` prints the binary's release
  version.
