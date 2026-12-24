# Changelog

All notable changes to earwig will be documented here. Format adapted from
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); earwig follows
[semantic versioning](https://semver.org/spec/v2.0.0.html).

The JSON event stream and the export file carry their own version,
`schema` (currently 1). Within one schema version fields and event types
are only added; anything else bumps it and is called out here.

## [Unreleased]

## [0.12.1] - 2026-12-23

### Added

- **`earwig drive SCRIPT --out DIR`** (hidden; release checks only, refused without `KLUG_SCRATCH=1` and a scratch `EARWIG_STATE_DIR`): the real window driven by a script. Input goes into the window's own event queue (no synthetic OS input, no Accessibility or Screen Recording permission, the app not activated), widgets are found by their labels, pictures are the window's own frames, and on macOS AppKit is asked which view a real click on a tab would reach. Each step is PASS or FAIL in `DIR/drive.log`; the window closes and stops what it started. `scripts/drive-journey.sh` runs the owner's journey with it in scratch state: the pre-release check in `docs/TESTING.md`.

### Fixed

- **"well it says restart under earwig but never does".** A program started from the Run box (or `earwig run`, or a restart) through a launcher such as `uv run server.py` runs the real server as the launcher's child. The list showed that child by its own pid and a click on it opened a second tab, which said "earwig did not start this Python program" (its output goes to "pipe to earwig") and offered Restart under earwig; the restart stopped the launcher of the first tab (leaving it "ended") and started a new one whose child was again a stranger, round and round. Now a process in the tree a live session started (or one earwig's helpers report from) belongs to that session: the list marks it open, a click or `:attach PID` shows that session's tab ("pid N runs under shop (N), started here: its tab"), and no second tab opens. The "did not start" lines are decided from facts (in the tree, earwig's helpers in its environment), never from the pid differing from the launcher's; a process another earwig started with its helpers says which earwig and offers no restart.
- **The launched tab is about the server**, not the launcher: its title, Overview and the list carry the listening child's pid, after a restart too (a restarted tab was titled with the launcher's pid). Traffic, This call and `p` through a launcher work without a restart; This call names the server process that served the call.
- **A restart replaces the tab it was started from, in place**, and says so in the bottom row ("upstream (89993): restarted under earwig in this tab"), so with the bars hidden it is visible too. The bottom row now starts with the program the window shows: `shop (80333) · started here · Overview · 1/2`.
- A program that merely descends from an earwig (started from a terminal opened by one, or by `earwig drive`) is no longer told earwig "started it with earwig's agent": only earwig's helpers in its environment count (found by the first real-window run of the journey).
- **`npm run` and `npx` with the inspector on.** A program started here gets Node's inspector, so npm's own node listened (its inspector port) and the tab described npm instead of the server under it. A Node inspector's port no longer makes a process the app when another process of the program listens.
- The tab clicks reported after `xx` ("clicks on the tabs up top do not work", "can't change the tabs") were not reproduced: in the headless journey and in the real window (`earwig drive`, AppKit's hit test at each session tab after `xx`) clicks on session and view tabs and `J`/`K`/`gt`/`gT` work, with ended sessions present and after a restart. Every surface the window has (the restart dialog in each state, the enable-capture dialog, Settings, the help, the command line, text boxes, a row's details, `q`'s question) was opened and checked: each lets a tab click and the keys act, or is in front and closes with Esc. These checks stay in the journey.

## [0.12.0] - 2026-12-23

### Added

- **Run a command starts a project.** The run box has a folder beside the command: the project selected or open in the window, else the last one used, else the folder earwig was started in; typed (`~` works) or picked with ⏷ (recent folders, your running projects). The program starts there with what "Restart under earwig" gives one: its output read, earwig's interposer and Python agent loaded, and Node's inspector open, so `p` never needs a restart for it. A folder that does not exist is refused; nothing is created, and nothing is ever written into the project.
- **Each folder remembers its command.** The last five per folder (20 folders, forgotten after 90 days unused) are kept in `projects.json` in earwig's folder; picking a folder fills in its last command, so Enter runs it again. `:run COMMAND` in a session tab starts in that session's folder; `:run` alone shows its last command first, and Enter runs it.
- **`earwig open FOLDER`** opens the window with that folder in the run box, its last command filled in and the keyboard in it. Nothing starts until Enter.
- **The environment a terminal there would give.** Started from a terminal, earwig passes its own environment on; started from the Dock or Finder, it reads your login shell's once (`$SHELL -l -i`, at most 3 s, in the background) and lays it over its own, so `uv` and `node` are found. When the shell cannot be read, the program gets earwig's own and the session's first line says why. `EARWIG_LOGIN_SHELL` names another shell; empty turns the read off.
- **`NAME=value` in front** is set for that run and remembered with the command (`AWS_ENDPOINT_URL=http://127.0.0.1:5005 uv run server.py`). A key is a secret only by its name (TOKEN, SECRET, PASSWORD, `*_KEY`, …, the rule earwig redacts with): such a value is never shown, logged, put in a title or kept; the run box keeps the line without it and says "last time also OPENAI_API_KEY=…" so you type it again. A line whose arguments look like a secret (`--token=…`) is not kept at all.
- **This call has sub-tabs: Summary, Call path, Busiest functions, Flame graph, Memory & GC.** The call, its sentence and the profiling state stay on top; the sub-tab chosen stays for every call (`[` and `]` move between them, a click chooses one). Summary opens first: **Slowest in your code** (your functions by the time each holds itself and in the libraries it called, with file:line, share of the call, who called it and "mostly in boto3 (SSLContext.load_default_certs, ssl.py:534)" or "mostly waiting in the standard library (SocketIO.readinto)"; a click on a name shows it in Call path with the way to it open), then the steps, then the outbound calls. Each sub-tab is built only when shown.
- **Steps without configuration.** With `profile_step_labels` empty, an own function the call ran more than once with different values of an argument named `node_id`, `step`, `task`, `tool`, `stage` or `node` is a step labelled by that value (not `name`: it names a route or a flow) (`run_step(step="pack")` → `pack`), found from samples and timed exactly from the next call on (Python 3.12+). A function called once, or always with the same value, is not a step. Read only in your own code; the settings still override.
- **Your code without configuration.** Besides the project folder, the packages the project names as built from a folder count as yours: path, editable and workspace dependencies in `pyproject.toml` (`[tool.uv.sources]`, the uv workspace, Poetry `path`, `name @ file:`), `uv.lock` (`editable`, `path`, `directory`, `virtual` sources) and `package.json` (`file:`, `link:`, `workspace:`, `portal:`, the `workspaces` folders). Only those files are read, under 512 KB each, at most 200 names; `profile_own_packages` adds more.
- **`dd` removes the selected Traffic or AWS row, `dD` every row**, for good: their bodies and profile data are let go in the window and the session, a late update to a removed call does not bring it back, and an export has what is left. Clear still only hides (Show cleared brings rows back); its tooltip names both keys.
- **`:close`** closes the session's tab, as its ×, for when the tab strip is hidden.

### Changed

- The run box starts the typed line directly (split as a shell splits words), not through `/bin/sh -c`, which kept earwig's interposer out of what it started. A line with a pipe, `&&`, a redirection, `$VAR` or a pattern still goes through `/bin/sh -c`, and the session's first line says so.
- `earwig open PATH` on a path that does not exist exits 1 with a message and opens no window (it used to open one with an error line).
- `:run` completes as `run`, since the command may be left out.
- **The window starts with the title bar and tab strips hidden** (`hide_bars` now defaults to true; what `xx` shows). `xx` still shows them and is remembered; a `hide_bars` line you set is kept. The bottom row names the session and view, and `x +window` and `? keys` are there. With the bars hidden: `J`/`K` change session, `:close` closes one, `gt`/`gT` or `1`–`9` change view, `:export` writes the session, `:restart` restarts it, and `⌘,` / `?` open Settings and help. An existing `config.toml` keeps its old commented default line (`# hide_bars = false`); it is a comment, so it changes nothing.
- **Names.** The session's Profile tab is **Whole program**; the Profile pane of a Traffic row is **This call**, everywhere: the window, the help, the hints, `earwig keys` and the docs.
- **A call made while profiling was off** says so in one line with the button, then lists its outbound calls; what earwig sees of each runtime is on hover, not a wall of text. A process without samples in a profiled call says why in one sentence.
- **How to read the pane** is behind a small `?` beside the sub-tabs, closed at first and remembered, and says only what the shown sub-tab needs. `window.json` keeps `call_tab` and `call_help_open`; 0.11's `profile_guide_hidden` and `profile_open` are no longer read.
- **Whole program's memory tools** (Heap every, Poll heap, Snapshot, Check leaks, Allocation sites) are a group with one line on when to use them: memory growing, Poll heap and watch; then Check leaks; for where it was allocated, restart with `--malloc-stacks` and use Allocation sites. For a Python or Node program the group says it measures native memory (the runtime's allocations, not your objects) and starts folded.
- The three profile settings say they are optional overrides, in `config.toml` and in Settings.

