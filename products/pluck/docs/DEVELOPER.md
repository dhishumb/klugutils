# Pluck — Developer Guide

Architecture, module map, build instructions, and the platform gotchas that
bit us on the way here. (Pluck was called Hoarder until 3.0.0; the old
names survive only in `brand::legacy` and `migrate.rs`.)

## Architecture at a glance

One binary, three roles, picked by subcommand (`cli::parse`):

```
                 launchd  (gui/<uid>, label com.dhishumb.pluck, KeepAlive,
                    │      ~/Library/LaunchAgents/com.dhishumb.pluck.plist)
                    │ runs, and restarts within 5 s of any exit
                    ▼
┌───────────────────────────────────────────────────────────┐
│ pluck daemon                     (no tray, no Dock icon)  │
│  log::install → migrate::run → config → store → notes → ipc│
│  ├─ clipboard watcher thread: files → text → image        │
│  │    → store::push (dedupe, evict, atomic save)          │
│  ├─ ipc server thread ── store::* directly; Show via       │
│  │    main::dispatch_external; Reload → reload_config      │
│  ├─ hotkey listener thread → main::dispatch               │
│  └─ main thread: winit/eframe, one hidden viewport        │
│       "Pluck panel" (AXFloatingWindow, floating level),   │
│       app::PluckApp draws it when shown                   │
└───────────────────────────▲───────────────────────────────┘
                            │ ~/.pluck/pluck.sock (0600)
                            │ newline-delimited JSON, one
                            │ Request → one Response per connection
              ┌─────────────┴──────────────┐
              ▼                            ▼
   pluck copy|paste|ls|rm|pin|     pluck settings  (settings_app.rs:
   clear|show|status|daemon …      own eframe process, Regular policy,
   (cli.rs, exits after one        Dock icon; edits config.json, then
   request; daemon … also          sends Reload; Daemon section polls
   drives launchctl)               Status and drives launchctl)
```

Data, all under `~/.pluck/` (`$PLUCK_HOME`), dir 0700, files 0600
(`umask 077` from the first line of `main`, `paths::tighten` at daemon
start). The data key is not a file: it is the login-keychain item
`dev.dhishumb.pluck` / `db-key` (`db-key-<12 hex>` for any other data
dir; `crypto::resolve`). `docs/security.md` has the egress inventory.

```
~/.pluck/
├─ config.json     plaintext settings
├─ items.json      XChaCha20-Poly1305: every item, newest first, pinned flagged
├─ blobs/<id>.png  XChaCha20-Poly1305: image bytes
├─ secrets.json    XChaCha20-Poly1305: secret labels / slots (values in the
│                  Keychain, service "Pluck"; a migrated ref names its old service)
├─ notes.json      XChaCha20-Poly1305: the notes (3.5.0); never touched by the
│                  history cap, persist-off or `pluck clear`
├─ db-key.age      the data key sealed to the recovery recipient (3.17.0; age)
├─ db-key.age.recipient  the recipient it was sealed to
├─ pluck.sock      the CLI socket, mode 0600
├─ pluck.lock      single-instance lock;  settings.lock: one Settings window
├─ pluck.log       the daemon's stderr: appended, timestamped, kept 1 h (errors 24 h)
└─ launchd.log     launchd's stderr for the job (output before log::install)
```

The window is hidden almost all the time, and eframe only runs a frame
when something asks for one. The hotkey listener thread (blocking on the
`global-hotkey` receiver) and the socket server go through
`main::dispatch`, which pushes an `Event` on an mpsc channel and calls
`Context::request_repaint()`; `PluckApp::ui` drains the channel at the
top of the frame and shows/hides the viewport with `ViewportCommand`s.
While visible it asks for a repaint every 250 ms to pick up clipboard
and config changes. There is no tray icon: the panel opens with the
hotkey or `pluck show`. Settings is a separate process, `pluck
settings`: opening Pluck.app, `Ctrl+,` in the panel and the
`ShowSettings` request all start it.

### The name lives in `brand.rs`

`src/brand.rs` holds every form of the product name: `APP_NAME`
(`Pluck`), `CLI` (`pluck`), `BUNDLE_ID` and `AGENT_LABEL`
(`com.dhishumb.pluck`), `KEYCHAIN_SERVICE`, `DATA_DIR` (`.pluck`),
`HOME_ENV` / `ISOLATED_ENV` (`PLUCK_HOME` / `PLUCK_ISOLATED`),
`PANEL_TITLE` / `SETTINGS_TITLE`, the app ids, the socket / lock / log
file names and `LOG_PREFIX`. Log lines go through the `say!` macro
(`eprintln!` with the `pluck: ` prefix), declared there with
`#[macro_use]` so every module has it. `cli_name!()` expands to the
literal for the few `concat!` constants. `brand::legacy` has the
pre-3.0 names (`Hoarder`, `.hoarder`, `com.dhishumb.hoarder`); only
`migrate.rs`, the lazy keychain move and the "old agent still loaded"
warning read them. The scripts repeat the names in variables at their
top. `grep -rni hoarder src/ build.rs tests/` should hit only
`brand::legacy` and `migrate.rs`.

### Migration from Hoarder (`migrate.rs`)