### Fixed

- A value typed as `NAME=value` in front of a command no longer shows in the program's command line (Overview, `sh -c …`) or in the error line when it fails to start.
- A generator expression, comprehension or lambda is a line of the function holding it, not a function of its own: lists no longer lead with `spin.<locals>.<genexpr>`, and a step is "mostly in spin".
- A step whose first sample came a moment before its exact start shows once, not twice (once "timed from samples").
- **The first call after `p` in a program started from the Run box is profiled.** The Run box opens Node's inspector for every program, and the sampler waited up to 5 s for a Node port a Python program never prints, so the first window began about 5 s after `p`. It now waits only while the program has a node process (or no Python agent yet): the first window begins within a few hundred milliseconds.
- A route or flow handler is no longer a step: `name` is not one of the argument names that make steps by themselves (on a real app `run_flow(name="outer")`, called again by the inner `name="react-agent"`, led the steps and held the real nodes).
- A package the project builds from a folder counts as yours under the name it imports as (`node-agent-executor` installs `agent_executor`): the folder's `src/NAME/` or `NAME/` packages are listed, nothing in it read. A path to a built wheel or archive does not count.
- A step seen in a single sample reads one sampling interval, not "0µs (0%)", and no longer stands in "Took most" with nothing.
- Shares in the sentence and in "Took most" round the same way, and a step that ran reads "<1%", not "0%".
- earwig's own agent code (its garbage-collection callback, which runs on the app's thread) is no longer sampled as the app's (it showed in Busiest functions with a temp path).
- The call path's Where for a file outside the project reads from its package folder (`engine/__init__.py:8`); the whole path is on hover.

## [0.11.0] - 2026-12-21

### Added

- **A workflow's nodes are the steps, timed exactly.** With `profile_step_labels` set (`node_id`, say) on Python 3.12 or newer, each call that carries a label is timed at its start and its end, not from samples, and the Steps table is those calls in order, named by the label: when, time, share of the call, busy and waiting, the outbound calls it made, memory change, garbage collection, and whether it raised. The time before, between and after the steps has rows of its own, saying what ran there. The sentence at the top names the nodes. A timed call costs about 3 µs; functions that are not steps cost nothing. Python 3.11 and Node keep steps from samples, and the pane says so.
- **`profile_step_functions`** (`call_node.<locals>.run`): the functions whose calls are the steps, timed from the very first call. Without it earwig finds a labelled function from samples first, and its calls before that read "timed from samples".
- **Outbound calls are tied to the call that made them by thread.** A call the request's own thread wrote reads "made by this call"; one earwig cannot tell (asyncio, several requests on one thread) reads "matched by time". What an inner call into the app made is folded under it, not listed as the outer call's own. Flows gained `thread` and `peer_thread` (added fields).

### Changed

- The Profile pane is shorter: the explanations that repeated on every pane are in the guide, the help topic and tooltips. Order: the sentence, the axis, Steps, Outbound, then Call path, Busiest functions and Flame graph, closed under their headings until clicked (remembered). Other threads' call paths start folded.

### Fixed

- A call under a millisecond reads "<1ms", not "0µs".
- The Traffic table's Service column names the AWS service for calls to a local emulator too.
- The "back to" link's arrow no longer draws as a box.

## [0.10.0] - 2026-12-21

### Added

- **The Profile pane tells one call's story.** A sentence at the top says what the call did: its time, the steps that took most, its outbound calls, the process's memory change and garbage collection. Below it: the steps (your own functions under the handler) in the order they ran on the call's time axis, each with busy and waiting time and the outbound calls made inside it; the outbound calls themselves, on the same axis, each opening its own details (`go`, `gb` back); process memory and CPU around the call and each garbage collection during it; then the call path, who called whom, with frameworks folded (`e` opens every line, `f` shows framework frames); then the busiest functions and the flame graph as before. A three-line "how to read this" guide sits at the top (hide is remembered), and the help has a "read a profile" topic.
- **`profile_own_packages`**: installed packages to count as your code (`cfaas_engine, node_*`), also set by clicking "mine" on a folded line of the call path.
- **`profile_step_labels`**: locals that name a call (`node_id`), so a workflow's nodes show by name with their times. Strings and numbers only, cut at 80 characters; names that look like secrets are skipped.
- AWS calls are named in the outbound list from their signature, also against local emulators: "S3 GetObject", "DynamoDB PutItem", "Bedrock Converse".
- A call the app makes to itself shows as "into the app" in the caller's outbound list, and that call's pane says which call made it (matched by time and process).

### Fixed

- Python pool threads that share a name (FastAPI's AnyIO workers) are told apart, so two requests in flight are no longer merged into one thread's profile.

### Known limits

- Times come from samples every few milliseconds: a step shorter than that can be missed, and named calls are timed from their first to their last sample.
- Which incoming call caused an outbound one is matched by time and process; another call in flight can mix in.

## [0.9.1] - 2026-12-21

### Fixed

- earwig builds with Rust 1.97 and newer. It declared 1.100, which nothing in it needs, so a machine on Rust 1.99 could not install it. 1.97, 1.98 and 1.99.1 were built and linted on Linux; `rust-version` now says 1.97.

## [0.9.0] - 2026-12-21

### Added

- **`q` quits.** From the Traffic table `q` quits earwig, as closing the window does. An open row's details or Settings close first, and in a filter box, the `:` line or any other text field it types a q. When a program started here would stop with earwig, the first `q` says so and the second quits.
- **`p` profiles the next calls**, or stops: the same as the Profile pane's button and `:profile on|off`. Where a call's program cannot be profiled, `p` says why and what would make it work.
- **The Profile pane says why not, and offers the way.** For a program earwig attached to, the pane says earwig cannot add a profiler to a running process and offers "Restart under earwig"; for Node without its inspector, "Restart under earwig with Node's inspector" (`:restart inspect`, and a checkbox in the restart dialog). For a Node program earwig started without the inspector it gives the command.
- A call between two programs earwig started shows its **Caller** in the details. Flows gained `peer_pid` and `peer_process` (added fields).

### Fixed

- **One call is one row.** A request that packet capture decoded before the app accepted the connection stayed as a pending row ("…", 0 B out) beside the finished one. The in-process reading now takes over capture's row; when the request waited 50 ms or more for the app, the row says how long. A call between two programs earwig started showed three rows and shows one, the server's. A request through the tap is no longer captured a second time.
- A Node program earwig started is sampled within a second of turning profiling on; the first window used to start about 8 s late.
- A restart that opens Node's inspector keeps the program's own `NODE_OPTIONS`.

## [0.8.0] - 2026-12-20

### Added

- **One call's profile for Node.** With Node's inspector open (`--inspect`, or `earwig run --node-inspect`), a request's Profile pane has a Node block: the busy and waiting lane, the top JavaScript functions with `file:line`, and a flame graph, on the same axis as the Python blocks of a mixed app. V8 times samples on its own clock; earwig places them on its own by timing when each window starts and stops, and the block shows the error ("within ±1.2ms"). A window whose clock cannot be matched to within 10 ms keeps its totals and says why. "Profile the next calls" and `:profile on` drive every node with its inspector open, side by side with the Python agents. earwig still never opens a closed inspector; the block says how to. Profiles gained `untimed_reason` and timelines `clock_error_us` (added fields).

### Fixed

- earwig's own requests to a node's inspector (`/json/list`, the debugger WebSocket) no longer show as the app's traffic when the interposer runs in node.
- The proxy tests no longer fail now and then under load: they checked that a stopped proxy's port refused connections, and macOS can hand that port straight to another process. They now check that the proxy no longer answers and that this process no longer listens there.

## [0.7.0] - 2026-12-19

### Added

- **Linux** (X11; x86_64 and aarch64): the app list, connections, logs from files and from programs earwig starts, the Python agent, the HTTPS proxy and the shells' proxy, export and open, the keys, help and Settings, from `/proc` and libpcap. klug installs it there too (`./klug setup earwig`).
- **Packet capture on Linux** through a capture helper: `earwig install` (sudo, at a terminal) copies earwig to `/usr/local/lib/earwig/earwig-capture`, root-owned, 0750 to your group, with the one capability `cap_net_raw`. earwig starts it, it drops every capability once the interface is open, and streams packets over a pipe until earwig goes. It is its own file, so updates never ask again. Without it capture degrades to one plain line; as root earwig captures by itself. `earwig install --status --json` gained `facts.os` and `facts.helper_*` (added fields).
- Linux says plainly what is not there: native sampling, heap, leaks and allocation sites (macOS tools), the unified log, byte counts without capture (`nettop`) and the interposer read "not available on Linux".

### Changed

- The Settings key is `ctrl+,` on Linux (`⌘,` on macOS): the gear's tooltip, the help, the hint row and `earwig keys` say so.
- `earwig proxy ca --trust-instructions` on Linux gives no command: earwig never changes system trust, and Linux's store is the whole machine's.
- The runtime of a Linux program (Go, Rust) is read from its ELF sections, as from Mach-O ones on a Mac.

## [0.6.0] - 2026-12-19

### Added

- **A request's Profile pane**: what each process of the app was doing while the call was in flight, one block per process on the call's time axis. A Python process with earwig's agent (a program earwig started) shows the samples taken during the call: a lane of busy and waiting stretches, busy and waiting time, how much of the call sampling covered, its busiest functions and a flame graph. Every other process says in words what earwig can see for its runtime and what would make a per-call profile possible (Node.js: the inspector's samples have no time kept yet; Rust, Go, native: `sample` has totals only; Python without the agent: `:restart`). No number is shown that was not sampled. **Profile the next calls** in the pane, or `:profile on` / `:profile off`, samples window after window. `h` / `l` reach it after Timing.
- Profiles carry per-sample times (`ProfileSample::timelines`, schema 1, added fields): code locations only, never a value. Bounded at 16 MB per session and per window, oldest windows first (said once), and let go after a day unread; the windows' totals stay.