`migrate::run` runs in the daemon right after `log::install` and the
store key (`crypto::init(Owner)`, 3.17.0), before `config::init` and the
store. It writes everything under that key (it gets it as an argument;
without one, no Keychain, it does nothing). It acts only when
`~/.pluck/items.json` is missing, `~/.hoarder` exists and has no
`MIGRATED-TO-PLUCK` marker, and never with `$PLUCK_HOME` set. It
re-encrypts every file with the new dir's key (tests without a given
key still copy `.key`), converts `permanent.json` + `history.json` (or takes a
2.7+ `items.json`) into `items.json`, copies `blobs/`, copies
`secrets.json` with each ref's `service` set to `Hoarder`, and passes
`config.json` through `config::parse` (dropped keys removed). The old
`autostart_path` names the old binary and would make `sync_on_startup`
point the new agent at it, so `autostart` / `autostart_path` come from
a `~/.pluck/config.json` that already exists (`pluck daemon install`
writes one before the agent's first start) or the path is cleared. The
marker is written last; a failure before it retries on the next start.
The keychain is never touched at startup: `store::fetch_secret` reads a
ref from its `service`, and on the first success saves the value under
`Pluck`, deletes the old entry and clears the field (pure core:
`settle_secret_move`, unit-tested). A failed save keeps reading the old
entry.

### Role selection (a bare `pluck`)

`cli::role` (pure; `cli::Launch::detect` gathers its inputs, and only
for a bare invocation) decides what `pluck` with no command does:

1. `__CFBundleIdentifier == cli::BUNDLE_ID` (`com.dhishumb.pluck`;
   LaunchServices sets it to the launched app's id, while a shell
   inherits its *terminal's* id) or a `-psn_…` argument → **Settings**
   (Finder, Spotlight, Dock);
2. stdin is a FIFO or a regular file → **copy** it (`echo hi | pluck`);
3. the daemon socket exists → **show** the panel; if `show` then finds
   nobody (a stale socket after `kill -9`), `main` runs the daemon;
4. otherwise → run the **daemon**, so a bare `pluck` works on a fresh
   machine.

The LaunchAgent always passes `daemon` explicitly. Processes we spawn
(`launchagent::spawn_detached`: Settings from the daemon, a daemon from
Settings) drop `__CFBundleIdentifier` and `XPC_SERVICE_NAME` and get
their own process group, so they pick their role from their arguments,
never believe they are the agent's job, and survive launchd stopping
the job (which signals its process group).

### `PLUCK_HOME`: scratch daemons

Anything that is not the user's real install runs with `PLUCK_HOME`
pointing at a scratch directory (keep it short: a Unix socket path is
at most 103 bytes, gotcha 13), and usually `PLUCK_ISOLATED=1`:

- data, socket, lock and log all follow `PLUCK_HOME`; nothing reads or
  writes `~/.pluck`;
- `migrate` never runs, so a scratch daemon is never seeded from
  `~/.hoarder`, and the old-agent warning is skipped;
- the LaunchAgent label becomes `com.dhishumb.pluck.scratch-<8 hex of
  FNV-1a(PLUCK_HOME)>` (`launchagent::label_for`, stable across builds),
  its plist sits next to the real one under that name and carries
  `EnvironmentVariables` `PLUCK_HOME` (and `PLUCK_ISOLATED` when set),
  so `pluck daemon install|start|stop|restart|uninstall` and Settings →
  Launch at login can be tested without touching the real agent; a
  scratch daemon never installs or loads an agent on its own
  (`sync_on_startup` is skipped). Always `pluck daemon uninstall` a
  scratch agent when done;
- `PLUCK_ISOLATED=1` adds: no clipboard watcher, no system-clipboard
  writes, no global hotkeys, and the Accessibility state is only
  checked, never prompted (a launchd-run scratch binary is not trusted
  and the system dialog would land in front of the user).

## Module map (`src/`)

| File             | Responsibility                                                                                |
| ---------------- | --------------------------------------------------------------------------------------------- |
| `brand.rs`       | Every form of the name (see above), `brand::legacy`, the `say!` log macro                     |
| `main.rs`        | Entry: `cli::parse`, then the daemon (`run_daemon`: instance lock, log, `migrate::run`, eframe launch, `Event`), the Settings window, or a client command; `Hotkeys` (one manager for the run, `apply` unregisters everything and registers a config's shortcuts, id → event table read by the listener thread), `reload_hotkeys`; `reload_config` (IPC `Reload`: re-read config.json, log the changed fields, re-register hotkeys if they changed, apply a lower history size, honour persist-off); `open_settings`; `dispatch_external` for the socket server |
| `migrate.rs`     | One-shot `~/.hoarder` → `~/.pluck` (see above): `migrate_dir` (testable on any two dirs), `legacy_items` (`permanent`+`history` or a 2.7+ `items.json`), the marker |
| `cli.rs`         | Hand-rolled argument parsing (`parse`, pure), role selection for a bare `pluck` (`role`, `Launch`, `BUNDLE_ID`), the usage table (`usage()`, built from `brand`), and the client side of `copy/paste/ls/rm/pin/clear/show/note/import-curl/status/daemon …`; `agent_summary` / `restarts_summary` for `status` and Settings |
| `ipc.rs`         | `Request`/`Response`/`WireItem`/`WireKind` (serde, base64 image bytes), the daemon's socket server thread and `request()` / `request_timeout(req, Option<Duration>)` for clients; `Menu` waits for the pick with no timeout; `request_cap` (the request-size limit, also checked by `pluck menu`); Windows stubs return "unsupported" |
| `app.rs`         | `PluckApp`: the centred panel (38 pt header, 30 pt rows, 20 pt footer), show/hide, resize-to-content, keyboard handling, paste flow; `View` (`Root`, `In { source, section, from_root, trail }` or `Note { id, from }`, the note editor, or `ImportCurl`, the Import curl form of 3.11.0 with `FormUi` its focus and `form_back` where Esc goes, `FORM_ROWS` high), `Trail` (a tree source's path and each level's selection), `OpenDetail` (the detail view), `NoteEdit` (the editor's buffers, focus, autosave clock), `Row` (`Item`, `Secret`, `Line`, `Source`, `Node`), tree navigation (`descend`, `ascend`, `track_query`, `drive_trees`), the breadcrumb (`fit_crumbs`), the root's rows and search (`root_rows`, `root_action`, `root_prefix`), the search hint (`hint_text`), `Action` execution; `rows_on_show(panel_rows, event)` for the native show path |
| `app/editor.rs` | (3.19.0) The note editor's editing keys over `editing.rs`: `Editing` (find bar, selection, `goto`, the held events, the keys sheet, `mono`), `ed_key` (one editing key per frame, at the front of the input; the rest held for the next frame), `lead_key` (an exact Ctrl/Cmd chord), find and replace, `draw_note_body` (a layouter that lights matches; wrap on or off), the footer's `note_place`, `note_open_outside` / `open_outside` (a Ply pane where Open Kludge went last, else TextEdit; `outside::watch`) |
| `app/frames.rs` | (3.31.3) Smooth frames: `OneRun` (a blocking job on a worker thread, one at a time; `start` with a wake, `take` the result once; what `drive_lists` runs `ps` and Tatami's listing through), `FrameClock` (`frame_ui`'s phases), `SlowFrames` (the `slow frame N ms: …` line for a frame of 50 ms or more, at most one a second) |
| `app/rows.rs` | (3.32.0) Big lists: `Rows` (an `Arc<Vec<Row>>` with a serial, derefs to `[Row]`), `RowsKey` (view, mode, query, the source's `rows_gen` stamp; `same_level`), `RowsCache` (`last` and the unfiltered `base`, `get`, `shown`, `put`, `built` for tests), `Want` (a big level's text waiting for its worker), `key_sample` (the key column over the 64 longest keys, `KEY_SAMPLE`), `grouped` (70,000), `BIG_LEVEL` (5,000), `FILTER_PAUSE` (60 ms) |
| `app/jsonui.rs` | (3.19.0) A Kludge or HTTP detail's JSON, browsed, over `sources/http/jsonview.rs` (the pure part: `Doc::from_spans` finds `json::pretty`-format blocks in any detail's spans, `Folds`, `find`, `path`, `value` and `block_text` always masked, `folded_tail`): `sync_json` (rebuilt only when the body's fingerprint changes; a non-JSON body cached as such), `json_keys` (cursor, folds, find, `Ctrl+y` value, `Ctrl+p` path, `Ctrl+Shift+e`), `draw_json` (`show_rows`, a painted marker per object and array, `line_job`). 3.20.0: code too, over `Doc::code` (blocks folded by indentation, `lines_of`, `Folds::go`): `code_doc` (coloured once per body by `sources/kludge/code.rs`), a line-number gutter, the hit's line lit and centred, Shift with a move selects lines (`anchor`), `Ctrl+y` the lines, `Ctrl+p` `repo/path:line`, `Ctrl+c` the code, `code_to_kludge` (`Ctrl+Shift+e` at the cursor's line, the place picker), `step_hit` (`Alt+Down`/`Alt+Up`: the list's next or previous code hit). 3.21.0: any source's detail (`print`: the fingerprint, with `revealed`; no document for a hidden secret span that runs over lines), a text body that is JSON as a whole formatted once its fingerprint changes (`spans_of`, `http::json_text`), `json_to_kludge` from another source through Kludge's top (`View::open`, then the picker) |
| `app/preview.rs` | (3.21.0) A code hit's preview beside the list: `PreviewState` (the hit under the cursor, its `Arc<code::Preview>`, rebuilt only when the hit or `has_lines` changes; `since`/`asked`: one `kg show` through `open_detail` after `REST` on a hit that `wants_lines`), `sync_preview`, `preview_rows` (narrow: the list's rows plus `PREVIEW_ROWS`; from `WIDE` points: at least `PREVIEW_ROWS`), `preview_split`, `draw_preview` (header, numbered coloured lines, the symbol's lines lit, `… N more lines`), `char_width` (a row's room in characters), `code_title` (the code view's header) |
| `app/repos.rs` | (3.29.0) Repos in the panel: `repos_op` (Browser's `Browse … in Repos` row: the field's link), `open_repos_at` (enter Repos, descend to a target), `repos_chords` (`Ctrl+s` save, `Ctrl+c` copy, `Ctrl+p` link, `Ctrl+Backspace` forget a recent row; `Ctrl+g` on a Browser pull request row), `drive_repos` (a link's levels via `take_jump`, the save form via `take_form`), `handle_repo_save_keys` and `close_repo_save` (`Mode::RepoSave`: the search field is the destination; `repo_typed` holds what it held); unreleased: `Op::Fetch` (`fetch_op`), `/word` on the list (`repos_list_search`, `repos_list_descend`, `repos_search_from_list`, `repos_back_to_list`; decision 55) |
| `app/folders.rs` | (unreleased) Folders in the panel: `folders_op` (`Action::Folders`: hands the `Op` to the source, then does its `Outcome`: a footer line, the run view, `Mode::GitText`, the browser; `Op::GoTo`/`Op::Kludge` set `handoff`), `folders_chords` (`Ctrl+g` its tab, `Ctrl+Shift+e` Kludge, `Ctrl+c` copy the path; in a repository `Ctrl+Enter` commit, `Ctrl+a`/`Ctrl+u` stage/unstage all, `Ctrl+o` the last run; Branches `Ctrl+n`; Stashes `Ctrl+Enter` pop, `Ctrl+Backspace` drop), `folders_detail_keys` (a run view's `Ctrl+k` stop, `Ctrl+Enter` the pull request it made), `handle_git_text_keys`/`end_git_text` (`Mode::GitText`: the search field is a commit message, a branch name, a stash message, a pull request's title and text; Enter is `FoldersSource::text_enter`, Esc gives the field back what it held) |
| `app/textsearch.rs` | (3.41.0) A Google search as text in the panel: `open_text_results` (`Op::Results`: Browser's results level, the words in the field), `drive_text_results` (a search row's search without results: `take_fallback`, the page opened by `Op::Fallback`), `text_results_chords` (`Ctrl+c` copies the AI Overview). The source's side is `sources/browser/text.rs`: `State`, `Hit`/`Cited`/`Answer`, `parse_results`/`parse_summary` (Ermine 3.9's RPC `search.results` and `search.summary` through `ermine-cli call`), `run` (the worker: results, then the overview), `begin_text`/`drive_text` (Repos' rule: after `PAUSE`, one at a time, a newer text cancels), `text_rows`/`answer_rows` (3.44.0: the answer blocks' rows, the overview's row and its sources, the results), `text_op`/`text_keys`/`answer_detail`, `text_ready` (config `browser_search`, a Google engine, Ermine running and not without `search-results`). 3.44.0: `Block`/`Body` and `parse_answers` (Ermine 3.11's `answers`, read defensively; sent as `Done::Answers` before the results and again with the summary), `impl Hits for BrowserSource` (`text_preview`: the pane's content for a row, laid out for the pane's width; `by_width`, `stamp`), and `sources/browser/pane.rs` (display-width layout: `table` with `fit_columns`, `prose`, `list`, `facts`, `cut`, `wrap`; `plain` renders a preview as text for tests). `app/preview.rs` takes Browser as a hit source, keeps the pane's width in characters (`fit_preview`, `DEFAULT_COLS`) and rebuilds on `Hits::stamp` |
| `notes.rs`       | Notes (3.5.0): `Note`, the pure `Notes` model (`create` refuses a blank note, `update` reports `Changed`/`Unchanged`/`Missing` and moves `updated` only on a change, `delete`), `read_file`/`write_file` with the cipher passed in (tests use a fixed key), and the daemon's copy behind a `Mutex` + generation counter; each change is written on a worker thread under a save lock (`crypto::encrypt` → `atomic_write`). An unreadable file goes to `notes.json.corrupt` |
| `editing.rs`     | (3.19.0) The note editor's pure text operations on `(text, Sel)` in chars: `duplicate`, `delete_lines`, `move_lines`, `indent`/`outdent`, `newline` (keeps the indent), `toggle_marker` (bullet, box), `find_all`/`step`/`current`, `replace_one`/`replace_all`, `format_json` (through `http::json`), `line_text`, `status` |
| `outside.rs`     | (3.19.0) Open in Kludge or the user's editor: `dir` (a verified `0700` `pluck-edit-<uid>`), `write_private` (`0600`, `create_new`), `pane_argv` (the editor, then a `.done` marker), `watch` (each save into the note; ends on the marker, `open -W` returning or `LONGEST`), `read_back`, `open_text_edit`, `remove_later`, `sweep` at daemon start |
| `sources/`       | The launcher's sources (see "The launcher" below). `mod.rs`: `Source` trait (`id`, `name`, `sections`, `rows`, `activate`, `hint`; for trees `is_tree`, `rows_at`, `crumbs`, `detail`, `on_open`, `visit`, `visit_root`, `reload`, `open_detail`, `take_status`; 3.8.0: `close_detail`, `can_reveal`, `reveal`, `copy_detail`, `detail_keys`; 3.9.0: `on_hide`; 3.16.0: `take_preselect`, a picker's remembered row; 3.20.0: `code_view`, a detail that is code, its `CodeView`, and `row_spans`, a row drawn in colours; 3.21.0: `row_spans` takes the hint's room in characters; 3.22.1: `on_tuck`, revealed values masked when the panel is tucked away, and `take_handoff`, a run or a go-to that reached Ply's window; 3.32.0: `rows_gen`, a stamp that changes whenever a level's rows would (None: built on each call), `search_size`, `filter_job`, a `FilterJob` (`Box<dyn FnOnce(&AtomicBool) -> Vec<Row> + Send>`) run on a worker for a big level, and `busy_note`, Repos' `indexing paths…`), `TextView` (3.21.0: a clipboard item or a note read-only, `Ctrl+o`, JSON formatted; `copy` the text as stored) and `looks_json`, `Action`, `SourceId`, `Detail`/`Body` (`Body::Rich`: `Span`s, dim or secret, their `Tone` (3.20.0: `Kw`, `Comment`, `Type`, `Faint` too), and a run's `RunState`; `mask`), `Waker`, `Registry` (Clipboard, Notes, Processes, Tatami when found, Containers when Podman or Docker was found, Kludge when found, Issei when found, Artifactory when `/usr/bin/curl` is (3.15.0), then Menu while one is pending; `get_mut`; 3.12.0: `editor`/`editor_mut`/`editors_mut`, the `env::KeyEditor` of Kludge or Issei, and of Artifactory's login in 3.15.0, whose `secret_fixed` turns `Ctrl+s` off). `artifactory/` (3.15.0): `mod.rs` the source (a fixed two-level tree, not an arena: the top's packages and its action rows, a package's versions; `group` into `Package`/`Version` by `Key` (normalised name, normalised version, repo), `Load`, `Login`, `order` (child index by package name, only ever added to) and `keys`/`ids` (a version's stable row id), `ensure`, `receive` with an epoch, `restore` with `Armed`, `restored`, the outcomes kept by `Key`, `held` (a version detail's version while the listing is read again), the Test report, the `KeyEditor` of the user ID then the password, `Op`); `api.rs` the REST calls through `Curl` (`curl_config`, its `quote`; `-K -` on stdin, `--fail-with-body`, `-w` status), `Http` (curl or a test double), `call` logging verb, status and time, `aql_query`, `parse_aql`/`parse_storage_list`/`parse_properties`, `TrashFile`, `list_trash` with the storage fallback, `restore` with its existence check and `Outcome`, `test`, `parse_time`/`utc`/`ago`, `files_words`, `encode`; `names.rs` PEP 503 names (`normalize_name`, `aliases`, `matches_alias`, `aql_pattern`), PEP 440 versions (`Version::parse`, `normalized`, `Ord`), `parse_file` (sdist and wheel, `Dist`, `Kind`); `creds.rs` the login file (`Creds` with a `Debug` that prints neither, `Store::pluck`/`at`, `load`, `save`). `cli.rs` (3.12.0, out of `kludge/`): the `Runner` trait (now with `stream_term`) and `Bin`, `find_binary(name, …)`, a `Tool` (log prefix, name, newer-version line) for `call`/`call_in`/`call_cap`/`reported`/`read`/`with_code` (3.12.1: `answer`, a call whose exit 1 still carries its answer, stdout kept whatever the code; `failure_text`, a failure in words; Issei's `call_stdout` is built on them), `log_line`/`looks_secret`/`secret_span`, `needs_newer` (Kludge's words and clap's `unrecognized subcommand` / `unexpected argument`), `error_text`/`strip_ansi`/`one_line`, `ply_sessions` (an Open … level), `Armed` (press twice), `took` (a run's time), `CAP`, `CONFIRM`. `env.rs` (3.12.0, out of Kludge's profile env): `EnvEntry` (part, key, value, secret, masked, hide), `Envs` (values by scope, the revealed scope: `hint`, `real_value`, `put` keeping hidden ones hidden, `start_reveal`/`put_revealed`/`unreveal`), `find_value`, `valid_key`, `KeyEdit<T>` and `take_value`, and the `KeyEditor` trait the panel's `Mode::KeyName` / `Mode::KeyValue` drive. `issei/` (3.12.0): `mod.rs` the tree (an arena like Kludge's: `Item`, `Built`, lazy levels, `ensure`, `receive`, `count`, `keys`, `ctrl_enter`/`ctrl_o`, `start_run` with the prod and restore `Armed`, `stop`, `run_detail`, `copy`, the env scope and `KeyEditor` impl, the version gate `version_ok`, `call_stdout` for `lint`'s exit 1 and, 3.13.1, `restore`'s; 3.16.0: `set_picker`/`picker_rows`/`run_in`/`run_at` (where a launch runs), `ply_rows`/`poll_ply`/`stop_ply`, `cycle_policy`/`set_policy`/`launch_hint`, `app_row`; 3.24.0: Run's rows `Item::RunProject`/`RunProfile` and their launches as nodes outside any level, `row_key`, `row_env`/`cycle_env` (config `run_envs`), `launch_item`/`launch_node`/`launch_row` (`RowLaunch`), `row_tag`, `prod_ok`/`cancel_prod`, `test_op`; 3.25.0: `debug_op`, `Item::DebugApps`/`DebugApp` and `Item::BranchRoots`/`Branch` reached as child `CHOOSE`, `Nav`/`take_nav`); `debug.rs` (3.25.0) the Debug tab (`debug_gate`, `ask_kludge`, `debug_apps_of`/`debugged`/`debug_flags`, `toggle_debug`/`debug_tag`, `debug`/`debug_start`, `tab_args`/`kludge_args`, `event`/`Event`, `Heard`, the worker `run` tailing the events file, `running`; `branch`/`branch_roots`; 3.47.0: `QUIET`, `Heard::pending`/`waiting`/`news`, `Said::Note`/`Over`/`Failed`, `Tail` (`give_up`, `failed`, `end`), `found`/`Found`/`is_launch`/`leftovers`, `Job::by_hand`, `AppFail`/`launch_failed`; the editor route: `Route`, `run_routed`, `Tail::went`/`attach`, `Said::Route`/`Attach`, `Heard::editor`; 3.48.0: `KLUDGE_ENTRY`, `Job::kludge_new`, `Ready::entry`, `ended_args`/`ended_reason`, `Tail::tell_ended`/`tell_fails`/`tell_rest`, `leftovers_with_kludge`, `entry_of`/`twins`/`twins_of`/`twins_left_out`/`twins_refused`; in `mod.rs` `row_envs`; in `parse.rs` `Project::envs`/`env_names`); `editor.rs` (3.47.0: the editor route's pure parts: `decide`/`Decided`, the setting keys, `setting_value`, `program`/`is_kludge`/`split`, `Editor` (`name`, `opens`, `open_argv`), `AttachApp`/`attach_configs`, `EditorJob`/`Opener`, `spawn`, `tell`/`Attach`, `pretty`); `inply.rs` (3.16.0: `PlyRun`, a launch in a Ply tab, its `hint`/`tag`/`text`/`update`, `trim`; 3.47.0: `Note`, `PlyRun::noted`, a debug tab's `note`/`failed`/`over`/`fails`, and `Note::Route`/`Attach`, `PlyRun::editor`/`attach`); `parse.rs` (`version`, `projects`/`App::text`/`hint`, `env_entries` with part `<env>/<app>`, `said`, `profiles`, `stories`/`Story::text`, `lint`/`Finding::line`, `doctor_text`, `event`/`event_line` for `launch --json`; 3.13.0: `RestorePlan`/`OpenRun` for `restore --json` with `crashed`, `restorable`, `ownerless`, `summary`, `lines`, `OpenRun::hint`/`text`, `set_said`/`unset_said` for `env set | unset --json`, `stopping_words`, `OWNER_AWARE`/`RESTORE_BY_RUN`; 3.13.1: `counts`, `not_put_back` and `NotPutBack`, `OpenRun::hint`/`text` given the last restore's errors; 3.14.1: `FileState` and `RunFile::state`/`text`, `resolved`/`lost`/`lost_files`, `OpenRun::lost`/`would`/`errors_about`; 3.14.2: `Outcome` and `RunFile::outcome`/`error`/`last_error`/`last_failed`, `OUTCOMES`, `RestorePlan::outcomes`/`outcome_counts`/`counted_errors`, `OpenRun::done`, `short_error`; 3.16.0: `POLICY`, `App::policy_words`, `Project::policy`, `app_policy`, the `env` event's `policy`/`kept`); `token.rs` (3.19.0, Issei 2.2.0: the Token level's answers in words: `issei token --json`, `token test`, `token set`/`clear`, `settings get`, the work keys' order, a secret's `********`); `launch.rs` (`RunOut`: events and plain lines, the last 1 MiB of app output, the counts; `run_thread`; `run_tag`; the `LIVE` pid table, `stop_all`, `install_term_handler`/`on_sigterm`; `launch_path`/`nvm_bin`; 3.13.0: `RunKind::RestoreJson`, drawn from the plan at its end, `no open run` taken as closed meanwhile; 3.13.1: an exit 1 whose plan was read is a result, `Payload::Ran`'s `failed`); `restore.rs` (3.13.0) the restore at daemon start (`at_start`, `auto` → `Auto`, `closed_meanwhile`; 3.13.1: `at_start_with` notes what it could not put back, `noted`, `Auto::Restored`'s `errors`; 3.14.1: its `lost`; 3.14.2: its `told`, nothing noted with 1.7.0); in `mod.rs` 3.13.0: the Restore level (`restore_level`, `Item::OpenRun`/`RestoreNow`, `Payload::Plan`, `restore_plan`), `at_least` on the version, a restore's end idling the level so the dry run is read again. `kludge/` (3.7.0): `mod.rs` the tree (an arena of `Node`s with `Kids` static, lazy or a query level), the `Runner` (real binary or a test fake), jobs on threads (`spawn`, `receive`, an epoch drops stale work), query levels (`drive_query`: debounce, cancel), `Op`s for the panel (a run, the last run, a profile, Fetch all, the Ply session level, typing into a session), `keys`/`ctrl_enter`/`ctrl_o`/`copy`, `start_run`/`stop`/`run_detail`, the Ply session level (`Item::Sessions`, child `PICK` for a code hit); 3.9.0: `launch` (every run, the REAL AWS `confirm`), `Import file…` (`drive_import`, `start_scan`, `import_rows`), a profile's keys (`env`, `env_reveal`, `toggle_env_reveal`, `begin_edit`/`begin_new`/`name_edit`/`save_edit`, `delete_key`); 3.10.0: a DB table's level (`DbRows`, `drive_db`, `db_page`, `more_rows`, `table_rows`) and a row's value (`get_value` through `Runner::run_cap`, `value_body`, `copy_value`, `db_value_here`); 3.11.0: `reload_http` and `stale` (a listing begun before an import is dropped), `jump_to`/`take_jump`/`http_index` (the panel opens at a request by its path); `form.rs` (3.11.0) the Import curl form (`ImportForm`, `Field`, `Support`, `Preview`, `filter`, `clean_folder`, `import_args`; the source's `open_form`, `drive_form` with the debounced dry run, `collections`, `folders`, `suggestions`, `is_new`, `submit_form`, `take_imported`, `close_form`, `form_done`); `files.rs` (3.9.0) the import candidates (`scan`, `kind_of` with an 8 KiB sniff, `expand`, `shorten`); `http/link.rs` (3.24.0) Import from a link… (`LINK`, `import_args`, `is_link`, `import_call` and its `Outcome` (exit 3 is `Auth`), `LinkImported::line`, `PresetChoice`/`preset_choices`/`presets_call`/`cached_words`, `token_like`/`ClipToken`, `LinkState`/`Step`, `TokenEdit`; the source's `drive_link`, `link_rows`, `import_link`, `begin_link_token`/`save_link_token`, `link_done`/`link_presets`); `http/edit.rs` 3.24.0: the Auth row (`SavedAuth`, `AuthPick`, `TokenField`, `auth_choices`/`cycle_auth`/`auth_words`/`set_by_auth`, `"auth"` first in `patch`, `edit_presets`); `run.rs` (3.8.0) a run's output (`RunOut`: lines per pipe, `\r` and ANSI cleaned, the cap, a JSON verb's stdout aside, the token while its view is open) and its thread (`run_thread`); `parse.rs` the CLI output (`http_tree`, `notes_tree`, `kg_hits`, `db_tables`, `profiles`, `s3_page`, `presets`, `token`, `login`, `needs_newer`, `secret_span`, `error_text`; 3.9.0: `curl_command`, `curl_target`, `imported_line`, `run_line`, `env_entries`, `set_answer`, `unset_answer`, `valid_key`; 3.10.0: `db_page`, `db_value`, `db_rows_args`, `db_get_args`, …; 3.11.0: `http_tree` on `collection`/`folder`/`name`, `path_parts`, `request_text`, `curl_preview`, `imported`, `added_request`, `old_import`, `import_flags`, `refusal_about`; 3.11.1: `note_scored`/`kg_scored`/`kg_symbols_scored` (`Scored`), `stderr_note`, `embed_trouble`, `ask_event`, `ask_source`; 3.14.3: `AskPlan`/`ask_plan`, `history_masked`, `AskSource::root`; 3.12.1: `EmbedCheck` (`embed_check`, `lines`, `summary`, `mismatched`), `check_text_summary`, `ServerStatus` (`server_status`, `reembedding`, `reembed_line`, `summary`), `CODE_TABLE`/`NOTES_TABLE`, `db_tables` keeping a vector table's `(dim, model)`); 3.11.1 in `mod.rs`: Ask Kludge… (`QueryKind::Ask`, `AskPart`, `Hits`/`Found`, `search_call`, `ask_rows`, `hits_rows`, `why_row`, `answer_sources`), `read` (a parse error says so), `with_code`, `log_line`/`looks_secret`; `doctor.rs` (3.11.1) Check Kludge and `pluck doctor kludge` (`report`, `report_with`, `daemon_report`; 3.12.1: `embeddings`, `server`, `not_run`); `code.rs` (3.20.0) code's colours, pure: `Lang`/`lang_of` (by extension), `colour`/`colour_line` (a hand-written tokenizer per family: keywords, strings with escapes, line and block comments, numbers, types and capitalised names; a `State` carried line to line for block comments, Rust's nested ones and raw strings, Python's and TOML's triple quotes, JS template and Go raw strings; plain over `COLOUR_CAP` lines), and the rows' and details' pieces (`hit_row`, `hub_row`, `dep_row`, `hub_detail`, `dep_detail`); 3.21.0: `place_spans`/`dirs_label` (a hit's place file first, `repo › dir/…/sub/`, cut to a room in characters, middle directories first) and `Preview` (`code`, `fit`, `is_lit`); in `mod.rs` `Item::Hit::lit` (`kg search`'s `symbol_lines`), `hit_place`, `hit_preview`, `has_lines`, `wants_lines`, `DetailState::Value`'s formatted copy, S3, Valkey, a note and a DynamoDB item as `DetailState::Formatted`; 3.20.0 in `mod.rs`: a code hit's `kg show <t> --json` (`DetailState::Code`, `Payload::Code`, `code_payload`, `hit_label`), `code_view`, `row_spans`, `is_hit`, `open_at`, `KG_HELP`; in `parse.rs` `KgShown`/`kg_show`; 3.12.1 in `mod.rs`: `vector_why` (a vector search's re-embed line from `server status`, or the table's `embeddings check` finding), `Hits::why`, `QueryKind::table`, the `reembedding` flag and the `checked` cache, `server_status`, `embed_check`; in `run.rs` the check's `--json` read into rows, its text asked for again without `--json`. `clipboard.rs` also holds a secret's detail view (3.8.0). `notes.rs`: rows from a notes snapshot, ages. `tatami.rs`: `find_binary`/`detect`, `parse` of `list-windows --all --json` + `list-monitors --json`, `run` with a timeout, `act` (focus, then `close` / `move-node-to-workspace`). `clipboard.rs`: `Tab` and the four sections, rows from the store snapshot. `processes.rs`: `ps` parsing (`parse_ps`, `display_name`), refresh, signals via `/bin/kill`, the refusal for our own pid. `menu.rs`: the pending `pluck menu` (`submit`, `answer`, `current`, sequence numbers) and `MenuSource`. `passwords.rs` (3.35.0): Yoink's logins (decision 51). `apps.rs` (3.38.0, Linux): System › Apps, the XDG desktop entries (`parse_desktop`, `exec_argv`, `app_dirs`, `scan`, `find_program`, `AppsSource` with Terminal and Browser first, `launch_of`/`Launch`, `spawn_window`/`spawn_window_in` detached, 3.47.0: in a folder with a PATH). `root.rs` (3.22.0): the main menu's table (`DIRECT`, `GROUPS`, `Entry`, `Group`, `Target`, `Start`, `Node`, `EntryId`, `GroupId`), `root_rows`/`group_rows`/`search` (labels, then aliases), `entry_for`/`group_holding` (back navigation), `len_on_show`/`group_len_on_show` (the native show path). `browser.rs` (3.22.0): `find`/`detect` (the bundle first), `socket_path`/`fnv1a64`/`listening`, `encode`/`search_url`/`check_template`/`confluence_template`/`with_confluence`, `Tab`/`Pane`/`Bookmark` and their parsers, `Cli` (the socket in the environment), `call` (verb-only logging, `Called::Down` for exit 2 `cannot connect`), `Starter`/`Spawn`, `Op` and `Driver::run`, `BrowserSource` (top rows, Tabs, Bookmarks by folder, Extensions, `root_rows`, `op`, `keys`); 3.28.0: the top is the jump list (`jumps`/`Jump`, `jump_section`, `blank_top`), `Typed`/`fuzzy`/`ranked`/`pr_word`/`is_jump_label`, Pull requests' `Slot`s (`refresh`, `want`, `prs_rows`, `list_rows`, `pr_row`/`pr_url`), Tabs, Extensions and Help gone. `github.rs` (3.28.0): `List`, `search_args`/`batches`/`query_len` (`MAX_QUERY`, `MAX_REPOS`), `Pr`/`parse_prs`/`merge`/`tag`/`age`/`epoch_secs`, `find_gh`/`detect_gh`, `Extras`/`parse_extras`/`resolve`/`Place`, `origin_url`/`parse_remote`/`scan`, `GhError`/`classify`, `Gh::search` (`GH_HOST` on every call), `Ask`/`fetch`. `containers.rs` (3.6.0): `find_engine`/`detect`, `parse_podman` / `parse_docker` / `parse_machines`, `merge` (dedupe by full id, order), `short_image`, `list` (the three CLIs side by side), `act` (stop/start), the `Worker` thread and its `Update`s, `ContainersSource` (`apply` keeps the last rows on a failed listing), `ContainerOp` and its terminal argv; 3.29.0: `repos.rs` (Repos, always present: `SourceId::Repos`, `Action::Repos`, in the Code group; its tests in `repos_tests.rs`), `github.rs`'s `gh api` helpers, `Link`/`parse_link`, `Cache`. 3.32.0 (plan `docs/plans/pluck-big-lists.md`): kludge `mod.rs`: `S3_MORE`/`S3_LISTING`/`S3_PAGE`, `Item::S3More`, `Op::S3Whole`, `list_s3_whole`, `s3_one_page`, `S3Some`/`drive_s3_some`/`s3_some_listed`/`s3_some_for` (narrowed listings, child `NARROW | node`), `s3_glob_over`, `s3_size`, `s3_filter_job`/`S3Snap`, `stamp` (bumped by `receive`, `insert`, `idle_below`, `reset`, `drop_s3` and the listings' starts); kludge `parse.rs`: `s3_more`, `glob_literal`. repos: `Tree::lazy`, `add_paths`, `whole`, `partial`, `search_until`, `Index`, `ask_index`/`indexed`, folders by `git/trees/<sha>` (`contents` when there is no sha), `search_rows`/`index_note`, `rows_gen` = `version`. `github.rs`: `folder_path`, `valid_sha`, `parse_folder_tree`, `search_text_args`, `search_list`. `browser.rs`: `GH_SEARCH_ID`, `GhSearch`, `Op::SearchGithub`, `search_github`, `Done::Searched`. 3.33.0 (decision 50): issei `mod.rs`: `Mine`, `ask_mine`, `mine_in`, `mine_rows`, `before_help`, `select_added`, `settings_path`, `mine_waiting`/`take_mine_joined`, `Item::JiraUnset`, `Op::JiraSettings`, `Target::Mine`; `parse.rs`: `Issue::mine_line`/`mine_hint`; `app.rs`: `mine_keep`. Unreleased: `folders/` (`mod.rs` the source, `git.rs`, `list.rs`, `pr.rs`, `run.rs`, `tests.rs`; decision 57) |
| `command.rs`     | `run(bin, args, timeout)`: an external command with stdin closed, both pipes drained on threads, killed at the deadline; `run_with` adds a cancel flag, a stdout cap and returns the exit code (`Output` keeps stderr); `stream_input` (3.8.0 as `stream`) hands each stdout / stderr chunk to a sink as it arrives (`Pipe`); 3.9.0: `run_input` and `stream_input` write an input to the child's stdin on a thread, then close it (a value for `profile set`, a curl command); `Failure` (`Spawn`, `TimedOut`, `Exit(stderr)`, `Cancelled`); `is_executable`; 3.29.0: `run_bytes` (env, cancel and cap, stdout kept as bytes in `RawOutput`: a file's raw contents for Repos); unreleased (Folders): `run_group` (a bounded read in a process group of its own, stdin null, variables unset, the whole group SIGKILLed at its deadline, `kill_group`), `stream_group_env` (`stream_group` with variables unset), `pump`'s `group` flag |
| `terminal.rs`    | Open a command in a terminal window (3.6.0): `Kind`, `Installed::detect`, `choose`/`resolve` (config `terminal`, `auto` order), `shell_quote`/`shell_line`, `session_name`, `open` and the Plyterm recipe (`open_plyterm`, `plyterm_script`, `typed_line`); 3.8.0: `parse_ply_sessions` (attached marks; 3.16.1: Ply 2.8.0's `  (N windows)` suffix, `windows_suffix`, read as the window count and cut from the name), `is_pluck_session`, `reap` / `reap_in_background` (delete `pluck-` sessions without a window), `type_into` (`ply send` into a user's session, then Plyterm forward; never creates one). 3.7.0's `hold` is gone |
| `ply.rs`         | Ply 2.7.0 (3.16.0): `version`, `sessions` (`ply ls --json`, read past a daemon's start-up line on stdout), `started` (`run --json`), `choices` (the picker's rows, in order: sessions in the realpath'd root, other live ones by `last_used`, on disk, a new unique one, Here), `typed_choice`, `preselect` (config `run_places`), `Job` / `run_args` / `start` (`ply run … --tab [--new] --cwd --title [--keep] [--no-window] --json -- argv`, PATH through `Runner::run_env`), `pane_state` (a live session, the pane id and the title Pluck gave it, read from `ls --json`'s `name`), `close` (`close-pane` only after `ls` shows that pane; 3.16.1, Ply 2.8.0 `CHECKS`: `close_args` adds `--session` and `--title`, and Ply's refusal reads `that tab is no longer Pluck's launch; nothing closed`), `Probe` (`ply --version`, per open; `version`); tests: `FakePly`, and `ScratchPly`, the drop guard that stops a live test's scratch plyd with `ply daemon stop --force` |
| `settings.rs`    | The Settings sections General / Capture / Hotkeys / Containers / Kludge / Artifactory (3.15.0: URL and alias, drafts saved when the field is left) / Browser (3.22.0: the Confluence address helper, the engines) / Appearance / Help (3.22.0: `WHERE_THINGS_WENT`) (egui widgets; every change goes through `config::update` and is reported in `Edits`; hotkey fields are drafts committed when the field is left) |
| `settings_app.rs`| `pluck settings`: the `Pluck Settings` window (own eframe process, 520×620, decorated, resizable, Regular activation policy, one at a time via `settings.lock`); draws `settings.rs`'s sections plus Daemon (polled `Status` + agent state + restart count; Start / Restart / Quit / Open log on a worker thread) and About; sends `Reload` after each change (300 ms debounce, at once for hotkeys) |
| `platform.rs`    | 3.38.0: a Linux `imp` (X11: `cursor_monitor`, `raise_window` takes the focus, `key_is_down`). `center_panel_origin` / `panel_height` / `visible_rows` (pure placement); 3.22.0: `expanded_frame` / `expanded_viewport_frame` (the expanded viewer, from `MonitorRect::visible`); macOS: accessory activation policy, all-Spaces + tiler-proof window (decision 16), cursor monitor, native present, Apple Symbols fallback font. Windows: cursor monitor, native present |
| `color.rs`       | CSS-ish color string parser for the custom theme                                              |
| `config.rs`      | `Config` struct + `OnceLock<RwLock<Config>>` accessors (`init`, `get`, `update`, `reload`), JSON I/O; `parse` (sanitize, drop legacy keys) and `save_to` are shared with `migrate` |
| `store.rs`       | `Item`, `Kind` (text / image / files), `State`, `Snapshot`, `SlotItem`; capture watcher (files → text → image, `pick_payload`); dedupe + eviction; pin/unpin; save-as-secret; `fetch_secret` (with the lazy keychain move); `items.json` + encrypted `blobs/` |
| `secrets.rs`     | `SecretRef` (with the optional `service` of a migrated ref), keyring-core store init, per-service keychain CRUD (`save`, `fetch_from`, `delete_from`), encrypted metadata I/O |
| `paste.rs`       | Blocking paste pipeline (worker thread): clipboard write (`set_text` / `set_image` / `set_files`) + synthesized `Cmd/Ctrl+v` via `enigo` when `paste_on_select` is on and Accessibility is trusted (else copy + focus hand-back); `put_on_clipboard` writes an item with capture suppressed; 3.47.0: `synthesize_copy` logs each copy press's `CopyOutcome` (`Sent`, `NotPermitted` from `accessibility_trusted(false)` asked only after a failure, `Failed` with the reason) through `report_copy`, never the clipboard |
| `focus.rs`       | Remember the frontmost app before the panel takes focus; re-activate it before pasting (macOS + Windows) |
| `launchagent.rs` | The LaunchAgent: `plist_xml` (pure), `label` (scratch label under `$PLUCK_HOME`), `install` (records `autostart` in config.json, then writes and loads the plist; the registered path is the canonical binary, never the `~/.local/bin` symlink) / `uninstall` / `is_installed` / `is_loaded` / `status` (`launchctl print`, parsed by `parse_print`) / `start` (bootstrap or kickstart) / `stop` (bootout) / `restart` (kickstart -k); `sync_on_startup` (reconcile with `config.autostart`), `before_quit`, `legacy_agent_loaded`; the `control_start/stop/restart` used by `pluck daemon …` and Settings; `spawn_detached`. macOS only, "unsupported" elsewhere |
| `log.rs`         | `install()`: stderr → pipe → writer thread → `~/.pluck/pluck.log`, appended (0600), every line timestamped to the ms; retention (a thread: at start, then every 5 min) trims `pluck.log` and `launchd.log` in place to the last hour, ERROR and panic records to 24 h, and deletes `*.log.N`; `flush()` before `_exit`/abort; `starts()` counts daemon starts for `status` |
| `crypto.rs`      | XChaCha20-Poly1305 AEAD for the data files. 3.17.0: the key in the login keychain (`KEY_SERVICE` `dev.dhishumb.pluck`, account from `paths::key_account`): the `Vault` trait (`Keychain`, test fakes), `resolve` (every case: the item, the one-time move of `.key` proved against `probes` before deleting it, a fresh key only for an empty dir and only in `Mode::Owner`, closed with `no_item_line` / `wrong_item_line`, never a new key over data), `init`/`state`/`available`, `KeyState` (a `Debug` that hides the key), `PLUCK_TEST_KEY` (debug builds with `$PLUCK_HOME` only; 3.17.1: proved against the files like the Keychain's), `cfg(test)` fixed key; `parse_key` / `key_file_text` / `random_key`. 3.17.1: the data key's Keychain calls run with dialogs off (`SecKeychain::disable_user_interaction`, held for that call only) on a thread bounded by `QUIET_BOUND` (5 s; `bounded`/`bounded_for`); any failure is `KeyState::locked` (`LOCKED_LINE`, the Keychain's words in `why`); only `pluck store unlock` turns dialogs on (`allow_keychain_ui`); Secret values (service `Pluck`) are read as before; `closed_line` for the panel |
| `recovery.rs`    | 3.17.0: the master recovery key (age X25519): `recipient_path` (`$DHISHUMB_RECOVERY_PUB`, else `~/.klugutils/recovery.pub`; a temp path under `cargo test`), `create_at` (create / rotate), `Status` (the shared `sealed`/`stale`/`none` shape, `line`), `seal_into`/`reseal`/`seal_on_start`, `unseal` (`UnsealError`) |
| `transfer.rs`    | 3.17.0: `pluck store export` / `import`: the `PLUCK-EXPORT1` file (Argon2id `KDF` in the header, XChaCha20-Poly1305 with the header as AAD), `export`, `import` (staging dir, Secret values into the Keychain with undo, `--replace` keeps `before-import-<stamp>/` with `secret-values.json`), `Counts`, `SecretPlace` (`Here`), `FakeVault` for tests |
| `storecli.rs`    | 3.17.0: `pluck doctor`, `pluck store export|import|seal|recover|forget-keychain`, `pluck recovery create|rotate|status` (the instance lock for import/recover, Kludge/Issei seal status by version, `status_lines` shared with Settings), `daemon_doctor`. 3.17.1: `store unlock` (one read with dialogs allowed, then one without: "Allow" is told from "Always Allow"), `store backup LABEL`, `doctor --json` (`DaemonSeen`, `read_daemon_doctor`), Ply's seal (`ply_seal_word`, `store status --json`'s `recovery` and `state` only), Ermine pending, each product's version, a closed Kludge or Issei store as its hint |
| `backup.rs`      | 3.17.1: `pluck store backup LABEL` (the installer's `pre-<version>`): `take` copies the data files and the sealed key into `backup/<label>/` (0700/0600) via `.<label>.tmp`, encrypted files as they are (each proved with the key, `unreadable`), a plaintext one encrypted; `prune` keeps the newest `KEPT` (2); `valid_label` |
| `secret_input.rs`| 3.17.0: a passphrase or recovery secret from `/dev/tty` with echo off, else one stdin line; `MIN_PASSPHRASE` |
| `settings_security.rs` | 3.17.0: Settings › Security: create / rotate (press twice) / status; the secret's masked view (`Ctrl+e`, `Ctrl+c` without history, cleared on close) |
| `x11.rs`         | (3.38.0, Linux) One shared X connection (`with`, made again after an error): `pointer_and_monitors` (QueryPointer, RandR `GetMonitors`, the root as one monitor without them), `monitor_at` (pure), `xft_scale`/`xft_dpi`, `active_window` (the input focus, else `_NET_ACTIVE_WINDOW`), `window_class`/`parse_wm_class` (up the tree to a `WM_CLASS`), `activate` (`_NET_ACTIVE_WINDOW` from a pager), `viewable`, `take_focus` (raise and `SetInputFocus`), `modifiers_held`, `return_is_down`; `leave_fullscreen_for_launch` (a connection of its own on a thread, bounded by `fullscreen::BOUND`: the window before the panel leaves `_NET_WM_STATE_FULLSCREEN` before an app starts) |
| `fullscreen.rs`  | (Linux) An app started from the panel must not open under a fullscreen window (dwm focuses it there, unseen): `verdict` (pure: only a managed, fullscreen window that is not the panel), `remove_request` (EWMH remove, source 2), `before_launch` (called by `apps::spawn_window` and the browser's `Spawn`; never fails a launch) |
| `paths.rs`       | All persistence paths in the data folder: `$PLUCK_HOME`, else `~/.klugutils/data/pluck` whether or not it exists, never `~/.pluck/` (through `shared/klug-paths`; `unmigrated_line`, logged at start, names a `~/.pluck` that was never moved; a temp dir under `cargo test`); `KLUG_SCRATCH` / `klug_scratch` and `test_key_allowed` (3.34.0), `blobs/`, the socket name; `atomic_write` (tmp, 0600 even over a stale tmp → fsync → rename); 3.17.0: `create_private_dir` (0700), `tighten` (dirs 0700, files 0600), `default_dir`, `dir_tag` / `key_account` (the account rule; since 3.34.0 `klug_paths::key_account`: `db-key` for the old or the new real folder under the password database's home, no `PLUCK_HOME` or `KLUG_HOME`) |

## Key dependencies

| Crate                   | Why                                                            |
| ----------------------- | -------------------------------------------------------------- |
| `eframe` + `egui`       | UI. Native immediate-mode rendering (glow), no webview         |
| `global-hotkey`         | System-wide shortcuts; events arrive on a crossbeam receiver   |
| `clipboard-rs`          | Cross-platform clipboard reads/writes (text, image, files) + change notifications |
| `image` (png only)      | Thumbnails for image rows; PNG validation for `copy --image`; app icon PNGs in `build.rs` |
| `base64`                | Image bytes inside the socket's JSON                           |
| `enigo`                 | Synthesized `Cmd+v` / `Ctrl+v` keystroke after paste           |
| `keyring-core` + native store crates | OS keychain (Apple / Windows) for secret values   |
| `chacha20poly1305`      | AEAD for the encrypted JSON files                              |
| `objc2-app-kit`         | macOS: activation policy, Spaces, NSScreen, focus restoration  |
| `windows`               | Windows: monitor lookup, foreground window                     |
| `raw-window-handle`     | Reach the NSWindow behind the eframe viewport                  |
| `serde`/`serde_json`    | All-purpose config + persistence                               |
| `directories`           | Locate the home dir for `~/.pluck/`                          |

No HTTP client crate: the Artifactory source (3.15.0) runs
`/usr/bin/curl` through `command::stream_input`, its whole config on
stdin (`curl -K -`), so the login is never in argv, and no TLS stack is
added to the build (the Windows check stays as it was).

## Build & run

```bash
# Dev: against a scratch data dir, never the real ~/.pluck (a dev build
# is a different code identity, and it would fight the installed daemon
# for the hotkeys and the instance lock)
PLUCK_HOME=/tmp/pk PLUCK_ISOLATED=1 cargo run -- daemon
PLUCK_HOME=/tmp/pk cargo run -- status

# Release (unsigned; scripts/install.sh signs and installs it)
cargo build --release
```

A first start creates the data dir (0700), the Keychain item for its
key and `config.json` with defaults — or, for the real `~/.pluck` with a `~/.hoarder` next to it,
migrates that first.

```bash
cargo test                  # unit tests: store insert/dedupe/cap, ipc, cli parsing, crypto, …
cargo test -- --ignored     # macOS: real daemon in a scratch PLUCK_HOME, driven by the CLI
pluck --version             # prints the version and exits; used by the installer's smoke test
```

Release gates, all five before a version is tagged:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo check --target x86_64-pc-windows-gnu
./scripts/audit.sh          # cargo audit --deny warnings; ignores only what .cargo/audit.toml lists, with a reason
```

`./scripts/test-migrate-scratch.sh` (macOS or Linux, seconds, nothing
built) tests that moving `~/.pluck` has ended (klugutils tag
`last-migrate`), in scratch HOMEs with `KLUG_SCRATCH=1`, for both
`install.sh` and `install-linux.sh`: `--migrate` refuses with the pointer
line and changes nothing; every other mode refuses the same way while
`~/.pluck` is a real folder and `data/pluck` is missing; a `~/.pluck`
symlinked to `data/pluck`, a migrated layout and `PLUCK_HOME` pass the
check (`KLUG_GUARD_ONLY=1` stops right after it).

`cargo test --test keychain_scratch -- --ignored` (3.17.0, macOS GUI
session) runs the store verbs against the real login keychain under
scratch accounts only (`db-key-<hex>`), with a scratch
`DHISHUMB_RECOVERY_PUB`: a daemon makes A's key, `recovery create`,
`store seal`, `store export` (a short passphrase exits 2), `store import`
into B (a wrong passphrase first, refused, nothing written; then the
same items as A), and `store recover` into C, which has A's files and
sealed key but no item (a wrong secret exits 1, a non-secret 2, the
right one writes C's item, a second run is "nothing to do"). Its drop
guard runs `pluck store forget-keychain` for each dir and checks with
`security find-generic-password` that every item is gone. 3.17.1 adds
`a_rebuild_is_locked_headless_without_a_prompt_and_never_mints_a_key`:
build A (cargo's) and build B (A re-signed ad hoc under another
identifier, so its cdhash differs); A's daemon makes the scratch item,
B headless (`doctor`, `doctor --json`, its daemon) is locked with
`LOCKED_LINE` in about half a second (errSecAuthFailed, no dialog),
writes one log line, touches neither the files nor the item; A still
opens it; a guard deletes the item with A. The interactive half (B's
`store unlock`, Always Allow) needs a person at the screen and is not
run by the test.

`scripts/install.sh` takes `PLUCK_APP_DIR` (default `/Applications`), so
the whole `--upgrade` path runs on scratch: `PLUCK_HOME`, `PLUCK_ISOLATED=1`,
`PLUCK_TEST_KEY`, `DHISHUMB_RECOVERY_PUB`, `PREFIX` and `PLUCK_APP_DIR` all
under a short temp dir (the socket path must stay under 104 bytes),
`PLUCK_SKIP_CODESIGN=1 KEEP_BUILD=1 PLUCK_BIN=target/debug/pluck`, with
the real LaunchAgent plist present so the restart goes to the scratch
daemon (a scratch `PLUCK_HOME` gets its own label and is never
installed as an agent on that path).

### Install scripts (`scripts/`)

Modelled on the plyterm / kludge installers: non-interactive, idempotent,
env-var knobs, no CI or release artifacts (the repo is private; every
machine builds its own binary).

| Script            | Role                                                                                 |
| ----------------- | ------------------------------------------------------------------------------------ |
| `install.sh`      | 3.17.1: build → stage and sign `dist/Pluck.app` → `<staged> store unlock` in the foreground (the one Keychain prompt; on failure nothing changes, exit 1) → `<staged> doctor --json` (the counts before) → `<staged> store backup pre-<version>` → `/Applications/Pluck.app` kept as `Pluck.app.prev` → `ditto` the staged bundle in (byte for byte: the cdhash just allowed) → retire Hoarder (`hoarder_stop`, `hoarder_remove_cli`, `hoarder_seed_data_dir`) → `pluck daemon install` + `start` → wait ≤ 10 s for `pluck status` = running → `pluck migrate` and the rest of the Hoarder removal (app, data if the marker is clean, keychain entries if nothing remains, certificate) → first-run notes. `--upgrade`: `pluck daemon restart` instead of install, no notes. Then the post-check (`doctor --json` read with `plutil -extract`: the store open; on `--upgrade` the daemon on the new version with its store open and the same pinned, Secret and note counts, history not smaller); a failed one puts `Pluck.app.prev` back, restarts it and exits 1. `PLUCK_APP_DIR` moves the app (scratch runs). |
| `uninstall.sh`    | Bootout + stop + remove the plist, the symlink, the app (Pluck and any Hoarder); `--purge` (asks unless `--yes`) also `~/.pluck`, `~/.hoarder`, the Application Support folder, the `Pluck` / `Hoarder` keychain items and the `hoarder-codesign` certificate. |
| `hoarder-lib.sh`  | Sourced by both: every path, label, service and certificate a 1.0 … 2.9 Hoarder left behind, and the `hoarder_*` functions that remove them (`hoarder_migration_complete` guards the data). |
| `bundle-app.sh`   | `dist/Pluck.app` (executable `pluck`, bundle id `com.dhishumb.pluck`, `LSUIElement=true`); `--install` copies to `/Applications`, then removes `dist/Pluck.app` (and an empty `dist/`) and, when the binary came from `target/`, runs `cargo clean`. Without `--install` the bundle stays. |
| `make-dmg.sh`     | `dist/Pluck-<v>.dmg` for a Mac that won't build from source. Only the `.dmg` is kept: when it built the bundle itself, it removes `dist/Pluck.app` and runs `cargo clean` afterwards. |
| `codesign-lib.sh` | Sourced by the above. Creates/uses the self-signed cert `pluck-codesign` (3.1.0+; builds up to 3.0.0 used `hoarder-codesign`). The app's identity is bundle id + cert, so changing the cert re-prompts for Accessibility and Keychain once. |

**Build it, install it, keep nothing else.** A release build leaves
about 22 GB in `target/`, and `dist/Pluck.app` is a second copy of what
went to `/Applications`; `~/.local/bin/pluck` is a symlink into
`/Applications/Pluck.app`, so neither is needed once it is installed.
`install.sh` (after a successful install from a build it made itself or
reused with `SKIP_BUILD=1`, not with `PLUCK_BIN`), `bundle-app.sh
--install` and `make-dmg.sh` therefore delete them. `KEEP_BUILD=1`
skips the cleanup for iterating (`KEEP_BUILD=1 ./scripts/bundle-app.sh
--install` then `SKIP_BUILD=1 …` reuses the build); `SKIP_BUILD=1`
with no build left stops with a message saying to build without it.

Signing with one stable self-signed identity is what makes the
Accessibility (TCC) grant and Keychain ACLs survive upgrades — both key
on the binary's designated requirement, which is identical across builds
signed by the same cert. Ad-hoc signatures (`codesign -s -`) embed the
cdhash and change every build. See gotcha #7. **Except the Keychain
(3.17.1, found by Ply 3.0.x):** with no team ID macOS files an item's
access by cdhash too, so each rebuild reads the data key only after one
"Always Allow" (which asks for the login password). Hence `store
unlock` in the installer, and dialogs off everywhere else (`crypto`).
Pluck's daemon is restarted by launchd (`kickstart -k`), not by
re-exec'ing itself, so there is no parent to hand the key to across an
exec (`--key-fd`, as Ply and Kludge do); a restart of the same build
reads the item again without a dialog, since its cdhash was allowed.

## Code flow walkthroughs

### Capture path

1. `run_daemon` calls `store::start_capture()` after `migrate::run()`
   and `config::init()`, then `ipc::serve()`.
2. `start_capture` loads
   `items.json` (an unreadable one is moved to `items.json.corrupt`, never
   overwritten) and `secrets.json` metadata, applies the caps, advances
   `NEXT_ID` past every persisted id, deletes blobs no item refers to, and
   spawns the watcher thread (`ClipboardWatcherContext::<Handler>`).
3. `capture_current` checks `available_formats()` for the sensitive UTIs
   and `capture_paused`, then reads the clipboard in priority order
   (`pick_payload`, pure and unit-tested; each reader runs only if the
   ones before it came back empty): `has(Files)`/`get_files`, then
   `get_text`, then `has(Image)`/`get_image` → `to_png`. Text beats an
   image because Excel, Keynote and browsers put a rendered picture next
   to copied text. A payload matching the suppressed `Fingerprint` (our
   own clipboard write) is skipped; anything else goes to `push`.
4. `push` applies the size caps (`max_entry_bytes` for text,
   `max_image_bytes` for the PNG), validates image PNGs, writes a new
   image's encrypted blob, then calls the pure `insert`: same content as a
   pinned item or the newest item → no-op; same content deeper in the
   list → moved to the front keeping its id; otherwise a new item. Same
   content means text equality, image `(len, DefaultHasher)` over the PNG
   bytes, or the same path list. `evict` then drops the oldest unpinned
   items past `history_size` (pinned items never count or go), their
   blobs are deleted, `GENERATION` is bumped and `items.json` saved.
   `insert` has no global state so it's unit-tested directly.

### Command line path

1. `main` parses the arguments (`cli::parse`, pure; a bare `pluck`
   goes through `cli::role`, see above). `daemon` runs the daemon,
   `settings` the Settings window; everything else is a client and
   exits with its status (usage error 2, failure 1; a client that
   writes into a closed pipe dies of SIGPIPE quietly, like `cat`).
2. The client connects to `pluck.sock`, writes one JSON `Request` line,
   half-closes, and reads one `Response` line. A missing socket or a
   refused connection is "daemon not running".
3. The daemon's `ipc` thread accepts, spawns a thread per connection
   (30 s I/O timeout, request size capped from the config), and answers
   from `store` directly. `Copy` stores through `push(…, explicit)`
   (recorded even while paused) and then `paste::put_on_clipboard`
   writes it with capture suppressed. `Show` goes through
   `main::dispatch_external` → `dispatch`, the same path as the hotkeys;
   `ShowSettings` spawns `pluck settings` (and hides a visible panel).
   `Reload` calls `main::reload_config`. `Quit` answers, then calls
   `quit_now`.
4. The socket is bound as `.sock.tmp`, chmodded 0600 and renamed to
   `pluck.sock`, so it is never reachable with wider permissions; a
   stale socket from a killed daemon is removed first (the daemon holds
   the instance lock, so nothing else owns it).

### Show path

1. The hotkey thread (or `pluck show` via the socket) calls
   `main::dispatch(Event::Toggle | Show)`. While hidden, `dispatch`
   first calls `platform::present_window(cfg, app::rows_on_show(..))`:
   on the main queue it captures the frontmost app, sets the NSWindow
   frame to `center_panel_origin(cursor monitor, panel_width, rows)`,
   orders it front and runs the activation retries. Then it sends the
   `Event` and calls `request_repaint()`.
2. `PluckApp::ui` drains the channel. `show(view)` captures the frontmost
   app again, resets the search state and sets the view (`Toggle`/`Show`:
   the clipboard on its last section; `ShowMenu`: the root; `Menu`: the
   pending menu), remembers the cursor's monitor, and sends `InnerSize`
   + `OuterPosition` for the rows the list will show
   (`platform::panel_viewport_frame`), then `Visible(true)` and `Focus`.
   The log says `panel shown (clipboard, N rows)` (or `root`, `menu`,
   `processes`). `dispatch` sized the native window with
   `app::rows_on_show(panel_rows, event)`: the event, not the last view,
   decides what the next show opens.
3. Every frame, `fit_to_content` compares (width, rows) with what was
   last applied and, when the filtered row count changed, resizes and
   re-centres on the monitor the panel opened on (so moving the mouse
   while typing never moves it). `InnerSize` goes first: on macOS a
   resize keeps the bottom edge, so the top must be put back.
4. Losing the focus does not hide the panel (3.22.1, gotcha 9): it stays
   where it is until `Esc`, the toggle hotkey or an action closes it.
   `track_focus` (after the frame's events) mirrors the viewport's focus
   into `app::FOCUSED` and, on the way out, calls
   `focus::capture_prev_app()` once so a paste goes to the app the user
   went to. A show event while the panel is up and not focused is raised
   by `main::dispatch` (`wake_for`, `platform::raise_window`): the toggle
   sends nothing (the view stays), the others switch the view. A press
   on the unfocused panel raises it too (AppKit already makes a clicked
   winit window key: `canBecomeKeyWindow` and `acceptsFirstMouse` are
   true). `Ctrl+Shift+h` (`TUCK_KEY`, `tuck`) orders the window out but
   keeps the state `hide` would drop (the view, a detail and its run, the
   search, an edit, a pending menu); only revealed values are masked
   (`Source::on_tuck`). The toggle then calls `untuck` (no `enter_view`),
   sized by `rows_on_show` from `TUCKED_ROWS`; any other show goes through
   `show` and switches as on a visible panel. 3.25.3: `show` first calls
   `set_aside`, which moves the tucked view-level state (view, Kludge's
   `start`, mode, search, highlight, detail and its run flags and scroll,
   the JSON cache) into `PluckApp::aside` (`Aside`) instead of letting
   `enter_view` replace it; nothing is closed, so a run keeps writing its
   source's buffer. A pending menu is not set aside; a form sets aside
   its `form_back`. `back_from_aside` puts it back through `enter_view`
   (and `Source::enter_at`, `open_detail` again) and overwrites the
   fields. `has_tucked` (`tucked || aside`) drives `sync_tuck_key`:
   `main::tuck_hotkey` registers `TUCK_KEY` as a global hotkey
   (`Event::Untuck`, `Hotkeys::set_tuck`, kept across `apply`) only
   while something is tucked; a failure is logged and said once in the
   footer (`tuck_key_note`). In the panel `TUCK_KEY` goes back to an
   aside rather than tucking over it; `tuck` with one (a direct call)
   replaces it and logs so. `footer_text` prefixes `Ctrl+Shift+h back to
   <what>` (`label_of`) while there is an aside. 3.50.0: otherwise
   `tuck_hint` (`keys::TUCK.hint()`, `Ctrl+Shift+h tuck away`) is drawn
   in the footer's right corner by `draw_footer` when `tuck_fits` (the
   view's text as `footer_left` measures it, `TUCK_GAP`, the hint, the
   width); when it does not, `tuck_up` is set and the next frame's
   `draw_header` puts it in the header's right corner, so the view's
   keys keep the footer. `ctrl_shift_h_tucks_and_brings_back_every_view_and_mode`
   walks every view and mode; the run view no longer lists it among its
   keys.

### Paste path

1. `Enter` or a row click resolves the selected `Row`; a slot hotkey
   resolves `Snapshot::nth(n)` instead. The keystroke is sent only when
   `paste_on_select` is on *and* `accessibility_trusted(false)` (checked
   per paste); otherwise the item is copied, focus is handed back, and
   the footer has told the user to press Cmd+v. Secrets then linger 30 s.
2. `paste_item` hides the viewport and calls `focus::restore_prev_app()`
   on the UI thread, then spawns a worker thread.
3. The worker fetches the keychain value for secrets (`store::fetch_secret`,
   which also finishes a migrated secret's move to the `Pluck` service), sleeps 100 ms (the
   hide and the focus hand-back need a moment in the window server),
   writes the value to the OS clipboard via `clipboard-rs`, waits 20 ms,
   and synthesizes `Cmd+v` (`Ctrl+v` off-mac) via `enigo`. Images are
   decrypted from their blob and written with `set_image`, files with
   `set_files` (file URLs); both suppress their own capture (for images,
   the RGBA PNG clipboard-rs will hand back) and move the item to the
   front with `store::touch`, as re-copying a text does.
4. Slot hotkeys only hand focus back when the panel was actually open —
   otherwise the target app is already frontmost and re-activating a
   stale PID would steal the paste.

### Persistence

- `config::update(|c| ...)` mutates the in-memory `Config`, bumps
  `config::generation()`, and writes `config.json` synchronously. Loading
  drops keys earlier versions wrote (`popup_*`, `margin_*`,
  `quit_hotkey`) by rewriting the file when it still has them. The
  panel compares the generation counter once per frame (one atomic
  load) and only clones the `Config` when it moved. The store has the
  same `store::generation()` scheme. Hidden, the panel runs no frames at
  all.
- `Kind::Text` holds an `Arc<str>`, so the per-frame `items()` list is
  pointer copies, and `Snapshot == Snapshot` short-circuits on pointer
  equality for unchanged items. `serde`'s `rc` feature makes it
  serialize as a plain string. Image items hold only metadata (`w`, `h`,
  the blob path relative to the data dir, `len`, `hash`); the bytes are
  read from the blob on paste, `pluck paste`, and for thumbnails
  (decoded on a worker thread, uploaded as a texture, cached per id and
  dropped when the item goes).
- `save_items` and `save_secrets_metadata` serialize to JSON bytes →
  `crypto::encrypt(&bytes)` → `paths::atomic_write`. They fire on every
  mutation that touches the corresponding `State` slice. With
  `persist_history` off, `save_items` writes the pinned items only. Every file Pluck writes (`config.json`
  and the recovery recipient too) goes through `atomic_write`: `<file>.tmp` (0600),
  fsync, rename over the old file, fsync the directory. A crash mid-save
  leaves the previous file, which still decrypts, never a truncated one.

### Supervision and logging

- `main` takes the instance lock, *then* calls `log::install()`, so a
  second launch never touches the running copy's log. A copy started by
  the LaunchAgent (`XPC_SERVICE_NAME == "com.dhishumb.pluck"`) that finds the lock
  taken waits for it instead of exiting (see gotcha 12).
- The panic hook logs `pluck: panic: <msg> at <location>` and a forced
  backtrace, flushes the log and aborts; release builds use
  `panic = "abort"`. With "Launch at login" on, launchd restarts Pluck
  within 5 s.
- The capture thread rebuilds the clipboard watcher a second after
  `start_watch` returns. Store locks recover from poison
  (`clipboard::lock`), and a `heartbeat items=N captures=M` line every
  10 minutes shows whether capture is still moving.
- `PLUCK_ISOLATED=1` runs a daemon with no clipboard watcher, no
  system-clipboard writes and no global hotkeys. The integration test
  sets it (with `PLUCK_HOME`) so a scratch daemon never feeds test data
  to, or steals hotkeys from, a Pluck you are actually using.
- `crypto::decrypt` recognizes the `b"HRDR1\0"` magic header. Files that
  don't have it are treated as legacy plaintext-JSON and silently migrated
  on first load (the next `save_*` call rewrites them encrypted).

### Nothing held more than a day (Unreleased, `sources/sweep.rs`)

"We should not be holding on for things more than a day" (the user).
What a source keeps for convenience has a size bound and an age rule;
the user's content (clipboard history, pins, notes, secrets) is never
swept.

- **The sweep.** `app::keep::alarm` is a thread that asks for a repaint
  once an hour (`sweep::EVERY`) and once `VALUES_HOLD` after each hide.
  A hidden eframe window then runs `App::logic` alone (no egui pass,
  nothing painted); `PluckApp::logic` calls `tick`, which runs
  `Source::sweep(now, held)` on every source once an hour, shown or
  hidden. `now` is passed in: tests call `tick` with their own clock.
- **What is held** (`PluckApp::held`, an `InUse` per source): the rows
  shown and each row's level below, the open detail, and, while tucked
  or set aside, that view's level, rows and detail. A hidden panel that
  is not tucked holds nothing (the next show starts anew).
- **The arenas.** Kludge's, HTTP's and Issei's nodes are a
  `sweep::Arena`: ids handed out in order and never again, freed nodes
  removed from a map. A freed id only misses (`get` is None; indexing
  reads an inert `Item::Gone` leaf and counts a miss), so no stale id
  can name another row. `compact` (`kludge::keep`, `issei::keep`) marks
  what the tree, the source's own fields and `held` reach, follows each
  node's kids, the ids its item names and the maps kept under it
  (queries' answers, DB pages, narrowed S3 listings, an answer's
  sources), then frees the rest and drops every map entry kept under a
  freed node in the same step. It runs at each sweep, and when a tree
  source opens once the arena grew by `COMPACT_SLACK` (512).
- **Age rules.** Unused for `UNUSED` (24 h) with nothing held: Kludge's
  and Issei's levels, details, query answers, DB pages, S3 listings,
  tokens' expiry notes, presets and flow counts; Folders' list, git
  states and diffs; a Repos tree a day after it loaded (unless held),
  previews and searches; Artifactory's listing, with its names and
  numbers rebuilt from the listing kept. Finished runs (Kludge, HTTP,
  Issei, Folders) go a day after they started and past `MAX_RUNS` (32),
  the oldest first; one running, viewed or held stays. GitHub's cached
  answers past their 10 minutes go at each sweep. Footer lines nobody
  took are kept to the last 20.
- **Values** (`Source::forget_values`): `VALUES_HOLD` (5 min) after the
  panel hid, Kludge's profile values and Issei's project env values go
  and their levels list again when next shown. Revealed values already
  go on hide and tuck.
- No setting: the bounds are fixed.

### The panel's bands

The panel draws three fixed bands — the 38 pt header (search field,
`TEXT · MEDIA · PINNED · SECRETS`), the list (30 pt rows, `item_spacing.y = 0`),
the 20 pt footer (key hints or the Accessibility hint) — each in its own
`UiBuilder::max_rect`, so the window height is exactly
`panel_height(rows)`. Keyboard shortcuts are consumed at the top of the
frame with `InputState::consume_key` so the search `TextEdit` never sees
them (`lock_focus(true)` keeps `Tab` from moving egui focus). The search
box re-takes focus whenever nothing else has it. Slot hotkeys are not
labelled in the UI; `Snapshot::nth` defines their order. `Ctrl+,` hides
the panel and calls `main::open_settings` (until 2.9.0 Settings was a
second view inside this viewport).

### Settings as an app

`settings_app::run` takes `settings.lock` (a second copy reads the pid
in it, activates that app and exits), loads the config, and opens a
normal eframe window: decorated, resizable, `Pluck Settings`, 520×620,
and switches the process to the Regular activation policy so it gets a
Dock icon (the bundle's `LSUIElement` starts it as Accessory). It never
calls `platform::configure_window`, so it reports `AXStandardWindow` and
tilers tile it, unlike the panel. Edits go through `config::update`
(atomic save) and a `Reload` request; the daemon's `reload_config` logs
`config reloaded (<changed keys>)`. A poll thread refreshes the Daemon
section every 2 s (`Status` over the socket, `launchctl print`, the
log's start count) so the UI thread never blocks on either; buttons run
`launchagent::control_*` on a worker thread.

### The launcher: sources, views, `pluck menu` (3.4.0)

The panel is a dmenu-style picker whose first source is the clipboard
(plan: `docs/plans/pluck-launcher.md`). Decisions, with the reason for
each:

1. **A source gives rows for a query and acts on a picked row**
   (`sources::Source`; `Action` = `Paste`, `Pick(line)`, `Drill(id)`,
   `Signal { pid, force }`, `Refresh`, `Nothing`). Naming that boundary
   lets later sources (Apps, a `Run` list from `~/.pluck/menu.toml`,
   script sources under `~/.pluck/menu/`) be a `Source` impl plus a line
   in `Registry`. `Row` stays in `app.rs` because the painter needs the
   clipboard's thumbnails, pin dots and slot badges. `Registry` has
   typed fields rather than a `Vec<Box<dyn Source>>` because the panel
   drives a few source-specific things (the clipboard's snapshot, the
   process refresh and signals, the menu's answer); `sources()` and
   `get(id)` give the ordered trait-object view everything else uses.
   3.22.0: the root no longer lists `sources()`. Its shape is a table in
   `sources::root` (`Entry { label, hint, aliases, target }`, `Group {
   label, hint, members }`, `Target` a `SourceId` and an optional
   `Start`), because names and grouping are presentation and change
   together; sources keep their logic and `SourceId::log_name`. Root and
   group rows are `Row::Menu { node, alias }`, picked as `Action::Menu`;
   `View::Group { id, from_root }` lists a group's members, and
   `View::In.group` remembers the group a member came from (Left and Esc
   go member → group → root). Kludge is opened at a node with
   `Source::enter_at(Start)` (`KludgeSource::start_at` sets `base`, where
   its paths start), not split into sources, so its loads, runs and
   profile stay one. `root_len_on_show` counts entries and groups from
   cached detection (`sources::detected`).
2. **The clipboard moved, its behaviour did not.** `Tab` and the old
   `items()` body live in `sources/clipboard.rs`; the `Ctrl+p Ctrl+s Ctrl+n Ctrl+1–9
   Ctrl+Backspace` chords stay in `app.rs` (`clipboard_chords`), gated on the
   clipboard being the open source. `Ctrl+,` works in every view.
3. **Two ways in.** `Ctrl+Shift+v` / `pluck show` open `View::In { Clipboard,
   from_root: false }` (no root, no back); `menu_hotkey`
   (`Ctrl+Shift+Space`) and `ShowMenu` open `View::Root`. `←` (only
   with an empty search, so the caret still moves) and `Esc` go up only
   when `from_root`; otherwise `Esc` closes. `pluck show` while another
   view is up switches to the clipboard.
4. **The search hint is the breadcrumb** (`Search`, `Search Clipboard`,
   a menu's `--prompt`); the section strip is drawn only for a source
   with sections, and the search field takes the full width otherwise.
5. **Root search spans sources**: matching entries and groups (3.22.0:
   by label, else by an alias, the alias drawn dim after the label:
   `Cloud · kludge`), then up to 20 rows of each source's section 0,
   painted after the source's name in `pal.dim`, then the Browser's
   `Search <engine>: <query>` rows for 2 characters or more (built from
   the query as typed, not lowercased); `Enter` asks that row's own
   source what to do.
6. **`pluck menu` is dmenu.** The connection thread calls
   `menu::submit` (which answers any earlier pending menu `None`),
   dispatches `Event::Menu` and blocks on the channel; the panel answers
   with `menu::answer(seq, …)`. Sequence numbers keep a late answer for
   a replaced menu from reaching the new one. The `Menu` connection
   drops its read/write timeouts and the client reads with none. Exit 0
   pick, 1 cancel, 2 error. The lines are never logged: the log has
   `ipc menu` and `ipc menu (N lines): picked|cancelled`.
7. **A pick or Esc hands focus back** (`paste::hand_back_focus(true)`
   on a thread), so the shell that ran `pluck menu` is frontmost again.
   Hiding for any other reason (`Ctrl+Shift+v`, `Ctrl+,`, a slot key)
   cancels a pending menu without moving focus. Clicking elsewhere no
   longer does (3.22.1), nor does tucking it away (`Ctrl+Shift+h`).
8. **Window size before the first frame**: `rows_on_show` takes the
   event (clipboard section count, `2 + pending menu` sources for the
   root, the menu's line count).
9. **Processes** run `ps -x -U <uid> -o pid=,pcpu=,pmem=,comm=` on entry,
   every 2 s while open, and at the root while a search is typed (an
   empty root runs none, so the launcher opens without a `ps`). `ps`
   (about 30 to 40 ms for ~650 processes on this machine) runs on a
   worker thread since 3.31.3 ("plucks interface is feeling a little
   choppy": on the UI thread it froze 2 to 6 frames every 2 s while a
   root search was typed). `drive_lists` (before and after the keys
   each frame) takes a result that landed and starts a due one through
   `app::frames::OneRun`: one at a time, a due tick while one runs does
   nothing, the old list stays until the new one lands and the thread
   asks for a frame. `refresh_processes` only marks it due. The
   highlight follows the pid when the result lands (not the first one
   after opening: that starts at the top); a signal's result shows in
   the footer for 2 s; our own pid is refused (`processes::refusal`).
   A refresh is split in two: `ProcessSource::lister` (the command, for
   the thread; tests swap in a fake) and `apply` (on the UI thread).
   A frame of 50 ms or more logs `slow frame N ms: <phase> N ms, …; N
   rows` (phases of 1 ms or more, at most one line a second,
   `app::frames::SlowFrames`).
   3.32.0 (big lists, decision 49): `frame_ui` calls `drive_filter`
   before each rows build. `rows()` returns the cached `Rows` for a
   level whose source gives `rows_gen`, else builds (`build_rows`). Typed
   text over more than `BIG_LEVEL` entries returns what showed, while
   `drive_filter` waits `FILTER_PAUSE` and runs the source's `filter_job`
   on a `frames::OneRun` (a newer text sets `filter_stop`; `Enter` builds
   it on the frame; a source that gives no job is noted in
   `filter_refused` and built on the frame). `draw_list` uses
   `ScrollArea::show_rows` with `ROW_HEIGHT`, scrolls to the highlighted
   row with `scroll_to_rect`, and counts `drawn_rows`; the key column and
   the preview's "any code hits" check (`preview_hits`) are once per list
   serial.
10. **Notes (3.5.0, plan `docs/plans/pluck-notes-tatami.md`) are their
    own store**, not clipboard items: written on purpose, they must never
    be evicted. `notes.rs` mirrors `store.rs` (mutex, generation,
    `HRDR1` file) but saves on a worker thread, because the editor
    autosaves while someone types and `atomic_write`'s fsyncs would stall
    the UI thread.
11. **The editor is a panel mode** (`View::Note`), not a second window:
    the panel's placement, floating subrole (Tatami must not tile it) and
    theme come for free. It takes the full `panel_rows` height. Every
    way out goes through `commit_note`: `hide` (Esc, Ctrl+Enter,
    Ctrl+Shift+n again, a handoff to an outside editor), `tuck` and
    `enter_view` (Esc back to the list or the root) call it, and a 1 s
    debounce (`NOTE_AUTOSAVE`) saves
    while typing. Focus between the two fields is moved by id *before*
    they are drawn (`handle_note_keys`): the frame's events are split at
    the Enter/Tab, the typing before it is applied to the old field
    (`apply_typed`) and the rest reaches the new one. Without that,
    synthesized or very fast typing after `Enter` landed in the label
    (measured 2026-10-28 with System Events keystrokes).
12. **Tatami** is found once (`sources::tatami::detect`: `$PATH`,
    `~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin`, since
    launchd's PATH is minimal). Listing (`list-windows --all --json`
    and `list-monitors --json`, 0 to 70 ms together) runs on a worker
    thread like `ps` since 3.31.3 (`tatami::list`, `TatamiSource::lister`
    and `apply`), with an 800 ms timeout per command, so a wedged
    tatamid cannot hold the list stale for long. Tatami takes a window id only on
    `focus`, so an action hides the panel (no focus hand-back) and a
    worker thread runs `focus --window-id H` then the follow-up.
    `tatami_hotkey` is off by default (Tatami's overview owns `Alt+o`)
    and `bindings` skips it, with a log line, when no CLI was found.
13. **Containers (3.6.0, plan `docs/plans/pluck-containers.md`)** list
    on a long-lived worker thread (Processes and Tatami use a one-shot
    thread per refresh since 3.31.3): `podman ps` goes
    over ssh to the Podman VM and takes 0.2–0.7 s (1.5–3 s with the
    machine under load), `podman machine list` 0.5 s, `docker ps` 0.3 s.
    `drive_containers` (called before and after the keys each frame)
    tells the `Worker` to list every 2 s while the rows can be seen (the
    source is open, or a root search is typed) and to stop otherwise,
    takes in its `Update`s and keeps the highlight on the same container
    id. `list` runs the three commands on scoped threads (one after
    another, a stop took up to 3 s to show) with a 5 s deadline each
    (`command::run`). Until the first listing the list is a dim
    `loading…` line. A failed listing after a good one keeps the rows
    and shows only the error: a timeout while a container stopped
    emptied the list once and moved the highlight onto the machine row
    under the next key. Stop and start run on their own thread and
    trigger a listing; shell, logs and `podman machine ssh` hide the
    panel (no focus hand-back) and open a terminal from a thread.
    Docker's failure is quiet while Podman works (Docker Desktop's
    socket is usually missing; its `podman` context lists Podman's
    containers under the same 64-hex ids, so `merge` drops them).
    `containers_show_all` is config so `Ctrl+a` sticks; `containers_hotkey`
    is off by default.
14. **Terminal recipes** (`terminal.rs`). Ghostty `open -na
    Ghostty.app --args -e <argv…>`, kitty `open -na kitty.app --args
    <argv…>`, Terminal.app `osascript` `do script "<quoted line>"` +
    `activate`. Plyterm, measured 2026-10-28 against `ply` 2.5.1 and the
    user's zsh (oh-my-zsh, powerlevel10k, nvm, thefuck; `zsh -i -c exit`
    4.2–5.0 s):
    - `ply attach <s>` without a terminal runs the window in-process and
      blocks, so the window comes from `open -na Plyterm.app --args
      attach <s>` (a detached `ply attach` when the app is missing). A
      session left from an earlier open is closed (`pkill -f 'ply attach
      <s>$'`) and deleted first, so nothing is typed into a live shell.
    - `ply ls` lists the new session within ~0.2 s, but its shell reads
      nothing for 3–9 s. Text typed meanwhile can be lost, and the
      terminal's input queue holds about 1 KiB while the shell does not
      read: 25 lines of 144 bytes typed during startup lost 8 (the
      daemon's `ply send` also blocked while the queue was full). The
      earlier fix, a `: > marker` probe every 500 ms, overflowed it on a
      slow start, and each queued probe cost a prompt cycle (~0.4 s), so
      the shell came 6.7 s after Enter.
    - So the command goes in a script (`$TMPDIR/pk-<hex>`) and only `
      /bin/sh <script>` (~75 bytes) is typed, at 0, 0.5, 1, 1.5, 2.5,
      3.5, 5, 6.5, 8 and 10 s (ten copies stay under 1 KiB) until the
      script deletes itself (12 s limit; on timeout the window is closed
      and the session deleted). The script then waits for `<script>.go`,
      which `open_plyterm` writes after its last `ply send` returned, and
      calls `tcflush(0, TCIFLUSH)` (`/usr/bin/perl -MPOSIX`), so the
      extra copies never reach the command; a copy the shell had already
      read finds no script and fails harmlessly. Then `clear`, `trap :
      INT`, the command, `pkill -f 'ply attach <s>$'`, `ply delete <s>`:
      a dead last pane does not close a Plyterm window, and the INT trap
      lets the tail run after `Ctrl+c` ends `logs -f` (the trap resets
      to default in the child). Measured: 3.2–8.4 s from Enter to a
      shell in searxng, five of five, versus 6.7 s before; the ignored
      test `plyterm_live_the_command_reads_only_what_is_typed_to_it`
      checks the command's stdin gets only what is typed to it.

15. **Tree sources (3.7.0, plan `docs/plans/pluck-kludge.md`).** A
    source can be a tree: `rows_at(path, …)` for a path of child indices
    from its top. The panel owns the navigation (`View::In.trail`: the
    path and the selection of each level above, put back on the way up;
    a ScrollArea id per path, so each level keeps its offset), the
    breadcrumb hint (`crumbs`, cut from the left by `fit_crumbs` against
    the measured width), the search-start memory (`track_query`) and the
    detail view (`OpenDetail`, drawn in the rows band, title in the
    header). The source owns loading: `visit` each frame for the open
    level (and `visit_root` at the root) starts work on threads and takes
    finished work in; a `Waker` asks for a frame when it lands. Generic
    so later script sources can nest without new UI; flat sources keep
    the defaults (`rows_at` = `rows` at the top).
16. **Kludge's CLI as menus.** The tree is an arena (`Vec<Node>`); a
    row's id is its node's index, so details, copies and keys find what a
    row stands for. Lazy levels (`Load::Idle → Loading → Ready/Failed`)
    are cached for the open; `on_open` drops those older than 60 s, so
    the root search's HTTP and notes listings are reused by the next
    drill. A profile change bumps an epoch: work started before it is
    dropped when it comes back. Query levels debounce (300 ms notes,
    400 ms kg) and set the previous call's cancel flag, which kills its
    child (`command::run_with`); an answer for a query that is no longer
    current is dropped. Measured 2026-10-29 (Kludge 5.16.2): `http ls`
    18–49 ms, `notes ls` 18–42 ms, `profile list` 29–40 ms, `kg search`
    86–115 ms (the bundled model loads in each process), `http show`
    15–70 ms, `db list` 29 ms; Tokens' 48 `http show --json` four at a
    time take about 350 ms. Kludge prints `--help` on stderr, so a
    detail falls back to stderr when stdout is empty. Output is never
    logged; the log has `kludge: <verb> exit N in M ms`.
17. **Tokens are the presets, listed without fetching (3.8.0).** `http
    token` fetches when the cache is cold, so listing with it would log
    in to every provider. Tokens lists `http presets --json` (Kludge
    5.18.0; it never fetches): name, cached expiry, grant, host. A fetch
    (`http token --preset X --json`) is a run; its expiry replaces the
    listed one in the hint. (3.7.0 scanned every request's `http show
    --json`; that is gone.) A copied token or curl command goes through
    `paste::copy_text(_, false)`, which tells the watcher to skip it, so
    it never lands in history.
18. **Runs in the panel, not terminals (3.8.0).** The user had a pile of
    `pluck-*` Ply sessions from 3.7.0's held terminals. A send, a token
    fetch, Login, Logout and an index run through `Runner::stream`
    (`command::stream`: stdin null, no TTY, both pipes read on threads
    and handed over in arrival order) into a `Run` kept per `Item`, so a
    level loaded again (a new node) finds its row's run; the view is
    `RUN_ID | node`. The run's thread writes `RunOut` under a mutex; the
    panel reads it each frame (100 ms repaints while it runs) and the
    end comes back as `Payload::Ran` (handled whatever the epoch, so a
    profile change still reports it). JSON verbs' stdout is kept aside
    and parsed at the end: Login shows `logged in: …`, a token view the
    token (secret span), source and expiry. The token is stored only
    while `viewing`; `close_detail` drops it. Limits: send and token 120
    s, Login 90 s (Kludge's own login command gives up at 60 s), Logout
    10 s, index 600 s. Login is `cloud login [profile] --json` (no AWS
    calls); 3.7.0's `cloud check` probed ListBuckets, which the user's
    role cannot do, and is never used.
19. **Secrets masked until `Ctrl+e` (3.8.0).** `Body::Rich` spans can be
    secret; the panel draws `sources::mask` (8 dots and the last 4
    characters, only dots under 12) unless `PluckApp::revealed`, which
    `drop_detail` resets (closing, another detail, hiding). `Ctrl+c`
    copies `Body::copy_text` (the real text) with history off when a span
    is secret, unless the source copies something else (`copy_detail`:
    the token; `http show --reveal` for a request). Secret spans: a run
    of `http send -i` marks header values (`parse::secret_span`:
    Authorization, Proxy-Authorization, Cookie, Set-Cookie, any name
    with token / secret / key) and JSON string fields named with token /
    secret / password. `http show` is masked by Kludge; `reveal` runs it
    again with `--reveal` into `details[REVEAL_ID | id]`, removed on
    close. A clipboard Secret's view fetches the keychain value on a
    thread and drops it on close.
20. **Open Kludge types into the user's Ply session (3.8.0).** "dont use
    existing ply terminal. use your own renedered. lastly when it says
    open kludge it should ask for in what ply session and only open if
    one is open otherwise not." The level lists `ply ls` (a `FakePly`
    in tests), `pluck-*` left out; `Enter` is `terminal::type_into`.
    `ply` has no way to tell what a pane runs (checked `ply --help`,
    2026-10-30), so the hint warns that it types into the focused pane;
    `*` (attached) becomes `window open`. A code hit reaches the same
    level as child `PICK` of its query level; the panel's `Trail` keeps
    each level's typed text, so `Esc` brings the search back.
21. **Leftover sessions (3.8.0).** The Plyterm script deletes its
    session when the command ends; leftovers were sessions whose window
    was closed first. Plyterm's windows all live in one `ply` process,
    so the script's `pkill -f 'ply attach <s>$'` finds nothing; Pluck
    cannot close a window, but it can see that a session has none.
    `terminal::reap` deletes `pluck-*` sessions `ply ls` shows without
    `*`, at daemon start (`PluckApp::new`), before each Plyterm open and
    when Containers opens; any other name is never touched.
22. **Feature detection (3.8.0).** An older Kludge answers a verb or
    flag it does not know with its usage text and `unknown subcommand`,
    `unknown or malformed subcommand` or `unknown flag` (exit 1 or 2;
    fixtures `kludge-old-*.txt` from 5.17.0). `parse::needs_newer`
    matches those, not a bare `unknown` (an unknown preset prefix is an
    ordinary error), and `call` turns them into `NEEDS_NEWER`, shown as
    a dim row that does nothing, or as a run view's one line.
23. **Kludge busy work (3.9.0).** "can i use kludge import into
    collections maybe edit env those kind of things". Measured against a
    scratch store: Kludge's CLI takes `KLUDGE_DB_PATH`, and with
    `XDG_RUNTIME_DIR` and `HOME` in a scratch directory it finds no
    server socket and writes that file (with a server, `http import`
    saves through the server into the real store); Kludge's own tests
    isolate the same way. `http import` and `http run` reject `--help`,
    so their output was learned that way. An import is a run
    (`RunKind::Import`); its stderr's `imported …` line is the footer's,
    and when it ends HTTP loads again. `visit` loads every lazy level on
    the path, and `rows_at` shows `loading…` for a path under a level
    loading again, so the open `Import file…` level comes back by
    itself; the two import rows sit before the collections, so a new
    collection does not move them. `Item::Folder` carries
    `collection/folder`, which `http run` takes (`--env`, not
    `--profile`, for the profile). A run or send whose collection name
    has `REAL AWS` is armed by the first `launch` and started by a second
    within `CONFIRM` (3 s); any other run disarms it; the guard is in
    `launch`, so the row, its detail and a root search hit all pass it
    (3.8.0 had none). A run's coloured error report (`Error:` / `0:` /
    `Location:`) is replaced by `parse::error_text` of it.
24. **A profile's keys (3.9.0, Kludge 5.19.0).** `profile show <name>
    --all --json` builds `HTTP` and `Env` groups of `EnvKey` rows; the
    values live in `KludgeSource::env` (by profile), never in the arena's
    nodes (which outlive a level). Kludge 5.19.0 marks each row
    `masked` when its `value` is the mask `********` (a stored `secret`,
    or a plain key whose name looks secret); `masked`, not `secret`,
    decides whether the value here is real (`real_value`; `find_value`
    refuses a masked one, so the mask is never copied or pre-filled).
    `EnvEntry::hide` (masked or secret) draws a row hidden and survives a
    `--reveal` answer (`keep_hidden`), where nothing is masked.
    `Ctrl+e` refetches with `--reveal`; `unreveal` puts `********` back
    in every hidden row and loads the level masked again, on a second
    `Ctrl+e`, on leaving the profile's subtree (`visit` checks
    `env_scope`) and on `on_hide`. An edit fetches the real value with
    `--reveal` (`take_edit_value`, polled by the panel), the panel's
    field holds it (`Mode::KeyValue` since 3.12.0, `KludgeValue` before; a password field for a secret
    until `Ctrl+e`), and `save_edit` sends it on stdin through
    `Runner::run_in`; `profile set` and `unset` always get `--http` or
    `--env` from the group (without one Kludge guesses from a unique
    existing key). The field never feeds a source's query (`drive_trees`
    passes an empty one outside `Mode::Search`) and is cleared on `Esc`,
    on save, on hide and on any view change. Until Kludge 5.19.0 the
    verbs are unknown (`profile: unknown or malformed subcommand`, exit
    1; 5.19.0 says the same to a verb it lacks with exit 2; fixtures
    `kludge-old-profile.txt`, `kludge-unknown-verb-5.19.txt`) and the
    level is one dim row. A missing key on `unset` (exit 1, `` `NOPE` is
    not in the env part of profile … ``) is an ordinary error.
25. **A DB table's data (3.10.0, Kludge 6.2.0).** "the database view
    does not actually show data". A table (`Item::DbTable`, from `db
    list`; the `fts_*` lines after `total` are skipped) is a
    `Kids::Query` node with its own state, `DbRows` in
    `KludgeSource::db`, not a `QueryState`: an empty query lists too,
    and pages append. `drive_db` lists the first page at once and a
    typed key prefix after `DB_DEBOUNCE` (300 ms), `db rows <table>
    [--prefix <q>] -n 200 [--after <key>] --json`; a new prefix bumps
    `seq` and kills the call on its way, so an older page is dropped
    when it lands. `next` makes a `more…` row (`Item::DbMore`, `Op::More`
    to the panel, `more_rows`), replaced in place by the next page, so
    the highlight lands on its first row. The table's crumb carries its
    `db list` line instead of a dim header row, which the selection
    would start on. Kludge masks every preview; a `masked` one is drawn
    as `••••••••`. A key that is not text comes as `hex:<hex>` and goes
    back to `--prefix`, `--after` and `get` as it is; Kludge matches it
    by whole bytes (`hex:0` finds nothing, `hex:00` does), so
    `parse::db_prefix` sends a half-byte prefix without its last digit
    and `table_rows` keeps the rows whose key starts with the typed
    text. An 8-byte key that reads as microseconds between 2000 and 2100
    (`http/history`'s) gets its UTC time first in the hint
    (`parse::time_key`; the label stays the key, so typing and copying
    still match it). A masked `db get` says `db get: secret values
    masked (--reveal shows them)` on stderr with exit 0, not an error.
    `Enter` on a row is `db get <table> <key> --json` into
    `details` as `DetailState::Value`, through `Runner::run_cap` with a
    16 MiB cap (a cut JSON answer would not parse), shown cut to `CAP`
    (`value_body`); the value is dropped on close. `masked` decides, as
    for a profile's keys: a masked value is a secret span (Kludge's
    `********` is inside it, never the value), `can_reveal` is true, and
    `reveal` fetches `--reveal` into `details[REVEAL_ID | id]`, dropped
    by `close_detail` (Esc, another detail, the panel hiding).
    `copy_detail` always answers for a row: the real value when one is
    here (`db_value_here`), else a `--reveal` fetch; `real_db_value`
    refuses a masked answer. Copies go through `copy_text(_, false)`. A
    row's `Ctrl+c` copies its key. Nothing calls `db delete`, `drop` or
    `compact`. Kludge 6.0.1 answers the new verbs with its usage error
    (`db: unknown flag --json` / `--reveal`, exit 1; fixtures
    `kludge-old-db-rows.txt`, `kludge-old-db-get.txt`; 6.2.0's unknown
    `db` verb is `db: unknown or malformed subcommand`, exit 2,
    `kludge-db-unknown-verb-6.2.txt`; its ordinary errors, exit 1 `` no
    table `x` (kludge db list names them) ``, `` no row `k` in `t` ``,
    `<name> is a full-text index, not a table`, and `-n 0`'s usage, exit
    2, are shown as Kludge says them; the other fixtures are 6.2.0's
    output on a scratch store with fake values), which
    `needs_newer` already knows, so a table's level is the one dim row.
26. **The Import curl form, and names with `/` (3.11.0).** "it created a
    collection called curl which did not even show in pluck". Kludge
    names an imported `curl -X POST …/v1/orders` `POST /v1/orders`, and
    `http ls` prints its path `curl/POST /v1/orders`; `http_tree` split
    every `/`, so the request sat under folders `POST ` › `v1` that do
    not exist. kludge-99 confirmed the import is not async (with a server
    it writes SQLite before it answers), and a scratch server measured
    the same. Kludge 6.4.0's `collection` / `folder` / `name` fields
    key the tree; without them `path_parts` ends the folders at the
    first segment that starts with the method and a space, or is empty.
    A reload asked for while HTTP is being listed marks it `stale`
    (`loaded` drops that answer and the level lists again); before,
    `ran` reset only a `Ready` level. The form is a panel view
    (`View::ImportCurl`, like `View::Note`), 14 rows whatever
    `panel_rows`; its text, preview and refusals are the source's
    (`form::ImportForm`, so threads report through `receive` like any
    level), its focus the panel's (`FormUi`), moved before the fields
    are drawn with `apply_typed` for keys typed earlier in the frame
    (3.5.0's fix). Answers for the form (`Target::Form(seq)`,
    `Target::Support`) are taken whatever the epoch, and a preview or
    import that is not the current `seq` is dropped. `http import
    --help` is asked once per run: 6.3.1 says `unknown flag --help`, and
    `--curl - --dry-run` `--curl takes one argument` (`old_import`, which
    `needs_newer` does not match); either makes the form command-only,
    importing into `curl` as before and finding the request from the
    `request `…` added to the … collection` line. The dry run and the
    import send the command through `Runner::run_in` on stdin; the dry
    run is debounced 400 ms and killed by its cancel flag when the
    command changes. After an import the panel opens Kludge at HTTP
    (listing again) and `take_jump` walks the new listing to the
    request with the answer's `path`, giving the trail and the row; the
    trail's `above` holds each level's child index, so `Esc` goes back up
    with the group highlighted. A refusal goes under the field its words
    name (`refusal_about`); a taken name offers `--replace` when `--help`
    lists it, until the collection, folder or name is edited. Config
    `kludge_import_collection` is the collection last imported into
    (`config::try_update`, which a unit test's panel, with no loaded
    config, skips). 6.4.0 (measured on a scratch store): a refusal is one
    plain line naming the flag first (`http import: --collection `a/b`:
    a collection name has no /`, `--folder `a//b`: an empty folder name`,
    `--curl: the command starts with `curl``, `--name: a name, not
    empty`, exit 2 with the usage after it, which `error_text` now stops
    at; a taken name `request `x` already exists in shop/orders (--replace
    overwrites it)`, exit 1), so `refusal_about` reads the flag. A `/` in
    the collection and an empty folder part are refused by the form
    before Kludge is asked. Collection and folder names match ignoring
    case (`--collection Shop` imports into `shop`), so `is_new` and the
    suggestions compare that way. Kludge trims each folder part and the
    slashes at the ends. The dry run's `url` has no query (`query` has
    it). With a server the command goes over the socket (6.3.1 used a
    temporary file).
27. **Searches where you type, and Ask Kludge… (3.11.1).** "none of the
    searches work … nothing shows any results." The query levels ran
    (an app test typing through egui's text event, and 6.6.0 on a
    scratch store, both list hits), but the log showed where the user
    typed: at the root (`http ls` and `notes ls` only, `visit_root`) and
    at Kludge's top (`profile list`, then the panel shrank to one row,
    `No matches.`). There `rows_at` only ran `search`, which matches the
    loaded rows' text and skips `Kids::Query`, and the root's `rows` only
    the HTTP requests and note titles; no verb ran. Now `visit` at the
    top also drives Ask Kludge… (`QueryKind::Ask`) with the typed text
    and `rows_at` lists its rows below the menu matches, and the root's
    `rows` starts with an `ASK_ID` row (`Op::Ask`: the panel opens Kludge
    at Ask Kludge… with the root's text). Ask's three `AskPart`s
    (`kg search`, `notes search --related`, `notes search`) run on their
    own threads under one cancel flag (`Target::Query { part }`), each
    answer kept per part (`QueryState::parts`, `Hits`); `ask_rows` lists
    Code, then the related notes, then the text search's notes the
    related one missed (a note both found once, `· text`), tagged from
    `parse::Scored`. Every search keeps Kludge's stderr line
    (`parse::stderr_note`): shown dim above the hits (`vectors
    unavailable: …`) or in their place (`nothing matches …`); an empty
    code search with nothing said asks `kg roots` (`nothing indexed
    yet`). An embedding search's empty or failed row is the one
    `Item::EmbedCheck` node (dim, `Enter: check embeddings`): `kludge
    embeddings check` in a run view. 6.6.0 answers an unknown top verb
    with `unknown argument "ask"`, which `needs_newer` now matches. The
    Answer row (`Item::Answer { q }`, a run per question) is asked for
    once per run (`ask --help`; `unknown argument "ask"` means no); with
    `ask` it sits on top and `Enter` runs `kludge ask <q> --json`, the
    JSONL drawn as it comes (`parse::ask_event`) and its `source` lines
    rows under it when it ends (`answer_sources`); without, a dim line at
    the bottom, so the first hit stays the selected row. `kludge ask`
    and `embeddings check` are written from kludge-99's announcement and
    tested on the fake only (3.12.1: the check is measured on 6.8.0,
    note 29). The `kg` verbs run on Enter show their
    stderr dim below stdout (`run_spans`). `PluckApp::frame_ui` is
    `eframe::App::ui` without the window setup, so tests run whole
    frames with `Context::run_ui` and type with `egui::Event::Text`.

    At work "a ton of options none of them really return anything",
    while `kludge kg search auth` answers there. The query levels use the
    same `Runner` (`spawn` → `self.runner`, `Bin(detect())`), binary and
    environment as `http ls` and `notes ls`. Every parser was checked
    against 6.6.0's real output on a scratch store (fake data,
    `kludge-6.6-*.json`, one test per verb): `http ls`, `notes ls`,
    `notes search` (text and `--related`), `kg search`, `kg symbol`, `kg
    roots`, `kg hub --all`, `kg deps`, `db list`, `db rows`, `db get`,
    `profile list` all read; `kg show`, `why`, `neighbourhood`, `links`,
    `http show` and `notes show --raw` are shown as text, no parser. So
    nothing failed silently here; to see what differs at work, Check
    Kludge (the last top row) and `pluck doctor kludge` run `kludge
    --version`, `kg roots --json`, `kg search test --k 20 --json`, `notes
    ls -n 0 --json` and `http ls --json` through the same runner (the CLI
    asks the daemon over the socket, `Request::DoctorKludge`, so its
    environment is launchd's, then runs them itself): the argv, exit
    code, time, stderr (300 characters, ANSI gone, a secret-looking line
    masked), stdout's size, its first 200 bytes only for `--version`, `kg
    roots` and `http ls` (URL queries cut), whether Pluck's parser reads
    it, and PATH, HOME, XDG_RUNTIME_DIR, the cwd and `KLUDGE_*` (a path's
    value, any other only `is set`). A level whose answer does not parse
    says `couldn't read Kludge's answer (<serde's error>)` and the log
    names the verb and the error (`read`); a failed call's row ends `(exit
    N)` (`with_code`); every call's log line has, on failure, the first
    stderr line (`log_line`, masked when it looks secret), and a call
    that cannot start says `did not start: <error>`, in the log and the
    row. A daemon started with `env -i HOME=<scratch>
    PATH=/usr/bin:/bin:/usr/sbin:/sbin` finds `kludge` only in
    `~/.local/bin`, `/opt/homebrew/bin` or `/usr/local/bin`: elsewhere the
    Kludge source is off (`kludge: no kludge CLI …` in the log).

29. **Kludge 6.8.0's embeddings (3.12.1).** Kludge 6.7.0 and 6.8.0
    changed what a vector search says, added `kludge embeddings check
    [--json]`, and made a 6.8.0 server re-embed a store written by
    another model by itself. Measured on a scratch store (fake notes, a
    fake 300-file code root; `KLUDGE_CONFIG_PATH` naming ollama's
    `nomic-embed-text`, then `llama3.2:1b` (2048-dim) for a real
    mismatch, an endpoint on port 1 for an embedder that does not
    answer, and a `bundled` model that is not there for a failed probe):
    - `kg search` and `kg neighbourhood` fall back, exit 0, with the
      text hits and `kludge: vectors unavailable: <why>; text matches
      only` on stderr (the `kludge: ` prefix was not in kludge-99's
      announcement). `notes search --related` does **not** fall back: it
      exits 1 with `embed: …`, `embeddings unavailable: …` or
      `` sqlite search: `notes/items` holds 768-dim embeddings, the query
      has 2048 ``, also during a server's re-embed. A dimension mismatch
      with no server fails `kg search` too (exit 1, `vec search: …`).
      During the code index's re-embed `kg search` answers what it has,
      with `index: upgrading in the background (0 repos left) - results
      may be partial until it ends`.
    - `embeddings check --json`: one pretty-printed value (`embedder`,
      `probe`, `tables`, `verdict`, `fix`), exit 0 when ok and 1 on
      `mismatch` or `failed`, the JSON on stdout either way; exit 2 is
      a usage error. A failed probe can come with mismatched tables (the
      bundled case). `cli::call` keeps no stdout on a non-zero exit, so
      the check is read through `cli::answer` (it collects `stream`'s
      pipes; Issei's `lint --json` now uses it too), and in a run view
      through `RunKind::Check` keeping stdout aside as JSON. A Kludge
      whose check has no `--json` (`unknown flag `--json``, the words
      6.8.0 uses for any unknown flag) is asked again without it and its
      text shown as is; one with no `embeddings` verb (6.6.0) is
      `needs a newer Kludge`.
    - `server status` has no `--json` (the flag is ignored). Under
      `embeddings: <backend> <model> (<dim>-dim|dim unknown), <state>`
      (`remote`, `resident, last used …`, `unloaded`, `failed: …`) there
      is a line per vector table ending `ok`, `MISMATCH - queued`,
      `MISMATCH - re-embedding n/m` or `MISMATCH - waiting: …`; later
      `embeddings: re-embedding <table> for <model>: n/m` (`re-embed
      waiting - …`, then `re-embedded for … (9s)` for a while) and
      `index: re-embedding (i/n) (<repo>)`. 404 notes re-embedded in
      about 9 s with nomic, 15–20 s with llama3.2:1b. The check runs in
      its own process and does not ask the server, so while the server
      re-embeds it still says MISMATCH and to restart the server.
    - `db list` appends `(768-dim, nomic-embed-text)` to a vector table;
      `db_tables` kept only the first word (`(768-dim,`); it keeps the
      rest of the line now. `vec/meta` is a new table.

    So: a vector search's answer goes through `vector_why` on its
    thread. When the answer failed, was empty or fell back, or the last
    status showed a re-embed (the `reembedding` flag, so the line
    follows the progress and goes when it ends), it asks `server
    status` (12–22 ms); a re-embed of the search's table (`QueryKind::
    table`) becomes a dim `re-embedding …: N% (n/m)… results may be
    partial until it ends` row. The code index's own re-embed is left to
    Kludge's note. Otherwise an empty or failed answer runs `embeddings
    check --json` (cached a minute in `checked`, since it embeds a
    probe) and a mismatched table becomes `embeddings check: <table>
    <detail>; <fix>` (the fix only for a mismatch: a failed probe is
    already the search's own line). Both rows run the check on `Enter`.
    The Check embeddings view (`EmbedCheck::lines`) draws the embedder
    and probe, a row per table led by its verdict (`ok`, `empty`,
    `unknown`, `MISMATCH`), the verdict, a `server` row when `server
    status` shows a re-embed (whose fix, start the server, is then
    replaced by `none needed`), and the fix. A parsed check is a result
    (`ok`), whatever its exit code. The doctor adds the check's
    `summary` and `server status`'s, never the probe's error (it holds
    paths) or the store's path. Fixtures: real 6.8.0 captures with the
    scratch paths shortened to `/tmp/pluck-scratch/…`;
    `kludge-embeddings-check-assumed.json` (a table written before 6.8.0,
    `model` null) and the `waiting` status follow kludge-99's field
    rules, and `kludge-old-embeddings-check-json.txt` is 6.8.0's own
    answer to an unknown flag with `--json` put in.
28. **Issei (3.12.0).** "lastly can we also build a last tab called
    issei. it is another product i have." Issei 1.4.0 grew a CLI for it
    (`--json` listings, `env show | set | unset`, `launch --json`), and
    1.5.0 a `restore` that stops what a killed launch left running; the
    source is plan `docs/plans/pluck-issei.md`, built like Kludge's
    (decision 16). What the two share is in `sources/cli.rs` and
    `sources/env.rs` rather than copied: the runner and its logging, and
    a level of keys. A Kludge profile and an Issei project are both a
    *scope* of `Envs` (Issei's *part* is `<env>/<app>`), and the panel's
    edit modes became `Mode::KeyName` / `Mode::KeyValue` over the open
    source's `KeyEditor`, with `Ctrl+e`, `Ctrl+n`, `Ctrl+Backspace` in a
    key level going to it (`PluckApp::key_chords`). An `env set` passes
    `--secret` / `--plain` only when `Ctrl+s` changed the flag: Issei
    sets it in every env of the app, and names a new key's by itself.
    `issei --version` is asked once per open (kept 60 s); below 1.4.0
    a level that needs the verbs is the `needs a newer Issei (1.4.0 or
    later)` row without a call, and clap's usage error from any call
    becomes the same row (`cli::needs_newer`). `lint --json` exits 1
    with errors and still prints the JSON, so it is read through
    `stream` (`call_stdout`), which keeps stdout whatever the exit code.

    **A launch** is a run kept by the source (`launch.rs`), so it
    outlives its view and the panel hiding; the child is the daemon's
    (stdin closed). `command::stream_term` has no deadline and stops it
    with one SIGTERM when `stop` turns true, then waits, never SIGKILL
    (Issei's own teardown kills its apps after its grace); the view says
    `still stopping…` after 20 s. Each JSONL line is turned into a run
    line as it comes (`api  up`, `web  | …`, `torn down · 1 file
    restored`); app output past 1 MiB drops its oldest lines, the events
    never. A pre-flight-warnings refusal (exit 1, warnings, no `planned`)
    sets `needs_force`: `Ctrl+Enter` runs it again with `--force`. A
    prod launch and Restore after a crash take a second `Enter` within
    3 s (`cli::Armed`).

    **PATH.** Measured: with launchd's PATH (`/usr/bin:/bin:/usr/sbin:
    /sbin`, the daemon's, `launchctl print`) a launch fails pre-flight
    (`` `npm` not found ``). Asking the login shell (`zsh -lic`) would run
    the user's dotfiles from the daemon, so a launch gets config
    `issei_path`, else `launch::launch_path`: the tool directories that
    exist (`~/.local/bin`, `~/.cargo/bin`, nvm's default node, `~/.bun`,
    `~/.deno`, `~/go/bin`, Homebrew, `/usr/local/bin`), then the daemon's.

    **Pluck's own end.** A SIGKILLed parent leaves Issei's apps running
    and, measured, an orphaned `issei` whose stdout broke stopped its
    apps but left the `.env` replaced (`issei restore` then said
    `restored 1 file(s), stopped 0 app(s)`). So live launches' pids sit in
    `LIVE`, a fixed table of atomics: `quit_now` calls `stop_all` (SIGTERM,
    up to 4 s), and the daemon installs `on_sigterm` when Issei was found:
    SIGTERM to each live launch, `waitpid(WNOHANG)` polls for up to 4 s
    (launchd's `exit timeout` for the job is 5 s), two static lines on
    stderr, then the default action. Only async-signal-safe calls.

    **No restore at start (3.12.0; resolved in 3.13.0, decision 29).**
    `issei restore` with nothing open is cheap (30 ms, `nothing to
    restore`), but Issei 1.5's `runs` table has no owner:
    `restore_open_runs` treats every run without `ended_at` as crashed,
    so a launch running right then in Issei's TUI or a terminal would be
    stopped and its files put back. Pluck therefore only offered **Run ›
    Restore after a crash** (press twice, refused while one of its own
    launches runs) and asked Issei to record the owner.
29. **Issei 1.6.x (3.13.0).** Issei 1.6.0 records each run's owner (the
    issei's pid and start stamp in `runs`), and `restore` acts only on
    runs whose owner is gone; a row from before 1.6.0 has none and counts
    as crashed. `restore [--dry-run] --json` prints one object (`runs`
    with `owner {pid, alive} | null` and `action restore | skip`), 1.6.1
    adds `--run <ID>` (repeatable; an id that is not open fails before
    anything is touched with `issei: no open run 7, 9 (…)`, exit 1, text
    only). So decision 28's blocker is gone, and **the daemon restores at
    start** (`restore.rs`, its own thread, after the SIGTERM handler):
    `--version`, `restore --dry-run --json`, then `restore --json --run
    <id>…` of exactly the runs `OpenRun::crashed` picks (`action
    restore` and an owner with `alive: false`). A run with no owner is
    never restored unasked: it could be a launch in Issei's TUI or a
    terminal that a pre-1.6.0 issei started. With 1.6.0 (no `--run`) the
    restore runs only when nothing restorable is ownerless. It is
    skipped while `launch::live()` counts a launch of Pluck's (asked
    before the dry run and again before the restore; Issei's owner rule
    covers the rest), and a scratch, isolated daemon skips it unless
    `ISSEI_HOME` names a store. A `no open run` answer is a race (the run
    closed after the dry run): the dry run is read once more, never a
    failure. The log gets `RestorePlan::summary` (counts), never an error
    (they name paths). **The Restore row** becomes a level on 1.6.0: one
    row per open run from the dry run, then `Restore N runs` (press
    twice) running `restore --run <ids> --json` as `RunKind::RestoreJson`,
    drawn from the plan at its end (a line per run, the summary, each
    error). Any restore's end idles the level, so the dry run is read
    again. **`env set | unset --json`** (1.6.0) are read into the text
    answer's own line (`set_said`, `unset_said`), the text kept for 1.4
    and 1.5 (`at_least(OWNER_AWARE)`). **`stopping.signal`** (1.6.0: a
    headless launch tears down when its parent exits or its stdout
    closes, handling EPIPE) reads in words (`stopping_words`). Issei's
    own **`launch_path`** setting (Settings tab; stored JSON-encoded in
    `settings`) wins over the PATH Pluck passes: measured, a launch
    under launchd's PATH passes pre-flight with it set and fails without.
30. **Issei 1.6.2 (3.13.1): a restore's errors are a result.** `restore
    [--run ID …] --json` exits 1 when `errors` is not empty and still
    prints the whole object (stderr empty); a lost backup is such an
    error (`<target>: backup <path> is gone and the file still holds
    what issei wrote; the original is lost`), and so is a dir it cannot
    write (`<target>: Permission denied (os error 13)`). An exit 1 whose
    stdout parses as the plan is therefore read as a result, in the run
    view (`answered` in `run_thread`: `o.ok`, the end `1 error · exit 1
    · …`) and at start (`call_stdout`, `Auto::Restored { errors }`); an
    exit 1 with no JSON stays a failure (a store error) or `no open run`.
    `restored` counts the files put back, so `counts` says `no file put
    back` when it is 0 with errors. Issei keeps such a run open with
    only the failed file, and its next dry run lists that file with no
    error and `would restore 1 file(s)`; so Pluck keeps the last
    restore's errors by run (`not_put_back`: each error naming one of
    the run's targets): the source's own after a restore there
    (`Payload::Ran.failed`), else the restore at start's (`noted`, a
    static the daemon's `at_start_with` sets; `auto`, which tests call
    side by side, does not). The row's hint starts with `1 file could
    not be put back: fix it by hand, then restore again`, and its
    detail shows the error. The log never gets an error's text (paths).
    1.6.2 also reads `apps[].running` for a live run and matches npm by
    file name, so an orphaned npm app is stopped.
31. **`kludge ask` (3.14.0, Kludge 6.10.0) and Kludge 6.11.0.** "ask
    questions about data, code, whatever it has in its vector db".
    Measured on a scratch store: fake notes, a fake code root, one send
    to a throwaway server on 127.0.0.1. The agent was Kludge's
    in-process `echo` kind, or an `ollama` agent on the local
    llama3.2:1b. Both are free, and no hosted model was called.
    - **What Kludge does.** `ask - --json` reads the question from
      stdin, so it is never in argv. The output is JSONL, `type`
      first, one object a line, flushed per line: `text` chunks, then
      `source` (`kind`, `ref`, `score`), then `done` (`agent`), or
      `error` (`message`) as the last line with exit 1. stderr has
      `ask: <why>` on a failure, and the notes `vectors unavailable:
      …; text matches only` (bare), `ask: code and notes unavailable:
      …` and `ask: nothing in the store matched; answering without
      context`.
    - **Refs.** A note's ref is its title (`notes show` takes a title).
      Code is `<root name>:<path>:<a>-<b>`, plus two spaces and the
      symbol when it has one. HTTP is `<METHOD> <url>  #<history id>`.
    - **Scores.** Code's score is a cosine. A note's is the fused rank
      (~0.016), and an HTTP row's is 0.
    - **Detection.** `ask --help` prints the usage. 6.6.0 says
      `unknown argument "ask"` (`parse::ask_known`).
    - **Run kind.** An ask is `RunKind::Ask`. `RunOut::ask`
      (`run::AskOut`) takes its stdout event by event, so the view does
      not parse JSON each frame, and an unknown line stays a line. At
      the end, when a source is code, the run's thread asks `kg roots
      --json`: a code ref names its root by its last path part, and
      `parse::ask_source` needs the root to make an ordinary
      `Item::Hit`. Under no known root, a code ref becomes `kg show`
      (with a symbol) or an `Item::AskSource` that says so.
    - **The rows.** `Item::History` is `http history show <id>`, drawn
      as a send is (`secret_span` hidden until `Ctrl+e`). The `Ask:`
      row's node is made once per question (`ask_nodes`) as it is typed,
      so it is there before the searches' debounce; only `Enter` (or
      `Ctrl+Enter`) runs it. `last_answer` feeds the empty level's
      `Last answer:` row. `ask_spans` draws the view: the stderr notes
      dim (the failure's own `ask: <message>` line left out, since the
      error event says it), the text, then the failure
      (`ask_failure`), or the sources dim. `copy_answer` copies with
      `paste::copy_text(_, false)`.
    - **Logging.** The log line is special-cased. It holds the exit
      code, the time, the sources per kind and the agent (`kludge: ask
      exit 0 in 2432 ms · sources note 6, code 8, http 1 · agent tiny`),
      and never stderr, since a failure can quote retrieved text.
    - **The doctor.** It runs `ask --help`, never a real ask. It reads
      the agent from `[search] ask_agent` (`parse::ask_agent`, one key
      read from the TOML text), from the `KLUDGE_CONFIG_PATH` file
      (which wins over the store), else from `config export config`.
      Its stdout is kept in memory only.
    - **6.11.0: status.** `server status --json` gives `{"server":null}`
      and exit 1 with no server, and exit 2 on an unknown flag. 6.8.0
      ignores the flag and prints its text. `read_server_status` tries
      the JSON, then the text in the same answer, then a call without
      the flag. `server_status_json` maps the JSON onto the text's
      `ServerStatus`, worded as the text is. It reads `store.path` and
      `sessions` but never keeps them.
    - **6.11.0: re-embeds.** A table being converted is `re-embedding
      n/m`, without `MISMATCH - `. `reembed_line` reads both, and leaves
      the code table's to Kludge's own `index: re-embedding (…)` note
      on a code search, so it is not said twice. The check's
      `reembedding` verdict, while the server converts, is healthy:
      `verdict_word` is `re-embedding`, the tables' `progress` is shown,
      and the fix is `none needed`.
    - **6.11.0: fallback rows.** `notes search --related` now falls back
      like `kg search`. The fallback rows carry `"vectors": false`;
      `Scored::text_only` and `Found::text_only` show `text` in place of
      the 0 score (`Code · function text`, `Notes · text`).
      `stderr_note` skips the bundled model's `embeddings: loaded …`
      line. `db list`'s `(2048-dim, llama3.2:1b, re-embedding 288/307)`
      was already kept whole.
32. **Issei 1.6.3 (3.14.1): a file's state.** Every `runs[].files[]`
    entry has `state` (`backup` | `delete` | `resolved` | `lost`, the
    dry run too; a restore's answer keeps the state found before it
    acted), and the plan has `resolved` and `lost` beside `restored`
    (now only the files put back or deleted). All three are optional
    (`RunFile::state: Option<FileState>`, `#[serde(other)]` for a state
    not known yet; `RestorePlan::resolved` / `lost: Option<u64>`), so
    1.6.0–1.6.2 parse as before. The Restore level reads LOST from the
    dry run (`OpenRun::lost`: `1 file LOST (backup gone): fix it by
    hand, then restore again`, `lost_files` on the Restore row); the
    detail shows each file's state (`RunFile::text`). `counts` adds `, N
    back already` and a dry run's `, N LOST (backup gone)` or a
    restore's `, N not put back`, and says `no file put back` (`no file
    to put back`) whenever `restored` is 0; `summary` no longer adds `,
    N error(s)` when `lost` counts them. Measured: a real restore's
    `lost` also counts a dir it cannot write (`Permission denied`), and
    the next dry run calls that file `backup`. So the 3.13.1 note of the
    last restore's errors (`restore_failed`, `noted`) stays, narrowed
    by `OpenRun::failed` to files the dry run still has to put back
    (not `lost`, which it says itself, nor `resolved` since); the run
    view's lines use the unfiltered `errors_about`. The restore at start
    still acts on every `crashed` run whatever its files' states: an
    all-`resolved` run is closed by it, a `lost` one has its apps
    stopped and stays open; `Auto::Restored { lost }` logs `lost N`,
    never a path.
33. **Issei 1.7.0 (3.14.2): outcomes and the last error.** A real
    restore's `runs[].files[]` has `outcome` (`put_back` | `deleted` |
    `resolved` | `lost` | `error`, null in a dry run and for a skipped
    run) and `error` (the message, without the target); every file has
    `last_error`, which a dry run shows until the file goes back. All
    optional (`RunFile::outcome: Option<Outcome>`, `#[serde(other)]`),
    so 1.6.x parses as before. With outcomes, `counts` is
    `outcome_counts` (put back, deleted, back already, LOST, errors, each
    on its own; `summary` adds only errors about no file, `, N other
    error(s)`), and a run's line is `OpenRun::done`. Without them (1.6.x)
    nothing changed, `not put back` included. The dry run's
    `last_error` is the row's `last restore failed: <short_error>: fix
    it, then restore again` and the detail's line under the file
    (`RunFile::last_failed`: not for a `lost` file, which its state
    says, nor a `resolved` one, which keeps its old `last_error`,
    measured). So with 1.7.0 the 3.13.1 note is not used:
    `IsseiSource::restore_failed` is empty when `at_least(OUTCOMES)`,
    and the restore at start notes nothing (`Auto::Restored { told:
    true }`, its summary `RestorePlan::summary`). The note, `names`,
    `not_put_back` and `errors_about` stay for 1.6.0–1.6.3, which have
    no `last_error`. A restore's answer gives each file's `last_error`
    from before it acted; only `outcome` is read there.
34. **Kludge 6.12.0 (3.14.3): what Kludge now does itself.** Measured
    on a scratch store (fake secrets such as `Bearer fake-token-123`,
    sends to a throwaway server on 127.0.0.1, the `echo` agent); the
    fixtures are `kludge-6.12-*`.
    - **History masking.** `http history show` masks secrets: an
      Authorization or Proxy-Authorization keeps its scheme (`Bearer
      ********`); Cookie, Set-Cookie and secret-named headers become
      `********`; secret JSON fields are masked in place (layout and
      key order kept, so the masked and the revealed text have the same
      lines). stderr then says `http history: secret values masked
      (--reveal shows them)` (`parse::history_masked`), exit 0. The
      JSON has `masked` on `show` and on each list row, and the list's
      snippets are masked. The history keeps no query string at all
      (the URL is stored without it), so its query masking was not
      seen. Pluck reads the text: `history_view` makes each `********` a
      secret span with `masked by Kludge` dim below, into
      `DetailState::Masked` (`Payload::History`). `can_reveal` is true
      for it, so `Ctrl+e` runs `http history show <id> --reveal` into
      `REVEAL_ID` as `http show` does (`reveal_args` names both), and
      `close_detail` / `on_hide` drop it. `copy_detail` copies the
      revealed entry (fetched when it is not here) with
      `copy_text(_, false)`: the panel's own copy would copy the mask.
      An older Kludge's entry (no stderr line, and no dry run answered)
      still goes through `history_spans`; with `masks_history` set and
      nothing masked the entry is plain text, Pluck hiding nothing.
    - **`ask --dry-run --json`.** One `plan` line, `{"type":"plan",
      "agent":{"kind","name","source"},"embedder":{"backend","model"},
      "budget","k":{"code","http","notes"}}`, exit 0; with no agent the
      `error` line alone, exit 1, and `ask: <message>` on stderr
      (``no agent `x` in [[agents]] ([search] ask_agent)`` for a
      missing one). No question, no stdin, no retrieval, no model call.
      `parse::ask_plan` reads it (None for 6.10.0's `unknown flag` usage
      error or an older Kludge). `ask_verb_known` runs it first (with
      the profile flag, at most once per `FRESH`, again after a profile
      change), then `ask --help` when it gave no plan. A plan or its
      error sets `ask_plan` and `masks_history` (only 6.12.0 answers
      it); `ask_hint` puts the agent, or the reason, in the `Ask:` row's
      hint. The doctor's `ask` line uses it too (`ask: available (agent
      echo, echo, from [search] ask_agent)` via `AskPlan::words`, or
      `ask_failure`); `ask_help` (the 3.14.0 `ask --help` and TOML
      reading) is only the fallback.
    - **`config export`.** It now honours `$KLUDGE_CONFIG_PATH` and
      says `config: from $KLUDGE_CONFIG_PATH <path>` on stderr (plus `
      (missing: the built-in default)`). Pluck no longer needs it on
      6.12.0; the fallback still reads the file itself first.
    - **`root` on code sources.** A code `source` event has `root`, the
      absolute path (`AskSource::root`); `ask_source` uses it before
      `roots`, and the run's thread asks `kg roots --json` only when a
      code source has none.
    - **`http show`.** It masks Cookie and Set-Cookie now, and no
      longer masks an empty value. Pluck shows `http show` as Kludge
      prints it and never parsed it, and `secret_span` never masked an
      empty value, so nothing relied on the old masking.

35. **Artifactory (3.15.0).** "one more entry called artifactory. the
    idea is to go to artifactory with a userid/password. look in the
    trash can. have all items under a certain alias
    (xxx-xxxxxxx-<package name>) be listed. it will have a tar gz and
    whl. pressing a key restores them." Then: "you will list all the
    versions deleted. then i will select the version to restore and you
    will restore just that one", and the credentials "saved in the
    sqlite db with an option to update". Plan:
    `docs/plans/pluck-artifactory.md`.
    - **Transport.** No HTTP crate: `/usr/bin/curl` with its config on
      stdin (`url`, `request`, `user = "id:password"`, `data-binary`,
      `proto = "=http,https"`, no `location`, `connect-timeout`,
      `max-time`, `write-out = "\n%{http_code}"`, `silent`,
      `show-error`, `fail-with-body`), read through `stream_input`
      because `run_input` drops stdout on a non-zero exit and exit 22
      (an HTTP error) must keep its body. Exit 0 or 22: the last line is
      the status; any other exit is curl's own error line (`Could not
      resolve host: …`). Measured on curl 8.7.1: the config's quoting
      (`\"` in a password), the Basic header, the body and the status on
      exit 22. `noproxy` names localhost only (the fake server); a proxy
      from the environment still applies elsewhere, but launchd gives
      the daemon none.
    - **The login.** Pluck has no SQLite: the login is
      `~/.pluck/artifactory.json`, encrypted like `items.json`
      (`crypto`, `atomic_write`, 0600). It is read on the worker thread
      for each call and never kept in the source; rows show
      `Creds::user_shown` (`mask`). The edit is the key modes:
      `begin_edit` puts a `KeyEdit<Step>` whose value is already
      fetched (empty), the panel enters `Mode::KeyValue`; `save_edit` of
      the user ID keeps it in `pending_user` and puts the password's
      edit, which the panel takes the next frame the same way; the
      password's is saved on a thread. Empty keeps what is saved.
      `secret_fixed` keeps `Ctrl+s` out of the footer and the keys.
    - **Listing.** AQL first (`items.find` over `auto-trashcan`,
      `"type":"file"`, a `$or` of `$match` patterns: each `-`, `_`, `.`
      of the alias as `?`, as normalised and in capitals, since
      `$match`'s case rule is not documented; `.include("repo", "path",
      "name", "size", "created", "modified", "property.*")`, repo, path
      and name being what a non-admin must include). A 4xx but 401, or
      a 5xx, falls back to `GET api/storage/auto-trashcan?list&deep=1
      &listFolders=0` and `?properties` per matching file (at most
      `MAX_PROPS`, unlogged one by one, counted). A trashed file's
      path is `<repo>/<path>` under the trash can; `trash.time` (Unix
      ms; ISO 8601 read too), `trash.deletedBy`,
      `trash.originalRepository` and `trash.originalPath` win over the
      path when present; a file without them keeps its `created` (or
      `lastModified`). Only `.tar.gz` and `.whl` whose PEP 503 name
      starts with an alias are kept; other files under the alias are
      counted (`skipped`).
    - **A version** is `Key { package, version, repo }`: the sdist's
      version is the first dash field from which the rest reads as PEP
      440, the wheel's its second field, both normalised, so
      `xxx-xxxxxxx-pkg-1.0-1.tar.gz` and
      `xxx_xxxxxxx_pkg-1.0.post1-py3-none-any.whl` pair up. Versions
      sort by deletion, newest first, then by version.
    - **Restore.** Per file: `GET api/storage/<repo>/<path>` first (200:
      `Outcome::Exists`, never restored over), then `POST
      api/trash/restore/<trash path>?to=<repo>/<path>` (path and query
      percent-encoded but `/`, so a local version's `+` stays one). 2xx
      restored (JFrog documents 202), 404 gone, 409 exists, 400 or 403
      denied (JFrog documents 400 for permission), anything else failed.
      `Armed` keys the confirm by package, version and repo; a restore's
      `Payload::Restored` is taken whatever the epoch, the listing goes
      idle and is read again, and the outcomes stay for the row's tag
      and the detail (`held` keeps the detail's files meanwhile).
    - **Logging.** `api::call` logs `<verb> <path kind> → <status> in N
      ms`; the listing logs its counts and the restore `N of M files
      restored`. The login is never in a log line, a row or argv.

36. **Where a run goes: Ply 2.7.0 (3.16.0).** "when i do a run or
    debug session in issei where will it open? right now it opens
    inside pluck which is not really feasible since logs might not fit
    well … give user a prompt to choose where the run session should
    run … this can also be extended for edits using kludge." Plan
    `docs/plans/pluck-ply.md`; the shared part is `ply.rs`.
    - **Ply's contract, measured** on scratch daemons (`XDG_RUNTIME_DIR`,
      `PLY_STATE_DIR`, `HOME` under `$TMPDIR`, always `--no-window`):
      `ls --json` is `[{name, live, windows_open, last_used, tabs:
      [{index, name, active, panes: [{id, index, cwd, process, idle,
      title, name, focused}]}]}]`; `cwd` is `/private/var/…`; a `--keep`
      pane whose command ended has `process` `ply`; an on-disk session
      (`live: false`, a copy of a state dir) has `process` `""` and its
      saved pane ids. `run --json` prints `{"pane","session","tab"}`
      (`tab` from 0); `--tab --new` works on a session that exists and
      on one that does not; an unknown command or a missing `--cwd`
      exits 1 before any tab is made (`Error: run: no such directory:
      …`, `Error: no-such-cmd-zz: command not found`). Closing a pane
      closes its tab and shifts the later tabs' indexes, so a row reads
      its tab from `ls` each time. A `ply` that has to spawn its daemon
      prints `… INFO ply::client: spawning daemon …` on **stdout**
      before the JSON (`ply-ls-spawning.txt`), so `sessions` starts at
      the first line that opens a JSON value.
    - **A pane's environment** is the daemon's, plus the caller's PATH
      (measured: a pane of a plyd started with a scratch `HOME` and
      `ISSEI_HOME` saw both). So Pluck passes the launch PATH
      (`launch::launch_path`) as the `ply run` child's PATH
      (`Runner::run_env`, `command::run_env`); nothing else of Pluck's
      environment reaches the issei in the pane.
    - **Issei.** Enter on a launch or a profile is `Op::Pick(n)` when
      `ply` is there and `Probe::runs()` is not `Some(false)`: the panel
      calls `set_picker(n)` and descends into child `PICK` (an
      `Item::Places { of }` node, loaded on the ply runner: `--version`,
      then `ls --json`; below 2.7.0 only Here in Pluck, its hint
      `ply::OLDER`). Rows are `Item::Place { of, place }`; a typed name
      is a row of its own (`TYPED_ID`, from `visit`'s query and
      `picked`). `run_at` remembers the place (`config::try_update`,
      `run_places["issei:<slug>"]`), asks twice for prod (`Armed`, keyed
      by title and place), then `ply::start` on a thread; its answer
      (`Payload::PlyStarted`) is taken whatever the epoch and becomes a
      `PlyRun` (`inply.rs`). The Run level's rows start with those
      (`PLY_ID | index`); `poll_ply` re-reads `ls` every 2 s while one
      runs and the panel shows Issei. `Ctrl+k` (`stop` → `stop_ply`) is
      `ply::close`: `ls` first, then `close-pane <id>` only when that
      pane, live, carries the title Pluck gave it; Pluck never signals
      the issei itself (it is Ply's child). The restore at start needs
      no change: the pane's issei is the run's owner and alive, so the
      dry run skips it (verified live: `Nothing { left: 0 }` beside a
      Ply launch). Open Issei uses the same rows (`Item::Sessions` loads
      `Places` on 2.7.0; no Here, no tracking, no `--keep`).
    - **Kludge.** `Item::Hit` carries its `root` (`kg search`'s `repo`,
      an answer's root), so `Op::Pick { argv, root }` and
      `Item::Sessions { argv, root }` know where the tab opens and
      which sessions sit in it; the rows are `Item::Place { of }`, `of`
      the Sessions node; `run_at` keeps `run_places["kludge:<root>"]`
      (`kludge:` for Open Kludge), titles the tab `kludge · <file>:<line>`
      and passes neither `--keep` (an editor's tab closes with it) nor a
      PATH. An older Ply keeps 3.8.0's `type_into` rows, with a dim
      `OLDER` row under them.
    - **Env policy (Issei 1.8.0, `parse::POLICY`).** `App` reads
      `env_policy` and `env_policy_effective`; with 1.8.0 an app is a
      group of **Details** (`Item::AppDetails`) and **Env policy**
      (`Item::AppPolicy`, its text from `projects` each frame), whose
      `PolicyPick` rows run `app set … --env-policy p --json` and update
      `projects` from the answer (`parse::app_policy`). The root's
      search treats an app group as a hit itself. `policy_once`
      (`Ctrl+p`, `cycle_policy`) adds `--env-policy` to the next
      launch's arguments (`launch_args`, here or in Ply) and is then
      dropped. The `env` event's `policy` and `kept` are drawn as `,
      project-wins, 3 keys kept` (`policy_said`).
    - **The run view's size.** Measured headlessly (egui's own fonts):
      a detail is 12 pt monospace (14 pt rows, 85 columns at the
      default 640 pt; 17 lines in the 240 pt list band), not large in
      itself. What made a run view feel big: it always took the full
      `panel_rows` (`list_len` is `usize::MAX` for any detail), whatever
      the level it came from; it opened at the top and never followed
      the output, so a launch's log ran off below; and the `running ·
      …` line scrolled away with it. Now `detail_run` (a
      `Body::Rich { run: Some(_) }` at open) keeps `detail_rows`, the
      rows the panel had, clamped to `RUN_MIN_ROWS` (5) ..
      `panel_rows`; its spans are 11 pt (`RUN_MONO`: 13 pt rows, 93
      columns); `detail_follow` sets the offset to last frame's bottom
      (`detail_max`; never `f32::MAX`, which egui lays out before
      clamping, so the frame would be blank) until the wheel or `Up`,
      `PageUp`, `Home` move off it, and `End` or reaching the bottom
      follow again; the state line is drawn above the `ScrollArea`.

37. **Ply 2.8.0 (3.16.1).** Ply answered 3.16.0's asks (protocol 18).
    Measured 2026-11-05 on a scratch daemon (`XDG_RUNTIME_DIR`,
    `PLY_STATE_DIR` and `HOME` under `$TMPDIR`, `--no-window`):
    - **Logs on stderr.** A `ply ls --json` that spawned its daemon
      printed only the JSON on stdout, the `spawning daemon` line on
      stderr. `ply::sessions` still skips to the first JSON line, for
      2.7.0.
    - **A checked `close-pane`.** `ply close-pane <id> --session S
      --title T`: `--title` is the label `ply run --title` set (`ls
      --json`'s `name`; a pane's `title` is the terminal's own). A
      mismatch exits 1 and closes nothing: `Error: pane 1 is in session
      demo, not not-this-one`, `Error: pane 1 is named "demo · local ·
      run", not "someone else's"`. `ply::close` keeps its `ls` check
      first (an on-disk session's ids are remapped, and every id
      restarts when the daemon starts cold), then sends `close_args(…,
      checked)`; `checked` is `Probe::version() >= CHECKS`, asked
      first when the probe has aged out. `mismatch` turns the refusal
      into `<title>: that tab is no longer Pluck's launch; nothing
      closed`; any other failure is said as Ply said it.
    - **Plain `ls`.** `*` still means live in the daemon; a session a
      window shows ends `  (1 window)` / `  (N windows)` (two spaces).
      `parse_ply_sessions` cuts that from the name (before, `type_into`
      and `open_plyterm`'s polling compared `demo  (1 window)` with
      `demo`) and, once any line has one, reads it alone as "a window
      shows it"; with none anywhere `*` does, which on 2.7.0 or 2.8.0
      counts every live session as shown, so `reap`'s plain fallback
      deletes nothing it is not sure of. `reap` reads `windows_open`
      first, as in 3.16.0.
    - **`ply daemon stop [--force]`** stops the daemon on the env's
      socket (`$XDG_RUNTIME_DIR/ply/sock`, else `$HOME/.ply/run/sock`),
      saving as SIGTERM does, and returns once the socket is gone (64
      ms). Without `--force` it refuses while panes live (`Error:
      running shells would end: demo (1 pane); --force to stop
      anyway`, exit 1); with no daemon it says `plyd isn't running
      (<path>)`, exit 0. It never starts one. The live tests stop
      their scratch daemon with it (Testing).

38. **The grouped main menu (3.22.0, plan `docs/plans/pluck-menu-browser.md`).**
    "i also think it would be a good time to maybe organize the dmenu a
    little since it is getting big. we should also maybe rename the
    items to more generic terms rather than products that i have". Seven
    rows (Clipboard, Notes, Browser, Code, Data & cloud, Run, System), so
    the root fits `panel_rows = 8` with a pending menu. Kludge's ten-row
    top level became start nodes: its arena keeps node 0 (`Top`, never a
    screen) with `Search code`, `Ask`, `Knowledge notes`, `Open editor`,
    `Cloud` (S3, DynamoDB, Valkey, Vault, then `Account`: Profile, Login,
    Logout), `Databases`, `Check tools`, `Help`; `start_child` maps a
    `Start` to its index. `find` looks four levels deep (Cloud › Account
    › Profile › a profile's keys). The 3.18.0 HTTP-moved row is gone.
    Labels are generic; hints, errors and version messages keep the
    product. A test (`no_row_label_names_a_product`) walks every level of
    every source on fixtures. `seen_menu_322` makes the root's footer say
    once that the menu is grouped. Config keys, log names and CLI names
    did not change.
39. **Browser (3.22.0, `sources/browser.rs`).** Ermine through
    `ermine-cli`, found once, the bundle first
    (`/Applications/Ermine.app/Contents/MacOS`): `~/.local/bin`'s
    `ermine` and `ermine-cli` are `/bin/sh` wrappers, and no shell runs
    for Ermine. Every value is its own argument (`open <url>`,
    `pane-open <url>`, `focus id:N`, `pane-focus N`); the only
    `:command`s are fixed (`:open -w`, `:open -p`, `:jump`, `:prs`,
    `:term`), and typed text that would read as one (`:` or `-` first)
    is refused, so a query can never become an Ermine command (`;;`
    chains them). New tab is `--json get url.default_page` then `open`.
    After an open, `call window.raise`. Search URLs are Pluck's
    (`search_url`: RFC 3986 unreserved kept, every other UTF-8 byte
    `%XX`), from `browser_engines` (Google by default; Settings › Browser
    adds Confluence from its address: `atlassian.net` takes
    `/wiki/search?text={}`, anything else Server's
    `/dosearchsite.action?queryString={}`). Not running is `ermine-cli`'s
    exit 2 `cannot connect` (a missing socket or a stale one, connection
    refused): a search starts `ermine <url>` detached (`Starter`), the
    rest say `Ermine isn't running · Enter starts it`; entering Browser
    probes the socket with a connect (Ermine's rule: `$ERMINE_RPC_SOCKET`,
    else `<$XDG_RUNTIME_DIR|$TMPDIR|user temp>/ermine-<uid>/<fnv1a64 of
    ~/.ermine>.sock`), no process, and `ermine-cli` gets that socket in
    `ERMINE_RPC_SOCKET` (launchd may give the daemon no `$TMPDIR`). Tabs
    (`--json tabs`, panes inside each tab) and Bookmarks (`--json
    bookmarks`) are one call each per entry, on a thread; Extensions show
    when the bundle has `ermine-extras` and ask `--json get
    extras.enabled` once. The log has `ermine: <verb> exit N in M ms`,
    never a URL. Not installed: `/usr/bin/open <url>`.
    3.23.0: the top is `tops` (New tab, Tabs, Bookmarks, Extensions,
    Help; `top_len_on_show` sizes the show path from `detect`), typing
    adds a `Search <engine>: q` row each and `Open: q` first only when
    `looks_url` (a scheme, or no space and a dot, `localhost` or a
    `:port`). `op(row, Where)`: `Where::Tab | Pane | Private` is Enter,
    Shift+Enter, Ctrl+Enter, the same on every row that opens a page
    (the panel takes Ctrl+Enter before Shift+Enter, both before Enter).
    `Features` is `--json version`'s `features`, read once per run
    (`visit` at the top with Ermine up, or `Driver::private_tabs` on the
    worker), shared in `Known`; `private-tabs` makes Ctrl+Enter `open
    [url] --private`, without it New tab is `:open -p` and a page is
    `Op::Say(NEEDS_NEWER)` before any process. `:open -w` (New window) is
    gone; fixtures `ermine-spec-*.json` follow the spec asked of Ermine,
    not a live read.
41. **Run is a row per project and profile (3.24.0).** "i think the run
    debug menu options could be cleaned up": 12 rows per project (4 envs
    × 3 modes) became one, `Item::RunProject` (a leaf now) and
    `Item::RunProfile`, with the env on the row as its tag. A launch is
    still an `Item::Launch` / `Item::Profile`, but a node outside any
    level (`launch_node`, cached in `launch_nodes`), so its run view
    (`RUN_ID | n`), the picker (`Places { of }`), Ply's titles and
    `Ctrl+Enter --force` work as before; `last_launch` (by `row_key`)
    is what the row's tag, `Ctrl+Enter` and `Ctrl+o` are about. `Left`
    and `Right` (taken by the panel before its own Left, which goes up a
    level) cycle `ENVS`, kept in config `run_envs` under the
    `run_places` keys. A profile's launch passes `--env` only off its
    own env, so one left on its env is 3.23.0's argv exactly; Enter
    keeps its own mode (a debug profile stays one), `Ctrl+t` adds
    `--mode test`. Prod asks on the row (`PROD_AGAIN`, `Armed`); the
    second press sets `prod_ok`, so the picker's place (or Here) does
    not ask a third time within `PROD_OK`; `Esc` with a press waiting
    is `cancel_prod`, not back. `Shift+Enter` is the Debug tab
    (decision 43). Issei 3.0.0's per-app profiles (`"default": true`) are
    left out (`Profile::generated`); fixture
    `issei-3.0-spec-profile-list-default.json` follows the contract.
42. **Import from a link and Auth for one send (3.24.0, Kludge 7.7.0).**
    `QueryKind::ImportLink` runs nothing as you type: `drive_link`
    makes the rows' nodes (`link_nodes`), `link_rows` draws them, and
    only Enter calls `http import <url> [--preset P | --token -]
    [--profile p] --json` (`import_call`, through `Runner::run_in` for
    the exit code: 3 is a 401 or 403). The presets a 401 offers are
    asked once per import (`link_presets_asked`), by the level, which
    has a waker. A pasted token uses the panel's value field through
    `KeyEditor` (`link_token`: `edit_secret` and `secret_fixed` true,
    `save_words`), starting as the newest token-like clip
    (`newest_token` in `app.rs`, `token_like`: a JWT, or 20+ characters
    of a token's alphabet with letters and digits and no `.`/`:`); it
    goes on stdin only, `Zeroizing`, and no `Debug` prints it. Edit and
    send's Auth row is a read-only single-line `TextEdit` (so Tab and
    focus behave as the other fields), `Left`/`Right` taken before it
    draws. Done: Enter opens the collection (`request_at` matches a
    collection's `Folder` and lands inside it). Fixtures
    `kludge-7.7-spec-*.json` follow the briefed contract, not a live
    read.
43. **The Debug tab (3.25.0, Issei 3.0.0, Kludge 8.0.0, Ply 3.5.0).**
    "since debugger usually requres a terminal and an editor for it to
    be useful". The event channel is Issei's `--events <file>` (B3):
    Issei keeps its text in the pane, and the JSON lines go to a 0600
    file `outside::write_private` makes in Pluck's 0700 outside dir, one
    per launch, removed at `down`, when `ply ls` no longer has the pane
    (`ALIVE`), or by `outside::sweep` at the next start. A worker thread
    tails it (`TAIL`), never the frame; the source gets lines through its
    `tx` (`Payload::Status`, `PlyStarted` so the tab is a Running in Ply
    row). Kludge goes once every app `planned` as debug with a debugpy or
    node adapter has a `debug_ready` or a `debug_fail` (`Heard::settled`),
    not at `all_up`; a task's `debug_fail` (it finished first) resolves
    its app and is no failed launch; lldb is said and left out of
    `--app`. Pluck never connects to a debug port (debugpy has one
    client). The tab is `--new --tab --tiling manual` (`tab_args`);
    Kludge (3.52.0, as 3.25.0 to 3.49.0) goes left of Issei in it,
    `--split left --size 65% --at <issei pane> --at-title "debug -
    <name>"` (`side_args(Side::Beside(pane))`, the pane `Tail::pane`
    from the tab's `ply run --json` answer). `open_side` falls back to
    3.50.0's tab of its own, `--new --tab --title "kludge: <name>"
    --tab-title "kludge - <name>"` (`Side::Tab`), only when Ply refused
    the split (`ply::run_given_or_refused`: a non-zero exit, so nothing
    started; a timeout may have started it and is not tried again), and
    `Said::Kludge`'s second field (`editor::InPane::OpenedTab` for an
    editor) carries why for the footer. Pluck never splits a pane it did
    not open for this Debug: `--at` is always the Issei pane just
    answered (or the kept Kludge pane, below), checked by Ply with
    `--at-title`. A running tab is found in `ply ls` by its pane's `name`
    in session `debug` (`debug::found`), never by a kept id (they
    restart with a cold plyd). 3.47.0: only a pane that runs the
    launch counts (`debug::is_launch`: not a shell by Ply's own
    `is_shell` rule, `ply::is_shell`, not `ply`, not idle; a process Ply
    cannot name counts as running). When Issei leaves the `debug`
    session's last pane, Ply keeps the slot with a shell in it under the
    same name (`ply-daemon` `mux.rs` `remove_pane`): the worker takes that
    as the tab gone, and the next Debug starts a new tab. When the last
    pane closes, Ply saves the session instead: `ls` lists it not live
    (so `found` sees no leftover), and `ply run debug --new --tab`
    revives it, its tab 0 a fresh shell under the old name, the launch
    in tab 1. So once `ply run` has answered, the worker reads `ls`
    again and closes every other pane of the tab's name with no launch
    in it (`debug::leftovers`: never the pane just opened, another
    name, or an unknown process) by id with `ply::close` (checked:
    session and title); one path for both cases, in that order so the
    session never empties under the new tab; one tab is left. The
    worker also reports why a flow ends without Kludge
    (`Payload::DebugNote`, `inply::Note`, outside the epoch check like
    `PlyStarted`): footer, the Running in Ply row (`PlyRun::note` as the
    tag while it waits, `failed` as the hint, `fails` in the detail) and
    the log (the reason, the number of `tail` lines, never the lines).
    Issei's `fail` is said always, with 4.2.0's optional `tail` (read
    loosely: a `tail` of another shape keeps the `fail`; ANSI removed;
    the last `TAIL_MAX` = 20). Each `fail` is kept (`debug::AppFail`,
    one per app, a second for an app replacing its first); the reason
    is `debug::launch_failed`: one as Issei said it, several as `2 apps
    failed: a: <reason>; b: <reason>`, each reason's first line cut to
    `REASON_SHORT` (48) at a word, the app's name never; the detail has
    each app's whole reason and lines, app by app. Kludge not opened (no debugger
    listening, Ply refused the split) leaves the launch running; an end
    with nothing said (no `fail`; `down` before the apps were ready, or
    the tab gone) gives `Job::by_hand`, `cd <root> && <issei argv>`
    without `env` or `--events`. The file is read once more after `down`
    or the tab going, before it is removed. `QUIET` (120 s, a field
    `debug_quiet` so tests set it short) ends a wait with nothing new:
    news is any event but `output`, and `output` of an app still waited
    for; the apps never reported are resolved as failed (`Tail::give_up`)
    so `Heard::settled` opens Kludge with the ready ones, or reports none
    ready; before `planned`, `QUIET` with nothing is said once (`nothing
    from Issei in 120 s; look at its tab`) and the tailing goes on. The
    last read after the launch ended opens no Kludge (`Tail::ending`).
    `LONGEST` (12 h) stays the bound for a flow making progress.
    The chooser's adapters are `list
    --json`'s `debug_kind`; ids follow Issei's rule (bare in one
    project, `slug/app` across). All debugged is `--mode debug`, some is
    `--debug-apps` (never both: exit 2). The gate reads `issei
    --version`, `kludge --version` (once per run, `ask_kludge`) and the
    Ply probe; unknown is `CHECKING`. Issei 3.0.0 also drops `story
    prep`: `Ctrl+Enter` on a story reads `story show --json` and opens
    `kludge --tab g` in the repo picked (`Nav` brings the panel to the
    picker or the chooser once the answer is in). Fixtures
    `issei-3.0-spec-*.json(l)` and `ply-3.5-spec-ls-debug.json` (since
    replaced by `ply-3.23-spec-ls-issei.json`, decision 56) follow
    the contracts, not a live read. The session is `issei` since
    decision 56.
    3.47.0, the editor route (`issei/editor.rs`): "kludge is my prime
    case but vscode should also be supported". debugpy takes one
    client, so a Kludge attached first makes VS Code's attach fail. The
    worker decides once per start, after the running-tab check and
    before `ply run` (`editor::decide`, on the worker thread, never the
    frame): config `debug_editor` `kludge` (the default) asks nothing; otherwise one
    `issei settings get editor-command --json` (Issei's Settings keys,
    `key_of` of the labels in Issei's `tui/views/settings.rs`). Empty,
    a failed call (an Issei without the verb or the key), or `kludge` /
    `kl` by basename is `debug::Route::Kludge`: `run_routed` with the
    Kludge route is the 3.47.0 flow above, the same Ply argv (`run`, the
    tests' entry, is `run_routed` on it). Anything else (or
    `debug_editor` `editor`) reads `editor-args`, `open-editor-on-debug`
    and `editor-is-a-terminal-app` (one call each; a failed read: no
    args, off, a terminal unless Issei's GUI list names it) and is
    `Route::Editor` (`EditorJob`: Issei's runner, the project of a bare
    id, the projects' roots from `list --json`, the opener). The tab,
    tailing, waiting, `QUIET` and failure reporting are shared; where
    Kludge would open, `Tail::went` runs `Tail::attach`: once, `issei
    debug attach-config <slug> --json` per project of the ready apps
    (Issei 4.2.0; an older Issei's clap error reads
    `editor::NO_ATTACH_VERB`, and the ports come from `debug_ready`),
    the editor opened at each project's root once when `Editor::opens`
    (open on debug, not a terminal app, not Kludge), with Issei's own
    argv rule (`Editor::open_argv`, after `Config::editor_open_argv`:
    `{root}`, `{files}` as the folder, `--wait`/`-w` dropped for a GUI
    editor), detached through `apps::spawn_window_in` in the root with
    the launch PATH (`editor::spawn`; a test build refuses any program
    outside the temp dir), and `editor::tell` makes the words:
    `Said::Attach` → `inply::Note::Attach` (the footer, `PlyRun::attach`
    as the tag and the detail; `Said::Route`/`Note::Route` marks the row
    so a flow with none ready reads `running, nothing to attach to`).
    `Source::copy_detail` copies `Attach::paste` (the configurations
    with no matching launch.json entry of the owner's, `editor::pretty`
    with `name`, `type`, `request` first) in place of the detail's
    text. The Kludge gate (`debug_gate`) is unchanged on both routes.
    3.48.0 (the user's work project: one web app and a launch.json
    config for the same server, imported as two apps; Debug left Kludge
    alone, `[waiting]`, with nothing saying why). The Issei pane runs
    under Ply's `--keep` (`tab_args`, Ply 2.7.0's flag, inside the 3.5.0
    gate): Issei's last lines stay; `ply ls` then names `ply` as the
    pane's process, which `is_launch` already took as ended, so `found`
    says `Leftover` and `End::Gone` comes within `ALIVE`. Once the new
    tab is open `leftovers_with_kludge` closes each leftover and the
    `kludge: <name>` pane in its tab (Kludge first, both checked
    `close-pane`s), never the new tab's panes or a running launch's
    Kludge. Run rows cycle `row_envs`: the project's `envs` from `list
    --json` (Issei 6.0.0), a profile's the envs its projects share,
    else `ENVS`; `row_env` keeps a stored choice only while it is one of
    them. Kludge 8.15.0 (`KLUDGE_ENTRY`, read from the `ask_kludge`
    version, `Job::kludge_new`): `kludge_args` adds `--entry
    <app>=<file>` for each ready app whose `debug_ready` had `entry`;
    `Tail::tell_ended` runs `kludge debug --set <set> --ended <app>
    --reason -` through the Kludge runner's `run_in` (the reason's first
    line on stdin, `ended_reason`; 5 s), once per app Kludge attached
    to, only after Ply opened its pane: at a `fail` for that app, after
    Kludge opens for a `fail` read before it, and at the end (`down` or
    the tab gone, not `LONGEST`) for every other app (`the launch ended`,
    or `the launch ended: <app>: <reason>`). One Kludge pane per set
    (the chain rehearsal: stop, then Debug, left two): with Kludge
    8.15.0 `run_routed` looks (`reusable`) for a `kludge: <name>` pane
    running Kludge in a tab with no launch of that name (one beside a
    kept Issei pane first; 3.52.0: never one in a tab named `kludge -
    <name>` / `editor - <name>`, 3.50.0's own tabs), closes the kept
    Issei pane (`Reuse::kept`) first, and opens Issei with
    `split_beside` (`--split right --size 35% --at <kludge pane>
    --at-title "kludge: <name>" … --keep`; 3.50.0 used `tab_args`, a
    new tab, and closed the kept pane after). Refused, it opens
    `tab_args`, drops the reuse (`drop_kept`: that Kludge pane is closed
    once the tab is open, and Kludge opens fresh beside the new Issei).
    `old_side_tabs` closes a Kludge or editor pane of the name in a tab
    of its own once the new tab is open, so an upgrade from 3.50.0 ends
    in the same layout. `Tail::relaunch` focuses Kludge's pane after a
    `--relaunch` that took. Stop (`Ctrl+k` on the debug row,
    `stop_ply`) closes the Issei pane only; Kludge stays for reuse. `Tail::kludge` then runs
    `relaunch_args` (`--relaunch`, 5 s) instead of a pane: 0 is done
    (`Said::Kludge` with the kept pane, its tab read again), 3 is
    `mismatched` (Kludge's line once, footer and log, no pane), anything
    else closes that pane and goes on as with no pane: `close_set_args`
    (`--close`; 0 or 1 go on, 3 is `mismatched`), then `kludge_args`.
    After the new tab opens, `stray_kludges` closes every other Kludge
    pane of the set (not running Kludge, an older Kludge's, a refused
    split's) that `leftovers_with_kludge` did not pair, before Kludge
    opens again. `ended_r` (Kludge 8.15.0, the Kludge route) gates all
    three calls. K4: a Kludge pane is not kept (no `--keep`: a normal
    quit must close it), so `watch_kludge` checks the pane it opened at
    each `ALIVE` `ls` for `KLUDGE_EARLY` (10 s); gone means Kludge
    exited at once, said with the command to run by hand. Footers: the
    `Started` tab is read again (`pane_state`) after any close, so
    `running in Ply` and `attached` name one tab; `short_paths` cuts a
    long absolute path in a fail footer (`Note::footer`, the event
    lines) to its last two parts, the hint, detail and log keep it
    whole. The twin guard (`twins`):
    debuggable apps of one project are one program when they start the
    same file (`entry_of`: the debug argv, else run, past debugpy's own
    options, joined to the app's dir, `{root}/` read) or share a folder
    and the run command, the module or the row env's port; the first is
    kept. A project row leaves the twin out of the chooser and the
    launch (`--apps <kept>`; `--mode debug` alone would start it) and
    says so; a profile row is refused (`twins_refused`).

    **Kludge 8.19.1: the Kludge route is one tab** (unreleased,
    `docs/plans/kludge-debug-one-tab.md`). `debug_start` builds the
    `issei launch …` argv exactly as before. It also computes
    `Result<OneTab, String>`:
    - `one_tab_versions`: Kludge `KLUDGE_PROJECT` 8.19.1 and Issei
      `ISSEI_FOR_KLUDGE` 5.0.0, both or Err. 8.19.0 is refused: it has
      no `--stop`, and a closed pane only detached its session.
    - `one_tab(kludge, issei bin, launch words, PATH, pane_vars)`:
      `project_flags` maps the words after the binary to `kludge debug`'s
      flags in Kludge's order. The slug becomes `--project`; `--profile`,
      `--env`, `--apps`, `--debug-apps` and `--env-policy` carry over;
      `--mode debug` and `--force` are dropped, being Kludge's own.
      Another mode, any other word, a flag twice, or a value Kludge
      refuses (empty, `-`-led, a control character, an empty app) is Err.
      Nothing is dropped silently.
    - `project_flags` also returns the stop words, `debug (--project
      <slug> | --profile <name>) [--env <e>] --stop`: `--env` only when
      the launch had one, so a profile at its saved env stops every env
      of it.
    - `OneTab::argv` is `ply::with_pane_env`: `ply::pane_vars()`
      (`UV_PROJECT_ENVIRONMENT`) as `env K=V` in front of Kludge, since
      Ply passes on PATH only. Kludge 8.19.1's client carries PATH,
      `UV_PROJECT_ENVIRONMENT`, `ISSEI_HOME` and `KLUG_HOME` to Issei.
      `one_tab` is Err when the bin is not named `issei`: Kludge runs
      `find_program("issei")` on its PATH. `OneTab::path` is the launch
      PATH with the bin's folder first.

    On `Route::Kludge` with Ok, the worker calls `run_one_tab`. The
    editor route and `land` (Run, make, sync) are untouched; their argv
    tests are unchanged. `run_one_tab` steps:
    1. `kludge <stop words>` (`run_stop`, 40 s), to stop a launch of the
       target Kludge still runs with no tab, e.g. after `<leader> d l`;
       its ports would clash with the new one. Exit 0 is said in the
       footer; exit 1 "nothing is running" (the usual answer, about 2 s:
       Kludge's `LAUNCH_APPEARS`) is silent; anything else is logged and
       the tab opens anyway.
    2. One `ply run` (`one_tab_args`: `new_tab_args` without `--keep` or
       `--tiling`, `-- [env K=V] <kludge> debug …`, PATH
       `OneTab::path`).
    3. After `ONE_TAB_CHECK` (1.5 s), `ply ls` must show that pane (by
       id and title) still `is_launch`. If not, `OneTabEnd::Fallback`:
       the footer gets the `cd <root> && <kludge argv>` to run, and
       `run_routed` follows unchanged.
    4. `close_others` closes the name's leftovers. It is the cleanup
       block `run_routed` had (`leftovers_with_kludge`, `old_side_tabs`,
       `stray_kludges`), moved out so both call it.
    5. `Said::Started` then `Said::OneTab(stop words)` →
       `Note::OneTab` → `PlyRun::kludge_stop`. No events file, no tail.

    On a Debug again, `Found::Running(pane)` with `one_tab_running`
    (its `process`, from Ply's `tcgetpgrp` + `proc_name`, is neither
    `issei` nor the bin's file name, and no `kludge:`/`editor:` pane of
    the name is anywhere) is focused with `already: true` and the
    `Note::OneTab`. There is no `reopen_left`. An unknown or empty
    process counts as the old layout.

    `Ctrl+k` on a row with `kludge_stop` calls `stop_one_tab` on the
    source's thread, with the row's age and `StopWaits::default()`:
    - Exit 1 "nothing is running" while the launch is younger than
      `retry_within` (5 s): asked once more after `retry_after` (3 s).
      Kludge's client starts Issei only a moment after the pane opens.
    - Exit 0: `Ok("<title>: <Kludge's stdout line>; <tab>")`. Kludge
      sent Issei one SIGTERM and saw `down`. `<tab>` is from polling
      `ply ls` for up to `pane_wait` (10 s): "Kludge's tab closed" once
      the pane is gone (a shell Ply left in its slot is closed at once),
      else `ply::close` (checked by session and title) and "Kludge's
      tab was still open, so Pluck closed it". Closing is safe: with
      8.19.1 a closed pane stops the apps, never detaches.
    - Exit 1 "nothing is running" otherwise: `Ok("<title>: Kludge has
      nothing running for it (its apps are not running); <tab>")`,
      the pane checked once with no wait.
    - Exit 1 for any other reason (still stopping after 30 s, Issei
      ended without `down`), exit 3 (`kludge_said`: the mismatch), or
      anything else (`kludge <words>: exit N: <line>`):
      `Err("<title>: not stopped: …")`, `stop_at` cleared, the pane
      left.
    A second `Ctrl+k` while it runs says "stopping…" and sends nothing.
    Row state is what Pluck can see: `in Kludge <t>` while the pane
    runs, `ended` when `ply ls` no longer has it.

    **The tab goes to the Ply window you were in** (3.54.0, Ply 3.29.0,
    `ply::FRONT`). Before, every tab went to `SESSION` (`issei`), which
    opened a window of its own. Ply 3.29.0's `ls --json` gives each
    session `focused_at`: unix ms of the last time a window on it gained
    the keyboard focus, 0 with none (plyd's `Notices` stamps it,
    strictly increasing). `debug::tab_session(ls, front)` picks the
    latest `focused_at` among sessions `ours` allows with
    `windows_open > 0`, then the latest `last_used`, else `SESSION`.
    `ours` is live, not `debug` (3.48.0's, holding old `kludge:` panes)
    and not `pluck-*` (`terminal::is_pluck_session`; the reaper deletes
    those once windowless, which would take the tab with it).
    - Pluck reads it from the `ply ls` it already makes before each
      launch, so it costs no extra call. A daemon-side `ply run --front`
      was considered and dropped: plyd cannot tell Pluck's own sessions
      from the user's.
    - `Job::session` is set on the worker (`debug_start`) once `ls` is
      in. `tab_args`, `one_tab_args` and `side_args` use it.
      `split_beside` takes the session of the kept pane
      (`Reuse::session`). After the Issei tab opens, `run_routed` rebinds
      the job to the session that holds Issei, so Kludge splits there.
      `land` picks its own with `tab_session` and answers
      `Landed::Running(session, pane)`.
    - Every lookup reads every `ours` session, not `SESSION`: `found`,
      `leftovers`, `leftovers_with_kludge`, `reusable_left`,
      `old_side_tabs`, `stray_kludges`, `left_closed`, `side_pane`,
      `debug_panes`, `one_tab_running`.
    - Every close and focus names the session `ply::session_of(ls,
      pane)` gives (`close_listed`). Pane ids are the daemon's, so the
      pane id is the handle, and `PlyRun::session` comes from Ply's
      `run` answer or that lookup.
    - `front_ok(version)` gates it. A Ply known to be older keeps
      `SESSION`, and the "starting" footer says why (`starting`); a
      version not read yet keeps `SESSION` and says nothing.
    - Ply 3.29.0 also takes a window back to the tab it was on when a
      `ply run --tab` tab closes (`mux::RunReturn`), so a Debug adds one
      tab and focuses it, and nothing else of the user's moves.
    - Tests: `a_new_tab_goes_to_the_window_focused_last`,
      `the_window_you_were_in_needs_ply_3_29`,
      `a_tab_in_the_users_session_is_found_and_addressed_there`,
      `a_run_tab_lands_in_the_window_focused_last`,
      `a_kept_kludge_in_the_users_session_is_reused_there`. Live:
      `live_front_session_on_a_headless_ply` (ignored; stand-in windows
      attached to a scratch plyd by a client the caller runs).

    **Python + Rust** (3.56.0, unreleased; `issei/native.rs`, tests in
    `issei/native_tests.rs` and `scenarios/native.rs`). Issei 7.4.0
    gives a Python app with a pyo3 / maturin extension a non-null
    `native` in `list --json` (`parse::App::native`, a `Native` of
    crates, modules, symbols and `by`; `native_debug` the setting) and
    in `debug_ready` (`debug::Ready::native`, a `ReadyNative` with
    `python_pid`). Both are read loosely: absent, null or another shape
    is None and never loses the listing or the event. Kludge 8.21.0's
    `debug --project` attaches lldb-dap to that Python itself, so the
    one-tab route sends nothing new. The two-pane `--set` route does:
    `Job::kludge_native` (Kludge >= `KLUDGE_NATIVE`, read in
    `debug_start`) makes `kludge_args` and `relaunch_args(.., native)`
    append `native_args(ready)` - `--native <app>=<crate>` per crate of a
    `Ready::native`, a bare `--native <app>` when Issei names none; an
    older Kludge never gets the flag (it would refuse the whole `--set`).
    - The way (`native::Way`, `native_way()`): `way(debug_editor,
      Issei's editor)` - `Kludge` (config `kludge`, or Issei's editor
      empty, unreadable or Kludge), `Vscode(name)` for a VS Code-family
      editor (`code`, `code-insiders`, `codium` / `vscodium`, `cursor`,
      `windsurf`), `Other`, `Unknown` until Issei's `settings get
      editor-command` is read (one call on the check's thread,
      `EditorAnswer { command, codelldb }`). On `Vscode` the line is
      `vscode_line(name, codelldb)`: CodeLLDB (`vadimcn.vscode-lldb`)
      named while no `vadimcn.vscode-lldb-*` folder is in that editor's
      extensions (`codelldb_installed`, one `read_dir`, nothing run);
      `Other` no line.
    - Asked again (`native_reask`, from `on_open`): a check answer that
      is not `ready` (or none), or a VS Code way with CodeLLDB missing,
      is dropped and asked again on the same thread and cap, at most
      once per `REASK_EVERY` (30 s); a ready one is kept for the run.
    - `native::versions(kludge, issei)`: `KLUDGE_NATIVE` 8.21.0 and
      `ISSEI_NATIVE` 7.4.0, worded like `one_tab_versions`.
      `native_route()` is those plus config `debug_editor` not
      `editor`.
    - `native_apps(n)`: Run row `n`'s debugged (`debug_on`) debugpy
      apps that are native. `native_hint` adds `· debug python + rust`
      to the row's hint (after `launch_hint`); `native_tag` makes a
      chooser row `debug python + rust` (`debug_tag`).
    - `ask_native(wake)`, from `visit` beside `ask_kludge`: once per
      run, only on the route and with a native app listed, `kludge
      debug --native-check --json` on a thread (`native::ask` through
      `cli::answer`: stdout whatever the exit; exit 0 or 1 is read,
      anything else, a timeout (`CHECK_TIMEOUT` 10 s) or output that is
      not the JSON is `Some(None)`, no line). Stored in
      `native_check: Arc<Mutex<native::Answer>>`.
    - `native::line(check)`: None when ready; `will-install` always
      reads `… will be installed on first debug (<install>)`; else
      Kludge's `line`. `level_rows` puts it as a dim info row under the
      Run row (the Run level) and last in the chooser (`native_line`).
    - `debug_start`'s footer: `starting(…) · <native_footer>`, which is
      the line on the route, or `native::versions`' reason when the row
      has a native app and Kludge or Issei is older (the row unchanged).
    - The editor route: `EditorJob::env` (the launch's env) and
      `editor::native_line` add `Python and Rust together: run "issei:
      <app> python + rust (<env>)" in <editor>` to the attach detail of
      a ready native app. Issei writes that compound to launch.json;
      Pluck still picks no configuration name itself.
    - Tests: `native::tests` (versions, every state's line, a real
      stand-in process on exit 0 / 1 / 2 / 3 and a timeout), the
      source over a fake Kludge (`native_tests`, with
      `vs_code_as_isseis_editor_names_codelldb_not_lldb_dap`,
      `the_way_follows_debug_editor_and_isseis_editor`,
      `a_not_ready_answer_is_asked_again_when_the_source_opens`),
      `debug::tests::a_native_app_gets_native_on_the_set_route_when_kludge_takes_it`,
      and two scenarios
      with the real issei behind a wrapper that reports 7.4.0.
44. **Browser as a jump list, pull requests (3.28.0, `browser.rs`,
    `github.rs`).** The top's children are fixed indices (`TOP_PRS` 0,
    `TOP_MARKS` 1), not row positions: the jump rows before them vary.
    Tabs are read once per show (`on_show` drops them, as the
    bookmarks), so the main menu and Browser share one `--json tabs`.
    Labels follow Ermine's `jump_entries`: the active window is the
    first tab's. Matching is each word in order over one lower-case
    haystack per row (label, title, URL; a bookmark's
    `Folder/Sub/Title`; a PR's `owner/repo#N title author`), stricter
    than Ermine's per-word subsequence score, as the plan asks (`work
    board` must not find `Board/Work`). `#N` words filter a PR by
    number. The PR lists are `Slot`s in the source (the daemon's cache):
    `due` uses the last try, not the last answer, so a failing `gh` is
    not called every frame; `refresh` runs the due lists one after
    another on one thread (GitHub's secondary limit dislikes concurrent
    searches); without `gh` it says so at once and starts nothing. My
    repos' clone scan rides on the Repos fetch and comes back with its
    answer (`Done::Prs`'s third field), so no lock is shared. The batch
    cap was measured live (CHANGELOG 3.28.0): HTTP 502 from 216
    distinct repositories (5816 characters of `q`), HTTP 414 from 241
    (6534); `MAX_QUERY` 3000 and `MAX_REPOS` 100 keep under both
    whichever drives the 502. A not-logged-in `gh` is told from its exit
    4, its `gh auth login` advice or HTTP 401 (`classify`): Pluck never
    runs `gh auth status` the way Ermine's extras do. extras.toml is read
    by a small reader of its two keys (no TOML crate). Fixtures:
    `gh-2.92-search-prs.json` (the shape read live, rows made up),
    `gh-spec-not-logged-in-stderr.txt` and
    `ermine-spec-tabs-two-windows.json` (spec, not live).
45. **Repos (3.29.0, `repos.rs`, `github.rs`, `app/repos.rs`).** A tree
    source whose first path index is a target (`Target`: owner, repo,
    `At::Default | Link { segs, blob } | Pr(n)`) interned in a
    `RefCell<Vec<Target>>`, so `rows_at` (`&self`) can hand a stable
    child index for any row it builds; the indices below it are entry
    indices of that target's `Tree` (`entries` in the answer's order,
    `kids` per folder, folders first), so a level's folder is its last
    index, and a search hit's folder is a plain `Descend` (Left goes
    back to the search, as in every tree). A link's folder is opened
    once its tree is in: `take_jump` gives the levels and each level's
    highlighted row, and the panel rebuilds the `Trail` (as HTTP's
    `take_jump` does), so Left from there is the parent folder. Loads
    run on a thread (`load`: repo, refs, pull, tree; a truncated tree
    keeps none of its partial entries and lists `contents` per folder,
    `ensure_dirs` making a link's ancestors); `Cache<T>` (`github.rs`)
    keeps repository answers and `Arc<Tree>`s for `REPO_FRESH` per
    `host owner/repo@ref`, and `on_open` drops a target's stage once
    that old. A 404 on the tree of an asked ref asks the repository, to
    tell a missing ref (offer the default branch) from a missing
    repository. The search memo (`memo`, keyed by target, `version` and
    the text) keeps per-frame `rows_at` from searching again; measured
    live 0.03–0.19 ms per keystroke on axum (697 paths), 5.1 ms worst on
    a made-up 100,000-path tree (release build). `drive_search`: one
    `gh search repos` at a time (`searching`), started `PAUSE` after the
    last change (a sleeper thread wakes the panel), a newer text sets
    the running one's cancel flag (`run_bytes` kills it) and starts once
    `Done::Found` for it arrived; `peak` counts concurrent searches for
    the test. Saving: `plan` (each file once, `rel` below the folder it
    was marked in, a lone file by name), `run_save` (`PARALLEL` scoped
    threads over one `AtomicUsize`; `safe_target` makes folders one at a
    time and treats `AlreadyExists` as another worker's folder, a race
    the first live save hit; `write_file` is `create_new` +
    `O_NOFOLLOW`, mode 644); an existing file is skipped before any
    fetch. The save form is `Mode::RepoSave` over the search field, its
    rows `save_rows`; the default destination comes from `ply ls --json`
    on a thread (`focused_pane`: the most recently used live session not
    `pluck-*`, its active tab's focused pane). Enter when done is
    `ply run <session> --tab --cwd <dest> -- $SHELL` (`ply::start_noted`)
    or `/usr/bin/open <dest>`. The code view's `CodeView.link` makes its
    `Ctrl+p` copy the raw link, and `jsonui` hands a Repos detail's
    `Ctrl+c` to `copy_contents` (the file, not the drawn lines) and
    leaves out `Ctrl+Shift+e` and `Alt+Down`. Repos sits in Code, not
    at the root: the root with a pending menu fits `panel_rows` (8), a
    test the plan's root row would have broken. Fixtures:
    `gh-2.92-api-{repo,tree,contents-dir,pull,matching-refs}.json` and
    `gh-2.92-search-repos.json` are live shapes from tokio-rs/axum (the
    tree trimmed, with a submodule, binary, big, LFS and script rows
    added; the fork's owner renamed), `gh-spec-api-tree-truncated.json`
    is spec. The fake `gh` is a `/bin/sh` script with a `case` per route
    (`repos_tests.rs`), any other call a 404 as gh says it.
46. **Enter opens a request editable (3.30.0, plan
    `docs/plans/pluck-http-edit-in-place.md`).** `activate_node` gives
    `Op::EditSend` for a request, a flow and `As saved` when
    `opens_editable` (HTTP's tree, Kludge 7.3.0); otherwise a request is
    `Action::Detail` and a flow `Op::Run`, as before. The request as
    sent is the ordinary detail of the form's node, opened over
    `View::EditSend` (`Ctrl+d`, `AS_SENT_KEY`): the view stays
    `EditSend`, so the form in `KludgeSource::edit_send` lives on, and
    `in_edit` is `edit_open() && detail.is_none()`, `as_sent` the
    other half. What closes the form keys on `edit_open` (`enter_view`,
    `hide`, `open_edit_form`, `drive_edit`, `wanted_rows`;
    `reading_kind` is `edit` for both, so the frame does not move).
    `handle_as_sent_keys` takes Esc, Left, `Ctrl+d` and
    `Ctrl+Shift+Enter` back to the form (`back_to_edit`: the detail
    dropped, masked again) and `Ctrl+Enter` to `edit_submit`, before
    `handle_detail_keys` sees them (its Ctrl+Enter would send the
    request as saved, its Ctrl+Shift+Enter would start a new form). A
    flow's request as sent is `http show <path> --entry <name>` (and
    `--reveal`). `Ctrl+d` because egui's `TextEdit` binds no `Ctrl+D`
    (it takes Ctrl+A/E/B/F/N/P, H, K, U, W) and it reads "details", the
    old `Enter details`.
47. **A provider opens editable; Ctrl+s saves its body (3.31.0, plan
    `docs/plans/pluck-provider-edit-save.md`).** `activate_node` gives
    `Op::EditSend` for `Item::Provider` too when `opens_editable`. The
    form's node is the provider's (so a send is `launch_with`'s Provider
    arm, which takes the patch on stdin like a request, and `Ctrl+d`
    opens that node's detail, `open_provider`, titled `As filled:`);
    `EditSend::provider` (`ProviderForm`) holds the name, Kludge's
    `source`, the 8.4.0 gate (`PROVIDER_SAVE`, worked out when the form
    opens), the replace question and a save under way. One thread asks
    `http show <runprovider> --json` then `http providers show <name>
    --json` (`Payload::EditProvider`), so the form is ready with both;
    `fill_provider` makes the provider's body `orig.body` with kind
    `json` (Kludge's fill sets it), so a changed body never adds
    `body_kind`. `save_provider` (`Target::ProviderSave`, handled before
    the epoch check, like a flow's delete) sends `orig.body` when the
    form's text is still `body_start` (the pretty copy is not what
    Kludge has), and on success moves `orig.body`/`body_start` to what
    was saved, so a later `Ctrl+Enter` left alone is `{}` again;
    `reload_providers` marks the level idle (or stale while it loads),
    as `reload_http` does. Esc while the question is up is
    `keep_provider_entry` (the form stays). `Ctrl+s` is free in the form:
    egui's `TextEdit` binds no `Ctrl+S`. Kludge 8.4.0's `--json` answer
    is a spec fixture (`kludge-8.4-http-providers-save.json`); the fake
    keeps saved entries (`provider_entries`) so `providers show` and the
    list read them back.
48. **S3 wildcard in a folder; the code view follows its cursor (3.31.1,
    plan `docs/plans/pluck-s3-glob-preview-scroll.md`).** `rows_at` at a
    node `s3_folder` knows (a bucket, a prefix) with a `*` or `?` typed
    (`parse::is_glob`) gives `s3_glob_rows`: the folder's own kids
    matched by `parse::glob` (anchored, lowercased, `*` and `?` never
    over a `/`; a subfolder by its name with and without its `/`), not
    the recursive `search`. `visit` calls `drive_s3_all`, which runs
    `cloud s3 ls <bucket/prefix> --all --json` once (`Target::S3All {
    node, seq }`, `S3All::Loading(seq)`); `s3_listed` makes the answer
    the folder's kids (`Load::Ready`, so a plain load still on its way is
    dropped by `loaded`'s Loading check, and a page-2 subfolder row
    descends by its child index) and records `S3All::Ready(at)` with the
    level's `at`: `s3_whole` holds only while the kids are that load, so
    any reload (`Ctrl+r`, `reset` on open or a profile change,
    `reset_cloud`) makes the next wildcard list it whole again without
    hunting every reset. A failure stays (`S3All::Failed`) until
    `reload` or a reset removes it. The search field's hint comes from
    the new `Source::search_tip` (`S3_TIP`), put after the crumbs by
    `fit_hint` (crumbs drop from the left first; without room, the
    crumbs alone). Cloud's Help row gets a Pluck preface (`CLOUD_HELP`)
    as Search code's has. The preview fix is Gotcha 20.
49. **Big lists (3.32.0, plan `docs/plans/pluck-big-lists.md`).** "can
    you try it with s3 and other github loading a lot of data? i think
    we should so lazy laods if possible and use search to effectively
    show data". Measured on a fake S3 folder of 70,000 keys (a release
    test, egui's default 10,000-point screen): a frame took 116 ms with
    nothing typed, 114 ms for the typing frame and 13 ms with a word
    typed (every row laid out each frame; the whole folder filtered
    again on every `rows()` call, several a frame). After:
    0.25 to 0.35 ms with nothing typed (0.02 ms on a 15-row panel), 0.12
    to 0.26 ms for the typing frame, 0.03 ms with a word typed. Per 1,000
    entries on the frame: S3 text 0.06 ms, Repos paths 0.05 ms, an S3
    wildcard 0.3 ms (a row built per hit; `parse::glob` now two cursors
    and the last `*`, no table), so `BIG_LEVEL` is 5,000: the slowest
    about 1.5 to 2.5 ms, once per typed change
    (`the_big_level_filters_on_the_frame_in_a_few_ms`).
    - **Rows once** (`app/rows.rs`): `RowsCache` keeps the level's rows
      under a `RowsKey` (view, mode, query, the source's `rows_gen`) and
      the level's unfiltered rows as `base`, so clearing the search is
      instant. A source with no `rows_gen` is built on each call, as
      before. Kludge's `stamp` is bumped by `receive`, `insert`,
      `idle_below`, `reset`, `drop_s3` and the listings' starts; Repos'
      is `version`.
    - **Drawn on screen only:** see the frames paragraph in decision 9
      (`show_rows`, `ROW_HEIGHT`, `key_sample` over the 64 longest keys,
      `preview_hits` once per serial).
    - **Search on a worker:** `Want` holds the text, `drive_filter`
      waits `FILTER_PAUSE` (60 ms), then runs the source's `filter_job`
      on a `frames::OneRun`; the footer says `searching 70,000…`
      (`grouped`); a newer text sets `filter_stop`. Kludge's
      `s3_filter_job` filters an `S3Snap` of the folder; Repos'
      `search_rows` filters the paths with `search_until`.
    - **Repos lazy:** `Tree::lazy` opens on `git/trees/<ref>` (top folder,
      not recursive); a folder is `git/trees/<sha>` (`valid_sha`,
      `parse_folder_tree`, `folder_path`), `contents` when GitHub gave no
      sha; `Index` and `ask_index` fetch `?recursive=1` once, on the first
      typed text (`add_paths`, `whole`, `partial` for a truncated list),
      and `busy_note` says `indexing paths…` meanwhile. rust-lang/rust's
      recursive tree is 16.6 MB, 2.7 s (torvalds/linux 17.6 MB, 3.8 s).
    - **S3 lazy:** one page as before; `s3_more` (parse.rs) reads
      Kludge's stderr. Kludge's `cloud s3 ls` prints `one page of
      s3://… (--all lists every page)` exactly when S3 has a next page
      (Kludge `crates/kludge-core/src/cloud_cmd/quick.rs`, `s3_ls`); with
      a Kludge that says nothing, a page of `S3_PAGE` (1,000) gets
      `Item::S3More`. `Op::S3Whole` / `list_s3_whole` list the folder
      whole. A wildcard with a literal start (`glob_literal`) runs
      `S3Some` (`drive_s3_some`, `s3_some_listed`, `s3_some_for`, the
      listing a child `NARROW | node`): Kludge passes the prefix verbatim
      to ListObjectsV2 with delimiter `/`, so a prefix not ending in `/`
      returns the keys and subfolders starting with it, named in full;
      Pluck names them below the folder with the folder's prefix
      (`s3_page(.., prefix)`). S3 compares the literal as typed, so a
      start in another case lists nothing: an empty narrowed listing
      (`s3_none_start`) makes `drive_s3_all` list the folder whole once
      (`list_s3_whole`; `s3_glob_over` shows `searching all keys…` until
      it is in) and match it case-insensitively as 3.31.1 did, and
      Kludge's `busy_note` puts `no keys start with "<literal>"; searched
      the whole folder` in the footer.
    - **Pull requests:** a full list (100) with text typed gets a last
      row (`GH_SEARCH_ID`, `GhSearch`); `Op::SearchGithub` runs
      `search_github` (`search_text_args`, `search_list`: the list's
      qualifiers, then `--` and the words) and `Done::Searched` appends
      what the list did not hold.
50. **Your open Jira stories at Stories (3.33.0, plan
    `docs/plans/pluck-issei-my-jira-stories.md`).** "this can be more
    feature rich where when i land on story i see open and in progress
    stories and have the option of moving on from here". No new Issei
    verb: Issei 3.1.0's `story find @me --json` (`statusCategory !=
    Done`) is the list, through the 3.26.0 `find_call` (exit 3 is
    `JIRA_UNSET` then Issei's line). `IsseiSource::mine` (`Mine`): `want`
    is set when Stories is entered (`visit`'s `last_level`), when its list
    starts loading there, and on `on_open`; `ask_mine` spawns the call
    (`Target::Mine`, `Payload::Found`) once the version is known, never
    before 3.1.0 nor while one is out. `mine_in` keeps a node per key
    (`Mine::nodes`, `Item::StoryAdd` as the 3.26.0 found issue, text and
    hint from `Issue::mine_line`/`mine_hint`) so a row's id survives a
    fetch; a stored issue (`stored`, or a key in the loaded `story list`)
    is left out at draw time (`mine_rows`), and the rows go before Help
    (`before_help`), in `level_rows` and, filtered on text or hint, in
    `rows_at`. Exit 3 is `Item::JiraUnset` (a dim row with a node id;
    `Op::JiraSettings`, the panel sets the trail to `settings_path`, Token
    › Settings); any other failure an `INFO_ID` dim row; a usage error
    nothing. The Issei source has no `rows_gen`, so its rows are built on
    each call; the panel keeps the highlight when the rows join:
    `drive_trees` notes the highlighted row's id while `mine_waiting`
    (`mine_keep`) and puts it back after `take_mine_joined`. After an add,
    `Mine::select` makes `select_added` set `preselect` once Stories lists
    again, so the new stored row is highlighted.
40. **The expanded viewer (3.22.0).** "cant we increase the size of the
    viewing area. sort of like a floating pane." One window, resized: a
    reading view (`reading_kind`: `edit`, `code`, `ask`, `run`, `json`,
    `text`, `detail`, `preview`) asks for `platform::expanded_frame`
    (`viewer_width` × `viewer_height` of the visible frame of the panel's
    screen, `MonitorRect::visible`, rounded, at most 1400 × 1000, at
    least the compact panel, centred), a list for the compact frame.
    `reposition` sends only `InnerSize` and `OuterPosition` (a test reads
    the viewport commands), so the `AXFloatingWindow` subrole and the
    floating level `configure_window` set stay, as the note editor's
    taller panel (decision 11) showed. `applied` carries
    `(width, rows, expanded)`. The toggle is `Ctrl+Shift+m`
    (`EXPAND_KEY`): `Ctrl+Shift+f`, the plan's first pick, is Format JSON
    in the note editor; `Ctrl+Shift+m` is monospace there too, but the
    editor is no reading view, so the toggle never sees it. Expanded
    type (`Typo`): 13 pt monospace, lines `round(13 × 1.35)` high, 16 pt
    padding, the column capped at 110 characters (plus the gutter and
    the fold marker) and centred; the kg preview goes beside the list
    (the frame is wider than `WIDE`). `fit_footer` keeps a compact
    reading view's keys in order while they fit, then `Ctrl+Shift+m more
    room`. Measured headless 2026-11-11 (`room_to_read_compact_vs_expanded`,
    1512 × 945 visible frame): 14 lines compact, 35 expanded, in the JSON
    viewer and the code view (3.31.1 counts the spacing between rows,
    Gotcha 20: the same frames measure 11 and 30). 3.25.3: a kind with no `viewer_expand`
    entry opens expanded only if it is in `config::EXPANDED_KINDS`
    (`code`, `preview`: code search); `Config::expands` is the one rule
    `PluckApp::expanded` asks.
51. **Passwords and the jump keys (3.35.0, plan `docs/plans/yoink-2.0.md`,
    Designs 9 and 9b).** `sources/passwords.rs` is a tree source over the
    `yoink` CLI (Design 8's contract: exit 1 not found, 2 usage, 3
    locked): `ls --json` on a thread once per show (`on_show`; the
    top's `visit`, or `visit_root` once something is typed), logins as
    rows whose id is their Yoink id hashed (`Login::row_id`, top two bits
    clear), `[0]` the generator (its search field is the length and
    symbols, `parse_gen`; the choice is in the row id, `Gen::row_id`),
    `[0, 0]` Save as login (`parse_login`; what the rows were built from
    is kept in `typed`, a `Mutex`, so Enter saves what was shown). Exit 3
    is `Load::Locked`: one row, `Op::Unlock`, which the panel runs with
    `terminal::open` (`yoink store unlock` in a Plyterm session). Every
    other `Op` runs after the panel hid, on a thread
    (`app::passwords_op`): `reveal` reads stdout through `cli::Bin` (a
    pipe; the value never in argv or the log, one trailing newline
    dropped) into `paste::paste_secret`; Open site runs the Browser
    `Driver` (`Op::Page`) then `paste::copy_secret` (no keystroke). The
    calls go through `PluckApp::pastes` (`Pastes::SYSTEM`; `for_test`
    records them, `Pastes::RECORDED`, so no test writes the clipboard).
    `paste_secret`'s hold is `paste::hold_secret` over a `Board` (the
    system clipboard, a fake in tests); a secret is written with
    `paste::SECRET_TYPES` (concealed, transient, Pluck's no-history),
    the clip put back after it plainly. A card copies `card.number`, a
    note `notes` (Yoink 2.0.0 has no password for them). `pluck
    recovery status` lists Yoink (`storecli::yoink_seal_word`: Ermine's
    status shape; `recovery` the shared word, or an object in the shared
    shape; a `key` of missing, mismatch, locked or error adds Yoink's
    `error` line; a stale seal names `yoink store seal`). The fixture was
    checked against the real Yoink 2.0.0 (commit 1e351415), and
    `app::tests::passwords_end_to_end_with_the_real_yoink` (ignored;
    `PLUCK_REAL_YOINK`, `PLUCK_REAL_YOINK_LOGIN`,
    `PLUCK_REAL_YOINK_LOCKED`: wrappers running the debug `yoink` in a
    scratch HOME on `YOINK_TEST_KEY` / `YOINK_TEST_KEYSTORE=refuse`)
    drives the panel against it. The tests run
    `src/sources/testdata/yoink-2.0-spec.sh`, a fixture of the contract
    copied into a test folder (`passwords::fixture::yoink`), whose
    `argv.log` shows a revealed value never reached a command line.
    The jump keys are `root::JUMPS` (name, letter, label, entry, `Then`:
    open, a child by label such as Cloud › DynamoDB, or Browser with an
    engine first, `BrowserSource::prefer_engine`); `jump_letters` puts
    `jump_keys` overrides first (an override takes the letter from the
    entry that had it). `PluckApp::jump` lists `Row::Jump`s on the root
    or a group; `handle_jump_keys` starts it on `Space` with nothing
    typed (and `Event::ShowMenu` on a focused, empty root), takes the
    typed letter out of the input before the field sees it, and
    `jump_to` opens the entry from its group, then the child or the
    engine. `config::fill_shortcuts_335` is the one-time step
    (`seen_shortcuts_335`, `#[serde(default)]` so a config from before
    reads false while `Config::default()` is true) that gives empty
    `browser_hotkey`, `http_hotkey` and `passwords_hotkey` their
    `SHORTCUT_*` defaults unless another shortcut has the chord. The
    plan's Ctrl+Shift+b, k and h all clash with Ply's default
    `ctrl_shift_alias` (and h with `TUCK_KEY`), so Browser has a,
    Passwords y and HTTP none.
52. **The Passwords drill-down (3.36.0, plan
    `docs/plans/passwords-drilldown.md`, Designs 4 to 8).** A login row
    has `child: Some(index + 1)` (its place in the list; `[0]` stays the
    generator), so `Enter`/`Right` descend into `[k]`, the entry level
    (`entry_rows`). A root search hit returns the same `Action::Descend`;
    `PluckApp::descend_row` opens Passwords first (the login
    highlighted, `from_root`) when the view is not inside a source. A
    field row's id is `FIELD_TAG | index << 8 | field` (`field_of_row`;
    `FIELDS` names Yoink's field, the label and the mask), so `activate`
    and `keys` need no path. Rows follow `Login::entry_fields`: the
    kind's rows, filtered by Yoink 2.0.1's `fields` when it is there.
    `Ctrl+e` (`app::passwords_chords` → `toggle_reveal`) reads the field
    with `revealed` on a thread; the answer (`Answer`, tagged with
    `reveals`, which every `hide_values` bumps, so a late one is dropped)
    becomes a `Shown` whose value is a `Zeroizing<String>`. `visit`
    hides on leaving the entry and calls `expire(Instant::now())`; the
    worker wakes the panel once `linger` is up; `on_hide`, `on_tuck`,
    `on_open`, `on_show` and `visit_root` hide. Tests step the clock
    (`expire(now + SECRET_LINGER)`) or shorten it (`set_linger`). Not
    `Ctrl+r`: it is `reload_level` in every tree source and Passwords is
    one; `Ctrl+e` is the reveal key of detail views and key levels, and
    Passwords has no key editor, so it was free. The per-frame row's hint
    and egui's text layout hold ordinary copies of a shown value while it
    is on screen; only the source's copy is zeroized. In tests `say!`
    also keeps its lines (`brand::said`), so a test asserts that no
    revealed or pasted secret reached the log.
53. **Flows, a section of its own (3.37.0, Kludge 8.9.0, plan
    `docs/plans/kludge-flows-section.md` Design 7).** `Item::Flows` is
    a top row of HTTP (`http::top`, after Providers; `TOP_ROWS` 11) and
    an `aside` subtree. `flows_kids` lists `http flows --json`
    (`flow_list_rows`): a flow with one target is an `Item::Entry`
    (`collection`, `path` = the target, `name`) directly, so Enter
    (`Op::EditSend`, `http show <path> --entry <n> --json`), Ctrl+Enter
    (`Op::Run`, `--entry`) and Ctrl+Backspace are the 3.26.0 code paths
    unchanged; one with several (or none) is an `Item::FlowTargets` lazy
    level over `http flows targets <c> <n> --json` (`flow_target_rows`,
    an `Item::Entry` per target). Everything is gated on `flows_ok()`
    (`FLOWS_SECTION` = 8.9.0): before, `flows_rows` gives the level one
    info row and `flows_kids` stays `Idle`, as Export does before 8.1.0.
    `ask_flows` asks `http flows --json` instead of `http entries
    <collection>` and `flows_known` gets `FlowsOf::Targets`, so only the
    requests named there become levels (`FlowsOf::Count` keeps 3.26.0's
    every-request rule for 8.1 to 8.8). `delete_flow` takes
    `FlowTargets` too and runs `http flows delete`; `flow_deleted` and
    `reload_http` call `reload_flows` (an import can make a flow).
    `form_imported` (app.rs) on a flow with 8.9.0 calls `jump_to_flow`
    and puts the trail on Flows; `take_jump` then answers
    `take_flow_jump` (Flows' index, the flow's row) once Flows is listed.
    There is no `entries save` verb in Kludge, so Ctrl+s on a flow is
    left out. `files::Kind::Curl` offers `.sh` / `.curl` / `.txt` files
    starting with `curl` in Import file…; Kludge 8.9.0 itself turns a
    flow curl in a file into a flow. Fixtures `kludge-8.9-http-flows*.json`
    are live reads of a debug 8.9.0 on a scratch store; the live test
    (`scripts/live-kludge-flows.sh`, now finding Kludge at
    `../kludge` in the monorepo) also walks HTTP › Flows.
54. **Repos' code search (3.40.0, `repos.rs`, `github.rs`,
    `app/preview.rs`).** "the search is mostly going to be on a single
    repo and a word search is fine. local search i can just use kludge
    search" (the user). Inside a repository, text with `/` first
    (`CODE_PREFIX`; `code_query`) is GitHub's code search, not a path
    filter: `/` is find-in-page in Ermine, a leading `/` matches no path
    of a tree (they have none), `?` is a pending Browser branch's and
    `#` / `@` / `:` / `-` are taken (pull request numbers, Jira people,
    Ermine's commands). `Gh::search_code` runs `gh api -X GET search/code
    -f q='<scoped_words> repo:<o>/<r>' -f per_page=30 -H <TEXT_MATCH>`
    (one raw field, so an `@` is not a file; `repo:`/`org:`/`user:`
    dropped), capped at 4 MB; `parse_code` reads only `items[].path` and
    `text_matches[].{property, fragment, matches[].{text, indices}}`
    (`content` only), `total_count`, `incomplete_results`, and places
    each match by its `indices` as characters, then as bytes, when the
    text there is the match's, else by looking for its text. The debounce
    the top had is now `Pause` (typed, at, running), one each for the
    top (`top`) and the code search (`code_pause`); neither starts while
    the other's process is alive, so `peak` stays 1 across both. A code
    search's answer is kept by target and words (`Code`); its rows are
    `CODE_ID | t << 32 | i` (never a tree entry: the lazy tree may not
    hold the file, and a hit is at the default branch), resolved by
    `hit_of`; `FileAt` (`file_at`) makes a tree file and a hit one thing
    for `detail`, `open_detail`, `code_view` (its `hit` the first line
    holding the match), `raw_link`, `copy_contents` and `page_op` (with
    `#L<n>` once the text is in). A new answer drops the hits' previews
    (their ids are places in the answer). `drive_code` knows the searched
    branch when the target opened at its default, else from `repos`
    (`Cache`), else asks `repos/o/r` on the search's thread first and
    keeps the answer. `RateLimited` (now also HTTP 429) sets `code_hold`
    for `CODE_HOLD` from the search's thread, which wakes the panel once
    it is over; words with an answer, limited or not, are never asked
    again until Ctrl+r (`reload` drops it). `sources::Hits` (Kludge's
    `is_hit`/`hit_preview`/`has_lines`/`wants_lines`, and Repos') lets
    `sync_preview` show either through `Registry::hits_of`; Repos'
    `Preview` is `bare` (fragments have no line numbers: no gutter). Esc
    with a `/` query in a repository clears the field (`track_query`
    puts the row back) instead of going up. Fixture
    `gh-spec-api-search-code.json` is GitHub's documented shape, not a
    live read; the fake `gh` gained `Answer::Fail` (stderr and an exit
    code) and `calls_on` (each call's `GH_HOST`).
55. **Repos' search where the files are (unreleased, `repos_local.rs`,
    `repos.rs`, `github.rs`, `command.rs`, `app/repos.rs`).** On the
    user's first real use GitHub answered `{"total_count":0,
    "incomplete_results":true}` for any word in their own public repo:
    the REST API searches only the legacy index. Decisions:
    - **Order: clone, fetched copy, GitHub** (`ReposSource::way`, one
      `Way` per answer, kept in `Code.way`, so an answer from another way
      is asked again, e.g. once a copy is fetched). The clone wins
      because it is instant, exact and offline; GitHub stays for
      repositories with neither (rate limit unchanged). `way` is None
      while the clone scan (`github::scan_paths`, now with each clone's
      folder) runs; the search waits for it.
    - **A clone is searched at a commit, not the working tree:**
      `git rev-parse --verify --quiet <ref>^{commit}`, then
      `origin/<ref>`, then `HEAD` (said); then `git -C <clone> -c
      core.fsmonitor=false grep -n -I -i -F -z --no-color --no-column
      --full-name --max-count=5 -e <words> <commit> --`. That is what
      Pluck's tree shows, needs no checkout, and the preview reads the
      same bytes (`git cat-file blob <commit>:<path>`), so the line is
      exact. `--max-count` is git 2.38+: refused, it is asked again
      without. `--no-color`/`--no-column` keep a user's config from
      changing the output. macOS's `/usr/bin/git` is never run (it
      offers the developer tools install, a window): Homebrew's, the
      Command Line Tools' or Xcode's own `git` is (`local::GIT`).
    - **One literal phrase** (`-F`, `-i`; the scoped words joined by one
      space), not words in any order: grep has no AND, and it matches
      what the user reads in the row.
    - **Bounded** (`local::bounded`): through the `Runner`'s `stream`,
      ended at `LINES_MAX` (200) lines or `BYTES_MAX` (256 KB) with a
      stop flag the caller's cancel is copied into; exit 1 with an empty
      stderr is no match; a failure's row is its first line with any
      word holding a `/` dropped (no paths in rows or the log). The log
      has verbs, exit codes, line counts and times only.
    - **The fetch is explicit** (`FETCH_ID | t`, `Op::Fetch(t)`,
      `fetch_op`; Enter again stops it). `Gh::download` streams `gh api
      …/tarball/<ref>` into a `create_new`, `O_NOFOLLOW`, 0600 file
      through the new `command::stream_env` (spawn with env + `pump`), so
      it is never in memory, cut at 200 MB (GitHub's `size` refuses
      bigger first; `RepoInfo` gained `fork` and `size`). `tar -tzf`
      names are checked as they stream (`check_name`: no absolute path,
      no `..`, one top folder, `pax_global_header` aside, at most
      300,000) before `tar -xzf … --strip-components=1 --no-same-owner
      --no-same-permissions` (bsdtar and GNU tar both take these);
      symlinks are then unlinked, so nothing in a copy points out of it.
      Everything happens under `.part-<sha>` names removed on any
      failure (`Parts`' drop) and at the next fetch; only the final
      rename makes `<sha>/`, the one thing `Copies::find` trusts.
    - **Keyed by the tree's sha** (`github::tree_sha` of the
      `git/trees/<ref>` answer Pluck already has, `Tree::sha`): it
      changes exactly when the content does, so no extra call is needed
      to know the ref moved; the tarball is asked by ref. A new copy of
      a ref drops the older copy of that ref (`<sha>.used` holds `<secs>
      <bytes> <ref>`). Small race, accepted: a ref that moves between
      the tree's load and the download is kept under the older sha until
      the next load.
    - **LRU** (`Copies::evict`): at most `KEPT` (5) copies and
      `KEPT_BYTES` (500 MB), least recently searched first (a search
      `touch`es `.used`), never the one just made; a copy over 500 MB
      unpacked is refused. `paths::tighten` stops at depth 4, so it never
      walks the copies.
    - **grep, not rg**: Pluck runs `rg` nowhere else, `grep -r -n -I -i
      -F --null -m 5` is on every Mac and Linux box (BSD and GNU take the
      same flags), and rg's ignore/hidden rules would make a copy's
      search differ from a clone's.
    - **The list** (`top_rows` with a `/` query is the list unfiltered;
      `visit` at the top never calls `drive_search` for it): the source
      keeps the pause (`list`, `list_went`), `list_search_due` is true
      once per text, and `app/repos.rs` (`repos_list_descend`, called
      from `drive_repos`) goes into the highlighted row's child with the
      query, leaving the list's own text empty; `enter_from_list` primes
      `code_pause` so the search starts as the tree is in. `track_query`
      keeps the highlight while a `/` query is on the list; Esc in that
      search (`came_from_list`) goes back up and re-highlights the
      repository (opening it moves it first in the recent rows).
    - Tests: `repos_local_tests.rs` (the in-process `FakeTool` for git,
      tar and grep; the `/bin/sh` fake gh for the download), plus two
      that run the real `tar`/`grep` and the real `git` on a tiny repo
      made in a temp dir (own config, no signing), skipped when missing.
56. **Run works like Debug; Sync dependencies (unreleased, Issei 6.1.0,
    Ply 3.23.0).** The user: "maybe we just follow what debug does. we
    can change session from debug to issei and name tabs as debug -
    appname/profilename, run- appname/profile name". One Ply session
    (`debug::SESSION` = `issei`) for every tab Pluck starts for Issei;
    `debug::kind_title(kind, name)` = `<kind> - <name>` for `run`,
    `test`, `debug`, `sync`, `make` (3.50.0; `ply::pluck_named` knows
    them, and `kludge` and `editor`);
    `target_name` makes a profile named like a project `<name>
    (profile)`, so the two never share a tab (or a Kludge set).
    - **Landing.** `debug::land(ply, log, title, cwd, argv, env,
      tab_named)` is the one path for Run, Test and Sync (Debug keeps its
      own, decision 43, now in session `issei`): `ply ls`, then
      `found_titled`: `Found::Running(pane)` → `Landed::Running` (the
      caller focuses it and starts nothing: `go_to_running`, the footer
      `running already; went to its tab`); `Found::Leftover(pane)` (the
      `--keep` pane of an ended run) is logged; either way
      `new_tab_args` (`--new --tab`, which also makes a missing
      session; 3.50.0: never `into_tab_args`'s `--split right --at`,
      gone). 3.50.0: make targets land the same way (`Item::Make`,
      3.52.0 `Op::MakeInPly`, `IsseiSource::make_in_ply`, Shift+Enter
      through `make_tab_op`; tab `make_title`: `make - <slug>:
      <target>`, argv `make <target>` after `parse::safe_target`).
      3.52.0, Enter (`Op::Make`, `IsseiSource::make`) runs it in the
      panel instead: a `Run` of `RunKind::Make` keyed by the row's item,
      `run_thread` with `IsseiSource::make` (a `Runner`, `Bin("make")`;
      tests swap a fake) and `Runner::stream_group`
      (`command::stream_group`: `current_dir` = Issei's `make.cwd`, stdin
      null, `process_group(0)`, one SIGTERM to the group on stop,
      `command::terminate_group`); env `PATH` = `launch_path`, the rest
      Pluck's own. `LIVE` holds it as `pid | GROUP` (`term_entry`), so
      `stop_all` and `on_sigterm` reach make's recipes; `live()` (the
      restore's count of Issei launches) skips it. Its stderr is never
      logged (the recipes' output), only the exit; Issei's `newer` and
      store checks are off for it. `RowLaunch::Show(RUN_ID | n)` opens
      the run view; a running one is shown, never started twice; one in
      Ply is gone to. Then `ls` again and every pane of the title with
      no launch in it is closed (`ply::close`, checked by session and
      title), the new one never; the tab number is read after that.
      `--keep` on every pane, `--tab-title` with Ply 3.23.0.
    - **No where.** `launch_row` no longer opens the place picker for a
      Run row (`RowLaunch::InPly` straight away); `Places` and
      `run_places` stay because Branch in Kludge's Git tab and Open
      project runner use them. The env is the row's (`Left` / `Right`,
      kept in `run_envs` as since 3.24.0); prod still asks twice on the row.
      Every launch from Pluck passes `--force`, so a pre-flight warning
      never stops it; Issei 6.1.0 refuses only on errors anyway.
    - **No history.** The Running in Ply rows are gone; a `PlyRun` is
      still kept per row (`ply_runs`, `PLY_ID | n`) and is what the
      row's tag (`<env> · <kind>: <state>`), `Ctrl+k`, `Ctrl+g` and
      `Ctrl+o` read. `Enter` on a row whose tab runs it goes there.
    - **Sync.** `parse::App.sync` is `list --json`'s per-app `sync`
      (`{tool, argv, cwd, by}`, null or absent → no row; an Issei
      before 6.1.0 has no group). `Item::Sync` rows under Run › Sync
      dependencies, hint `<argv> · from <by>`, `Ctrl+o` the command,
      the folder, the tab; `IsseiSource::sync` runs the argv as Issei
      gave it in the app's folder (`root/cwd`, refused when not a
      folder) through `land` with title `sync - <slug>/<app>`; no
      Issei call, no shell. Without Ply it says to run it in a terminal.
    - Fixtures: `ply-3.23-spec-ls-issei.json` (session `issei`, a
      `debug - demo-shop` tab, a pane of the same title in another
      session) and `issei-6.1-spec-list-sync.json` (a real Issei 6.1
      `list --json` of two fixture projects, paths moved under
      `/Users/me/src`).
57. **Folders (unreleased, `sources/folders/`, `app/folders.rs`,
    `command.rs`).** The user: "i usually have a list of terminal tabs
    open … allow me to git commit and create pr and some git operations
    from pluck on those directories where it applies". A tree source
    (`SourceId::Folders`, `Action::Folders`, `EntryId::Folders` in the
    Code group, jump `l`), present when `folders::detect` finds a git
    (`git::find_git`: the launch PATH, then Homebrew's; on macOS
    `/usr/bin/git` only with the developer tools there, since the shim
    alone opens Apple's install dialog).
    - **The list** (`list.rs`, pure): `cwds` (each distinct pane `cwd`
      of a session `issei::debug::ours` keeps, with its `Place`s),
      `group` (by `git rev-parse --show-toplevel`, asked in parallel by
      `resolve_all`, each `git::QUICK`; a worktree is its own top;
      repositories by name, then the rest by path; `Resolved::Unknown`
      is a row with its reason), `tilde`/`parent_words`. Each
      repository's `git status` on a thread of its own
      (`git::READ_LIMIT`): `states`, `…` until then. Read on open and
      `Ctrl+r` at the top only: the levels below use the folder's index
      as their child, which a re-read would move (runs are kept by the
      repository's top, `runs`).
    - **The repo view** (`mod.rs`): rows by id `rid(kind, f, n)`
      (`K_ACT`'s `Act`, `K_FILE`, `K_BRANCH`, `K_STASH`, `K_RUN`); child
      `BRANCHES`/`STASHES`. `load_repo` reads status, `for-each-ref`
      (`git::BRANCH_FORMAT`), `stash list`, the push remote
      (`pick_remote`: the branch's, else `origin`, else the only one);
      then `check_pr`. Stage/unstage (`quick`, `Git::write`: no SIGKILL,
      one SIGTERM at `INDEX_LIMIT` so git removes `index.lock`) say so in
      the footer; everything else is a `run::Run` (one per repository
      at a time) of `Step`s (`Git`, `Commit`, `CheckStash`,
      `CheckBranch`, `Gh`) on a thread (`run_steps`, the first failure
      ends it, `git::explain` adds what to do), drawn as `Body::Rich`
      with a `RunState`, stopped by `Ctrl+k` (`Run::ask_stop`, one
      SIGTERM to the group via `stream_group_env`). Diffs for the
      preview pane through `Hits` (`open_detail` on a `K_FILE`;
      `app/preview.rs` asks again when `stamp` moves and the row has no
      lines, since a file row is a place in a list read again). Texts
      typed (`Typing`: a commit's summary then body, a branch, a stash
      message, a PR's title then text) through `Mode::GitText`.
    - **Safety** (`git.rs`'s module docs): `safe_env` on every child
      (`GIT_TERMINAL_PROMPT=0`, `GIT_ASKPASS`/`SSH_ASKPASS` =
      `failing_program`, `SSH_ASKPASS_REQUIRE=force`,
      `GCM_INTERACTIVE=never`, editors failing, no pager,
      `GIT_OPTIONAL_LOCKS=0`, `GH_PROMPT_DISABLED=1`), `UNSET`
      (`GPG_TTY`, `GIT_DIR`, `GIT_WORK_TREE`), stdin null, a process
      group without a terminal (`command::group_command`). `pre_args`:
      `-c credential.helper=` first on every call (git's reset of the
      helper list: no osxkeychain, no Git Credential Manager, so never a
      Keychain dialog), then gh's helper for `https://<host>` alone.
      OpenPGP signing through `gpg_wrapper` (`--batch --no-tty
      --pinentry-mode error`, written 0700 into `outside::dir`); X.509
      and an SSH signer of its own (`gpg.ssh.program`) refused. The argv builders are the only operations (tested
      against `NEVER`); a typed value is one `--opt=value` argument or
      follows `--` with `--literal-pathspecs`; a new branch passes
      `branch_name_ok` and `check-ref-format --branch`; a stash is
      checked by its commit before apply, pop or drop. Logged: verb,
      exit, time; shown lines through `redact_line`.
    - **Pull requests** (`pr.rs`): offered when `gh_repo` (gh found, the
      remote `github::parse_remote`'s on the host `set_github` resolved
      like Repos') says so, else `PrState::Absent(why)`; `gh pr list
      --head`, the default branch from `refs/remotes/<r>/HEAD` else `gh
      repo view`, `prefill` from `git log <r>/<base>..HEAD`, `gh pr
      create` with every value `--flag=value`; the URL from its output
      (`created_url`), `Ctrl+Enter` in the run view opens it.
    - Tests (`folders/tests.rs`): porcelain v2 / branch / stash parsing,
      a `ply ls --json` fixture (`LS`: dedupe, worktree, non-git,
      skipped sessions), argv with hostile values, then the source on
      real repositories in temp dirs (`Scratch`: `GIT_CONFIG_GLOBAL` /
      `GIT_CONFIG_SYSTEM` scratch files whose credential helper leaves a
      marker no Pluck call may make, `GIT_ALLOW_PROTOCOL=file`), a
      loopback server answering 401, a fake gpg, a fake `gh`, a git that
      hangs.

## Linux (3.38.0)

Plan `docs/plans/linux-wave-1.md` in klugutils, Designs 1 and 6. X11
only; everything below is `cfg(target_os = "linux")` and macOS is as it
was.

- **The key store** (`crypto::os_store`): `keyring` 3 with only
  `sync-secret-service` (as plyd and Yoink), not keyring-core (which is
  `cfg(not(linux))` now). Same service and account names as the
  Keychain's; the item's account is the attribute `username`
  (`secret-tool lookup service dev.dhishumb.pluck username db-key`). A
  D-Bus failure is an `Err` from the vault, so `resolve` keeps the store
  closed (`LOCKED_LINE` is "no Secret Service (start gnome-keyring); the
  store stays closed" on Linux) and mints nothing. The quiet bound
  (`QUIET_BOUND`, 5 s) applies unchanged: a gnome-keyring that would
  prompt (no login collection yet) times out instead of hanging.
  `STORE_NAME`, `KC`, `HERE`, `HERE_KEY` and `MISSING_ITEM` word the
  notes per platform; on macOS they are the old words exactly.
- **The clipboard** (`paste::with_clipboard`): one `ClipboardContext`
  for the run behind a mutex. clipboard-rs's X11 context spawns a thread
  per context that serves the selection and never ends (it holds an
  `Arc` of the context), so a context per call leaked two X connections
  and a thread per clipboard change; and two reads on one connection
  would take each other's replies, hence the mutex. `paste::System` is
  the `Board` that locks per call, so a secret held 30 s never blocks
  the capture. clipboard-rs prints to stdout on every selection change:
  the unit drops stdout.
- **The panel:** a `with_window_type(Dialog)` viewport (dwm floats
  dialogs; class `pluck` comes from the app id), hidden on the first
  frame (X11 maps it at start whatever `with_visible(false)` says, and
  dwm focuses it), placed with `cursor_monitor` (`x11.rs`; positions in
  root pixels, `scale` from `Xft.dpi`), and focused by
  `platform::raise_window` after `Visible(true)`: `SetInputFocus` on the
  panel's window (`configure_window` keeps its id) until it holds, six
  tries 80 ms apart, since dwm sometimes left a just-mapped panel
  unfocused and typing went nowhere. `focus.rs` reads the input focus
  first: dwm leaves `_NET_ACTIVE_WINDOW` stale after focus it did not
  give.
- **Hotkeys:** `global-hotkey`'s X11 manager runs on its own thread and
  takes calls from any, and `on_main_thread` is a plain call here, so the
  `Hotkeys` live in a `Mutex` (`with_hotkeys`), not the UI thread's
  thread-local. `AlreadyRegistered` is another client's grab
  (`grab_failure`). Defaults: `config::keys` (the Linux block says why
  each chord).
- **Paste:** `paste::in_terminal` (`TERMINALS` by `WM_CLASS`) adds Shift
  to the synthesized chord; `synthesize_chord` first waits (≤ 1 s) for
  the user's own modifiers to be let go (`x11::modifiers_held`): on X11
  XTest keys join the held Super.
- **Supervision** (`launchagent.rs`): the Linux `imp` drives a systemd
  user unit (`unit_text`, `unit_name_for`, `parse_show`); `PLUCK_UNIT` is
  launchd's `XPC_SERVICE_NAME`; `KillMode=process` keeps what the
  daemon spawned alive across a restart; the unit's own copy stops
  itself with `--no-block`. `KLUG_SCRATCH=1` runs no systemctl.
  `scripts/install-linux.sh` is the installer (`install.sh` execs it).
- **No display at start** (`display.rs`, `display::ensure`, called in
  `run_daemon` after the log is up and before the store key and the
  clipboard watcher). The unit is `WantedBy=default.target`, so on a
  machine that logs in on a tty and starts X later (xinit, or a display
  manager that never activates `graphical-session.target`) systemd starts
  the daemon with no `DISPLAY`; the variables reach the user manager only
  once X runs (`import-environment` in `~/.xinitrc`). It used to panic in
  clipboard-rs, fail the event loop and exit 0, which
  `Restart=on-failure` ignores: dead for the session. Now `display::find`
  (pure, tested on every platform) decides from `WAYLAND_SOCKET`,
  `WAYLAND_DISPLAY` and `DISPLAY` whether a display answers (a local X
  display's socket, file or abstract, must take a connection; a remote
  one is taken as there). None: the unit's copy (`launched_by_agent`)
  logs one line and waits, `poll_delay` 1, 2, 3, 4, then 5 s, asking
  `systemctl --user show-environment` (and its own environment again,
  for an X that comes back on the same `DISPLAY`); when one answers it
  logs one line and `exec`s itself with the manager's `DISPLAY`,
  `XAUTHORITY` and `WAYLAND_DISPLAY` (same pid: systemd sees no restart,
  the start limit is not used; fd 2 goes back to `systemd.log`, since
  the log pipe's reader dies with the exec). It never gives up, and logs
  nothing per look. A copy not run by the unit exits
  `display::NO_DISPLAY_EXIT` (75) after one line; a failed `exec` too,
  and `Restart=on-failure` then starts one with the manager's
  environment. An event loop that fails for any other reason exits 1
  (Linux; macOS unchanged, KeepAlive restarts whatever the status). The
  unit text did not change for this, so an installed unit is not
  rewritten. `pluck status`, `pluck daemon status` and `pluck doctor`
  give the last run's reason when the daemon does not answer
  (`log::last_stop_in`: its last "no display yet", "event loop failed"
  or "ERROR panic" line since the last start). `tests/no_display.rs`
  runs a real scratch daemon with no display (Linux).
- **Tests:** the three clipboard-writing app tests use `assert_copied`,
  which accepts the clipboard's refusal when `DISPLAY` is unset (and
  prints why); run `cargo test` under a scratch Xvfb to check them in
  full. `laptop()` gives its monitor in each OS's native units.

Testing on megabox (what 3.38.0 was checked with): everything in a
scratch `HOME`, `XDG_*` and `XDG_RUNTIME_DIR`; Xvfb on a free display
(`:90`, never `:0` or the user's); the Secret Service only inside
`dbus-run-session` with its own `gnome-keyring-daemon --unlock
--components=secrets` fed a test password; a bare `dbus-run-session`
is not "no Secret Service" (D-Bus activation starts gnome-keyring): use
no bus at all. dwm and st run on the Xvfb display to check the float,
the focus and the Ctrl+Shift+v paste; `xclip` copies (redirect its
output: it stays alive serving the selection). Never install the unit
for the real user: `KLUG_SCRATCH=1` writes it without systemctl, and
`systemd-analyze --user verify` checks it.

Linux gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D
warnings`, `cargo test` (headless, and again with `DISPLAY` on a scratch
Xvfb).

## Gotchas, in the order we hit them

1. **macOS Dock icon flash**. Setting `NSApplication.activationPolicy =
   .accessory` via `objc2-app-kit` after the event loop starts hides the
   Dock icon for the rest of the session, but the icon still flashes
   briefly at launch. The release fix is `LSUIElement=true` in
   `Info.plist`, which requires bundling.

2. **Keychain entries are bound to the binary identity**. `cargo run
   --release` produces a fresh binary on every code change; macOS
   Keychain Services refuses to hand previously-stored entries back to
   the new binary. Up to 3.16 the AEAD key for files therefore lived in
   `~/.pluck/.key`. Installed builds are signed with the stable
   `pluck-codesign` identity, whose designated requirement survives
   rebuilds, so since 3.17.0 the key is a Keychain item (moved there
   from `.key` once). Dev builds run against a scratch `$PLUCK_HOME`,
   whose item is its own (`db-key-<hex>`), or with `PLUCK_TEST_KEY`.

3. **Focus restoration through unbundled launches**. When you `cargo
   run` from a terminal and the panel hides, macOS sometimes bounces
   focus back to the launching terminal (the parent process) instead of
   the user's intended target app. Fix: `focus::capture_prev_app` snapshots
   `NSWorkspace.frontmostApplication` *before* the panel steals focus, and
   `focus::restore_prev_app` re-activates that exact app via
   `NSRunningApplication.activateWithOptions` before the synth-paste
   fires. Windows does the same with `GetForegroundWindow` /
   `SetForegroundWindow`.

4. **Two instances**. Autostart plus a Finder double-click used to give
   you two Plucks: two clipboard watchers, two histories in RAM, and a
   second set of hotkey registrations that silently failed. `main` now
   takes a `File::try_lock` on `~/.pluck/pluck.lock` and exits if it
   can't. The lock is released by the kernel on any exit path, including
   `libc::_exit`.

5. **Autostart path drift**. The LaunchAgent records an absolute path. When
   the binary moves (the 1.0.x `~/.cargo/bin` → `.app` move, a renamed
   bundle) the agent points at nothing while the plist still exists.
   `config.autostart_path` remembers what was registered; `sync_on_startup`
   re-registers when it differs and the old target is gone. Register the
   executable, never the `.app` directory (launchd execs the path
   directly), and resolve symlinks (`~/.local/bin/pluck` links to the
   bundle's binary). The 3.0 migration clears the old app's path: it
   still exists, so `sync_on_startup` would otherwise "follow" it and
   point the Pluck agent at the old binary.

6. **The panel lived on one Space**. A window is bound to the Space that
   was active when it was created (at login: usually Desktop 1), so the
   hotkey on any other Space "showed" it somewhere else.
   `platform::configure_window` sets `CanJoinAllSpaces |
   FullScreenAuxiliary` on the NSWindow, reached through
   `raw-window-handle` on the first frame.

7. **The panel opened on the primary monitor**. With several displays the
   primary one is often the laptop screen off to one side.
   `platform::cursor_monitor` (NSScreen + `NSEvent.mouseLocation` /
   `MonitorFromPoint`) picks the monitor under the cursor.
   `ViewportCommand::OuterPosition` takes egui points which eframe
   multiplies by `pixels_per_point`; on macOS winit divides by the same
   factor again, so points pass through, while on Windows the value is
   physical pixels — `native_to_viewport` hides that difference.

8. **Hidden windows never get a frame**. `Context::request_repaint()`
   only makes eframe call winit's `request_redraw`, and AppKit does not
   deliver redraws to a window that is ordered out (the first frame after
   startup is the one exception, which hid this bug). So the hotkey and socket
   threads go through `main::dispatch`: when the panel is hidden, a
   show/toggle first calls `platform::present_window`, which positions
   the NSWindow / HWND and orders it front natively (on the main thread
   via `dispatch2` on macOS), and only then sends the `Event` and asks for
   a repaint. Slot pastes and the copy chord while hidden are handled on
   the hotkey thread without a frame. `app::VISIBLE` mirrors the app's state for
   this decision. The app must also not loop on `request_repaint_after`
   while hidden.

9. **Focus loss no longer hides (3.22.1)**. Until 3.22.0 a panel that
   lost the focus hid itself, which closed an HTTP run's view while the
   user worked on another screen ("the run/window closed without me
   seeing what happened"). Now the panel stays; `app::FOCUSED` tells
   `main::dispatch` that a hotkey means "bring it back" (raise, keep the
   view) rather than "close it". The viewport still reports `focused ==
   Some(false)` for a frame or two after `Visible(true)` until the OS
   makes it key: until it has been seen focused, `FOCUS_GRACE` (1 s)
   keeps that flicker from marking the panel as behind another app.
   Actions that relied on the focus loss to close the panel (a run or a
   go-to in a Ply pane, a note opened in its editor) now hide it
   explicitly once the other window has it (`handoff`,
   `Source::take_handoff`, `outside_said`'s flag); a failure leaves the
   panel up with why.

10. **enigo must synthesize on the main thread (macOS)**. Mapping a
    letter to a key code goes through Text Services Manager, which
    `dispatch_assert_queue`s the main queue and traps (`SIGTRAP`) from any
    other thread — the process dies with nothing in the log. The Dioxus
    build got away with it because its tokio tasks ran on the main
    thread. `paste::synthesize_chord` now hops to the main queue via
    `platform::on_main_thread` (`dispatch2` `exec_sync`); the sleeps
    around it stay on the worker thread.

11. **The `keyring` facade pulls in a database**. `keyring` 4 depends on
    an embedded SQL keystore unconditionally, which drags in a C `zstd`
    build that needs a cross C compiler. We depend on `keyring-core` plus
    the one native store crate per platform (`apple-native-keyring-store`,
    `windows-native-keyring-store`) instead.

12. **KeepAlive restarts every exit, including clean ones.** Measured
    2026-10-23: a `KeepAlive` job that exits 0 is started again every
    `ThrottleInterval` (5 s). Hence: a LaunchAgent copy that loses the
    instance lock waits on it instead of exiting; `quit_now` calls
    `launchagent::before_quit`, which boots the agent out first;
    `pluck daemon stop` and Settings → Quit daemon boot it out before
    asking the daemon to quit; a copy that *is* the job never boots
    itself out on install / uninstall (`launchctl bootout` would kill
    it) — the plist change applies at the next login; and Settings →
    Launch at login off only removes the plist, leaving a running job
    alone until logout. With `PLUCK_HOME` set, only the scratch label is
    ever touched (see "`PLUCK_HOME`: scratch daemons").

13. **A Unix socket path is at most 103 bytes** (macOS `sun_path`).
    A deep `$PLUCK_HOME` (a sandbox's scratch dir, for instance) makes
    `bind`/`connect` fail with "path must be shorter than SUN_LEN"; both
    errors now say how long the path is. The daemon binds a *shorter*
    temporary name (`.sock.tmp`) and renames it, so the temporary name
    never fails where the real one would fit.

14. **egui's fonts have no `▤`, `⌃`, `⌘`, `⌥`, `⌫` or `⏎`.** The default
    fonts are Ubuntu-Light + emoji fallbacks for proportional text, Hack
    for monospace; only Hack has all of `¶ ▣ ▤` (the `pluck ls` kind
    marks; the panel rows dropped theirs in 3.1.2). None of them has the macOS key
    glyphs (checked against the cmaps of all four bundled fonts), so slot
    badges and hints drew boxes until 2.8.0, which adds
    `/System/Library/Fonts/Apple Symbols.ttf` as a fallback to both
    families (`platform::symbol_font`, macOS only).

15. **A borderless winit window is an `AXStandardWindow`, so tilers tile
    it.** tatami (and yabai, AeroSpace) manage a window when its AX role
    is `AXWindow` and its subrole `AXStandardWindow`; measured on
    2026-10-23, the 2.7 popup (style mask Borderless | Resizable |
    Miniaturizable) reported exactly that and escaped tatami only
    because the daemon is an Accessory-policy app. `configure_window`
    now calls `setAccessibilitySubrole(NSAccessibilityFloatingWindowSubrole)`
    (`NSWindow` conforms to `NSAccessibility` in objc2-app-kit 0.3.2),
    `setLevel(NSFloatingWindowLevel)` explicitly (winit's always-on-top
    is the same level, but this is now logged), adds `Transient |
    IgnoresCycle` to the collection behaviour and `setMovable(false)`.
    The log line `window subrole AXFloatingWindow level 3 movable false`
    confirms it; `osascript -e 'tell application "System Events" to tell
    (first process whose unix id is <pid>) to get subrole of every
    window'` must say `AXFloatingWindow` and `tatami list-windows --json`
    must not list the panel. Address the process by pid: `process
    "pluck"` resolves to whichever `pluck` System Events finds first.
    The window title is `Pluck panel` so a title rule can single it out.

16. **`ps -ax -U <uid>` lists everyone's processes on macOS.** With
    `-a` the `-U` filter is a union, not a restriction: measured
    2026-10-27, `ps -axo user= -U $(id -u)` printed 661 of our
    processes plus 149 `root` and 18 `_rmd` ones. The Processes source
    uses `-x -U <uid>` (658 of ours, plus 2 setuid ones whose real uid
    is ours).
17. **A spawned child inherits the spawning thread's signal mask.**
    std's `Command::spawn` says so ("Inherit the signal mask from the
    parent rather than resetting it", `posix_spawn` without
    `SETSIGMASK`). The first live Issei launch blocked SIGTERM on its
    thread (to keep the daemon's handler off it) and `issei` started with
    SIGTERM blocked: `Ctrl+k`'s SIGTERM never arrived, and 30 s later the
    view said `still stopping…`. Never block a signal on a thread that
    spawns; `launch::tests::a_run_thread_childs_one_sigterm_reaches_it`
    fails (in 3 s) if one is.

18. **`ply` prints its daemon's start-up line on stdout.** Measured
    2026-11-05 with Ply 2.7.0: the first `ply ls --json` against a
    runtime dir with no daemon printed `… INFO ply::client: spawning
    daemon cmd_path="…/plyd"` (ANSI-coloured) on stdout, then the JSON.
    `ply::sessions` and `ply::started` start at the first line that
    opens a JSON value; `ply-ls-spawning.txt` is that capture. Ply 2.8.0
    prints it on stderr; the skip stays for 2.7.0.
19. **egui moves focus on `Tab` too.** `Focus::begin_pass` reads `Tab`
    from the pass's raw input before the app runs, so a form that moves
    focus itself on `Tab` (Edit and send) moved it twice: the form's
    `request_focus`, then egui gave it to the next widget while drawing
    (Method went to the first header, skipping URL; 3.18.0–3.23.0). The
    form now calls `move_focus(FocusDirection::None)` when it took the
    `Tab` (3.24.0).
20. **`ScrollArea::show_rows` puts the item spacing between rows.**
    egui 0.36's `show_rows(ui, row_height_sans_spacing, …)` lays row `n`
    at `n × (row_height + item_spacing.y)`. `draw_json` drew rows of
    `row_h` but placed the cursor's line at `n × row_h` when it scrolled
    to it, so with the panel's 4 pt spacing it reckoned the line higher
    than it was drawn: in a Repos preview the cursor went below the
    bottom while the view stayed put (3.29.0–3.31.0; the JSON viewer and
    the code view since 3.19.0 and 3.20.0). The scroll now uses the
    pitch, `row_h + ui.spacing().item_spacing.y`, and the room the area
    is about to take before a first frame has measured it.
    `JsonView::drawn` (tests only) records the rows' area and the
    cursor's line as drawn, so `cursor_on_screen` checks egui's own
    geometry rather than the same arithmetic; with the old pitch the
    Repos test fails at Down #30 with the view not moved.

## Adding a feature

A typical mini-flow:

1. If it has persisted state, add a field to `config::Config` (remember
   `#[serde(default)]`) and a default in `Default for Config`.
2. If it has clipboard-side logic, add a function in `store.rs`.
   State mutations live there and should always end with
   `save_items()` (and `secrets::save_metadata` for secrets), which
   write through the `crypto` layer. If the CLI needs it, add a
   `Request` variant in `ipc.rs` and a subcommand in `cli.rs`.
3. If it has UI, add it to `app.rs` (`draw_header` / `draw_list`) or a
   section in `settings.rs`. Settings widgets mutate the window's cached
   `Config`, call `config::update` in the same frame and mark
   `Edits::saved`; the window then sends `Reload`. If the daemon must do
   more than read the new value where it uses it, add that to
   `main::reload_config`.
4. If it has a keyboard shortcut, add a `consume_key` arm to
   `PluckApp::handle_keys`. Consume it there — if the `TextEdit` sees
   the key first it will eat it.
5. Anything OS-specific goes in `platform.rs` or `focus.rs`, with a
   no-op fallback for the other platforms, and must pass
   `cargo check --target x86_64-pc-windows-gnu`.

## Testing

End-to-end scenarios (the panel headless against the real Ply, Issei
and git; the CLI as a process) and the rule that every reported bug
gets one: `docs/TESTING.md`.

`cargo test` covers the pure pieces: the launcher's sources (a menu's
filter and pick, `ps` parsing with spaces and `.app` bundles, CPU
order, pid search, the refusal for our own pid, the clipboard's
sections, the pending-menu replace/answer rules), the root's rows and
hint text, `pluck menu` parsing and line splitting, `menu_hotkey`'s
default, notes (an encrypted round-trip through a scratch file with a
fixed key and the `HRDR1` header, a blank new note refused, an emptied
note kept, `updated` unchanged without a change, the list's order,
titles, search and ages, the editor's `apply_typed`), Tatami (real
`list-windows --all --json` / `list-monitors --json` fixtures parsed
into sorted rows and hints, search on title and monitor name, numeric
workspace order, the binary lookup order and its absence, the
not-running message), Containers (real `podman ps [-a] --format
json`, `podman machine list` and `docker ps --format '{{json .}}'`
fixtures: order, image shortening, Docker rows with a Podman id
skipped, a stopped machine left out, show-all off and on with the
`292 years` case showing no age, query hits, the action per row kind,
the empty-list line, failure texts, the engine lookup, `list` with fake
engines running side by side, a failed listing keeping the last rows),
`terminal` (shell quoting read back by a real `sh`, the `auto` order,
session slugs, the Plyterm script and its tail after an interrupt, run
for real with a fake `ply`; `reap` deleting only windowless `pluck-`
sessions and `type_into` sending the quoted line only to a listed
session, both with a fake `ply`), `command::run` (output, stderr's first
line, the deadline), `command::stream_input` (pipes in arrival order,
cancel, the deadline) and stdin reaching the child (`run_input`, a
child that never reads it), Kludge 3.9.0 (import and `http run` output
measured on a scratch store, the announced profile verbs' shapes with
fake values and 5.18.0's answer to them: curl detection and its
method-and-URL hint, Import curl and Clipboard `Ctrl+i` sending the
command on stdin and HTTP loading again, Import file… over a scratch
home (sniffed, filtered, a typed path, `--link`), a refused import's
message, a collection or folder run with `--env`, REAL AWS needing a
second press within 3 s for runs and sends, a profile's keys masked,
revealed and masked again on leaving or hiding, an edit fetched with
`--reveal` and saved over stdin with its part flag, a new key's name
checked, a delete on the second press, the newer-Kludge row; in
`app::tests` the value field cleared on `Esc` and hide, `Ctrl+Enter`
and `Ctrl+o` on a collection row), Kludge 3.10.0 (the announced `db rows`
/ `db get` output of 6.2.0 on a scratch store with fake values, its
errors and 6.0.1's answer to the verbs: a table
as a level found by name, `fts_*` never a table, the first page, `more…`
loading the next with `--after`, a key prefix after the debounce, a
newer prefix killing the listing it replaces, a masked preview and value
hidden, `Ctrl+e` fetching `--reveal` and dropping it on close, the mask
never the copied value, a big value cut in the view and whole for
copying, a missing key's message, the newer-Kludge row, `hex:` keys
passed back as they are, a half-byte hex prefix, a time key's UTC hint),
Kludge 3.11.0 (6.3.1's `http ls` with `/` in request names on a scratch
store, and 6.4.0's `collection`/`folder`/`name` listing, dry run,
import answers and refusals on a scratch store with fake values: one row `POST /v1/orders` under
`curl`, not folders `POST ` › `v1`; the Import curl row and `Ctrl+Enter`
opening the form; the clipboard curl, the dry run's preview and name on
stdin only, Kludge's message for a non-curl command, a typed name kept;
collection and folder suggestions, `new collection`; a required
collection, the import's arguments, HTTP listed again and the jump to
the request; a taken name and `--replace` on the second press, dropped
by an edit; 6.3.1's form with the command alone, no dry run, the jump
from its `added` line; a reload asked for while HTTP lists; in
`app::tests` the form from the row, `Ctrl+i` and `pluck import-curl`,
Esc back or hidden, hide dropping it, Tab / Shift+Tab / Enter with keys
typed in the same frame, a suggestion picked with Down and Tab, the
panel at the new request with `added … to …`),
Issei 3.12.0 (fixtures from Issei 1.5.0 on a scratch store with two
fake projects and fake values: every level's rows, hints and tags, an
app's detail, a project's keys masked, revealed, masked again on
leaving and hiding, an edit fetched with `--reveal` and saved over stdin
with the flag only when `Ctrl+s` changed it, a new key named, a delete on
the second press; a launch's lines, tags (`running 0 s · 1 up`,
`stopped`, `failed`) and footer lines, `Ctrl+k`'s one stop, a PATH
given; pre-flight warnings offering `--force`, a dying app, prod and
Restore after a crash on a second press, Restore refused beside a
launch; stories, lint grouped and clean, doctor, help; 1.3.2 and clap's
usage error giving the newer-Issei row; the Ply session level;
`RunOut`'s events, cap and plain lines, `run_thread` with a child that
traps TERM, `launch_path` over a scratch home; `command::stream_term`
sending one SIGTERM and waiting; `cli::needs_newer` on clap's words; in
`app::tests` an Issei key edited through the key modes and a launch
shown, stopped with `Ctrl+k` and reported in the footer),
Issei 3.13.0 (fixtures from Issei 1.6.1 on a scratch store: a dry run
with a dead-owner run and a live one, one with an ownerless run, an
empty one, a `--run` restore, `no open run`, `env set | unset --json`;
the Restore level's rows, hints, tags and a run's detail, a restore by
id on the second press and the dry run read again, a run closed
meanwhile, refused beside a launch, 1.6.0 without ids and its ownerless
warning, 1.5.0's single row and a usage error's row; the restore at
start restoring only dead-owner runs by id, never an ownerless one,
1.6.0 only when all crashed, nothing beside a launch or with 1.5.0, a
second dry run after `no open run`; a plan's summary and error lines;
the `stopping` reasons),
Issei 3.13.1 (fixtures from Issei 1.6.2 on a scratch store: a restore
whose backup was gone, exit 1 with its JSON, one that also stopped an
orphaned npm app, the dry run after it, a dry run with a live run's app
`running`; a restore with errors ending as a result in the view, the
footer and the end line, the level's row and detail saying what to fix,
and a later restore clearing it; an exit 1 with no JSON as a failure;
the restore at start counting the errors, a store error as `Failed`;
`no file put back`, `not_put_back` and the run lines),
Issei 3.14.1 (fixtures from Issei 1.6.3 on a scratch store, one run per
file state: the dry run's states and counts, the LOST row before any
restore, each file's detail, the restore's `back already` / `not put
back` and `closed:` lines, `no file put back` with only resolved files,
an unwritable dir told from the last restore and a LOST file said once,
the restore at start restoring all four and counting `lost`),
Issei 3.14.2 (fixtures from Issei 1.7.0 on a scratch store, one run per
outcome: the outcomes and their counts, the run lines, the dry run's
`last_error` as the row's hint and in the detail, also from a new
source with no restore seen, a resolved file's stale `last_error` not
said, a restore's own `last_error` not read, a skipped run with no
outcome, the restore at start noting nothing on 1.7.0 and still noting
on 1.6.3),
Artifactory 3.15.0 (`artifactory/tests.rs`, a fake Artifactory: an
HTTP server on 127.0.0.1 that answers ping, version, AQL or a 403 to
it, the trash can's file list and properties, a target's storage info
and restore with 202, 404, 409 or 400, and checks Basic auth for the
fake `user1` / `fake-pass`; the real `/usr/bin/curl` talks to it, so
the stdin config runs end to end, and a curl wrapper records argv as
`-K -` only. Fixtures `artifactory-*`: an AQL answer (two packages of
the alias, an sdist and a wheel spelled differently, a version in two
repos, a wheel-only rc, a `.asc`, another team's package AQL's wildcard
matches, a file without `trash.*` properties), the storage list,
properties, version and error bodies. The levels, typing, the detail,
the press-twice restore (an expired or another version's first press),
exactly two restore calls with their `to`, the list read again, a file
already at the target never restored over, 404, 409 and 400 worded, the
AQL fallback, 401 and a dead port as error rows, Test connection, the
login typed and saved encrypted (empty keeps it, hidden drops it), the
registry order; `names` on real-world sdist and wheel names and PEP 440
reading and order; `creds` encrypted, 0600, another key refused, `Debug`
blind; `app::tests` the login through the key modes and a restore with
`Ctrl+Enter` twice),
Kludge 3.8.0 (fixtures of the announced 5.18.0
shapes with fake values and 5.17.0's usage errors: presets, the token
view masked and dropped on close, Login's lines and its call never
being `cloud check`, a send's secret spans, a run stopped with its key,
the Ply session level with and without sessions, `http show
--reveal`; `RunOut`'s lines, `\r`, ANSI and cap; `Ctrl+e` and its reset
in `app::tests`), the registry order with and without Tatami and
Containers,
`notes_hotkey`'s default and `tatami_hotkey` staying blank,
`store::insert` (ordering, cap,
eviction skipping pinned items, move-to-front dedupe for text / images /
files, pinned no-op), `Snapshot::nth`, store-lock poison recovery, the
Hoarder → Pluck migration (`migrate`: a 2.5-era fixture written with
`crypto::encrypt_with` — 3 history items, 1 pinned, 1 secret ref, a
config with `popup_width` — into 4 items, a ref marked with the old
service and a clean config; idempotent; the marker stops a re-import; a
2.7+ `items.json` + blob into a dir with its own key; unreadable files
skipped and left in place), the lazy keychain move's order,
every IPC `Request`/`Response` through serde_json and a 1 MiB image
through base64, CLI parsing and `ls` formatting, the stability of
clipboard-rs's PNG re-encode that image suppression relies on, the `crypto` AEAD round-trip / tamper / legacy-plaintext
detection, `paths::atomic_write` (no `.tmp` left; a simulated kill
between tmp write and rename leaves the old file decryptable), the log
sink (append, timestamp on every line) and its retention (records, ERROR/panic kept 24 h, in-place trim keeping the inode and a line appended mid-trim), the
LaunchAgent plist (keys, escaping, `plutil -lint`, the real agent's
plist byte for byte, the scratch label and its
`EnvironmentVariables`), the `launchctl print` parser on captured
samples, role selection for a bare `pluck` (our bundle id, another
app's bundle id, `-psn_`, piped stdin, with and without a daemon
socket), `daemon start|stop|…` parsing, the usage table, the log's start counter, the
config's changed-field list, the color parser and the hotkey spelling
normalizer. Tests write only to
`$TMPDIR/pluck-test-*`. The panel placement (`center_panel_origin`
for a 2560×1440 monitor at (3432, −163)), the row clamp, the config
defaults / clamps / legacy-key cleanup and the capture priority are unit
tests too. Everything touching the window, the pasteboard, or the
keychain is manual:

- Capture 3 strings → panel → see all 3 newest-first on All, the panel
  640×148 (38 + 3 × 30 + 20)
- `Ctrl+Shift+Space` → root with Clipboard and Processes; `⏎` on Processes, type
  a name, `⏎` → footer `sent TERM to …`, row gone within 2 s; `←` back
- `Ctrl+Shift+n` → `panel shown (note, 8 rows)`; type a label, `Enter`,
  a body, `Esc` → `note saved (id N, M chars)`; `pluck daemon
  restart`; the note is in Notes unchanged; `xxd ~/.pluck/notes.json`
  starts `HRDR1`; `Ctrl+Enter` on it pastes the body into TextEdit
- Launcher → Tatami lists what `tatami list-windows --all` lists;
  `Enter` on a window on another workspace makes `tatami list-windows
  --all --json` show it `focused`; `Ctrl+3` / `Ctrl+Backspace` on a
  throwaway window move / close it; `tatami list-windows --all --json`
  never lists the panel, in the editor or the lists
- Containers (Podman running): `loading…` then the rows of `podman
  ps`; `Ctrl+a` gives `podman ps -a`'s, still after close and reopen,
  `Ctrl+a` again goes back; `Enter` on a container gives a Plyterm
  window with a shell inside it (the log: `terminal: pluck-<name>
  started after N ms (K typed)`), `exit` closes it and `ply ls` has no
  `pluck-*` left; `Ctrl+l` follows the logs and `Ctrl+c` closes that
  window; `Enter` on `podman machine` gives a VM shell; `Ctrl+s` on a
  throwaway (`podman run -d --name pluck-test alpine sleep 600`) stops
  it and the row leaves; `podman rm -f pluck-test` afterwards.
  `cargo test --release plyterm_live -- --ignored` opens a Plyterm
  window and checks the command reads only what is typed to it;
  `cargo test plyterm_live_reap -- --ignored` opens two throwaway
  sessions (`zz-live-<pid>`, `pluck-zz-live-<pid>`), types a `touch`
  into the first with `type_into`, checks `reap` keeps every session
  with a window or another name, and deletes both; never point it at
  your own sessions
- `cargo test kludge_live -- --ignored --nocapture` (the installed
  `kludge`, with a server on 127.0.0.1:8080 for the `cfaas-local` ping):
  Tokens and Login on Kludge 5.17.0 say `needs a newer Kludge`, the ping
  send streams with `set-cookie` and the like masked
- `kludge_live_scratch_imports_a_run_and_profile_env` (3.9.0) writes, so
  it runs only against a scratch store: build the tests, then run the
  test binary itself with `KLUDGE_DB_PATH=$S/home/.kludge/kludge.db
  XDG_RUNTIME_DIR=$S/run HOME=$S/home` (it refuses a `/Users/<name>`
  home), collections to offer in `$S/home/Downloads` and
  `$S/home/Desktop`, and a throwaway server on 127.0.0.1:8080. It imports
  a curl command and each file, links a Bruno folder, runs `Fake
  Postman`, and prints what the profile verbs say. Measured 2026-11-02
  (5.18.0): each import 10–12 ms, the run 16 ms (`1 passed, 1 failed`
  against `python3 -m http.server`, which answers POST with 501), the
  scan 0 ms for 5 entries; `profile show` is unknown there. Never point
  it at `~/.kludge`
- `kludge_live_scratch_profile_env` (3.9.0, Kludge 5.19.0), the same
  scratch setup with a profile `pluck-scratch` made there (`printf
  'K=fake…' | kludge profile import pluck-scratch - --http`, then
  `--env`): its keys masked (`hidden`) and revealed, masked again on
  leaving, an edit pre-filled with the real value and saved, a plain and
  a secret key added, one deleted on the second press, then deleted
  again (the missing-key error). It prints key names and states, never a
  value. Measured 2026-11-02: every `profile` verb 12 ms. Re-linking a
  Bruno folder says `refreshed <name>: +0 ~0 -0`
- `kludge_live_scratch_db_rows` (3.10.0), the same scratch setup with a
  fake profile (`kludge profile import pluck-scratch - --http`, then
  `--env`) and a fake curl command (`kludge http import --curl -`)
  imported there and sent once (a throwaway server on 127.0.0.1:8080,
  for `http/history`): DB's tables, each table's rows with their sizes,
  each value masked or plain, revealed and compared with `kludge db get
  --reveal` and the fake secrets, `Ctrl+c` (only with `PLUCK_ISOLATED=1`,
  so the system clipboard and the running Pluck's history are never
  written), `http/history`'s `hex:` keys and a half-byte prefix. It
  prints names, keys, sizes and yes/no answers, never a value or a
  preview. Measured 2026-11-04 (6.2.0): `db list` 17–18 ms, `db rows`
  11–20 ms, `db get` 11–17 ms; revealed values equal `db get --reveal`'s,
  the masked ones hold none of the fake secrets. With 6.0.1 (2026-11-03)
  each table's level was one `needs a newer Kludge (update Kludge)` row
- `kludge_live_scratch_searches` (3.11.1, `app.rs`): the same scratch
  setup (`KLUDGE_DB_PATH`, `HOME`, `XDG_RUNTIME_DIR` in a scratch dir;
  it refuses a `/Users/<name>` home) with fake notes (`notes add`) and a
  scratch repo indexed there (`kg index <dir>`); the scratch store needs
  an embedder (`kludge config import config <file>` with a
  `[router.embeddings]` section, copied without its keys). It builds the
  panel with the real Kludge and types into each search level, the kg
  verbs (Enter), the top and the root's Ask Kludge row, frame by frame
  with no window, printing rows and tags of the fake data. Measured
  2026-11-04 (6.6.0): `notes search` 22–60 ms, `--related` 53–202 ms,
  `kg search` 78–125 ms, `kg symbol` 53 ms, typing to rows 0.4–0.7 s
  (the 300/400 ms debounce included); Ask lists `fibonacci [Code ·
  function 0.76]` … `Fake note about fibonacci [Notes · related 0.79 ·
  text]` and `(Answer: needs a newer Kludge (update Kludge))`. On an
  empty store each level says why (`notes search: nothing matches …`,
  `nothing indexed yet: Code index (kg) › Index`); with no embedder
  `… embed: error sending request for url (…/api/embeddings)   Enter:
  check embeddings`
- `kludge_live_scratch_embeddings` (3.12.1, `kludge/tests.rs`): the
  same scratch setup, the embedder picked with `KLUDGE_CONFIG_PATH` (a
  `[router.embeddings]` file); run the test binary itself
  (`target/debug/deps/pluck-*`), since cargo needs the real `HOME`. It
  runs Check embeddings, a code and a related search, Ask Kludge… and
  the doctor, printing the dim rows, the hit counts and the verdicts.
  Measured 2026-11-04 (6.8.0, ollama): all ok through a scratch server,
  check 0.4–1.6 s (the probe), searches 0.4–2.4 s; a mismatch with no
  server, the search error, then `embeddings check: notes/items written
  by ollama nomic-embed-text at 768-dim, the active model makes 2048;
  start or restart the server …`; the embedder down or the bundled
  model missing, the code search's text hits under `vectors
  unavailable: …`, the related search's error, the view's `probe
  FAILED`; a scratch server restarted on the other model, `re-embedding
  notes/items for llama3.2:1b: 6% (26/404)… results may be partial until
  it ends` under the related search, the view's `server` row and `fix
  none needed`, the doctor's `server: running · … · re-embedding …`
- `kludge_live_scratch_ask` (3.14.0, `kludge/tests.rs`): the same
  scratch setup, with `[search] ask_agent` in the `KLUDGE_CONFIG_PATH`
  file (an `echo` agent, or an `ollama` one on a small local model:
  never a paid one). It runs the `Ask:` row of Ask Kludge… with
  `PLUCK_LIVE_Q` (or a question about the fake data), then a second ask
  stopped after 0.3 s, then the doctor's line. It prints the run's end,
  the time to the first text, the answer's size (never its text), the
  stderr notes, the footer and keys, and each source row with what
  `Enter` and `Ctrl+Enter` do. Measured 2026-11-04 (6.10.0, then
  6.11.0):
  - The echo agent: 6.3 s, sources note 6, code 8, http 1. Every code
    source was a `Hit` at the scratch file and line. The HTTP source
    was the history entry (288 B).
  - llama3.2:1b: the first text at 1.2 s, all of it in 2.4 s.
  - No agent configured: exit 1 in 13 ms, `Kludge could not answer: no
    agent configured: set [search] ask_agent or add an [[agents]]
    entry (kludge config edit)`.
  - The stopped ask: `stopped · 0.3 s`.
  - The doctor: `ask: available (agent tiny)`, or `(agent: the chat's
    default; [search] ask_agent is empty)` through `config export`.

  `kludge_live_scratch_embeddings` on 6.11.0 through a scratch server
  restarted on the other model gave the view's `verdict re-embedding
  by the server: coder/index/chunks 13% (41/307), notes/items 10%
  (43/403)` and `fix none needed`. With the embedder down, the related
  search showed text hits tagged `text`.
- `kludge_live_scratch_import_form` (3.11.0), the same scratch setup,
  with or without a scratch Kludge server: the server needs a short
  socket path, so `XDG_RUNTIME_DIR=$(mktemp -d "${TMPDIR}pk.XXXX")`
  (`$TMPDIR` is short; the scratchpad is not), `HOME` and
  `KLUDGE_DB_PATH` in the scratch dir, `kludge server start` with that
  environment, and `kludge server stop` with it afterwards (it reads
  `server.json` in that runtime dir, so it can only stop the scratch
  one; check the real server's pid is still there). It opens the form
  on a fake `curl -X POST …/v1/orders`, imports it, and checks the jump
  lands on one row named as Kludge named it. It prints names, paths and
  yes/no answers, never the command. Measured 2026-11-04 (6.3.1, so the
  command-only form): no server, `--help` 22 ms, import 16 ms, `http ls`
  25 ms; through a scratch server (its log says `kludge server:
  imported curl (curl)`), 15, 14 and 12 ms; both land on `curl` › `POST
  /v1/orders`. With 6.4.0 it also runs a dry run (12–19 ms, nothing
  fake in it), a named import into a new collection and folder, the
  collection in other case reused, a taken name then `--replace`, a name
  with `/` (one row `POST GET a/b`), each import 17–19 ms and each jump
  12–46 ms, without a server and through a scratch 6.4.0 server (its
  log: `imported`, `imported`, `replaced`, `imported`)
- `issei_live_scratch_levels_edits_and_a_launch` (3.12.0, `issei/tests.rs`)
  writes, so it runs only against a scratch Issei store: build the
  tests, then run the test binary with `ISSEI_HOME=$S/store HOME=$S/home`
  (it refuses a `/Users/<name>` home and `~/.config/issei`) on a store
  holding a fake project `demo-shop` (one Node app listening on
  127.0.0.1:4517, an `.env.example`, an original `api/.env`) and fake
  values; `env -i … PATH=/usr/bin:/bin:/usr/sbin:/sbin:~/.local/bin` with
  `PLUCK_ISSEI_TOOLS_HOME=$HOME_REAL` shows what a launch gets under
  launchd. It lists every level, reveals and masks a project, edits,
  adds and deletes a key, launches `local · run`, stops it with
  `Ctrl+k`'s SIGTERM, checks `torn down · 1 file restored`, the tag
  `stopped` and the port free, then runs lint, doctor and stories. It
  prints names and yes/no answers, never a value. Measured 2026-11-04
  (Issei 1.5.0): listings 8–30 ms, `env set` 15–18 ms, `env unset` 31
  ms, `doctor` 573 ms, the launch `all up` in 0.8–1.4 s and `down` 64 ms
  after the SIGTERM, the `.env` back byte for byte.
  `issei_live_scratch_sigterm` (`PLUCK_ISSEI_ENV=$S/proj/demo-shop/api/.env`
  as well) starts the test binary again as a child that installs the
  daemon's SIGTERM handler and launches `demo-shop`, then SIGTERMs it:
  the child ended by SIGTERM 60–226 ms later with the launch down, the
  `.env` restored, no `.env.issei.bak` and the port free; `issei
  restore` afterwards: `nothing to restore`
- `issei_live_scratch_restore` (3.13.0, `issei/tests.rs`), on the same
  kind of scratch store with three fake projects: `demo-web` left with a
  crashed run whose owner is gone, `demo-pay` with one whose owner
  columns were cleared (a pre-1.6.0 row), and `demo-shop` launched in a
  terminal. A crashed run is made without SIGKILL: snapshot the store
  (`sqlite3 .backup`), the `.env` and `.env.issei.bak` while a launch is
  up, stop it with SIGTERM, put the snapshot back (killing the launch's
  parent no longer works: 1.6.0 tears down with `stopping: parent
  exited`). It runs `restore::auto` (expects one run restored, one left)
  and the Restore level, then restores what it lists. Measured
  2026-11-04 (Issei 1.6.1): the restore at start in 66 ms (`--version` 8
  ms, dry run 28 ms, `restore --run 1 --json` 26 ms), `demo-web`'s
  original `.env` back; the level `run 2 · demo-pay … owner unknown …
  [restore]`, `run 3 · demo-shop … owner alive (pid …) … [skip]`,
  `Restore 1 run`; `restore --run 2` 28 ms, then only `run 3 ·
  demo-shop` listed and its launch still running
- `issei_live_scratch_restore_lost` (3.13.1, `issei/tests.rs`), Issei
  1.6.2: `demo-pay` a crashed run (the snapshot above) whose
  `.env.issei.bak` was deleted and whose app pid was pointed at an
  `npm run start` started in its own process group (an orphan),
  `demo-shop` a launch held by a live shell. It runs
  `restore::at_start_with` (expects one run, one error) and the level,
  then restores what it lists. Measured 2026-11-04: at start 39–103 ms
  (`restore --json` exit 1, 14–76 ms), the orphan stopped (`stopped 1
  app(s)`) and the run left open with its file; the level `run 4 ·
  demo-pay · 1 file could not be put back: fix it by hand, then restore
  again · … 0 apps (0 running) [restore]`, `run 5 · demo-shop · … owner
  alive (pid …) · 1 file · 1 app (1 running) [skip]`; `restore --run 4`
  exit 1 in 14 ms, the footer `… no file put back, stopped 0 app(s), 1
  error`, the Restore row's tag `1 error · exit 1 · 0.0 s`; the live
  launch untouched
- `issei_live_scratch_restore_states` (3.14.1, `issei/tests.rs`), Issei
  1.6.3: four crashed runs by the snapshot above (`demo-shop` backup;
  `demo-web` with its `.env.issei.bak` deleted: lost; `demo-pay` that
  and its `.env` rewritten by hand: resolved; `demo-new`, which had no
  `.env`: delete). It reads the level, each run's detail, then runs
  `restore::at_start_with` and the level again. Measured 2026-11-04:
  `run 2 · demo-web · 1 file LOST (backup gone): fix it by hand, then
  restore again · …`, `run 3 · demo-pay · … 1 file (1 back already) …`,
  `Restore 4 runs · … · 1 file LOST (backup gone): left as it is, its
  run stays open`; at start 46 ms (`restore --json` exit 1 in 16 ms):
  `restored 2 file(s), 1 back already, 1 not put back, stopped 0 app(s);
  lost 1`; then only `run 2 · demo-web` listed, LOST once. A scratch
  daemon on the same store logged the same `at start` line
- `issei_live_scratch_restore_outcomes` (3.14.2, `issei/tests.rs`),
  Issei 1.7.0: five crashed runs by the snapshot above (`demo-pay`
  resolved, `demo-ro` with its app dir `chmod 555`, `demo-shop` backup,
  `demo-web` lost, `demo-new` delete). Measured 2026-11-04: at start
  195 ms (`restore --json` exit 1 in 98 ms): `put back 1 file(s),
  deleted 1 (no original), 1 back already, 1 LOST (backup gone), 1
  error, stopped 0 app(s)`, nothing noted; a new source then lists
  `run 2 · demo-ro · last restore failed: Permission denied: fix it,
  then restore again · …` and `run 4 · demo-web · 1 file LOST (backup
  gone): …`, the detail's `last restore failed: Permission denied (os
  error 13); fix it, then restore again`. A scratch daemon on the same
  store logged the same `at start` line and no path
- **A scratch plyd is always stopped (3.16.1).** A live test that
  starts a scratch Ply daemon (its first `ply` call spawns one on the
  env's socket) makes a `ply::tests::ScratchPly` before that call. The
  test runs with `XDG_RUNTIME_DIR`, `PLY_STATE_DIR` **and `HOME`** under
  one scratch dir (`PLUCK_LIVE_SCRATCH`, under `$TMPDIR`), so neither
  `$XDG_RUNTIME_DIR/ply/sock` nor Ply's fallback `$HOME/.ply/run/sock`
  can be the user's daemon's. When the guard drops (the test passed, or
  failed and unwound) it checks that the socket, both env dirs and
  `HOME` are under that scratch dir, refusing (and running nothing)
  otherwise, then runs `ply daemon stop --force` with exactly those
  three set; it prints `scratch plyd (<socket>): stopped` or `plyd
  isn't running (…)`. Never stop a daemon by pid or signal, and never
  run `ply daemon stop` without the scratch env: with the user's env it
  would stop their daemon. `ply::tests::the_scratch_guard_stops_only_a_
  daemon_under_its_scratch_dir` checks the refusals with a fake `ply`.
  Set `ZDOTDIR` to the scratch `HOME` too (and `PLY_NO_RC=1`): a
  session's first tab is a shell, and a `ZDOTDIR` of your own would read
  your rc files. Afterwards `ps -axo pid,command | grep '[p]lyd'` should
  list nothing new. (The `plyterm_live_*` tests in `terminal.rs` are
  different: they open real Plyterm windows, which attach to your own
  daemon, and make throwaway sessions there; they start no scratch
  daemon.)
- `ply_live_scratch_launch_in_a_tab_each_policy_and_close_pane` (3.16.0,
  `issei/tests.rs`): run with the scratch store's `HOME` and
  `ISSEI_HOME` (the scratch plyd it starts passes them to its panes),
  `XDG_RUNTIME_DIR`, `PLY_STATE_DIR`, `PLUCK_LIVE_SCRATCH` (all four
  under it), `PLUCK_PLY_NO_WINDOW=1`, `PLUCK_LIVE_ENV` (the fake
  project's `.env`) and `PLUCK_LIVE_ORIGINAL` (a copy); it refuses
  non-scratch paths, and its `ScratchPly` stops the daemon at the end.
  On Ply 2.8.0 (3.16.1) it also sends, past Pluck's `ls` check, a
  `close-pane` naming another session and one naming another title
  (`LivePly`'s `twist`) and checks that each says `that tab is no
  longer Pluck's launch; nothing closed` and the pane still runs; and
  that each `Ctrl+k` sent `close-pane <id> --session demo --title "demo
  · local · run"`. Measured 2026-11-05 (Ply 2.8.0, Issei 1.8.0): `ply
  run demo (a new session) in 28 ms: pane 1 tab 2`; the mismatches exit
  1 in 7–14 ms; each checked close 7–23 ms (two runs), the `.env` back
  byte for byte 57–116 ms later; Kludge's picker opened `/bin/echo` in a new
  tab (30 ms); `scratch plyd (…/run/ply/sock): stopped`, no new plyd;
  made to fail at its first check with a scratch daemon holding a live
  pane, it panicked and then said the same, the socket and pane gone.
  Each policy's merged `.env` as with 2.7.0. Earlier, with Ply 2.7.0
  (3.16.0, measured the same day): `ply run demo (a new session) in 30
  ms: pane 5 tab 2`, then two launches into a new tab of it; while
  running, `replace` held only Issei's keys, `issei-wins`
  kept `PROJECT_ONLY` with Issei's `FAKE_MODE`, `project-wins` kept the
  project's `FAKE_MODE` and filled its blank `FAKE_TOKEN`; the restore
  at start beside the first said `Nothing { left: 0 }`; `ply
  close-pane` (14–16 ms) and the `.env` back byte for byte 55–60 ms
  later each time; the row `ended · ran 0.7 s` on the next poll. Then
  Kludge's picker opened `/bin/echo <file>:1` in a new tab of `demo`.
  Values are compared, never printed (keys only)
- The form by eye: a scratch daemon (`PLUCK_HOME` under `$TMPDIR`,
  `PLUCK_ISOLATED=1`), `pluck copy` a fake curl, `pluck import-curl`, then
  `screencapture -x -R<x>,<y>,640,478` with the position from the log's
  `position panel at` line (only the panel). A fake `kludge` script
  first on that daemon's `PATH`, answering `http import --help`, the dry
  run, `http ls --json` and `profile list` from the fixtures, shows the
  four fields; the real 6.3.1 shows the command-only form
- `printf 'a\nb\n' | pluck menu` → `↓ ⏎` prints `b`, exit 0; `Esc`
  prints nothing, exit 1; the terminal is frontmost again
- Filter, ↓/↑, Enter — pastes the right item into a target app
- Click a row — same as Enter
- Pin (`Ctrl+p`) — the row gets a dot on All and shows on Pinned; evict via FIFO — survives
- Save secret (`Ctrl+s` → label → Enter) — moves out of All, into
  Secrets; restart app, secret still there
- Enter on a secret — value pastes (after Accessibility grant)
- `Ctrl+Backspace` on a secret — disappears from both `secrets.json` and
  Keychain Access.app
- Pause capture toggle — header shows `paused`, new copies don't enter
  the list
- Toggle theme switch — panel recolors live without restart
- Hotkey on a second monitor / another Space — panel appears centred there
- With tatami running: the subrole / `list-windows` check in gotcha 15
- Change the toggle hotkey in Settings, leave the field — the daemon log
  shows `config reloaded (toggle_hotkey)` and every shortcut unregistered
  and registered again; the new chord works
- `pluck settings` (scratch `PLUCK_HOME`): `osascript -e 'tell
  application "System Events" to tell (first process whose unix id is
  <pid>) to get {name, subrole} of every window'` says `Pluck
  Settings, AXStandardWindow`; `tatami list-windows --json` lists it as
  `tiled`; the Dock shows it while open
- Scratch agent: `PLUCK_HOME=<scratch> pluck daemon install`, then
  `restart`, `kill -9` (back within 5 s), `stop` (stays down), `start`,
  `uninstall`; `launchctl list | grep scratch` is empty afterwards
- Verify `~/.pluck/items.json` is binary (`xxd` shows `HRDR1\0`)
- Migration on a machine with Hoarder: `scripts/install.sh`, then
  `pluck status` (running, the old item and secret counts), `pluck ls |
  wc -l`, the log's `migrate:` line and one `secret #N: moved from
  keychain service "Hoarder" to "Pluck"` per secret; afterwards
  `launchctl list | grep -i hoarder`, `pgrep -x hoarder`, `ls -d
  ~/.hoarder /Applications/Hoarder.app`, `security find-generic-password
  -s Hoarder` and `security find-certificate -c hoarder-codesign` all
  come back empty. With a dismissed Keychain prompt the installer keeps
  the old entries and says so; `pluck migrate` + `install.sh --upgrade`
  finish it.
- `grep -c <known-text>` in `~/.pluck/*.json` returns 0

`cargo test -- --ignored` (macOS, needs the GUI session) runs
`tests/cli_roundtrip.rs`: it starts `pluck daemon` with a scratch
`PLUCK_HOME` and `PLUCK_ISOLATED=1`, then `copy` (stdin text, an
image file, two files), `paste` (byte-identical PNG), `ls`, `kill -9`,
restart, checks all three items and that `items.json` decrypts, then
`status` (including the scratch agent line and `restarts since …: 2`),
a raw `Reload` after editing `config.json` (the log names
`panel_rows`), `pin`, `clear`, `rm`. A second test
(`menu_requests_show_wait_and_cancel`, its own scratch daemon) sends a
raw `Menu` with two lines (the log says `panel shown (menu, 2 rows)`
within 2 s), a second `Menu` (the first connection gets `Cancelled`),
then `pluck show` (`panel shown (clipboard, 2 rows)` for the two stored
items, and the second menu is cancelled); `pluck menu` with piped stdin
exits 1 on that cancel and 2 on empty input, and none of the lines
reach the log. It waits for the first frame (`window subrole` in the
log) before the first `Menu`: the socket answers before the event loop
is up, and a request then gets "the panel is not ready yet". A third
(`note_opens_the_editor_and_history_operations_leave_notes_alone`)
writes an encrypted `notes.json` under the known `PLUCK_TEST_KEY`
before starting the daemon, then checks `notes: 1 loaded`, that `pluck note` logs `panel
shown (note, 8 rows)` within 2 s, that leaving a blank note creates
nothing, that `copy` + `clear` leave `notes.json` byte for byte, that
the note decrypts after a `kill -9` and restart, and that its text is
not in the log.

Windows is type-checked from macOS with
`cargo check --release --target x86_64-pc-windows-gnu`; running it needs a
Windows machine.

## Roadmap

- Windows verification pass on real hardware, plus an install script
- Linux: Wayland (the hotkeys, the paste and the panel's placement are X11's)
- Windows transport for the command line (named pipes)
- "Clear all history" button in Settings