### Changed

- earwig's Python agent names each thread as it runs: a request's thread that ended before the window replied was `thread 6202667008`, and threads that reused its id were counted under the first one's name.

### Fixed

- **`earwig proxy off` followed at once by `earwig proxy on` no longer fails** with "another earwig process is starting the shared proxy", and `stop` no longer returns while its stop request is still on disk: the owner clears the request before it removes its state, and a new start waits up to 2 s for an owner that is stopping (`proxy::tests::a_stop_request_turns_off_whoever_runs_the_shared_proxy` failed about 1 run in 5 under load).

## [0.5.0] - 2026-12-19

### Added

- **A Traffic row's details as developer tools show a request**: panes Headers (General, the response's headers and trailers, the request's), Payload (query string and request body: a form as a table, JSON as a tree, `view source` for the text as sent), Preview (JSON as a foldable tree, HTML and text as text, an image named with its size), Response (the body as kept, its size, chunked, cut at the capture size) and Timing (waiting, download, total: only the times earwig has). `h` / `l` move between panes; `yr` copies the response body. A part earwig does not have says why (bodies let go by the memory budget, not decrypted, from an access log, no response yet). Credentials stay redacted in every pane and copy. The help has a new topic, "read a request".

### Fixed

- **A connection packet capture learns of before a poll names a loopback peer `localhost` at once**, as polling does; its first row had no host until the next poll (and `session::tests::attach_sees_connections_and_log_file` failed whenever capture was on).
- **Indenting a JSON body nested thousands deep no longer grows without bound**: indentation stops at 32 levels (16 KB of `[` was a quarter of a gigabyte of spaces).

## [0.4.0] - 2026-12-19

### Added

- **Settings and Help, at the right end of the top strip.** Two icon buttons, a gear (Settings, `⌘,`) and `?` (Help), each with a tooltip naming its key. There is no menu bar, in the window or native.
- **Keys, Ermine's way, with a one-row hint at the bottom.** `j/k` move a row, `gg/G` first / last, `ctrl+d/u` half a page, `Enter`/`o` open the row's details, `Esc` close them, `/` filter, `n/N` next / previous match, `yy` copy the row (an HTTP request as a curl command), `yu` copy its URL, `gt/gT` next / previous view, `1`-`9` a view, `J/K` next / previous session, `xx` hide / show the title bar and the tab strips (remembered), `⌘,` Settings, `?` help, `:` the command line. Keys never fire while a text box has the keyboard. `Esc` undoes one thing per press, the newest first (the details, the filter, the selection; Settings; the help's filter, then the help). The hint row shows the common keys and the prefixes (`g +go`, `y +copy`, `x +window`); after a prefix it shows what follows it; what does not fit goes to pages Tab turns. With the bars hidden it starts with the session and view.
- **The `:` command line**, with Tab completion: `:settings`, `:help`, `:run COMMAND`, `:attach PID|NAME`, `:restart`, `:restart decrypt`, `:proxy on|off`, `:export [FILE]`. The "earwig did not start this program" lines name the command beside their buttons (`or :restart`).
- **The help, laid out by task**: read a table, switch views, find an app, restart and capture, profile, window, and an About earwig page (the user guide, what earwig can see here, the version). It opens on where the keyboard is; typing filters it. `earwig keys` prints the same table (the window's keys, help and hint row are built from one list in `earwig-ui/src/keys.rs`); `earwig keys --json` keeps its shape (`schema` 1).
- **Settings, backed by `config.toml`** in earwig's folder (beside `window.json`): hide the bars, theme (system, dark, light), the Time column (clock or relative), project names (folder or package), secret redaction, the socket poll interval, the Profile tab's sample length, and whether the shell proxy comes back at start. Every option is in the file as a commented line with its default, written at the window's first start. A change in Settings (or `xx`, or the Names toggle) rewrites only that option's value; comments, spacing and order stay. A line earwig cannot read is ignored (that option keeps its default) and the window says which line, once; edits by hand are read within a few seconds. `earwig config [--json] [--template]` shows the file's path, the values in effect and the ignored lines.

### Changed

- **How projects are named moved from `window.json` to `config.toml`** (`project_names`); an existing `name_projects_by` is read once, when `config.toml` is first written. Whether the shell proxy was on stays in `window.json`; whether it comes back at start is the new `shell_proxy_at_start` (default `last`: as before).

## [0.3.2] - 2026-12-19

### Fixed

- **Memory stays bounded over days, and what nothing used for a day is let go.** A soak of two simulated busy days with no network now holds earwig's own allocations at a ceiling instead of growing. What changed:
  - **A hidden window no longer piles up events.** A window that is minimized, on another Space, or behind a locked screen still reads its sessions (they used to queue unread until it was shown). The window's listener list keeps only the newest scan.
  - **Traffic and log tables have a memory budget** of about 64 MB each on top of their row caps. The oldest rows lose their bodies first (a row's details say "bodies dropped"; headers, sizes and summaries stay), and then the oldest rows go.
  - **The shared proxy lets go of rows nobody has updated for a day** (`earwig proxy`, and the window's proxy-only sessions). Sessions on a process keep their rows, within the caps.
  - **Old heap snapshots keep only their totals.** The breakdown is kept for the first and the newest 20.
  - **Lost data is announced.** Each kind is said once as a notice in the session; a table's status line counts "older dropped".
  - **Other things that grew without limit are now bounded:**
    - rows waiting while a table is paused;
    - ids hidden by Clear;
    - process names seen over a long session;
    - per-connection request ids on keep-alive connections (tap, in-process);
    - flow ids remembered by `earwig stream`;
    - a log line with no newline (cut at 64 KiB with a marker);
    - a rotated log file, now read in 8 MiB turns instead of all at once;
    - log files tailed: a date-named log's old file is closed a day after the process lets go of it.
  - **More caches let go of entries after a day unused:** the tracker's and capture's DNS answers, the tap and in-process client addresses, and the proxy's refused hosts.
  - **Schema 1 gains `Flow.detail_dropped`**, written only when true. See [ARCHITECTURE.md#memory](docs/ARCHITECTURE.md#memory).

## [0.3.1] - 2026-12-19

### Fixed

- **`earwig` no longer holds up the terminal.** Typed in a terminal, `earwig` (and `earwig gui`, `earwig open FILE`) kept the terminal busy until the window closed, and closing the terminal took the window with it. It now launches like Ermine: earwig starts the window again in its own session, waits until the window is up and exits 0, so the prompt comes back at once (`earwig: the window runs on its own (pid N; log ...)`), and Ctrl-C or closing the terminal leaves the window open. What the window writes goes to `window.log` in earwig's folder (mode 0600), trimmed to its last 256 KiB once it passes 1 MiB, at each start and every 5 minutes. A window that cannot open still says why in the terminal, with its exit status. `--foreground` (`-f`, or `EARWIG_FOREGROUND=1`) keeps the old behaviour, as does a start with no terminal (scripts, launchers, tests); if the window cannot be started on its own, earwig says so in one line and opens it in the terminal. Only the window is affected: `stream`, `run`, `export`, `proxy` and the other commands run in the terminal as before.

## [0.3.0] - 2026-12-19

`./klug setup earwig` now sets earwig up completely by default: the shell
integration, so "HTTPS proxy for my shells" works in every new terminal,
and packet capture, because capture is what earwig is for.

### Changed

- **klug installs the shell integration and sets up packet capture.** After installing earwig, `./klug setup earwig` and every `./klug update` end with a phase that runs `earwig install --shell-only` (no sudo) and then the packet-capture script (`earwig install --dry-run`'s, through `sudo` in the terminal), each only when `earwig install --status` says it is not done yet: a later update asks no password and rewrites no rc file. Before sudo asks, klug says what changes under `/Library` and why a password is needed (the one-time `/dev/bpf*` access); there is no y/n question. Ctrl-C at the prompt skips it, and a cancelled or failed sudo leaves earwig installed in reduced mode with one line saying so; updates do not ask again after that (`./klug admin earwig` or `./klug setup earwig` does). Without a terminal (scripts, CI) and in klug's scratch rehearsals sudo never runs; one line names `./klug admin earwig`. `--no-admin` / `--no-shell` leave either out on a machine (`--admin` / `--shell` put them back). `./klug admin earwig [--dry-run|--undo]` is unchanged.
- **A new shell starts no process for earwig.** The shell integration block used to run `earwig shell-init zsh --default-on` at every shell start, so a hung earwig binary would have hung every new terminal. `earwig install --shell-only` now writes that code to `shell-init.zsh` / `shell-init.bash` in earwig's folder (mode 0600) and the block only sources it, with shell builtins: earwig is there, the file is a regular readable file (never a FIFO), and its first line is earwig's header; anything else loads nothing and shows nothing. `earwig install --status` reports a 0.2.0 block, or a file another earwig wrote, as not current; `earwig install --shell-only` replaces the block in place and rewrites the file (klug does it after every install). `earwig uninstall --shell-only` removes the file with the block and still leaves the rc file byte for byte as it was. What `--default-on` means is unchanged.

## [0.2.0] - 2026-12-19

Earwig joins klugutils as its eighth product: `./klug setup earwig`
installs it, `./klug update` keeps it current, and it is never installed
on a machine where it was not named. macOS only.

### Added

- **Installed by klug.** `scripts/install.sh [--upgrade|--uninstall]` builds `earwig` (`cargo build --locked --release -p earwig`), stages it as `~/.local/bin/earwig.new`, signs it, checks the staged build (`--version` names this version and `shell-init` prints its shell code), then swaps it in and keeps the previous one as `earwig.prev`; any failure leaves the installed earwig as it was. It runs no `sudo`, edits no shell file and makes no Keychain item. The binary is signed with `SIGN_IDENTITY` (klug passes `klugutils-codesign`), else that identity when it exists, else ad hoc; the interposer library is signed with the same identity when it is built (`EARWIG_SIGN_IDENTITY`, `crates/earwig-core/build.rs`). `KLUG_SCRATCH=1` refuses the real home and signs ad hoc.
- **`./klug admin earwig [--undo] [--dry-run]`**, in klugutils: shows the exact script `earwig install --dry-run` (or `uninstall --dry-run`) prints and, on a yes at a terminal, runs exactly that with `sudo`. The only step of earwig that needs an administrator; `klug update` never asks for it. `klug status` and `klug doctor` name the capture mode (on, off, login needed, older, partial).
- **`earwig keys [--json|--tsv] [query]`**: the window's keys and what you can type into, in the help layout every klugutils product shares (shared/klug-help). The window binds no shortcuts of its own; the rows are its Enter-to-open, Enter-to-run, ⌘/⇧-click selection, header sorting and flame-graph zoom.
- **The boot script carries its version** (`# earwig ChmodBPF version 2`). `earwig install --status` gains the fact `boot_script_current` and says when capture was set up by an older earwig whose script differs; `earwig install` replaces it.

### Changed

- **earwig's folder is `~/.klugutils/data/earwig`** (`$KLUG_HOME/data/earwig`), where every klugutils product keeps its files. The first 0.2 earwig that starts moves 0.1.0's `~/Library/Application Support/earwig` there, once: each entry is renamed, never copied and never over something already there, so the CA keeps its key, its modes and its certificate and a CA you trusted stays trusted. An entry the new folder already has stays in the old folder untouched and earwig says so once; `.moved-from-0.1` in the new folder lists what moved. `EARWIG_STATE_DIR` and `EARWIG_CA_DIR` still override it.
- **The shell integration block never breaks a shell.** It drops earwig's stderr and evaluates only an answer that starts with earwig's own header, so a broken or replaced binary is silent at shell start (as an uninstalled one already was). `earwig install --status` reports a 0.1.0 block as not current; `earwig install --shell-only` updates it.

### Fixed

- **A shared proxy running for weeks no longer serves expired certificates.** Leaf certificates (valid 30 days) were cached until the cache filled; a cached leaf is now made again after 7 days.

### Nothing held over a day

- The proxy's leaf certificates are let go after a day unused (the accept loop sweeps every 10 minutes, so an idle proxy holds none).
- The reverse-DNS cache of a session is bounded (8,192 names, 1,024 lookups queued) and lets a name go after a day unused.
- Helper folders of other builds (`helpers/<version>-<hash>`, one per build) are removed once unused for a day, when a program is next started with the helpers on.

## [0.1.0] - not released on its own

Everything below is the history before klugutils, reconstructed from the
commit log (2026-12-18 to 2026-12-19), newest work last. macOS only.

### Added

- **The SDK, the widgets and the app, as three crates.** `earwig-core` finds processes listening on local TCP ports, attaches to one or launches a command, and gives its connections and logs as an event stream and as sortable, filterable tables. It has no UI, no async runtime and no global state: each `Session` owns its threads and stops them when dropped. `earwig-ui` draws those types with egui 0.36 (a sortable table, the listener picker, a session's tabs). `earwig` is the eframe window and the CLI: `list`, `caps`, `stream`, `run`, each with `--json`. `earwig stream` prints one schema-versioned event per line.
- **Connections without privileges.** A process's sockets and its children's are polled with `nettop` (per-socket bytes in and out; libproc without bytes as the fallback) every 500 ms. Remote ends are named by reverse DNS and labelled as a service from the hostname, the port, or a snapshot of AWS's published IP ranges compiled into the binary.
- **Logs.** Log-like files the process has open are tailed, with rotation followed; the macOS unified log is followed when nothing else exists; a launched command's stdout and stderr are read. Lines are parsed as JSON, logfmt or text with a level word; indented lines continue the line before them.
- **Packet capture and `earwig install`.** Behind the `pcap` feature, a session captures on `lo0` and the default interface, attributes packets to the watched process, reassembles TCP, decodes plaintext HTTP/1.x, and names hosts from sniffed DNS answers and TLS SNI. This is "full mode"; without it earwig is in "reduced mode" and `earwig caps` says what is missing and how to fix it. Capture needs read access to `/dev/bpf*`: `earwig install` sets that up once through sudo (an `access_bpf` group, a boot script and a launchd job, as Wireshark's ChmodBPF does), with `--dry-run` to print the script and `--status` to report each piece. `earwig uninstall` undoes it. The Traffic tab replaces its placeholder.
- **Profiling and heap.** On request only: sampled per-function and per-module time, a call tree and a flame graph from macOS `sample`; heap totals, growth, live memory by type, leaks, and allocation call sites for a program started with `earwig run --malloc-stacks`. Node processes with their inspector open are profiled as JavaScript over the inspector protocol (`earwig run --node-inspect` opens it). Python attached to is sampled natively: py-spy needs root on macOS and earwig never runs sudo. `earwig profile <pid>` on the command line, the Profile tab in the window.
- **Export and reopen.** A session saves to one versioned JSON file (`earwig export`, `--export FILE`, the window's Export) and reopens as a recorded session (`earwig open`, "Open an exported session", `Session::load`).
- **HTTP/2 and gRPC.** Cleartext h2c from capture and HTTPS through the proxy: a hand-written HPACK, multiplexed streams, `Upgrade: h2c`, and joining a connection mid-stream without guessing header fields it cannot know. A stream with `content-type: application/grpc` is a gRPC call: service, method, status, message counts and sizes, and a schema-less protobuf view of the first messages.
- **An opt-in HTTPS-decrypting proxy.** Behind the `proxy` feature, `earwig run --proxy -- <cmd>` starts a forward proxy on 127.0.0.1 and gives only that command the proxy and CA variables. The proxy presents certificates signed by a local CA created on first use (key mode 0600), opens its own verified TLS connection to the real server, and decodes the plaintext. System trust is never changed and upstream certificates are always verified. Hosts that refuse the certificate are reported; `--proxy-passthrough HOST` tunnels them untouched. `earwig proxy ca` prints the CA's path, prints (does not run) trust instructions, and removes it.
- **Redaction by default.** Credentials in headers, query strings and body previews are shown as their scheme and length (`Bearer [redacted, 143 chars]`) in events, the window and exports, on every decode path. `--reveal-secrets` turns it off for a session.
- **A shared proxy for shells, as an install-once toggle.** `earwig proxy`, or the window's "HTTPS proxy for my shells" checkbox, runs one shared proxy per user and publishes its address in a validated state file (0600 in a 0700 directory). `earwig install` (or `earwig install --shell-only`, no sudo) adds one marked block to `${ZDOTDIR:-$HOME}/.zshrc` (and `~/.bashrc` when it exists) that runs `earwig shell-init zsh --default-on`. At each prompt a hooked shell reads the state file with builtins, sets the proxy and CA variables and `EARWIG_PROXY_ACTIVE=1` while the proxy is up, and restores your own values exactly when it stops. The shell never evaluates the state file. `earwig-proxy on|off|status` stays as a per-shell override. Proxied flows name the client process. See the next entries for the toggle and the installer.
- **The Overview tab and `earwig info`.** What a process is, read without privileges and without touching it: command line, folder, parent, where stdin, stdout and stderr go; CPU and memory with two minutes of history; listening ports and busiest remotes; runtime, frameworks, project and git state; environment variable names (values on request, secrets redacted, never in events or exports).
- **Restart under earwig.** When an app prints to its terminal, which macOS lets no other program read, the Logs tab says so and offers to restart it under earwig with the same command, folder and environment so its output is captured. It shows the plan and asks first, restarts the whole wrapper chain (`uv run`, `npm run`, a reloader), and refuses shells, multiplexers, other users' and system processes. `earwig restart <pid>` with `--dry-run` and `--yes`.
- **Requests in reduced mode.** Without packet capture, the Traffic tab shows rows read from the app's access log (uvicorn, hypercorn, gunicorn, common and combined log format, werkzeug, morgan, tower_http, actix): method, path, status. A request tap (`--tap [PORT]`, "Tap incoming requests") listens on 127.0.0.1, relays to the app's port and decodes every request sent to it in full, with no privileges. "Enable full capture" runs the install script through macOS's own administrator prompt.
- **A left panel built around apps, not processes.** Listeners carry a project, runtime, label and category, and are grouped: your projects first as cards with port chips, then developer tools, apps and system, folded with counts. Identical processes fold into one row, command lines move to a hover, one click opens or focuses a session. Run a command, open an export and the shell proxy fold into a tools area at the bottom. Folding is remembered. The list and the Overview share one project and runtime detection, so they always agree, and the list marks open sessions in the colour of the tab's dot.
- **AWS call tracking.** Each decoded flow to AWS gets a reading: service, operation, region, the resources it names, request id, error code and message, throttling, the SDK's retry attempt, and per-service detail (DynamoDB expressions with names and values filled in, consumed capacity and counts; Bedrock model, tokens and stop reason). JSON, Query, REST-JSON and REST-XML protocols; local emulators are recognised by their SigV4 signature. The window gains an AWS tab with a per-operation summary; `earwig aws FILE` prints the same for an export. `Flow::aws` is optional and additive; the schema stays 1.
- **AWS event-stream bodies.** `application/vnd.amazon.eventstream` bodies (Bedrock's streaming calls, Lambda response streams) are decoded into one line per event. Body previews keep 16 KiB, and the Traffic search reads the first 4 KiB of each body.
- **`--tap-to PORT`**, for a process that listens on several ports (podman's `gvproxy`): which app port the tap relays to.
- **Requests, logs and Python code for apps started under earwig, with no sudo.** A plain local API server showed nothing useful when attached in reduced mode. A program earwig starts or restarts now gets two helpers through its environment. An interposer (a C library loaded with `DYLD_INSERT_LIBRARIES`, built by `build.rs` and embedded) copies the program's socket I/O to earwig, which decodes it into ordinary flows on the app's real port, marked `in_process`. earwig reads the program's code signature to predict when macOS will ignore the library and says so. A standard-library Python agent, loaded by a `sitecustomize`, gives function-level profiles and `tracemalloc` heap sites, with each function marked as your code, a library or the standard library. `--no-in-process` on `run` and `restart` turns them off; `SessionOptions::in_process` is off unless the embedder sets `InProcessOptions::ON` (see Changed). New within schema 1: the `in_process` event, `Flow::in_process`, `FunctionTime::origin`, `HeapSnapshot::python`, `ProfileSource::PythonAgent`. Cargo feature `interpose` builds the interposer with the system `clang`: on in the `earwig` crate, off by default in `earwig-core` (see Changed).
- **`earwig proxy on`, `off` and `status`.** The toggle without the window. `on` starts `earwig proxy --background` detached, logging to `shared-proxy.log` (0600) in the state directory, waits up to 20 s and says whether the shell integration is installed. `off` stops whichever process runs the shared proxy, the window's or the background one, by writing a stop request file (`shared-proxy.stop`) that the running proxy checks every 200 ms; nothing is signalled, except a SIGTERM fallback for a verified `earwig proxy` command that did not answer within 5 s. `status` exits 1 when off and reports whether the shell integration is installed. `earwig proxy --status` and `--stop` are the same as `status` and `off`. SDK: `proxy::shared::{STOP_FILE, request_stop, stop, StopOutcome}`; `Session::shared_proxy` honours stop requests.
- **Shell integration in `earwig install` and `earwig uninstall`.** `earwig install` adds the shell block first (no sudo), then does the privileged packet-capture step. `--shell-only` does only the shell step, non-interactively, for installer scripts; `--shell zsh|bash` (repeatable) chooses shells (zsh always, bash only if `~/.bashrc` exists); `--dry-run` prints each file and the exact block; `--status` lists where it is installed (`--status --json` has a `shell` key); `--user` conflicts with `--shell-only`. `earwig uninstall` removes the block first; `--shell-only` removes only it. The block is idempotent, written atomically with the file's mode kept, follows a symlinked rc file to its target, refuses broken markers and dangling links, and is removed byte-exactly. SDK: `earwig_core::proxy::rc`.
- **The window's shell panel says what is true.** Off, on and followed, on but not installed (orange, with **Install shell integration**), **Remove**, run by another process (unticking asks it to stop), and a collapsed Details. The window remembers the toggle (`shell_proxy` in `window.json`), turns it back on at start if nothing else runs a proxy, and stops its proxy when it quits.
- **Project names: Folder or Package.** A **Names: Folder | Package** toggle in the left panel names projects by their folder or by the name their manifest gives (`package.json`, `pyproject.toml`, `Cargo.toml` `[package]`, `go.mod`; for a virtual Cargo workspace, the member that builds the running binary). The list, tab titles and Overview heading follow, the filter matches both, and the choice is remembered (`name_projects_by` in `window.json`). The Overview's Code section shows the other name as a second row. `earwig list --json` apps carry `project` and `package`; `earwig info --json` `code.project` carries `name` and `package`. SDK: `ProjectNaming`, `AppInfo::package`, `AppInfo::display_title`, `ProjectInfo::display_name` / `other_name`, `overview::manifest_name` / `manifest_name_for`.
- **A launched session is named after the app.** With `earwig run -- uv run server.py`, `npm start` or `sh -c`, the Overview, tab title and summary line describe the process in the launched tree that listens, not the launcher. The first overview waits up to 6 s for a listener; the CLI prints the line once per app pid.
- **`Session::signal_launched`.** Passes a signal to the launched program and remembers its descendants; `Session::stop` then SIGTERMs the ones still alive and SIGKILLs after 2 s. `earwig run` uses it.
- **One line of guidance where something is missing.** Traffic, Logs, Profile and the Overview say why a view is empty and offer the fix, usually Restart under earwig.
- **A Summary column in Traffic.** `Flow::body_summary` (new, serde default, filled for every flow including older exports) reads the redacted request body: a JSON-RPC or MCP method, a GraphQL operation, an `action`/`type`/`operation`/`name` key, a model call or prompt-like text, or the first fields; gRPC shows the method. It never shows credential-like keys or values. The column sits after Request, is searchable, filterable and sortable, and is hidden until a row has one. SDK: the `summary` module, `FlowColumn::Summary`.
- **Narrow tables.** Columns have priorities and low-priority ones hide to fit; a "Columns (N hidden)" menu turns them back on. At 900 px Traffic keeps Time, Request, Summary and Status. SDK: `TableView::with_priorities`, `with_min_widths`, `with_hover`. A Status cell shows the full AWS error or gRPC status on hover.
- **A tap port picker.** "Tap incoming requests" on an app that listens on several ports asks which port to relay to (`--tap-to PORT` on the command line).
- **Tests for signals and the shell integration.** `cli_signals.rs` runs `run`, `stream`, `export` and `export --tap` under SIGTERM and SIGINT, and `run` as a background job. `shell_integration.rs` drives a real `zsh -i` under a temporary HOME, ZDOTDIR and state directory: install twice gives one block, `proxy on` sets the variables at the next prompt, `off` restores them exactly, a stale state file sets nothing, uninstall is byte-identical, a symlinked `.zshrc` stays a link. `launched_app.rs` checks that a launcher's overview names the listening child. Outbound plain-HTTP calls of a launched app (`urllib`, asyncio and `httpx` style) show as in-process `->` rows, now with a test. Unit tests use `$TMPDIR/earwig-unit-tests-<pid>` as the data directory; no test writes to the real data directory or your dotfiles.
- **A screenshot tour.** `cargo test -p earwig --test ui_tour` and `--test ux_tour` drive the real app shell headlessly with scripted clicks and typing, assert the results, and write a PNG of every screen to `target/ui-tour/` and `target/ux-tour/` in both themes.

### Changed

- **In-process helpers are off by default in the SDK.** `InProcessOptions::default()` is `InProcessOptions::OFF` (nothing loaded, nothing written); `InProcessOptions::ON` turns both on. `earwig run`, `restart`, the window's "Run a command" and the restart options use `ON`; `--no-in-process` gives `OFF`.
- **Cargo feature `interpose` is off by default in `earwig-core`**, so embedders need no clang, and on in the `earwig` crate (`default = ["pcap", "proxy", "interpose"]`). Without clang, `build.rs` warns and builds without the interposer, and `earwig caps` says "this build has no interposer: no clang was found when it was built". `EARWIG_CLANG` overrides clang and is checked again when it changes.
- **Recorded sessions have no Pause or Follow** (Clear stays). Selecting a row turns Follow off so the row stays visible above the details pane; deselecting turns it back on. A table's vertical scrollbar stays at the visible right edge when it scrolls sideways. A shell-proxy session shows only Traffic, plus AWS once there is an AWS call.
- **Framework hints in a Cargo workspace** come from the member that builds the binary, matching `dep = { workspace = true }` and `dep.workspace = true`.
- **HTTP/1 obsolete line folding** in headers is unfolded to one space, in requests and responses.
- **Flows come from capture, proxy, tap, in-process and access logs**; the README's reference for `--proxy` (only `run` and `restart`), `--poll-ms` (at least 100), event types and export objects was corrected, and the redaction limits are stated in full (log lines, command lines, access-log paths, first bytes of undecoded flows, gRPC message fields).
- Public `Error`, `Event` and `Feature` enums are `#[non_exhaustive]`, so additions do not break consumers.
- SigV4 `Authorization` values keep their credential scope and signed header names when redacted, and lose only the key id and signature. Session keys are matched exactly (`session`, `sessionId`, `sid`), so keys that merely contain the word are no longer redacted.
- Trailing `key=value` pairs on a text log line (tracing's `prompt done agent=a ms=9647`) become the record's fields. Cargo's own status lines (`Compiling`, `Finished`, `Running`) keep their own level instead of continuing the line before them.
- Stopping a session kills the launched program's whole process tree, not only the program.
- Heap polls of a Python program earwig started use the agent and no longer pause the app with `/usr/bin/heap`.
- Method, status, level and tab-state colours come from one theme palette that reads on both egui themes.

### Fixed

- **`earwig run` started as a background job now ends on SIGINT.** A script's background job ignores SIGINT and the setting survives `exec`; launched programs now start with the default SIGINT and SIGQUIT handling.
- **A shell child's grandchildren no longer outlive a passed-on signal** (see `Session::signal_launched`).
- **A race in the in-process agent's change reports** let a stale list arrive last; reports now go one at a time.
- **`run`, `stream` and `export` stop cleanly on a signal.** SIGINT, SIGTERM and SIGHUP now end the session in order and the export file is still written. `earwig run` passes SIGTERM and SIGHUP on to the command and waits up to 10 s for it.
- **`earwig export --tap` starts the tap**, as `stream --tap` does.
- **Sorting a table that was following new rows** now scrolls to the top, so the sorted order is visible.
- **Layout problems found by the screenshot tour.** Tables scroll sideways and fit their columns to the window; the details pane stays inside it; glyphs missing from egui's default fonts are replaced (a test now checks every character the window draws); empty tables say why they are empty; recorded sessions are labelled as such; Clear is reversible; listener selection is per row.
- **Rust panic lines** (`thread 'main' panicked at ...`) are parsed as errors.

### Security

- The shell integration is the one place earwig edits a dotfile: a marked block in the zsh (and bash) rc file, written atomically with the mode kept, removed byte-exactly, never with sudo. The stop request file and the background proxy's log are 0600 in the 0700 state directory. The shell hook reads the state file as data and never evaluates it. Details in `docs/security.md`.
- The trust model is documented in `docs/security.md`: what earwig reads, the one privileged step and how to undo it, the local CA, the proxy's scope, redaction and its limits, and what an export can contain.
