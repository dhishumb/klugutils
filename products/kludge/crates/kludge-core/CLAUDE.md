# kludge-core — app shell, chat, runtime, sysmon, term

Binary crate. Wires up the terminal, constructs the app, runs the
event loop. Hosts the chat pane (sibling of the tabs, not a tab
itself), the tokio runtime, the system / process monitor, and the
inline pty terminal.

Keep `main.rs` thin — wire-up only. All real logic lives in
modules.

## Client / server split

`main.rs` dispatches to one of three roles:

- **client** (`client.rs`) — the default. Owns a real terminal, owns no
  state. Forwards input up, paints cell diffs coming down, and performs
  the `ClientOp`s the server can't (suspend-to-shell, `fzf`, installers).
- **server** (`server/`) — `serve()` binds the socket, builds
  [`Services`] once, and accepts forever. Each connection is handshaked
  and then starts a session or re-attaches to one.
- **standalone** (`--standalone`) — the original single-process build.

### The `Frontend` trait

`app.rs`'s session loop is written against `frontend::Frontend`, not a
concrete terminal, with two impls:

- `LocalFrontend` — a real tty in this process (standalone).
- `WireFrontend` (`server/session.rs`) — renders into a `WireBackend`
  and bounces tty-bound work to the attached client.

Standalone deliberately runs *the same loop* as the daemon. A separate
legacy path would rot the moment the daemon path grew a feature.

### Session lifecycle

A session outlives its client. The session thread owns the `App` and
never stops while the session lives; clients come and go around it:

```
  client socket ──reader thread──> input_tx ──┐
                                              ├──> session thread (App loop)
  client socket <──writer thread── frame_rx ──┘
```

Both helper threads are replaced wholesale on re-attach, so the session
thread only ever sees `SessionInput` and doesn't care how many clients
have been through. A detached session keeps ticking but skips rendering.

**A detach is not a client gone (8.19.1).** The reader posts
`SessionInput::Detached` both when its connection ends and when its
client moves to another session (`ClientMsg::Switch` -> `hand_over`);
`App::tick_attach` calls `Tab::client_detached` either way. Only a
connection's end can orphan what the session started, so that alone
adds `SessionInput::ClientGone` -> `Frontend::take_client_gone` ->
`App::client_gone` -> `Tab::client_gone` (the editor stops its `issei
launch`). Each connection's reader carries the sessions its client
switched away from (`left_after_switch`, handed on by
`try_attach_client`), and each session counts the connections still
alive that left it (`SessionHandle::away`, raised before the hand-over,
lowered when one switches back or ends). A connection's end posts
`ClientGone` to its own session when `away` is 0, and to each session it
left when it was the last of them (`away_ended`); the session acts on
it only while nobody is attached (an attach clears it). Both readers
queue `Detached` before the session shows as free, so a switch back's
`Attached` always follows it. Tests:
`server::debug_project_stop_tests::{a_switch_away_keeps_the_apps_and_the_switched_clients_end_stops_them,
a_switched_clients_end_leaves_a_session_another_client_is_on}`,
`server::session::tests`. The `ws_list_tests` `Live` client blanks its
mirror on `ServerMsg::Redraw`, as the real client does.

Each session runs under `catch_unwind` — one tab panicking closes that
client's session, not the other nine.

`kludge server stop` sends SIGTERM; the handler is installed **without**
`SA_RESTART` so the parked `accept()` returns `EINTR` and the loop
notices. Sessions then get up to five seconds to run
`checkpoint_session` before the socket is removed. Then (8.19.1)
`DebugSetBoard::stop_every_launch(SHUTDOWN_LAUNCH_WAIT 10 s)`: every
`issei launch` this server started and still live - a session's that is
still stopping, one `<leader> d l` left on the board - gets its SIGTERM
and the server waits for `down` (`kludge server: stopped N issei
launch(es)` in the log). A session's own end already ran
`Tab::session_ending` (the editor's 10 s wait). There is no hot swap:
`kludge server restart` is a stop then a start. A server killed outright
runs none of this; Issei's own parent watch stops the apps then.
`ClientMsg::DebugProjectStop` (protocol 28, `kludge debug --project
<slug> --stop`) is `server::debug_project_stop` over
`DebugSetBoard::stop_launches` (`LAUNCH_APPEARS` 2 s, `STOP_WAIT` 30 s);
`debug_cmd::run_project_stop` prints the line or goes through
`control_failed`. Test: `server::debug_project_stop_tests` (two live
sessions over socket pairs with a fake issei: A's client leaves -> one
SIGTERM, `down`, A detached; B's profile of the same name runs on until
`DebugProjectStop { profile: true }`; the client's
`UV_PROJECT_ENVIRONMENT` reached A's Issei).

The session thread ends by writing `ServerMsg::Quit { code }` to an
attached client: `App::exit_code()` (0, or what `TabAction::EndSession`
carried), 1 when the loop failed or panicked. `client::run` returns the
code and `main::exit_with` exits the process with it once the terminal
is restored (standalone does the same with its own `App`).

### Edit sessions (`kludge <file>`, kludge as `$EDITOR`)

`kludge <file>[:line[:col]] ...` / `kl <file>` (`edit_args::parse_invocation`,
pure over `(args, kl, cwd, kind)`): a first word that is a subcommand
or a flag is the old dispatch; otherwise every argument must be an
existing file or a path with a `/` or `.` whose directory exists (a
new file - so `kludge serve` stays the unknown-argument error), with
`:LINE[:COL]` or a `+LINE` before it, made absolute against the
**client's** cwd. Under `kl` one argument that is a tab stays the tab
unless a file of that exact name is in the cwd. The client sends
`ClientMsg::OpenFiles { targets }` right after `Attached`
(`ClientMode::Edit`), before any key; `WireFrontend::absorb` parks it
and `App::run` takes it (`Frontend::take_open_files`) like `OpenTab`.
`App::open_files` sets `App::edit_session`, builds the Editor, calls
`EditorTab::set_edit_session(true)` *before* opening the files (each
with `open_path_at`), then `set_edit_set(paths)`. There is no session
restore to prevent - `new_session` restores nothing since the daemon
(the `session/v1` blob below is no longer read or written) - so the
flag only has to precede the opens. An edit session: indexes nothing
(the Editor posts no `IndexProject`, and `perform_action_from` drops one
anyway), skips `checkpoint_session` entirely (no tab checkpoint, no
auto-workspace), and the Editor neither loads, saves nor resets the
project's auto-workspace. The Editor posts `TabAction::EndSession {
code }` when the last edit-set file closes (0) or on `:cq` (1); the app
sets `exit_code` and `quit`. Tests: `app_edit_session_tests`,
`server::tests::open_files_edits_and_cq_quits_with_one`,
`edit_args::tests`, `help_tests::help_names_the_edit_form`. A client
whose terminal closes mid-edit leaves the session detached like any
other (`kludge --end-detached` ends it).

## Chat: shared pane, per-session view

`ChatPane` is the conversation — transcript, `AgentManager`, in-flight
turns, background jobs, coder runs. It lives in `Services` behind an
`Arc<Mutex<..>>` and is shared by every session, so a turn started in
one terminal streams into all of them.

`ChatView` is what must *not* be shared, and each session owns one:

| Field | Why it's per-session |
| ----- | -------------------- |
| `input` | Typing in one terminal must not appear in the others |
| `viewport_top` / `auto_follow` | Scrolling one must not yank the rest |
| `at_picker_open` | Modal state belongs to one keyboard |
| `pending_attachments`, `sticky_attachments` | Context queued for *this* session's next turn |
| `route_override`, `next_model_override`, `broadcast_next`, `strategy_override` | Describe a message being composed, not the conversation |
| `ctx` | `!grep` / `!sh` / `!ship` must resolve where *you* are |

Methods that touch any of these take `view: &mut ChatView`. When adding
a `!command`, ask whether it mutates the conversation (pane) or the
message being composed (view).

Two consequences worth knowing:

- Startup warnings (config / keymap / debug) are pushed **once**, by
  `Services::new`. Pushing them per session would append N copies to one
  shared transcript. A reload reports **once** too, from the session
  that asked (`App::reload_config_now` -> `ChatPane::report_reload`).
- `!reload` does no I/O under the chat lock: `cmd_reload` only sets
  `ChatView::reload_requested`; the session loop (`poll_async`) calls
  `Services::reload_config()` off the lock, then `report_reload`.
- A command that needs one of the session's tabs posts a `TabAction`
  on the view (`ChatView::posted_action`, taken by `take_tab_action`);
  `poll_async` performs it off the lock. Today that is `!ship --commit`
  / `!ship --pr` -> `TabAction::ShipPipeline { files, through, run }`,
  which `App::ship_pipeline` routes by role to the Git tab (brought
  forward, built if needed) - no `git` runs under the chat lock for
  those (plain `!ship` still resolves its range there). The editor's
  `<leader> t p` posts the same action with `run: false`. Test:
  `app::ship_action_tests`.
- `refresh_embeddings` builds its router with `EmbeddingsRouter::from_client`
  around the shared `EmbeddingClient`. Since 6.7 a reload that changes
  `[router.embeddings]` swaps the backend inside that client
  (`Services::sync_embedder`, from `reload_config` and `App::sync_config`;
  test `config_reload_tests::a_reload_that_changes_the_embeddings_swaps_the_client`);
  the router's agent vectors are keyed by the client's generation. Before
  6.7 the backend did not change until the server restarted (one
  shared client - the alternative was one ONNX model per attached
  client).

## Config hub (`config_hub.rs`)

`Services::hub: Arc<ConfigHub>` owns the `ConfigStore` and a parsed
`Snapshot` (`Arc<Config>`, `KeyMap`, `DebugConfig`, user rules text,
warnings). `ConfigHub::open` runs `prepare_store` (the one-time legacy
import, a no-op once there is a `config` row; defaults are never
written as rows) and `load_snapshot` (one `load_all` scan; per
document: override file -> row -> built-in default, `default_text`). Startup
is `server::startup_services()` for both the daemon and standalone:
the legacy-store refusal (below) -> store (`kludge_storage::open`) ->
runtime -> hub -> `Services`. `startup_services_on(opened)` is the same
over an opened store; `Services::store_desc` feeds `kludge server
status`'s `store:` line.

**A home this build cannot read** (`legacy_store.rs`). The 3.x LanceDB
migrator and the pre-v2 sled reader are gone (after 6.0.1), so a home
with a live `lance/` directory, or a sled `db/` (its `conf` file), and
no `kludge.db` would otherwise get an empty database created beside the
user's data. `legacy_store_notice(db, home)` (pure; a `lance.bak-*`
backup is a finished migration and never counts; a present `kludge.db`
always wins) gives the line naming v6.0.1 as the release that still
converts it; `refuse_legacy_store()` turns it into an error at
`startup_services` (server and `--standalone`: printed, exit 1),
`client::ensure_server_running` (before spawning a daemon whose error
would only reach the log) and `config_cmd::open_db` (every CLI command
that opens the store). Tests: `legacy_store::tests` (temp homes: live
`lance/`, a backup only, the database present, sled with and without
`conf`, a path outside the home).

Reload is pull: `hub.reload()` swaps the snapshot, re-applies the
overlay background and bumps `generation()`. `ChatPane::sync_config`
(top of `tick`) and `App::sync_config` (in `poll_async`) compare it;
the App re-reads leader / which-key delay / shed timer / keymap /
search deps / launch configs / this view's rules and calls
`Tab::config_changed` on every tab. `hub.put(doc, text)` = validate
(`config_hub::validate`, the real deserializers) + save + reload —
the server's `ConfigPut` handler.

`config_cmd.rs` is `kludge config list | export | import | edit`
(`edit` with a server running attaches a new session with the Settings
tab in front — `ClientMsg::OpenTab` — else `$VISUAL`/`$EDITOR` on a
temp copy). `kl <tab>` and `kludge --tab <tab>` (`main.rs`) take the
same route: `kludge_tab_api::tab_for_arg` resolves a letter or a tab
key, `open_tab_session` refuses a tab the build lacks
(`app::tab_in_build`, kept in step with `tab_slots` by
`lazy_tab_tests::kl_tab_args_open_their_tab`) and runs
`ClientMode::NewWithTab(key, targets)`; `TabSlot::answers_to` takes the key in
any case, so no display-name table. `invoked_as_kl` reads `argv[0]`'s
file name; under `kl` one argument that is a tab wins, anything else
falls through to the `kludge` dispatch. Tests: `help_tests`,
`server::tests::kl_h_lands_on_the_http_tab`.

**`--tab http --request <path> [--profile <p>]` / `kl http open <path>
[--profile <p>]`** (7.4, `tab_open.rs`; Pluck's "Open in Kludge"):
`tab_open::parse_tab` (pure, `cli_out::Args`: the tab, `--request`,
`--profile`; an error is one line, `main` prints `kludge: <line>` and
exits 2 - `--request` / `--profile` with another tab, an empty value, a
stray word or flag, no tab, an unknown one) -> `TabOpen { key, request,
profile }`; `http_cmd::run` routes `open` to `tab_open::parse_http_open`
(a usage error: `http open: <why>` + `OPEN_USAGE`, exit 2) before the
quick-access verbs (it opens no store). Both end in `open_tab_session`
(the build check, then `NewWithTab(key, TabOpen::targets())`: `pin:<p>`
then `request:<path>`, `kludge_tab_api::TARGET_PIN` / `TARGET_REQUEST`).
`App::run` takes `Frontend::take_open_tab() -> (name, targets)` and
calls `App::open_tab_with`: `activate` (built on the way) then
`Tab::open_target` per target - the HTTP tab's `open_target.rs` does
the rest (resolution, pin, status line). No new log line. Completions:
`tab_words` (`--request` the request paths, `--profile` the profiles),
`http open`'s path as `http show`'s. Tests: `tab_open::tests`,
`env_tests::open_tab_targets_open_the_request_and_pin_the_profile` (two
sessions: the request open and `http:dev` in A, the miss and the
unknown profile on B's status line, nothing pinned),
`server::tests::kl_h_lands_on_the_http_tab` (targets over the wire),
`completions::tests::tab_request_and_http_open_complete_the_request_paths`.

**`kludge debug --set <name> [--app <app>=<root>:<port>:<adapter>]...`**
(8.0, `debug_cmd.rs`; `docs/plans/debug-sets.md`, a contract sent to
Pluck): `debug_cmd::run` routes `--set` / `--app` (`--x=v` too) to
`run_set` before the `vscode` verb. `parse_set` (pure; the directory
check injected) -> `SetArgs { name, apps: Vec<DebugAppArg> }`: `--app`
parsed from the right (`rsplit_once(':')` twice: the root may hold `:`),
the root joined to the client's cwd and canonicalized (a directory),
the app name `[A-Za-z0-9_-]+` lowercased and unique, the adapter
`debugpy` / `node` (any case), the port 1..65535, the set name non-empty
without `/` (it names workspaces `<set>/<app>`); an error is one line
`kludge: debug: <why>`, exit 2. No `--app`: the store opened read-only
(`SqliteStore::open_read_only`; no store = no sets) must hold the set,
else `kludge: debug: no debug set `x` (there are: a, b)` (`none`), exit
2. Then `client::run(NewWithTab("editor", ["debug-set:<json>"]))`
(`kludge_tab_api::TARGET_DEBUG_SET` + `DebugSetOpen`; protocol 22) and
`exit_with` - the session's code; a failure to start is 1 (an `Err`).
The editor does the rest (`kludge-tab-editor` `debug_set.rs`).
Completions: `debug_words` (`vscode`, `--set`, `--app`, `--entry`,
`--ended`, `--reason`; `--set` the remembered sets, `--app` the set on
the line's apps as `app=root:port:adapter`, `--entry` `<app>=`,
`--ended` the apps, `--reason` `-`). Tests: `debug_cmd::tests`,
`completions::tests::debug_completes_sets_and_apps`,
`app_debug_set_tests`.

**8.15: `--entry <app>=<file>` and `--ended <app> [--reason <text> |
-]`.** `parse_set` returns `SetCmd::{Open(SetArgs), Ended { set, app,
reason: ReasonArg }}`; `--entry` rides `DebugAppArg::entry` (absolute,
else joined to that app's root, canonical when it exists; an app no
`--app` names, a second entry for one app, `--entry` / `--app` with
`--ended`, `--reason` without it: exit 2). `run_ended`: the reason
first (`reason_text`: `-` reads stdin through `take(REASON_READ_MAX)`,
a terminal refused; `debug_set::clean_reason` - one ASCII line, 300
chars), then `server::server_running()` (no server: exit 1, never one
started), then `client::debug_set_ended` (`client::control`: connects,
never spawns) -> `ClientMsg::DebugSetEnded` (protocol 27) ->
`server::debug_set_ended(board, set, app, reason, SET_APPEARS)`: waits
up to 2 s (50 ms steps) for a session to publish the set (a launcher
may speak right after asking for it), then
`DebugSetBoard::deliver` - `ServerMsg::DebugSetEnded { sessions }` or
`Refused` (`no running session has debug set `x` open` / `debug set `x`
has no app `y` (its apps: ...)`); the log line names the set, the app
and the reason's length only. `Services::debug_sets:
Arc<kludge_tab_editor::DebugSetBoard>` (one per server, the
`OpenWorkspaces` shape): each session's Editor publishes `(set, apps)`
from `poll` (`set_debug_board` in `tab_slots`) and takes its notes
there; `server::session` removes the session's row when it ends. Tests:
`debug_cmd::tests::{entry_files_ride_with_their_app, entry_usage_errors,
ended_parses_with_its_reason, the_reason_comes_from_stdin_or_argv}`,
`server::debug_set_ended_tests::ended_reaches_the_session_with_the_set_and_only_it`
(two live sessions of an in-process server over socket pairs, the
`ws_list_tests` harness: the word sent before the set is published still
lands, only on A's screen; unknown app / set refused; A's end
unpublishes).

**8.21: `--native-check [--json]`** (Pluck's "python + rust"; routed
first in `debug_cmd::run`): `parse_native_check` (pure; `--json` alone,
else `Out::usage_error(NATIVE_CHECK_USAGE, ..)`, exit 2) ->
`native_check_here`: the store read-only (`load_snapshot` for the
`debug` document's `[native]`, `kludge_tab_editor::native_install_failed_in`
for a remembered failed install; no store: an in-memory one so
`$KLUDGE_DEBUG_CONFIG` still counts; an unopenable one: the defaults
and a `kludge: debug: the store: ...` note) and `RealHost::for_env(&[])`
-> `native_check_out(cfg, host, failed, json)` (pure over the host;
`mode = "off"` is `Verdict::Off`, else `native::check` with no pid):
`Out::data` of the line or `{ready, state, adapter, from, line,
install, blocked}`, `failed` when not ready. Completions: `--native-check`
then `--json`; `cli_help` lists `NATIVE_CHECK_USAGE`. Tests:
`debug_cmd::native_check_tests` (a test `NativeHost`: every verdict's
line, JSON and exit), scenarios `native::{native_check_answers_one_line_or_its_json_and_exits_by_readiness,
native_check_reads_the_debug_documents_native_table}` (the real binary
in a scratch home; the first's verdict is the machine's, so it checks
the shape; the second imports a `debug` document with `mode = "off"`).

**8.21: `--native <app>[=<crate dir>]`** on `--set` / `--relaunch` /
`--join` (`is_set_flag`; `SET_USAGE`, `RELAUNCH_USAGE`, `JOIN_USAGE`):
`parse_set` collects them and, after the entries, checks each names an
`--app` whose adapter is debugpy (else exit 2, one line), sets
`DebugAppArg::native` (`get_or_insert_with` the default `NativeArg`) and
adds the crate dir (`entry_path` against the app's root; deduplicated;
`<app>=` with nothing is `--native `x`: no crate dir`). `--close` /
`--ended` refuse it (`--close takes no --app, --entry, --native or
--reason - ...`). Completions: `--native` then the apps. Test:
`debug_cmd::tests::native_gives_a_debugpy_app_its_rust_side`.

**8.15 rehearsal fixes: `--relaunch`, `--close`, the mismatch line.**
`parse_set` also returns `SetCmd::Relaunch(SetArgs)` (`--relaunch`, at
least one `--app`, `--entry` as for an open) and `SetCmd::Close { set }`
(`--close` alone); `RELAUNCH_USAGE` / `CLOSE_USAGE` (in `cli_help`).
`run_relaunch` / `run_close` (no server: exit 1, nothing started) ->
`client::debug_set_relaunch` (`ClientMsg::DebugSetRelaunch { set, open:
<DebugSetOpen JSON> }`) / `client::debug_set_close` -> the server's
`debug_set_relaunch` (`DebugSetBoard::relaunch`, after the 2 s
`wait_for_set`) / `debug_set_close` (`DebugSetBoard::close`, then up to
`CLOSE_TAKEN` 1 s for the sessions to take it - their debuggers
disconnect - then `SessionHandle::end` and `wait_gone` as `--end`: the
attached client gets `Quit 0`). A control call's failure goes through
`control_failed`: a protocol mismatch is exit 3 (`EXIT_MISMATCH`), else
`kludge: debug: <why>` exit 1. **K4**: `client::hello` turns a
`protocol mismatch` refusal into `client::Mismatch(line)`
(`mismatch_line`: `the running server is X and this is Y; run: kludge
server restart`, parsed from the server's `(kludge X)`; an older
wording names the protocol, or only that it refused); `main` wraps
`run_main` and prints any `Mismatch` in the error's chain
(`mismatch_of`) as `kludge: <line>`, exit 1. **Detach**: `App::tick_attach`
calls `Tab::client_detached` on the first detached tick (a switch away
too; 8.19.1: a `kludge debug --project` launch is stopped only on
`Tab::client_gone` - "A detach is not a client gone" above - and
`<leader> d l` keeps it even then) and
`Tab::client_attached` on reattach; a debug set keeps its debuggers
attached through both (K5: the editor only notes the detach).
**`--join`** (E-1): `SetCmd::Join(SetArgs)`, `JOIN_USAGE`; with a server
running `client::debug_set_holders` (`ClientMsg::DebugSetJoin` ->
`server::debug_set_holders`: `DebugSetBoard::holders` split by
`SessionHandle::attached`), then `join_choice` (pure): a detached holder
-> `client::run(ClientMode::Attach(id))`; only attached ones -> one line,
exit 1; none, or no server -> the `--set` open path. Tests:
`debug_cmd::tests::{relaunch_and_close_parse, join_parses_and_chooses,
a_protocol_mismatch_is_one_plain_line}`,
`server::debug_set_ended_tests::a_client_leaving_keeps_the_debugger_and_join_finds_the_session`
(a client leaves: the program's connection stays open, `--join` names the
session detached, `Live::resume` finds `1 api [attached]` on the same
connection, the app's end while detached closes it),
`server::debug_set_ended_tests::relaunch_attaches_on_the_new_port_and_close_ends_the_session`
(a live session attached to a real socket answering as debugpy: ended ->
EOF, relaunch onto a new port -> attached there, close -> EOF, `Quit 0`,
the set unpublished; `Live::quit_code`). The Settings tab (`kludge-tab-settings`, registered in
`App::new_session` behind `tab-settings`) gets `DocSchema { validate:
config_hub::validate, default_text: config_hub::default_text }`,
saves through its own `ConfigStore` over `Services::kv` and posts
`TabAction::ConfigChanged`. `App::perform_action` (`perform_action_from`)
is the one place a `TabAction` is performed (`App::run` calls
`perform_pending_actions`, which takes every built tab's pending action;
tests drive both with a no-tty `Frontend`).

CLI commands open the store directly (`open_store`, which also does
the first-start work when no server is running; `open_db` refuses a
home holding only an old store first) and write through the
server when one is (`put`).
`cli_config` is what `fetch-models` / `models` read.

`bundle.rs` is `kludge config bundle export <file|-> [--http] | import
<file|-> [--merge|--replace] [--only config|profiles|http]` (routed from
`config_cmd::bundle_cmd`): one TOML file, `kludge_bundle = 1`, `[docs]`
(name -> text), `[[profiles]]` with `[[profiles.http]]` /
`[[profiles.env]]` `EnvVar` tables (secret flags kept, cookies not
exported), optional `[http]` (collection name -> JSON, via
`kludge_tab_http::import::{collections_json, parse_collection_json,
put_collection, remove_collection}`). The header says it holds secrets;
a file export is written `0600`. `parse_checked` validates everything
`--only` selects (documents with `config_hub::validate`, lines via the
Settings grid's `locate_error`; profile names; keys; collection JSON)
before `import` writes anything. Merge: bundle docs replace, profiles
merge key by key (bundle wins), collections by name; replace also
removes what the bundle lacks (collections only when it has `[http]`).
With a server: `ClientMsg::BundleImport` -> `server::bundle_import`
(one `hub.reload()` when a document changed, a chat system line).

`cloud_cmd.rs` is `kludge cloud check [profile] [--valkey <name> |
--all-valkey]` (`check_text_with` takes a `Backends` so tests inject
mocks, and a `check::ValkeyPick`; the stored connections come from
`ConnStore`; opens the store directly, its
`CredCache` is over the `CredStore`, so a valid stored set is used and a
fresh login's set is stored - the only write) and `kludge cloud logout
[profile] | --all` (`logout_text(kv, who, run)`: counts the rows
directly, then `DbOp::Delete` on `cloud/creds` + `DbOp::Compact` through
`run` - `client::db_op` when a server runs, else `db_cmd::perform`).
`db_cmd::perform` bumps `kludge_storage::cloud_creds_generation` after a
delete / drop of `cloud/creds`, so the server's sessions drop their
in-memory copies. `server::startup_services` runs
`kludge_tab_cloud::auth::store::prepare` (expired rows removed, the table
compacted) after `EnvStore::prepare`.
`kludge cloud valkey list | add <name> <url> [--aws|--url] | rm <name>`
(`valkey_text(kv, args)`) writes `cloud/valkey` straight to the store
(tables open per call, so a running server's sessions see it on their
next read: `R` in the Valkey connections, or the next connection-list
read); passwords print masked. Test:
`cloud_cmd::tests::valkey_connections_from_the_cli`, `valkey_cache_flag_and_the_scoped_check` (`--cache`, and `check` on `S3_BUCKETS` / `DYNAMODB_TABLES`).
`kg_cmd.rs` is `kludge kg search <query> [--repo <root>] [--k n]
[--json] | symbol <name|path#name> [--repo] [--json] | index
[<path>|--all] [--reset] [--json] | roots [--json]` (5.0): `parse` (pure,
paths resolved against the CLI's cwd and made canonical) -> `Out {
stdout, notes, failed }` from `search_out` / `symbol_out` / `index_out`
/ `roots_out` over an `Index` (tests build one over a temp store with
`kludge_kg::HashEmbedder`). `search` / `symbol` / `roots` open the store
directly (`open_index`: `cli_config` + `open_db` + a `KgEmbedder` over
an `EmbeddingClient` from `[router.embeddings]` - the bundled model
loads in the CLI process). `index` with a server running sends
`ClientMsg::KgIndex { roots, reset }` (`client::kg_index`; the server's
`kg_index` handler runs `kg_cmd::run_index` on the shared `Index` and
pushes `kg: indexed N of M root(s) from the CLI`), else runs
`run_index` here; `run_index` reads `all_roots()` before a reset empties
the list. A stale (4.x) index adds `chat::STALE_INDEX_LINE` to the notes;
a re-embed in progress adds `chat::index_note`'s `index: re-embedding
(i/n repos, d/t chunks) - results may be partial until it ends` (the
store's record, the line `kludge server status` shows; 6.8.1 - it said
`(0 repos left)` before). `run` prints every note as `kludge: <note>`
(`stderr_lines`) and exits with `Out::code` - a failure is its one line
and exit 1, never an eyre report (6.8.1). A text-only search (a failed
embed or vector search) marks each `--json` row `"vectors": false`.
Tests: `kg_cmd::tests` (`the_subcommands_parse`,
`search_and_symbol_over_a_fixture_store`, `index_all_and_the_stale_line`,
`a_dim_mismatch_prints_text_matches_and_one_line`),
`server::tests::kg_index_runs_in_the_server_on_the_shared_index`,
`db_cmd::tests::clear_index_empties_the_kg_tables` (`clear-index`
covers `kg/*`: `INDEX_TABLES` and the `kg/` prefix).

**Chat and the code index (5.0).** `!index [path|--all] [--reset]` runs
on the blocking pool (`run_manual_index`, `ChatPane::manual_index_jobs`,
drained in `tick` by `drain_manual_index_jobs`): one line per root with
files / chunks / symbols / edges, the chunk total, and
`STALE_INDEX_LINE` (`index from 4.x: run !index --reset (or kludge kg
index --all)`) while `Index::needs_rebuild()`; `!search` pushes the same
line first. `!search` rows are `search_row`: `fused  repo/path:start-end` (the fused score, three decimals, since 5.2 - the order the list is in; before it the cosine) - `kind qualname` - i.e. `score  repo/path:start-end
kind qualname` (the snippet's first line for a window). Chat RAG
(`rag_attachment`): `rank_for_rag` orders by the hit's fused score
normalised to the best one, recency blended on top (never the cosine:
a full-text-only hit has cosine 0), then `rag_body` adds chunks under
`--- repo/path:start-end  kind qualname ---` headers until the next
would pass `[chat] rag_budget_tokens` (`est_tokens` = chars / 3.5,
rounded up); none fits -> no attachment. **Never silent:**
`rag_attachment` returns the attachment and a transcript line
(`PreparedTurn::rag_notes`, pushed after the `router >` line by
`dispatch_prompt`): `rag: skipped - <reason>` when the neighbourhood
failed (the embed's error when full text found nothing either), matched
no indexed code, or fitted nothing (`nothing fits in N tokens`); `rag:
vectors unavailable: <reason>; text matches only` when the embed (or, since 6.8.1, the vector search) failed
and full text answered (`Neighbourhood::vectors_unavailable`). RAG off
(`rag_top_k = 0`, an empty index) says nothing. `!search` goes through
`Index::search_where_or_text` (the text-only line first when the embed
failed), `!agent`'s `context |` line and `!design` say the same.
Test: `kg_chat_tests::a_failed_rag_says_so_in_the_transcript`. The search modal's RAG / Ask
modes pack the same neighbourhood (`search::rag::filter_to_root` keeps
the neighbourhood's order); the `!agent` retrieval lines use
`Hit::row_label`. Tests:
`chat::kg_chat_tests` (budget + symbol header, fused-then-recency order,
the row format, `!index --all` / `!search` / the stale line through a
real pane, RAG over an index leads with the named symbol),
`search::rag::tests::the_root_filter_keeps_the_neighbourhood_order`.

**The chat retrieves along the graph (K3, 5.2; `docs/plans/kg-slice-3.md`
sections 2-4, 6b).** Everything goes through `Index::neighbourhood` +
`Neighbourhood::pack` (kludge-kg), cheapest first (decision notes,
signatures, hub layouts, chunks), counted with `kludge_kg::est_tokens`
(the chat's own copy is gone):

- **RAG** (`rag_attachment`, in `prepare_turn` on its worker): the
  neighbourhood of the turn (`top_k = [chat] rag_top_k`), `rank_for_rag`
  over its hits (`with_hits`), `rag_body` = `RAG_INTRO` + `Packed::text()`
  packed to `[chat] rag_budget_tokens` minus the intro; nothing fits ->
  no attachment. Label `RAG (N of M hits, K notes, B-token budget, for:
  ...)` (or `RAG (N hits, K notes for: ...)` when nothing was cut).
- **`!agent`**: `spawn_retrieval(index, query, top_k, budget)` (a
  `kludge-chat-retrieve` thread) -> `Retrieved { hits, context, summary }`:
  the planner's at `[coder] plan_budget_tokens` (2500, `top_k`), a
  step's at `[coder] step_budget_tokens` (1500, `step_top_k`).
  `PromptInputs` / `StepPromptInputs` (kludge-agents `decomposer.rs`)
  gained `context: &str`, sent in place of the per-hit 60-line loop when
  non-empty (`hits` stays for the `agent run | ...` rows; a `context |
  <summary>` row follows them). The planner's `[repo layout]` is the
  target repo's hub (`dir_map_for_prompt(repo_root)` ->
  `hub_layout_text`: `repo:`, `package:`, `entry points:`, the layout
  lines, capped at `[coder.index] max_dir_map_lines`) - never
  `directory_map_text` (that stays `!tree`'s).
- **`!design` / `!why`** live in `chat/kg.rs` (a child module: it
  reaches the pane's private fields). Per-view state is one field,
  `ChatView::kg: ViewKg` (`design_job`, `design_pending`, `design_turn`,
  `design_save`, `save_job`, `why_jobs`); `has_pending_work` includes
  it. `!design <q>`: `cmd_design` -> a `kludge-chat-design` thread
  (`neighbourhood(q, default opts)`, `pack([chat] design_budget_tokens)`,
  `links()`) -> `drain_kg` (end of `tick`) pushes `design_confirm_line`
  (`design: <Packed::summary()> -> y to send, anything else cancels`) and
  arms `design_pending`. Keys: `kg_confirm_key` first in `handle_event`
  (input empty): `y` -> `send_design`; any other key cancels (`n` /
  `Esc` used up, others fall through; scroll keys keep it);
  `kg_command_cancels` at the top of `run_command`. `send_design` ->
  `kg_target([chat] design_agent)` (must be configured; else the view's
  pin, else rules routing - never embeds) -> `send_framed`:
  `AgentManager::prompt_framed` (kludge-agents: the framing appended to
  the agent's system prompt for one send) with `Attachment::Text {
  "design context", Packed::text() }`, an `InFlightTurn` with `turn` (a
  `next_turn_id`) and `framing` (a timeout fallback re-sends both).
  **Finished turns**: `ChatPane::finished_turns` (`(turn, answer)`,
  `FINISHED_TURNS` 32) is pushed on `Done` (the finalized body) / `Error`
  / a timeout with no fallback (`None`); the view's `design_turn` is
  matched there in `drain_kg` -> `design: save as decision note? y / n`
  (`design_save`). `y` -> `save_design` on a `kludge-chat-design-save`
  thread through `ChatPane::note_writer` (`NoteWriter = Arc<dyn Fn(title,
  body, links, tags, &NotesConfig) -> Result<id>>`;
  `notes_cmd::decision_writer` = `kludge_tab_notes::add_note` with the
  `decision` template and the body, set by `Services::with_embed` under
  `tab-notes`; unset -> `design: notes tab not built in`): `decision_title`
  (`Decision: ` + 60 chars), `decision_body` (`## Context` / `## Decision`
  / `## Links`), tags `decision` + `repo:<name>` per `per_repo`. Only
  counts ever reach the transcript.
- **`!why <symbol | path> [--explain]`**: `resolve_why` under the lock
  (store reads: `kg_cmd::parse_code_target` takes `repo:path#qualname`;
  `Index::symbol`, or `symbols_in` for a path, also cwd-relative /
  absolute; several -> the candidates as `repo:path#qualname` lines;
  none -> an error line), then `build_why` on a `kludge-chat-why`
  thread draws **the CLI's card** - the chat gathers nothing itself, so
  the two cannot drift: a symbol is `Index::why(sym, kg_cmd::WHY_NOTES,
  WHY_USES)` + `kg_cmd::commits_naming` (`git log -S<name>`) drawn by
  `kg_cmd::why_card`, exactly `kludge kg why`'s stdout; a file (the
  chat-only form) is `Index::why_file(root, rel, symbols, ..)` +
  `kg_cmd::commits_touching` (`git log -- <rel>`) drawn by
  `kg_cmd::why_file_card` over the same `card_rows` (edges as `from ->
  to (w)`). The card's text splits into transcript lines with every
  char outside printable ASCII dropped (`card_lines`: a commit subject
  cannot widen a row). `--explain` packs the card, the linked decision
  bodies (ids from the data's `decisions`, bodies from
  `ChatPane::notes_vec`, the vector store `Services` hands it) and the
  symbol's / file's source (`pack_pieces`, `[chat]
  why_explain_budget_tokens`) and `send_framed`s it (`why context`,
  `WHY_FRAMING`). `ChatPane::
  commands()` lists both (the palette). The editor's `<leader> t w`
  posts `TabAction::RunChatCommand("!why repo:path#qualname")`, which
  `perform_action` runs on this session's view.
- **The save watcher (6b; 8.3: see "Index scheduling and watchers")**:
  a batch whose kept paths hold a manifest (`index_queue::touches_manifest`
  -> `kludge_kg::manifests::is_manifest`) is queued with `manifest`, and
  the queue's runner (`index_runner`) calls the index hook after its run
  only then (so a `pyproject.toml` edit refreshes the hub note).

Tests: `chat::kg_chat_tests::{rag_attachment_stops_at_the_budget_and_names_the_symbol,
rag_attachment_over_the_index_leads_with_the_linked_decision_then_the_symbol,
the_plan_prompt_holds_the_hub_layout_and_the_budgets_hold,
the_save_watcher_calls_the_hook_for_a_manifest_only}`,
`chat::kg::tests::{design_confirms_counts_then_sends,
design_cancels_on_any_other_key, design_saves_a_decision_note_with_the_links,
why_card_lists_decisions_notes_edges_and_commits, why_card_is_the_cli_card,
why_names_candidates_when_ambiguous}` (the echo agent; a temp git repo,
skipped without `git`), the glyph guard's `chat:design-confirm` /
`chat:why` (a `-confirm` screen under `chat:` is a transcript line, not
a form on the overlay bg), kludge-agents
`decomposer::tests::the_packed_context_replaces_the_per_hit_snippets`.

`notes_cmd.rs` (feature `tab-notes`) is `kludge notes import <dir>
[--category-from-path] [--dry-run]`: `kludge_tab_notes::import_dir` over
a `NoteStore` on `config_cmd::open_db` with an `EmbeddingClient`
from `cli_config`'s `[router.embeddings]`; prints the per-file report
(`+` / `~` / `-` / `!`) then the summary. It writes the store directly
even with a server running (SQLite orders the two processes' writes on
its busy timeout; sessions
see the notes on `R`). Test: `notes_cmd::tests::import_args_parse`.
`db_cmd.rs` is `kludge db list | rows | get | delete | drop | compact |
clear-history | clear-index | vacuum`. `rows <table> [--prefix <key>] [-n
200] [--after <key>] [--json]` and `get <table> <key> [--reveal] [--json]`
are the read-only pair (for Pluck): `parse_read` (pure, `cli_out::Args`;
a usage error answers before the store opens) -> `exec_read(&SqliteStore,
ReadCmd) -> Out` over `SqliteStore::open_read_only(default_db_path())` -
never the server, no protocol change. `rows` reads one page with
`SqliteStore::rows_page(table, prefix, after, n + 1)` (key order, memcmp;
a vector table's ids, its payload only), the extra row deciding `next`
(the last key shown: what `--after` takes); `key_text` shows a key that
is not control-free UTF-8 as `hex:<hex>` and `key_arg` reads it back.
Every value goes through `kludge_storage::mask_value` (the DB view's
rule), the preview is `Shown::one_line` cut to `PREVIEW_CHARS` (120, `...`
included); `get` without `--reveal` notes `secret values masked` on
stderr. An unknown table / key / a full-text index
(`kludge_storage::fts::is_text_index`) is exit 1; `VERBS` / `usage_of`
feed the usage errors and `completions.rs` (`db` verbs, flags, live table
names). An unknown or malformed `db` verb is exit 2 (`unknown or malformed
subcommand`). Tests: `db_cmd::tests` (`rows_pages_in_key_order`,
`rows_preview_is_one_line_and_capped`, `secrets_are_masked_in_rows_and_get`,
`get_reveal_shows_the_value`, `unknown_table_or_key_exits_1`,
`fts_index_is_refused`, `vector_table_rows_omit_the_embedding`).
`confirm_needed(op, rows)` (pure) is the rule
table - `Compact` none, `Drop` of `PROTECTED` without `force` refused,
`Drop` with rows the name typed, everything else `y` - and
`confirmed(c, yes, tty, ask)` resolves it (`--yes` answers all; no tty
and no `--yes` refuses). `describe` prints the plan first. `perform(kv,
op)` is the one place writes happen - the server's `ClientMsg::DbOp`
handler and the no-server CLI both call it, so the protection holds
server-side too. `history_victims` keeps the newest N per `<name>/<ms>`
group (`config/history`, `env/history`) or of `http/history` (BE ms
keys); the trimmed tables are compacted. Protocol v10 added `DbOp`,
`BundleImport` and their `*Ok` replies.
Since 4.0 the store is SQLite: `compact <t>` hands free pages back,
`compact` alone is a `VACUUM` (one `(database)` report), `list` ends
with `file_lines` (the full-text indexes' rows and the file's size) and
`vacuum` removes vec0 tables / payload rows no vector table owns.
Protocol v13 added `ServerStatus::store` (`kludge server status`'s
`store: <path> (<n> bytes)` line). `kludge migrate-lance`, `kludge db
restore-lance` and `kludge migrate-sled` went with the old stores'
readers (after 6.0.1): those words are no subcommands any more, so they
end as the unknown-argument error.

Tests: `config_hub::tests` (defaults + override, profile doc, put),
`config_reload_tests::a_settings_tab_save_reaches_every_session`
(the Settings tab as the saver: `w` -> `ConfigChanged` -> reload ->
another session's editor gets `config_changed`),
`config_cmd::tests` (export/import round trip), `bundle::tests`
(export -> import on an empty store equals the source; merge keeps
local keys, replace removes them; `--only profiles` creates no config
table; a bad document imports nothing and names `document `config`:
line 3`), `db_cmd::tests` (`confirm_rules`, `confirmation_answers`,
`perform` refusing a protected drop, `clear-history` keeping 5 per
document), `server::tests::bundle_import_saves_and_reloads_once` /
`db_op_runs_in_the_server_and_keeps_the_protections`, `init::tests::
init_seeds_rows_and_writes_no_file`, `config_reload_tests` (a save in
session A reaches session B: config swap, `config_changed` once, the
overlay colour on B's next frame; holds `OVERLAY_BG_LOCK`, which the
glyph guard also takes), `server::tests::handshake_sends_settings_
before_caps` / `config_put_saves_and_reloads`.

## Profiles (per session)

`App::profile_active` is this session's active profile — per session
by the "for whom?" rule: switching in one terminal must not move
another's `{{KEY}}` substitution or child environment.
`App::new_session` starts it at `[profiles] active`
(`ProfilesConfig::starting_profile`, lowercased: profile names are
case-insensitive) and calls `Tab::profile_changed` on the first tab
(each later tab gets it at its build, `ensure_built`);
`App::set_profile` lowercases too; `TabAction::SetProfile(name)` (`Enter` in the HTTP sidebar's
Profiles view, the Settings tab's `s`) goes through `App::set_profile`,
which sets it, calls `profile_changed` on this session's built tabs only
and re-reads the child env. `profile_label` (`profile:<name>` plus every
built tab's `Tab::profile_note`; a name, never a value) is drawn by the
status row (`render_status_row`), the old bar (`render_tab_bar`, `[ui]
tab_bar = true`) and the which-key / `?` titles (`where_label`).

**Child env.** The active profile's `[env]` part is the session's
`SessionCtx::child_env` (shared by every clone of the session's ctx:
tabs, `ChatView`). `refresh_child_env` reads it on a `kludge-child-env`
thread (never the session thread: a store read); `poll_child_env`, run
from `poll_async` every loop, merges the result (ignoring one for a
profile no longer active) and starts a read when `env_generation()`
moved - so an edit anywhere reaches new children without a switch.
Applied at: the inline terminal (`term::shell_command`), `!` suspend
and `SuspendAndRun` (`ClientOp::{ShellSuspend, SuspendAndRun}.env`,
applied by whichever process runs the op), chat `!sh` and `!apply` run
steps (`chat::session_sh`), the coder loop's test command
(`chat::session_command`, with `CoderRun::child_env` / `ApplyState::
child_env` snapshotted at the start like `rules`), the editor's debug
launches (`LaunchConfig::extra_env`), the Git tab and the HTTP tab's
scripts. Excluded on purpose: LSP servers and ACP agents (shared across
sessions), kludge's own helpers (`rg`, `!grep`, fzf's lister, the `git`
queries behind `!ship`). The audit table is in `docs/guides/
profiles.md`.

The profiles themselves are `kludge_storage::EnvStore` rows.
`server::startup_services` runs `EnvStore::prepare()` (merge profiles
whose names differ only by case into the lowercase one, seed the five
defaults on the first start - with the empty cloud keys - add the empty
cloud keys to every profile once, migrate `http/envs` into `[http]`
once, then delete those rows) and logs its lines before any TUI owns the
terminal; `Services::new` does not, so test `Services` start with an
empty env table (tests call `prepare` when they want the seed).
Cross-session freshness is pull, like the config hub:
`env_generation()` moves on every write and the HTTP / Settings tabs
and every `App`'s child env re-read on `poll`.

**A key created in one profile** (8.2) is added, empty, as a
placeholder, to every other profile but `shared`: `import_text` and
`edit_profile` save through `EnvStore::save_edit` (so the server's
`EnvPut` / `EnvEdit` and the no-server CLI agree with the grids).
`edit_out` reads the profiles that will get it before the save
(`copied_to`, the store's rule) and adds the stderr note `also added KEY
(empty) to local, qa, prod`; stdout, the JSON and the wire are
unchanged. `show --json` adds `"placeholder": true` to a placeholder's
row only. `bundle::merge_part` never lets a bundle's placeholder replace
a local var. Test: `profile_cmd::tests::set_of_a_new_key_adds_it_empty_to_every_other_profile`.

`profile_cmd.rs` is `kludge profile list | show | set | unset | import
<name> <file|-> [--http|--env] | export <name> [--http|--env|--all]`
(the three new verbs below; `main.rs` also
routes the pre-v3.11 `kludge env ...` here, printing a note): reads
straight from the store; `import` goes through the server
(`ClientMsg::EnvPut { section }` -> `profile_cmd::import_text`, shared
with the CLI's no-server path) when one runs. `import_text` parses with
`parse_sections(text, section)` (markers win), refuses a text with any
bad line, by number, and saves nothing.

`show <name> [--http|--env|--all] [--reveal] [--json]`, `set <name>
<KEY> [--http|--env] [--secret|--plain] [--json]` and `unset <name>
<KEY>... [--http|--env] [--json]` follow the `cli_out` contract
(`VERBS` / `usage_of` / `help_text`; `parse_verb` is pure and answers a
usage error before the store opens; `exec(store, Cmd, Stdin { tty, read
}, save) -> Out`). `show`: `table` rows `part  KEY  value` (a line break
drawn `\n`), JSON `[{part, key, value, secret, masked}]`; `masked` =
`!reveal && (secret || is_secret_key) && value non-empty` - the `http
show` rule and its `MASK` - with a stderr note when anything was.
`set`: a tty stdin is refused (`SET_NEEDS_STDIN`, exit 2, never read),
else stdin minus one `\n` / `\r\n` (not UTF-8: exit 1). The edit is a
`kludge_ipc::EnvEdit` (`Set { section, key, value, secret }` / `Unset {
section, keys }`, `section: None` = the part holding the key);
`apply_edit(&mut EnvProfile, &EnvEdit) -> Result<EnvEdited, Refusal>`
does every check before it changes anything (bad key -> exit 1; no part
and the key in both / neither part -> `Refusal { usage: true }`, exit 2;
an `unset` key missing from its part or in both -> exit 1, every one
named, nothing removed). `exec` dry-runs it on the stored profile for
the exit code, then hands it to the `Saver`: `client::env_edit`
(`ClientMsg::EnvEdit` -> `ServerMsg::EnvEditOk(EnvEdited)`, protocol 17;
the server runs `edit_wire`) with a server running, else `edit_wire`
(`edit_profile`: load - never create -, `apply_edit`, `EnvStore::save`).
Output `edited_lines`: `set http API_KEY (secret, new)` / `(plain,
updated)`, `unset http FOO, BAR` (a line per part); JSON `{profile,
part, key, secret, created}` / `{profile, removed: [{part, key}]}`; the
server logs `edited_line` - names only, never a value. An unknown verb
prints the help and `profile: unknown or malformed subcommand - see
above` and exits 2 (the word `unknown` is what a caller feature-detects
on; no new message uses it: a missing profile is `no profile `x``).
`main.rs` routes `kludge env ...` to the same `run`, so the alias has
the verbs. Completions: `profile_cmd::VERBS`, profile names, and for
`set` / `unset` the profile's keys (`Names::profile_keys`). Tests:
`profile_cmd::tests` (`fixture` / `verb`: a temp store, stdin
injected; `show_masks_secrets_unless_revealed`,
`show_unknown_profile_is_exit_1`, `set_reads_stdin_and_strips_one_newline`,
`set_new_key_follows_the_rule_existing_keeps_flag_flags_override`,
`set_picks_the_part_or_asks`, `set_refuses_a_terminal_stdin`,
`set_bad_key_and_unknown_profile_exit_1`,
`secret_and_plain_together_is_usage`, `unset_is_all_or_nothing` (the
row byte for byte), `unset_ambiguous_without_flag_is_exit_1`,
`set_and_unset_never_print_the_value`, `edits_go_through_the_saver`),
`server::tests::env_edit_sets_and_unsets_through_the_server`,
`cli_out::tests::every_profile_verb_prints_json_and_a_usage_error_exits_2`
(ungated), `completions::tests::profile_completes_verbs_flags_names_and_keys`.

Tests: `env_tests::http_substitutes_from_this_sessions_profile` (plan
11: two sessions, `SetProfile` in A, `{{DB_URL}}` / `shared` fallback
in each, the status row, a store write reaching B; runs in the slim
`--no-default-features --features tab-http` build too),
`the_http_sidebar_sets_the_session_profile`,
`settings_s_in_session_a_leaves_b_alone`,
`the_env_part_is_this_sessions_child_env` (A's `[env]` part in A's
ctx and not B's, an empty value unsets, `!sh printenv` sees it, a store
write reaches it), `term::tests::the_shell_gets_the_session_child_env`,
`profile_cmd::tests`, `server::tests::env_put_merges_into_the_profile`,
and the glyph guard's `settings:profile-grid` /
`settings:profile-add-form` / `settings:profile-raw` /
`http:sidebar-profiles` / `http:profile-add-form` states, each asserting
the seeded secret's text is on no cell (`GUARD_DUMP=<prefix>` prints
the matching screens).

## Async runtime

Sits on a dedicated thread (`runtime.rs`). The TUI event loop
stays sync; LSP / DAP / ollama / pty / coder / embedding work runs
there. Communicate with sync code via `std::sync::mpsc` and
`tokio::sync::mpsc`.

The event loop polls with a timeout
(`event::poll(Duration::from_millis(100))`) so async results
(e.g. LSP diagnostics or DAP stopped events arriving on a worker
thread) get drained and rendered without requiring a keystroke.
~10 fps idle redraw.

## Scrolling: the frame path (8.2)

Measured by `scroll_perf_tests.rs` (`#[ignore]`d probes, `scroll_perf_*`:
key -> frame per stage through a real `NormalizingBackend<WireBackend>`,
a Unix socket and the client's mirror + blit, at 200x50, on the repo's
biggest file, a mid-size and a small one; the knobs are in the file's
header) and a pty smoke against an isolated daemon. What they showed and
what holds now:

- **A held key does not get a frame per repeat when the frames fall
  behind.** `App::run` skips the draw while `Frontend::input_pending()`
  (WireFrontend: a queued input event, the non-input messages absorbed
  on the way; LocalFrontend: `event::poll(0)`) and the last frame is
  younger than `MAX_DEFER` (33 ms). Each key is still handled and its
  actions performed in its own loop pass; only the draws between are
  skipped; an owed repaint (attach / resize) still draws. Tests:
  `app_frame_tests`.
- **A running index job is no reason to redraw.** It shows nothing until
  it ends, so `ChatPane::has_activity` leaves it out (it kept every
  session repainting at 10 Hz for a whole project index); its end is
  `ChatPane::index_news(view)`, once per view (`index_rev` /
  `ChatView::seen_index_rev`). Test:
  `chat::index_news_tests`.
- **Background work runs at `UTILITY`** (`kludge_tab_api::qos`;
  `KLUDGE_QOS=off` turns it off): the project index
  (8.3: every run on the one `kludge-index` queue worker - an Editor
  open, `!index`, the modal's `i`, `KgIndex`, the upgrade pass, the save
  watchers' batches - and the `kludge-watch` debouncers),
  `kludge-index-heads`, `kludge-index-upgrade`, `kludge-reembed`, the bundled embedder's
  `kludge-embed` pool and ONNX Runtime's pool (`kludge-embed-ort`, made
  by kludge-agents' `BackgroundThreads` thread manager; `ps -M` shows
  them at priority 20), and the `kludge-llm` worker. Everything else -
  the session loop, its reader / writer, the client - stays at the
  default class (31): 20 spinning `UTILITY` threads left the probe's
  p95 at 1.9 ms, 20 default ones pushed it to 55 ms; raising the frame
  path to `USER_INTERACTIVE` instead changed nothing (a CLI process's
  interactive threads still run at 31). A process kludge spawns starts
  the same whatever the spawning thread's class (`qos::tests`), so a
  default-class load from another process competes - 10 busy ones put
  the p95 at ~88 ms, ~5 ms clamped. Language servers are therefore
  spawned through `/usr/sbin/taskpolicy -c utility` (kludge-lsp
  `spawn_qos`; `main` passes `qos::enabled()` to
  `kludge_lsp::set_background_qos`), and their children (rust-analyzer's
  `cargo check`) inherit it; `ps -o pri` shows them at 20. DAP adapters,
  the shell / pty, `!` commands and ACP agents stay at the default.
- The client wakes on a frame (see kludge-ipc, "The client's paint
  loop"); the buffer copies nothing on a key that changes no text
  (kludge-buffer `seen_lines`).
- **Typing (unreleased): the chat pane never wraps the whole transcript
  per frame.** `ChatPane::transcript` is a `chat/transcript_view.rs`
  `Transcript` (derefs to `Vec<Entry>`; every `DerefMut` takes a new
  process-unique revision), and each `ChatView` keeps a `Layout`: every
  entry's lines and each line's exact wrapped height
  (`Paragraph::line_count`, ratatui's `unstable-rendered-line-info`) at
  that view's width. `render` updates it (nothing when the revision and
  width did not move; else entries whose lines came out equal keep their
  heights) and hands ratatui only `Layout::window` - the lines on screen
  with the scroll inside the first. Keep transcript writes going through
  the field (a `DerefMut`); a frame must not re-wrap on a key
  (`typing_perf_tests::a_key_in_the_chat_input_wraps_no_transcript`).
  Probes: `typing_perf_tests.rs` (`#[ignore]`d `typing_perf_*`, the
  scroll probe's pipe; numbers in the CHANGELOG's Unreleased).
- **Typing in the Editor (unreleased): a key costs its rows, not the
  file.** kludge-buffer carries each key's change as a `RowEdit`
  (`rowedit.rs`, kludge-buffer CLAUDE.md "A key that changes text costs
  its rows"): the syntax cache re-parses the edited row and stops where
  the parser state meets the old one, the bracket table likewise, the
  fold hashes / indent folds take the rows, `last_sent_text` and the LSP
  edit are spliced. The probe for it is
  `typing_perf_tests::typing_perf_editor_matrix` (`#[ignore]`): generated
  Rust / Python / TypeScript / Markdown files of 300 / 3,000 / 11,000 /
  50,000 lines in a scratch project, typed into mid-file and at the end,
  plain, with git changes (a scratch repo, three changed rows) and with
  every fold closed (`zM`), letters or a `mixed` stream (Backspace
  corrections, Enter), optionally paced and with a language server
  (`KLUDGE_TYPING_*` in its doc; a server runs when its binary is on
  `PATH`, the label says `lsp:on` / `lsp:off`); it prints p50 / p95 / max
  of the server's work per key, the worst key's stages and the three
  slowest keys. Run the test binary itself with `PATH=/usr/bin:/bin` for
  the no-server numbers; its servers run in the scratch projects and are
  stopped (`stop_servers`) after each case.

## Chat — `@`-picker for ad-hoc context

While the chat input is empty, `@` opens a one-shot picker for
queueing context onto the next turn. The next keystroke is the
action:

| Chord  | Action                                            |
| ------ | ------------------------------------------------- |
| `@p`   | Attach a system / process snapshot (top 10 by CPU + load avg) |
| `@x`   | Clear all queued attachments                      |
| `@@`   | Toggle **sticky mode** — queued attachments survive across turns until `@x`/`!detach` |
| `@?`   | Show picker help in the transcript                |
| `Esc`  | Cancel picker                                     |

The status line above the input shows the queue count and a `| sticky`
marker when sticky mode is on. Auto-attach of the active tab's
`chat_context` is unaffected (still controlled by
`[chat] attach_active_tab`).

## First-run wizard (`kludge init`)

`crates/kludge-core/src/init.rs` is the interactive subcommand for
new users (or anyone setting up a fresh machine). Runs before the
TUI starts, prints to stdout / reads from stdin — so the prompts
end up in terminal scrollback and are easy to debug.

What it asks:

1. Profile name (blank = no profile; otherwise saves the
   `profile:<name>` document as the embedder overlay).
2. Embedding backend: `ollama` / `openai_compat` / `bundled` /
   `disabled`.
3. If `bundled`: model name + whether to invoke `kludge
   fetch-models` right away (reuses `fetch_models::run`).

It writes no file: the rows go into the config store (through the
running server when there is one). Refuses by default if the `config`
document holds anything but the built-in default. Pass `--force` to
overwrite — the previous text stays in the document's history.

Implementation notes:

- The config text is built by minimal textual edits on top of
  `DEFAULT_TOML` (exposed publicly from `kludge-config`). Keeps the
  commented examples + `[[agents]]` defaults intact.
- Anchor lines used for `replace_line` are guarded by a test
  (`default_toml_has_expected_anchor_lines`) so a `DEFAULT_TOML`
  refactor that drifts those lines fails fast in CI.
- "Reconfigure" (rerun on top of an existing config) is v2.x — for
  now the workflow is `kludge config edit` or "rerun `kludge init
  --force`".

## Session restore (cross-restart)

History: under the daemon the blob below is neither read
(`App::new_session` starts every session empty) nor written
(`checkpoint_session` flushes only the tabs and the auto-workspace) - a
session comes back by outliving its client. Kept for the shape.

`crates/kludge-core/src/session.rs` writes a small JSON blob to KV
table `session/v1` (key `state`) on quit and reads it back in
`App::new`. Lets kludge come back where you left off instead of
cold-starting every launch.

Persisted:

- **Active tab** — `tabs[active].index`. Clamped on restore so an
  addon tab dropped via cargo features can't leave the index past
  the end.
- **Editor project root** — the editor's existing per-project
  auto-workspaces (`.proj<absolute-path>` in `editor/workspaces`)
  carry the buffer set + split layout + cursors. The session blob
  only needs the root key, which `App::new` passes back to
  `EditorTab::restore_project`. Missing root dir / missing files
  silently skip — no panic, no banner.
- **Chat viewport** — `viewport_top` + `auto_follow`, so the user
  comes back to wherever they were in the transcript.

Intentionally NOT persisted in v2.0:

- HTTP active slot (slots have no stable id; the saved
  collections / envs in `http/*` re-populate the tab anyway).
- Per-file cursor inside auto-workspaces (already lives in the
  workspace blob).

`App::checkpoint_session` flushes the editor's current
auto-workspace before snapshotting the project root, closing the
"open project, edit a file, quit without project-switching" gap
that pre-v2 lost.

## Tab registration and order

`tab_slots(picker, dap)` registers every tab this build has as a lazy
`TabSlot` - a `kludge_tab_api::TabSpec { key, name, role }` plus a
constructor `Box<dyn FnOnce(&Services, &SessionCtx, &Arc<Config>) ->
Box<dyn Tab>>` - for `files` (Explorer), `http`, `editor`, `git`,
`notes` (with the DB browser embedded as its second view when `tab-db`
is on: `NotesTab::new(..).with_db_view(Box::new(DbTab::new(..)))`, so
no DB tab is registered on its own), `settings`, `cloud`. `order_tabs`
lays them out by `config.ui.tab_order()` (`[ui] tabs`, default `editor
git http cloud notes settings files`; a name the build lacks is skipped,
a registered tab the order misses goes last). The `roles` map (`TabRole`
-> first index) is built from the **specs**, so role routes work before
the tab exists; the session starts on index 0 and `new_session` builds
that one tab.

**Lazy build rule.** A tab is built the first time something hands it
work: `activate` (digits, `Tab`, the palette, `<leader> <leader>
<letter>` / `TabAction::ActivateTab`, `activate_named` for
`ClientMsg::OpenTab`, the keymap's `tab.<name>`) and the role routes
(`OpenInEditorTab`, `OpenAt`, `OpenScratch`, the search modal's replace)
all go through `App::ensure_built` / `App::tab_mut`. The constructor
gets the config current at that moment (so a reload before the first
visit is in it) and `ensure_built` then calls `Tab::profile_changed`
with this session's profile. `Tab::config_changed` is **not** called at
build: the constructors that need it for settings `new` doesn't take
(Files / Notes `[ui] markdown_viewer`, HTTP `[http] watch_linked`, Cloud
`[cloud] allow_writes`) call it themselves, and the editor / Git take
the config in `new` - their `config_changed` sets a "config reloaded"
status and Git's re-walks `[git] repos`, which a fresh tab must not do.
`poll`, `checkpoint`, `config_changed`, `profile_changed`,
`shed_caches`, `open_buffers` and the profile notes run over built tabs
only (`built_mut`). A slot
`Deref`s to its tab and panics if unbuilt - only the active slot or one
just passed through `ensure_built` may be dereferenced; `name()` /
`role()` / `key()` answer from the spec. `App::built_tabs` feeds
`SessionInfo.built_tabs` (`kludge server status`: `session N tabs
built: editor git`). The chat agent's key reference
(`build_help_text`) is server-wide: each tab's help goes into
`Services::tab_help` (by title) when any session builds it, and only
grows. Tests: `lazy_tab_tests` (only the first tab at start, the tab
group builds Git, `OpenInEditorTab` from Files, `OpenTab`, a probe slot
built after a reload / profile switch that got neither hook while
unbuilt, the status row, the keymap's `tab.git`), measurement
`diet_tests::measure_fresh_session` (`#[ignore]`).

**Every built tab polls; actions come from any built tab.**
`App::poll_tabs` (from `poll_async`) calls `Tab::poll` on every built
tab, in front or not, so a debugger stop, an HTTP response, a Git
op or a vault sync merges while another tab is in front (before 4.1
only the tab in front was polled: a breakpoint hit stayed in the
editor's channel until you switched back). Only the front tab's answer
decides the redraw - an idle editor with a live debug session answers
`true` every loop and must not keep the HTTP tab repainting at 10 Hz.
A tab whose `poll` starts work that only makes sense while shown opts
out with `Tab::polls_in_background() -> false`: the Cloud tab (its
automatic login, `[aws]` discovery and listing; test
`cloud_login_tests::a_second_session_reuses_the_stored_login`, whose
hub's cache has its own logout counter - `test_support::
test_services_with_cloud` - since `cloud_cmd`'s logout test bumps the
process-wide one). A
background tab reaches the user by posting a `TabAction`:
`App::perform_pending_actions(fe)` (called by `run` every loop; tests
call it with a no-tty frontend) takes one action per built tab, the
front tab first, then the rest in tab order, and performs it through
`perform_action_from(from, ..)` - a `SuspendAndRun`'s `after_resume`
and an `FzfSelect`'s pick go back to the tab that posted it. The
editor posts `ActivateTab("Editor")` on every DAP `Stopped` (only into
an empty action slot), so a breakpoint hit while you are in the HTTP
tab brings the Editor forward. Tests: `debug_flow_tests::
a_tab_polls_while_another_is_in_front` (a probe behind the editor:
polled, no redraw, its action performed) and
`a_breakpoint_hit_in_the_editor_brings_it_forward_from_the_http_tab`
(a Python fake DAP adapter over stdio, written to the test's temp dir:
F9 + F5 in the editor, the HTTP tab in front, the stop - gated on a
file the test creates - brings the Editor forward with `x = 42` in the
variables, `S-F5` and the adapter process exits; prints `skipped: no
python3` without one).

Positions are the configured order's, and only digits / `<leader> N` /
`:tab N` (`TabAction::SwitchTab`) / `Tab` cycling use them. Every other
route goes by role or name: `OpenInEditorTab`, `OpenAt`, `OpenScratch`
-> `roles[Editor]`; Git's `follow_root` -> the `Git` role in
`activate`; `kludge config edit` (`ClientMsg::OpenTab`) ->
`activate_named("Settings")`, `kl h` / `kludge --tab h` the same with
the key (`open_tab_with("http", targets)`, built on the way, then
each target to `Tab::open_target`); `TabAction::OpenTabAt { name, target }`
(the Cloud tab's `e`) -> `App::open_tab_at` (name any case, then
`Tab::open_target(target)`: Settings opens `profile:<name>`); `F3`'s root -> the active tab's
`search_root()`. The v3.15 index audit fixed the tests that assumed
`tabs[0]` / `active = 0` was Files and `active = 1` was HTTP (they now
use `roles[&TabRole::Explorer]`); the non-test code had none. Tests put
a tab in front with `App::set_active` (builds it) and reach one with
`App::tab_mut`. The status row draws `N name` of the tab in front; the
old bar (`[ui] tab_bar = true`) draws every tab in that order. Tests:
`tab_order_tests` (the default order, a custom `[ui] tabs` with
OpenInEditorTab / OpenScratch / Git follow by role, `OpenTab` by name,
the DB view's `d` / `C` through the store, `?` / `F1` from it) and the
glyph guard's `shell:tab-bar` order check.

## The status row (`[ui] tab_bar`)

No top bar by default: `shell_rows(area, tab_bar)` (pure) gives the
window's last row to `render_status_row` - left, `status_row_text`'s
help hint (`Space ? keys`; the tab-group letters `Space Space c e f g h
n s  tabs |` left the row - they are on the which-key sheet, and
`kl <tab>` opens a session on one); right, `profile_label` in yellow and the
tab in front as ` N name ` in the old selected-tab colours. It is drawn
under every layout (normal, maximized chat / terminal), below the chat
/ terminal. The tab's own status line stays inside the tab. With `[ui]
tab_bar = true` (cached in `App::tab_bar`, followed by `sync_config`)
the old `render_tab_bar` takes the top row and there is no status row.
The which-key sheet's title gets `[<tab> | profile:<name>]`
(`render_which_key`) and the `?` modal's border title ` keybindings -
<tab> | profile:<name> - ...` (`HelpState::context`). Tests:
`lazy_tab_tests::the_status_row_replaces_the_tab_bar`,
`status_row_text_names_the_profile_and_the_tab`, the glyph guard's
`shell:tab-bar` and `shell:which-key-tabs` screens.

## Editor pass 2 hooks

- `agent_oneshot::RegistryAgent` implements `kludge_tab_api::
  OneShotAgent` over `Services::agents_registry` + `Services::hub` (the
  agent Ask uses: `config.search_ask_agent()`, read per request), on a
  `kludge-editor-agent` thread, 180 s cap - never the chat lock.
  `tab_slots`' editor constructor hands it to `EditorTab::set_agent`.
- `TabAction::AttachToChat(a)` -> `chat_view.queue_attachment(a)` +
  `focus_chat` (as the Ask modal's `F2`); `TabAction::SendToTerminal(t)`
  -> `App::send_to_terminal` (shows / spawns the inline terminal, then
  `TerminalPane::handle_event(Event::Paste)`, bracketed when the program
  asked). Test: `a_selection_reaches_the_chat_queue_and_the_pty`.
- Glyph guard screens `editor:popup` (on the overlay background) and
  `editor:tree-prompt` (`EditorTab::show_sample_popup` /
  `show_sample_tree_prompt`).
- `Services::open_workspaces: Arc<kludge_tab_editor::OpenWorkspaces>`
  (8.14): one per server, session id -> the workspace that session's
  Editor has in front (`<leader> w l`'s `(session N)`; the editor crate's
  "Workspaces"). `tab_slots`' editor constructor hands it over
  (`set_open_workspaces`); `server::session::spawn_session` sets the ctx's
  id (`SessionCtx::set_session_id`) before the `App` is built and removes
  the session's row when its thread ends - a quit, an error or a panic,
  after `catch_unwind`, before `Quit` is written. Standalone has no id,
  so nothing is published. Test: `server::ws_list_tests::
  the_workspace_list_marks_another_live_session` (two sessions on an
  in-process server over socket pairs: A's list marks B's workspace
  `(session N)`, A switches to it and sees B's unsaved text, B ends and
  the mark goes); glyph guard screen `editor:workspace-list`
  (a debug set's list, on the overlay background).

## Tab keys a tab can claim

`Tab::claims_tab_key()` (kludge-tab-api) lets a tab take a plain `Tab` /
`Shift+Tab` for its own use — the HTTP tab switches request / response
sub-tabs with it. The shell checks it before its tab-cycling arm; every
other route to a tab (`<leader> N`, digits, palette, `F3` search →
OpenAt) is unaffected. `TabAction::OpenScratch { name, text, ext }`
opens text in the Editor as a scratch buffer with a grammar (the HTTP
response `o`); `Tab::checkpoint()` runs on every tab at session end so
per-session state (the HTTP request-tab strip) is flushed.

## Quit confirm (`q`)

`q` (the shell's plain built-in, for tabs that don't capture input, and
the keymap's `quit` action) no longer leaves at once: `request_quit`
arms `App::quit_confirm` and `render_quit_confirm` paints one cleared
row over the bottom of the tab body (of the maximized chat / terminal
when one is up), under the modals. The very next key answers it, first
thing in `handle_event_inner` after the press filter: a plain `y` / `Y`
or a second `q` sets `quit` (`quit_confirmed`); anything else - `Esc`,
`j`, `Q`, a paste - clears it and is **dropped**, so a stray `q` then
`j` only cancels. `Q` stays free for tabs (Cloud's query form). The
wording (`quit_prompt`) is "end this session? y / q to end it, Esc or
any other key to stay" under the daemon - leaving the session loop
ends the session for good (`ServerMsg::Quit`, registry removal); the
terminal closing is what detaches - and "quit kludge? y / q to quit,
..." with `--standalone` (`main.rs` calls `App::set_standalone`).
`[ui] confirm_quit = false` restores the immediate quit; the value is
cached per session and follows reloads (`sync_config`). Per-session
view state. With unsaved editor buffers the line names them
(`quit_prompt(standalone, &quit_unsaved)`: `end this session? 2 unsaved
buffers (main.rs, lib.rs) - y / q to end it, ...`, three names then
`+N more`; `quit_unsaved` = every built tab's `Tab::unsaved_buffers`,
read when the confirm is armed). Quitting saves nothing: a file's
unsaved text stays in the server's `SharedDocs` (the next open of the
path, any session, gets it back dirty) until the server stops; a
scratch's is gone. **`<leader> <leader> q`** (8.2; `GlobalChord::Quit`
from the shell's `Leader`, `TabAction::RequestQuit` from the editor's)
-> `quit_chord`: `request_quit`, except in an edit session, where it
calls the Editor's `quit_all` (`:qa`: refused with the status line while
a buffer is dirty, else every buffer closes and `EndSession { 0 }`
follows) and brings the Editor forward. The tab group's sheet keeps
`q  quit` (`TAB_GROUP_EXTRA`) in `which_key_pending`'s tab filter.
Tests: `app::quit_confirm_tests` (incl. `leader_leader_q_asks_like_q_and_names_the_unsaved_buffers`,
`the_prompt_names_the_unsaved_buffers`,
`quitting_saves_nothing_and_the_server_keeps_the_unsaved_text`,
`the_tab_group_sheet_lists_quit`), `app_edit_session_tests::leader_leader_q_in_an_edit_session_is_qa`,
glyph guard screen `shell:quit-confirm`.

## Terminal paste (`App::handle_paste`)

The client enables bracketed paste, so a terminal paste arrives as one
`Event::Paste(String)`; it rides `ClientMsg::Input` like any event
(`kludge-ipc`'s codec test round-trips it) and `WireFrontend::absorb`
hands it to the app. `handle_event_inner` used to open with `let
Event::Key(key) = evt else { return }`, which dropped every paste
before a tab saw it - so no paste worked in v3.18 and earlier. Now a
paste goes to `handle_paste` first and follows the key precedence:
process popup search, help query (opens its prompt), palette query, the
search modal (query, or the open root / filter form), nothing for the
profile picker, the inline terminal (written to the pty, wrapped in
`ESC[200~ .. ESC[201~` when the program enabled bracketed paste), chat
input (whole text), else the active tab - **whether or not it captures
input**, and never a built-in (a pasted `q` is text). A paste while
the quit confirm is up cancels it and goes nowhere. A pending leader
is replayed to the tab first, as for any non-chord key. Each input
decides what a paste means: single-line ones take
`kludge_tab_api::paste_line` (first line), multi-line ones
`paste_text`. Tests: `app::paste_tests`, `term::tests`.

## The terminal cursor (`App::render`)

Inputs place the real terminal cursor (`kludge_tab_api::place_cursor`
and friends; see `kludge-tab-api`'s `cursor`) instead of painting a
reversed cell. ratatui keeps the last position a draw sets, so
`App::render` decides who may set it: the tab body renders inside
`without_cursor(!tab_keys)` (off while chat or the inline terminal is
focused, an overlay - search, profile picker, help, `~`, palette - is
open, or the which-key sheet is up), chat and the inline terminal
inside `without_cursor(!<focused> || overlay)`, and the overlays render
last (search query / its F6 / F7 forms, palette query, help `/` query,
`~` search). Chat places it after the input (the old `▏` glyph is
gone); the inline terminal at the vt100 cursor while focused (tui-term's
painted cursor hidden). Per session by construction: it is in each
session's `WireBackend`. Tests: `app::cursor_tests` (editor insert ->
chat -> palette -> back; an overlay with no input hides it).

Showing the chat gives it the keys: `cycle_chat_state` (`<leader> c`,
`\`, keymap `chat.cycle`) focuses the input on Collapsed -> Normal and
Normal -> Maximized and unfocuses on the way back to Collapsed (through
5.5.0 it showed the pane unfocused, titled `chat (i)`, and in an editor
buffer `i` is insert mode - the prompt never got the cursor). The
unfocused title names the real way in, `chat (<leader> i)` with the
session's leader (`ChatPane::render` takes it). `\` is a plain-key
built-in like `i`: an editor buffer keeps it. Tests:
`app::chat_from_editor_tests` (every way in from a buffer, a finished
echo turn, maximized, `Esc` back to the editor's mode).

## Command palette (`F4`)

`End this session` (keymap action `session.end`) ends the session for
good — Enter or `y` confirms, Esc / `n` backs out. It is what `q` does,
reachable from tabs that capture input. Sessions can also be ended
from another terminal with `kludge --end <id>` / `--end-detached`
(`ClientMsg::EndSession` → `SessionInput::End`; the server waits up to
5 s for the session to leave the registry).


Cross-app launcher overlay. Available from anywhere (including
inside an editor buffer — `F4` is in the shell's `GLOBAL_KEYS` table,
checked ahead of the `captures_input` branch, same as F1 / F3). There
are no Alt or Ctrl built-ins: AeroSpace owns Alt, zellij owns Ctrl.
Lists every globally addressable thing:

- **App actions** — the `Action` enum in `keymaps.rs`: help,
  process popup, focus chat, cycle chat/terminal, suspend to shell,
  tab next/prev, quit, palette (self), **Set app profile...**
  (`Action::ProfilePick`, keymap `profile.pick`: the profile picker).
  **Switch session...** (`Action::SessionSwitch`, `session.switch`),
  **Dismiss update notice** (`Action::UpdateDismiss`, `update.dismiss`).
  `Action::GoTab(name)` (keymap `tab.<name>`, any `DEFAULT_TABS` name,
  `explorer` = `files`) is bindable but no palette row - the Tabs rows
  cover it. The built-in `keymaps` document binds `ctrl+e g h l n t y`
  to the seven as active user bindings (`DEFAULT_KEYMAPS_TOML`; test
  `keymaps::tests::default_template_parses_clean`,
  `lazy_tab_tests::the_default_keymaps_jump_tabs_and_an_existing_document_is_untouched`).
- **Set HTTP profile...** (`PaletteKind::PinProfile`) — only while the
  active tab's `Tab::profile_pin_label()` is `Some` (the HTTP tab's
  `"HTTP"`), inserted after the app one: the picker in pin mode, whose
  pick goes to `Tab::pin_profile` (the Profiles view's `s`).
- **Tabs** — one row per registered tab; addons disabled via cargo
  features auto-drop.
- **Chat slash-commands** — pulled from `ChatPane::commands()`, i.e.
  the one table `chat::CHAT_COMMANDS` (`chat/commands.rs`), which also
  makes `!help` and the reference's "Chat commands (!)" section;
  `commands::tests::the_table_is_the_parser` keeps it equal to
  `run_command`'s arms. Picking one
  pre-fills `!<cmd> ` into the chat input and focuses chat; press
  Enter to run (or complete arguments first).

The palette's keys are `global_help::PALETTE` (`F4` itself is in
`global_help::GLOBAL`); the user reference is
[`docs/guides/keys.md#global`](../../docs/guides/keys.md#global).
The palette's `!` entries are `chat::commands::palette_commands()`, from
the one chat-command table `chat::CHAT_COMMANDS`.

Implementation: `crates/kludge-core/src/palette.rs` owns the entry
list, fuzzy matcher (~30 lines, hand-rolled substring scoring), and
overlay state. The overlay is rendered next to the help / process
popups in `app.rs::render_palette_overlay`. `nucleo-matcher` is now
in the tree for the help modal below; the palette wasn't migrated to
it — its list is short enough that the hand-rolled scorer is fine.

## The shell's key tables and `kludge --help`

`global_help.rs` holds every key the shell itself answers, one
`HelpTable` per state: `GLOBAL`, `PENDING` (a chord pending), `SEARCH`
(the modal's shared keys; the modes are `search::help_table`),
`PALETTE`, `HELP_MODAL`, `SWITCHER`, `PROFILE_PICKER`, `PROCESS`,
`CHAT_INPUT`, `CHAT_PICKER` (also the `@?` line), `CHAT_CONFIRMS`,
`chat::CHAT_COMMANDS` and `TERMINAL`. `global_help::tables()` is the
`?` modal's global categories and `keys.md`'s `## Global` (re-bless
after a change); `App::here_help` picks the Here. A row says what the
handler does - `app::global_help_tests` checks the reference is the
tables. `CHAT_COMMANDS` (`chat/commands.rs`) is the only list of `!`
commands: the palette, `!help` and the reference come from it.

`cli_help.rs` is `kludge --help`: the session commands, then one
block per area with each verb's synopsis - the `kludge ...` lines of
the area's `VERBS` table where it has one, its usage constants
(`ask_cmd::USAGE`, `debug_cmd::SET_USAGE`, `http_cmd::IMPORT_USAGE`,
`tab_open::OPEN_USAGE`, `cloud_cmd::VALKEY_ADD_USAGE`) or a line there.
`help_tests::every_verb_is_in_the_help` fails on a `VERBS` line missing
from it and on a `VERBS` table `help_keys::cli_areas` does not read.

## Help modal (`?`)

`crates/kludge-core/src/help.rs`. Replaces both the old filter-only
overlay and the bottom hint bar — the bar's row goes back to the tab.
There is still no hint bar: `?` opens on the **Here** section for the
current pane (below).
Shaped after plyterm's help: category sidebar with per-category counts
on the left, rows on the right, and the search prompt on the bottom
line (it's a prompt, not a title — it belongs where you type).

Two modes, on `HelpState::mode`, switched by the *user* and not by the
query. Keying them off `query.is_empty()` meant every letter typed
itself into the filter, so `j`/`k`/`q` were unreachable:

- **Browse** (default) — `j`/`k` (`↓`/`↑`) move, `h`/`l`
  (`←`/`→`, `Tab`/`S-Tab`) switch category, `g`/`G` jump to
  the ends, `/` opens the prompt, `q` / `?` close, and `Esc` clears a
  kept query before it closes. Anything else is ignored rather than
  typed. The sidebar picks a category; the
  body lists it in definition order.
- **Search** — every printable key is query text (`j` included).
  Every binding in every category is fuzzy-ranked with
  `nucleo-matcher` (the matcher plyterm uses), keeping matched
  character indices so the renderer can highlight them. The sidebar
  becomes a histogram of where the hits landed, and each row shows
  its category. `Enter` returns to Browse **keeping** the query, so
  the hits stay up and `j`/`k` walk them; `Esc` clears it first.

The two questions stay separate on purpose: `rows()` keys on
`query.is_empty()` ("what is shown"), `handle_key` keys on the mode
("what does a letter mean"). `HelpState::handle_key` is the whole state
machine and returns `HelpKeyOutcome::{Consumed, Close}` — pure, so it is
unit-tested rather than driven through a pty; `app.rs` only drops the
modal on `Close`.

A bare `?` only reaches the shell from a tab that doesn't capture
input — inside an editor buffer, an HTTP field or the notes editor it
is text. `F1` is the route that survives a text input; it's checked in
`handle_event_inner` ahead of the `captures_input()` branch, through
the `GLOBAL_KEYS` table (`global_key`). The old `Alt+?` / `Alt+/`
routes are gone — Alt belongs to the window manager. `<leader> ?` is
the second: the shell
resolves it through its `Leader` (`kludge_tab_api::leader`) →
`GlobalChord::Help`, and the
editor — which owns `<leader>` while a buffer is open — posts
`TabAction::OpenHelp` for the same chord.

**Row layout.** Rows are laid out by `HelpState::row_lines`, which is
pure (no `Frame`) so the columns are unit-tested. The key column is
sized from the rows actually on screen, clamped to `8..=24`, and an
over-long key is truncated with `...` — a fixed 18 meant
`<leader> o | <leader> d p` (25 chars) started its description at a
different column from every other row. **Every row is one line** (8.16):
the description is cut with `...` (`cut_spans` works on the styled
spans, so a fuzzy highlight survives the cut), and the `~related` /
category tag stays whole at its end while the description keeps
`MIN_DESC` (12) columns, else it is dropped. The selected row's whole
text - key and full description - is the **detail line** under the
rows (`detail_lines`: wrapped by `wrap_spans`, at most `DETAIL_LINES`
(3) lines, `...` past them; a rule above it). Scrolling still goes
through `scroll_start`; the cursor, `move_cursor`, `jump_first` and
`jump_last` count rows. Test: `help::tests::MODAL_SNAPSHOT` (100x24,
`Editor - splits`, the detail line naming `<leader> w s`).

Contents are rebuilt on every open (`App::open_help`) from, in order:
the active tab's **`help_here()`** — the focused pane / state's keys with
full descriptions, titled `Here: <state>` (`Here:
Profiles list`, `Here: insert mode`), category 0 and so
**selected on open**; an empty one adds no category — then **Type**
(`global_help::type_section`: what you can type into - the `F4`
palette, the chat input and `!help`, the workspace search, the help's
own `/` - each a row of the table that holds it, `TYPE_ROWS`; not in
`keys.md`, whose rows it repeats), then its
`hints()` as "<Tab> - most used", `global_help_sections()` and the tab's
`help_sections()`. `/` search ranks every category, Here included.
`HelpState::new(here, typing, global, tab, name, hints, ..)`. Test:
`help::tests::the_here_section_leads_and_is_selected`,
`help::tests::type_follows_here_and_leads_the_key_tables`,
`app_help_type_tests` (the order, the rows, the filter, and the picture
written to `$KLUG_HELP_PICTURES/kludge.txt` when set),
`picker_tests::help_opens_on_the_here_section` (the HTTP Profiles
list's row is `Enter app  s http-only  = follow  n new  l edit`), and the
glyph guard's `help` screen (`Here: browse` on it).

**Semantic pass.** Runs only while `EmbeddingClient::is_resident()` —
opening help never loads the bundled model. On open, a background task embeds every binding's
`"<key>  <desc>"` through the shared `EmbeddingClient` (one corpus per
open; most sessions never press `?`, so nothing is done at startup).
Once the query reaches three characters, the query is embedded and
cosine-ranked against the corpus, and up to six bindings that fuzzy
*missed* are appended as `~related`. Everything is best-effort and
non-blocking: results are polled on render and only shown when they
correspond to the *current* query, and a failed embed (backend off,
ollama down, model missing) silently leaves the modal fuzzy-only.

The modal's own keys are `global_help::HELP_MODAL` (opening it:
`global_help::GLOBAL`); the user reference is
[`docs/guides/keys.md#global`](../../docs/guides/keys.md#global). Its
Here section is `App::here_help`: the open overlay's table (the search
modal's mode, the switcher, the profile picker, the palette, the `~`
popup), the focused terminal's or chat input's, else the tab's
`help_here`. `?` / `F1` can't be reached while the chat or the
terminal has the keys today, so those two Here tables only show from
a future key.

## Profile picker (`<leader> p`)

`crates/kludge-core/src/profile_picker.rs`, `App::profile_picker:
Option<ProfilePicker>` — per session, like every overlay. Opened by the
shell's `<leader> p` (`GlobalChord::ProfilePicker`, in
`GLOBAL_LEADER_TREE`; the shifted `P` spelling is gone - no capital
bindings), the editor's (it owns the leader in a
buffer and posts `TabAction::OpenProfilePicker` through
`GlobalChord::of_code`; its previous pane moved from `p` to `N`, then
`b`; both
are in its `LEADER_TREE` and `EXPLORER_LEADER_TREE`), the palette's
"Set app profile..." /
`profile.pick` (`PickFor::App`) and "Set HTTP profile..."
(`PickFor::Pin("HTTP")`). The names are read with `EnvStore::list` on a
`kludge-profile-list` thread and merged in `poll_async` (`loading...`
until then) — never on the session thread. It owns every key while up
(checked right after the search modal): `j`/`k`/arrows, `g`/`G`,
`Enter` picks (`App`: `App::set_profile`; `Pin`: the active tab's
`pin_profile`), `Esc` / `q` close. Rows `@ <name>` mark this session's
app profile; the cursor opens on it. Drawn centred, `overlay::clear`ed,
the footer one line from `global_help::PROFILE_PICKER`
(`global_help::overlay_footer`: the table's rows in order, its `? / F1`
row left to the `? keys` tail, paged `... 1/n` at the box's width; the
box is widened up to 60 columns for it, `overlay_footer_room`). `?` /
`F1` (`overlay_help_key`, checked in `handle_picker_key` before the
picker) open the help over it on `Here: profile picker`; `Esc` gives
the picker back as it was. Tests: `profile_picker::tests`,
`picker_tests` (leader, editor chord, palette pin, `q` closes the
picker not the app,
`question_mark_over_the_picker_and_the_switcher_opens_their_help`) and
the glyph guard's `profile-picker` screen (on the overlay background).

## Session switcher (`<leader> <leader> <leader>`)

`crates/kludge-core/src/session_switch.rs`, `App::session_switch:
Option<SessionSwitcher>` - per session, like every overlay. Opened by
the shell's third leader (`GlobalChord::SessionSwitch`; the tab group's
sheet lists `Space  sessions`, which `which_key_pending`'s tab-letter
filter keeps), the palette's "Switch session..." and the keymap action
`session.switch` (`Action::SessionSwitch`), and
`TabAction::OpenSessionSwitcher` (for the editor, which does not post
it yet: its own leader keeps the tab group on a third press - a
follow-up in `kludge-tab-editor`). Rows: `> id state this tab age cwd`
from `Frontend::sessions()` - the server's `Registry::list()` read in
`WireFrontend` (no I/O, no client round trip); `None` standalone, where
the one row is this session (`App::started` for its age) and the title
says `standalone: no server`. It owns every key while up (checked after
the profile picker): `j`/`k`, `g`/`G`, `Enter` (this session: close; an
attached one: refused with a note; a detached one:
`SessionOp::Switch`), `n` (`SessionOp::New { cwd, shell }` of this
session), `d` + `y` (a detached one: `SessionOp::End`), `R` re-read,
`Esc` / `q` close, `?` / `F1` the help over it (not while `d` waits for
`y`). The footer is one line from `global_help::SWITCHER`
(`overlay_footer`, as the profile picker's), or the `d` confirm's text.
`handle_key` is pure and returns
`SwitchOutcome::Op`; `App::run` hands the op to the frontend between
events (`service_session_switch`, which also refreshes the list when
`wants_list` and shows `Frontend::take_session_note` - a switch the
reader refused - reopening the switcher). `WireFrontend::session_op`:
`Switch` checks the target and sends `ServerMsg::SwitchTo` (the move
itself is the reader's `hand_over`, see `kludge-ipc`); `New` spawns a
session for this client's caps and registers it, then sends `SwitchTo`;
`End` calls `SessionHandle::end` on a detached one. Standalone answers
every op with `frontend::NEEDS_DAEMON`. A successful switch closes the
switcher, so the session left behind shows its tab when someone comes
back. Tests: `session_switch::tests` (pure keys / rows),
`app::session_switch_tests` (the third leader, the sheet row, standalone
`n` / `d`, palette, keymap, `TabAction`, help rows),
`server::tests::the_switcher_moves_the_client_and_starts_and_ends_sessions`
(two sessions, a fake client that answers `SwitchTo`: `j Enter` moves
it, A stays registered detached; `n` starts C in B's cwd; `d y` ends
A), `a_switch_to_an_attached_session_is_refused`,
`probe_switcher_open_with_20_sessions` (PROBE), the glyph guard's
`session-switch` screen.

## The index's upgrade pass and git watch (`index_upgrade.rs`, 5.1)

`Services::index_upgrade: Arc<IndexUpgrade>` - one per server, the
`UpdateCheck` shape. `IndexUpgrade::new(on_run_done: RunHook)` (`RunHook
= Arc<dyn Fn(&Index) + Send + Sync>`, called on the worker after every
root it runs; `Services` passes a no-op today - the Notes hub notes go
there; `hook()` hands it to the `KgIndex` handler and `!index`
(`ChatPane::set_index_hook`, run on `!index`'s worker), so every manual
run calls it too). Every session's `poll_async` calls `maybe_start(now,
&index, [coder.index] watch_git)`: one lock when nothing is due.

- **Upgrade.** Once a minute (`RETRY`, the injected clock; never while
  a worker runs) `Index::stale_roots()` (off the state lock): empty ->
  nothing (a waiting line clears); `embedder().unavailable_reason()`
  -> `index: upgrade waiting - <reason>`, no run, again a minute later;
  else the roots are queued as one batch (`Upgrade` when the index is
  an older build's or a stale root is an indexed one not cut short,
  else `Resume` when every one is `Index::interrupted_roots` - a run
  cut short by a stop / crash / restart, or failed - else `NewRoot`:
  configured roots never indexed). `stale_roots` includes the
  interrupted roots (8.2), so the first check after a start re-queues
  them, current or never indexed: `index: finishing an interrupted run
  - 1 of 2 (api)`, then `index: finished 2 interrupted runs (..)`;
  `phase_word` keeps `upgrading` for it (the JSON's word list is
  Pluck's contract). The run itself sweeps and redoes the root (see
  kludge-kg's "A run cut short").
- **Git watch.** Every `WATCH_EVERY` (30 s) each indexed root's
  `Index::watch_targets` are stat'ed (`.git/HEAD`, the ref it names,
  `packed-refs`); the first poll records, a change marks the root and,
  `DEBOUNCE` (5 s) after it was seen, queues it (`Branch`). Never on a
  file save (the save watchers are separate).
- **Moves made while the server was stopped (8.3).** The stat poll's
  first pass only records, so a pull / checkout / rebase made before a
  start (an upgrade restart, a reboot, a terminal pull with no server)
  was missed until the repo was next opened. Every completed run of a git
  root (one with its own `.git`) records the commit it indexed
  (`kg/meta` `indexed_head:<root>`, `Index::set_indexed_head`; the HEAD
  is read *before* the run, so a checkout during it is not taken as
  indexed) - the queue's `index_runner` and the pass's own fallback both.
  Once per start, with `watch_git` on, `maybe_start` spawns
  `kludge-index-heads` (`UTILITY`; never on a session's thread) for
  `check_heads`: each indexed git root's HEAD (`index_queue::git_head`:
  read from git's files - `.git/HEAD`, the ref it names, else
  `packed-refs`; a worktree's `.git` file and its `commondir` followed;
  no process) against `Index::indexed_head` - moved: queued `Branch` (the
  normal run, changed files only, which records the new HEAD); no record
  (a root indexed before 8.3): the current HEAD recorded, nothing queued
  (no mass re-index on upgrade); not a git root: skipped. The 30 s stat
  polling stays for moves while the server runs; a run it triggers
  refreshes the record the same way. kludge-kg's `hub::git_head` /
  `RepoMeta.head` (another branch) read the same; the merge keeps one.
- **Through the index queue (8.3).** `set_queue` (from `Services`): the
  worker hands each root to `IndexQueue::run_blocking` (`Source::Upgrade`;
  a `Branch` job `changed()`, so it is queued again behind a run of its
  root in flight) and waits, so the pass runs one at a time with every
  other index request. Unset (tests driving the pass alone): it runs
  `index_repo` itself and records the HEAD.
- **The worker**, `kludge-index-upgrade`: drains the queue (deduped by
  root), `index.index_repo(root)` each (holding that root's lock, so a
  `kludge kg index` / `!index` at the same time waits), the hook after
  each, a log line each; when the queue is empty the batch's line.
- **The line** (`notice(now)`), in the status row's update slot (the
  update notice wins; `poll_async` reads it into `App::index_notice`
  and repaints when it changes, so the row is still pure). 8.3: a run the
  queue shows itself (`IndexQueue::notice`: an Editor open, `!index`,
  the modal's `i`, the CLI - `index: api (2 queued)`; a watcher batch
  only while others wait) wins; the pass's running line ends with the
  queue's ` (N queued)`; `phase_word` is `indexing` for the queue's own
  line:
  `index: upgrading to 5.1 - 2 of 5 repos (api)` /
  `index: indexing new roots - 1 of 2 (api)` / `index: re-indexing api
  (branch changed)` while it runs; `index upgraded to 5.1 (5 repos, 2m
  10s)` / `index: indexed 2 new roots (..)` for `DONE_SHOWN` (30 s)
  after; `index: upgrade waiting - <reason>` (also when a root failed).
  `kludge server status` prints it (`ServerStatus::index`, protocol 15;
  else `index: up to date (N roots)`, or the stale line).
- **Driven by the server too** (6.7): `Services::background_tick` - from
  `serve()`'s `kludge-bg-tick` thread every 2 s as well as every
  session's `poll_async` - so a server with no session upgrades its
  index and runs the git watch.
- **Off in tests**: `IndexUpgrade::new` under `cfg(test)` never starts
  (no test session re-indexes behind its test); `live()` runs.
- The chat's line while `needs_rebuild()` is
  `chat::stale_index_line(Index::outdated_root_count())` (`index:
  upgrading in the background (N repos left) - results may be partial
  until it ends`; `STALE_INDEX_PREFIX`), on `!search` (store reads only
  under the lock), `!index`, `kludge kg search` / `index` / `roots`.

Tests (`index_upgrade::tests`, a temp store, a gated `HashEmbedder`):
`a_version_5_store_upgrades_once_in_the_background` (two indexed roots
at "5" and a configured one: one claim, no second claim while the gate
holds the run, every root at "6" with its hub, the hook three times, the
notices in order, the line gone after 30 s), `an_unavailable_embedder_
waits_and_an_empty_store_claims_nothing`, `a_branch_change_re_indexes_
the_root_once`, `a_run_cut_short_is_finished_by_the_next_starts_first_check`
(an indexed root's re-run and a new root's first run killed by a
panicking embedder; a new `Index` = the restart: one claim, both whole,
the lines); `search::tests::a_dropped_index_job_still_ends_the_root_consistent`
(the modal's `i` job dropped mid-run: the run ends, the root audits
consistent); `app::session_switch_tests::the_index_notice_shares_
the_update_slot`.

## Index scheduling and watchers (`index_queue.rs`, 8.3)

**One queue, one run at a time.** `Services::index_queue:
Arc<IndexQueue>`: every index run goes through it - an Editor open
(`ChatPane::start_background_index`, `Source::Open`), `!index`
(`run_manual_index`, `Manual`), the search modal's `i`
(`search::index_job::IndexJob::spawn`, `Search`, progress through the
request), `ClientMsg::KgIndex` (`kg_cmd::run_index_with`, `Cli`; the
no-server CLI still runs `run_index` in its own process), the upgrade
pass and git watch (`Upgrade`), a save watcher's batch (`Watch`). One
`kludge-index` worker (`UTILITY`), started by `push` when there is work
and gone when the queue is empty; `run_blocking` = push + wait (worker
threads only). A runner that panics fails its run, never the queue.
Moving through five repos used to start five runs at once against one
embedder.

- **Order** (`place`, pure): an Editor open goes to the front (the newest
  open first); the rest first in, first out. A root already queued is
  merged (paths unioned, a whole-root request swallows paths, waiters and
  progress joined; an open moves it to the front). A root in flight takes
  a plain request on as its own (`Placed::Attached`: the result is the
  running run's); a request with changes (`Request::changed`: a watcher
  batch, a git move) is queued again behind it, so nothing a run may have
  read before the save is lost. An open of a root in flight as a batch
  is queued too (a batch covers only its paths).
- **Once per server for opens.** `ChatPane::indexed_projects` keeps the
  rule: opening the editor 30 times in one repo is one queued pass (that
  re-cuts nothing unchanged), then nothing; a failed run forgets the root
  so a reopen retries. The pane's `indexing project: <root> ...` /
  `indexed <root>: ...` lines stay (`(queued first of N)` when others
  wait).
- **The line**: `IndexQueue::notice` (see the upgrade pass's "The line").
- **Under the chat lock** only `push` (a lock, maybe a thread spawn);
  `!index` waits on the queue from a blocking-pool thread.

**Watchers only where a session works.** `Services::watchers:
Arc<RootWatchers>` holds one `notify` watcher per root that is both
asked to be indexed (`mark_indexable`, from `TabAction::IndexProject` in
`App::perform_action`, before the chat call) and held by some session.
Each `App` has a `watch_hold: RootHold`; `poll_async` sets it every loop
to the built Editor's `search_root()` (its project; `None` in an edit
session) - a compare when it did not move - and dropping the `App` (the
session ends) releases it. The count of holders per root is on the
shared `RootWatchers`, which session holds what on the session: A opens
X (on), B opens X (one watcher), A leaves (on), B leaves (off); a project
switch moves it. A repo open nowhere is not watched (its changes come
through the git watch or the next open). The `Starter` is injected
(`notify_starter` in production; tests count starts and stops,
`test_support::test_services_with_watch_starter`).

**A watcher batch is its changed paths.** `notify_starter`: a
`kludge-watch` thread (`UTILITY`) owns the recursive watcher; Create /
Modify / Remove events settle for `QUIET` (250 ms) - at most `MAX_BATCH`
(2 s) since the first, so a file written without pause (a log, a build)
cannot starve the saves beside it (it did: the old debouncer never fired
under writes every 50 ms) - then `batch_request` keeps the paths a run
would read (`PathFilter`: not `.git/`, not `Index::skips_rel` -
`[coder.index] exclude` and secret files -, not `[search] exclude` /
`.kludge/search-ignore` (`walk::Excludes`), not ignored by the root's or
a nested `.gitignore` or `.git/info/exclude` when `respect_gitignore` -
the deepest file with a say wins, a `!` whitelist included; the root
both as given and canonical, FSEvents reporting `/private/var`); a
deleted path is kept (its chunks go); nothing kept, nothing queued (a
`target/` rebuild no longer walks the repo). The request carries the
root-relative paths (`RunSpec::paths`). **kludge-kg has no
index-these-paths entry point yet**: the run is the root's pass, which
re-cuts only the files whose mtime moved; the paths are there for when
it has one (the per-file body of `index_repo_with_progress` is being
reworked for content hashes - extract it then). Dropping the watcher's
handle sends `Stop` to its thread.

Tests (`index_queue::tests`, `index_queue_tests.rs`; a fake runner, every
wait on a channel or the queue's state):
`fifo_an_open_jumps_the_queue_and_a_queued_root_is_merged`,
`a_running_root_is_queued_again_only_for_changes`, `one_run_at_a_time`
(six roots from six threads, at most one in flight),
`thirty_opens_of_one_root_give_one_run` (through `ChatPane`),
`a_panicking_run_does_not_stop_the_queue`,
`a_watcher_runs_while_some_session_holds_its_root`,
`two_sessions_share_one_watcher_and_the_last_to_leave_stops_it` (two
real `App`s opening a file of one repo),
`a_watcher_batch_queues_only_the_changed_paths_a_run_reads`,
`the_notify_watcher_queues_a_save_and_not_a_build` (a real watcher); the
resume test (`index_upgrade::tests::a_run_cut_short_is_finished_by_the_
next_starts_first_check`) runs through a queue; the HEAD check:
`index_upgrade::tests::{a_head_moved_while_stopped_is_queued_once_by_the_
first_check, an_unchanged_or_unrecorded_head_queues_nothing_and_a_plain_
root_is_skipped, git_head_reads_the_files_git_keeps}` (temp git repos -
loose, packed, detached, a linked worktree; skipped without `git`). PROBE
`probe_index_queue` (`#[ignore]`, release; `cargo test -p kludge-core
--release index_queue::tests::probe_ -- --ignored --nocapture`): numbers
in the CHANGELOG's 8.3 entry.

## The re-embed conversion (`reembed.rs`, 6.7)

A vector table another embedder wrote fixes itself. Every writer records
its embedder per table in KV `vec/meta` (`kludge_storage::vec_meta`; the
Notes tab's writes through `NoteStore::record_written`, the index's run
through `Embedder::name`); `vec_meta::verdict(info, active)` compares a
table with `EmbeddingClient::identity()`: `Empty`, `Ok`, `AssumedMatch` (a
table with no record at the active model's dimension - recorded, never
re-embedded), `Mismatch(why)` (another model, or another dimension -
whatever the record says), `Unknown` (no record and an HTTP backend's
dimension not known yet: the pass probes once with `PROBE_TEXT`).

`Services::reembed: Arc<Reembed>` (+ `reembed_deps`), the
`IndexUpgrade` shape, driven by **the server itself**:
`Services::background_tick(now)` (the index's `maybe_start`, then the
re-embed's) runs once in `serve()` before the accept loop and then every
`BACKGROUND_TICK` (2 s) on a `kludge-bg-tick` thread
(`app::spawn_background_ticker`, a `Weak` to `Services`), so a server
with no session converts (and upgrades its index); every session's
`poll_async` calls the same tick. (6.7.0's first cut ticked only from
sessions: a server nobody attached to never converted - test
`a_server_with_no_session_converts_an_unloaded_bundled_store`.)
`maybe_start(now, &deps)` is due when never checked, when
`embed.generation()` moved (a reload swapped the backend, missing bundled
files turned up), or a minute (`RETRY`) after a check that waited - and
the check and the conversion run on one `kludge-reembed` thread. Off in
tests (`Reembed::default()` under `cfg(test)`; `live()` runs).

- **Notes** (`reembed_notes`): every row of `notes/items` re-embedded from
  its stored payload with the save path's text
  (`kludge_tab_notes::NoteStore::embed_text_of`; the same `title \n
  body_md` without the Notes tab), then **one transaction**
  (`VectorStore::replace_vectors`): the vec0 table recreated at the new
  dimension under the same rowids, `vec_meta` (ids, payloads) and the full
  text untouched, the identity recorded. A row added or changed since it
  was read makes the swap write nothing and answer `Replaced::Stale(ids)`;
  those are embedded and the swap tried again (`SWAP_TRIES` 4). Until it
  commits the old vectors stay, so no note is ever lost.
- **The code index** (`reembed_index`): `Index::reset_for_reembed` (the
  roots, then the chunk table dropped and every other index table
  emptied) and `IndexUpgrade::queue_reembed(index, roots, model)` - a
  `Why::Reembed` batch: `index: re-embedding (i/n) (<repo>)`, then `index:
  re-embedded N repos (took)`; the pass starts the upgrade's worker at
  once (`IndexUpgrade::maybe_start`), not on the next tick.
- **Meanwhile** a search over the table answers `re-embedding for
  <model>: n/m` (`VectorStore::set_busy`; per store, never global).
- **Waiting**: with a mismatch and `unavailable_reason()`, nothing runs;
  `embeddings: re-embed waiting - <reason>` on the status row (before the
  index's line) and in `kludge server status`.
- **Status**: `notice(now)` (`embeddings: re-embedding notes/items for
  <model>: n/m`, `embeddings: re-embedded for <model> - 5 notes (2s)` for
  30 s); `table_reports(kv, vec, active, Some(&reembed))` ->
  `TableReport { info, verdict, detail, state, progress }`, `line()`
  (`notes/items  3 rows  768-dim  nomic-embed-text  MISMATCH - queued` /
  `re-embedding 2/3` while a pass converts that table or the code index
  rebuilds (its `vec/reembed` record: rows written of the rows there
  were) / `MISMATCH - waiting: <reason>` / `... ok`) and `json()`
  (`{table, rows, dim, model, backend, verdict, detail, state,
  progress}`), carried in `ServerStatus::model.state` after its first
  line and in `ServerStatus::json`'s `tables`; `Reembed::json()` is the
  `reembed` part (`{running, table, model, done, total, state}` /
  `null`).
- **A restart mid-rebuild** (6.8.1): the chunks table's verdict is
  `Reembedding` (the record), and `run` resumes it (`resume_index`: the
  record's roots not current yet through `queue_reembed`, which also
  takes over roots the stale check already queued); the last root's run
  ends the record (`Index::settle_reembed`). Test:
  `reembed::tests::a_rebuild_cut_short_by_a_restart_resumes_and_ends`.

**`kludge server status --json`** (6.8.1, protocol 19:
`ServerStatus::json`, built by `server::status_json` from the same
`StatusParts` the lines are): `{server: {pid, version, protocol}`
(the client adds it from `server.json`, `client::status_json`)`,
sessions: {attached, detached, list: [{id, cwd, active_tab, attached,
age_secs, buffers, built_tabs}]}, embeddings: {backend, model, dim,
state, last_used_secs}, tables: [TableReport::json], reembed: {running,
table, model, done, total, state} | null, index: {state:
none|up_to_date|stale|upgrading|indexing|reindexing|reembedding|done|waiting,
roots, detail: the index line, progress: {repos_done, repos_total,
chunks_done, chunks_total} | null}, llm: {state:
not_loaded|loading|resident|failed|absent, model, bytes, compute, error,
line}, help_docs, store: {path, bytes}, threads}`. `client::status_cmd`
(the `cli_out` contract): an unknown flag or a word is exit 2, `--json`
with no server `{"server": null}` and exit 1. The index line during a
re-embed is `Index::reembed_progress().line()` - `kludge kg search`'s
note (`chat::index_note`) is the same line plus `- results may be
partial until it ends`. `kludge embeddings check` asks a running server
first (`client::fetch_status_json`, `CheckEnv::server`): its `tables`
rows; a table it converts (or a mismatch it has queued) makes the
verdict `reembedding` (`verdict: re-embedding by the server: n/m`, no
fix, exit 0); a waiting pass or no server is `mismatch` with the fix,
exit 1. Tests: `server::tests::{status_json_has_every_part_and_the_running_reembed,
embeddings_check_reads_a_running_server,
kg_search_and_status_agree_during_a_reembed}`.

Tests: `reembed::tests::{a_server_with_no_session_converts_an_unloaded_bundled_store,
a_768_notes_table_is_re_embedded_for_a_384_model,
a_same_dim_model_change_re_embeds,
an_unknown_same_dim_table_is_recorded_not_re_embedded,
the_code_index_re_embeds_through_the_upgrade_pass,
an_unavailable_embedder_waits_and_a_swap_rechecks}`,
`server::tests::status_names_the_embedder_and_each_vector_table`,
`embeddings_cmd::tests` (`kludge embeddings check`: ok, mismatch, a
missing model), `db_cmd::tests::list_names_each_vector_tables_dim_and_model`,
`fetch_models::tests::the_closing_line_says_what_happens_next`.

`kg_cmd.rs` also has `hub [<root>|--all] [--json]` (`hub_out`: name,
root, package, counts, languages, layout, entry points, dependencies,
`depends on:` / `depended on by:` from the `depends` edges; JSON the
`RepoHub`, an array for `--all`; a root never indexed is a note and
exit 1), `deps [--json]` (`deps_out`: `api -> web  (/r/api -> /r/web)`)
and `links <repo:path#sym> [--json]` (`links_out` over
`notes/code_links`: rows with the path by suffix, the repo - a link
written without one matches any - and the symbol, or every link into
the file; `title  (line n)  id  -> [[target]]`; `parse_code_target`).
Tests: `kg_cmd::tests::hub_deps_and_links_parse`,
`hub_and_deps_over_two_repos`, `links_read_the_code_link_table`.

K3 (5.2) adds `neighbourhood <text> [--budget <tokens>] [--k n] [--repo
<root>] [--json]` (`neighbourhood_out`: `Index::neighbourhood` packed at
the budget - `DEFAULT_BUDGET` 2000, 0 = no cap - printed as the
sections, then `-- N left out, per repo: api 3, web 2  (~T tokens of
B)`; JSON = `Neighbourhood::to_json` plus `packed`) and `why
<symbol|path#symbol|repo:path#symbol> [--repo <root>] [--json]`
(`why_out`: `Index::symbol` narrowed by the repo name; none -> exit 1;
several -> the candidates `repo:path#qualname` on stdout and exit 1;
one -> `Index::why(sym, 5, 8)` plus `commits_naming` = `git -C <root>
log -S<name> --oneline -n 8 --date=short` (in the CLI process; kludge's
own helper, so no child env), drawn by `why_card`: `why <qualname>
(<repo>/<path>:<a>-<b>, <kind>)`, then `decisions:` / `notes:` / `used
by:` / `uses:` / `git:` rows with a 14-column hanging indent, `-` for
none; the chat's `!why` draws the same card, and `why_file_card` for a
path). `search`'s text rows are `kg_cmd::search_row` now - the **fused**
score first, three decimals (the one the list is ordered by; `--json`
keeps `score` = cosine and `fused`, and `symbol_lines`). Every `*_out`
fills `Out::value` (the JSON) whichever was asked; `--json` picks which
one prints. Tests: `kg_cmd::tests::neighbourhood_and_why_parse`,
`neighbourhood_and_why_over_a_fixture` (a temp git repo with two
commits naming `load_user`, a linked decision note and a naming note;
skipped without `git`); `help_tests::help_lists_the_new_kg_commands`.

## Update check (`update_check.rs`)

`Services::update: Arc<UpdateCheck>` - one per server. Every session's
`poll_async` calls `maybe_start(now, [ui] update_check, remote, version)`:
one lock when nothing is due (`due`: never ran, or 24 h since the last
start - in memory, so a restart checks again). The remote is `[ui]
update_remote`, else the checkout in `~/.kludge/install.json` (written by
`scripts/install.sh` from a git checkout), asked as `git -C <checkout>
ls-remote --tags origin`; no remote counts as that day's check. The
check runs on a `kludge-update-check` thread with `GIT_TERMINAL_PROMPT=0`
/ ssh `BatchMode` and a 60 s kill; an error is one server-log line and
nothing shown. `newest_tag` takes the highest `vX.Y.Z` (numeric; `^{}`
and pre-releases ignored); newer than `CARGO_PKG_VERSION` sets the
notice `vX.Y.Z available: git fetch --tags && git checkout vX.Y.Z &&
./scripts/install.sh --upgrade`, which `render_status_row` draws in
place of the `Space ? keys` hint (yellow) until `dismiss` - the palette's
"Dismiss update notice" / keymap `update.dismiss`, server-wide, for that
version. `kludge --check-update` (`update_check::cli`) runs the same
check now and prints the line. Tests never touch the network: every
`UpdateCheck::default()` built under `cfg(test)` is off, and
`update_check::tests` use `UpdateCheck::live()` against a local bare
repo with tags (`a_newer_tag_shows_once_a_day_until_dismissed`: newer ->
the line; same version -> nothing; no remote -> nothing; the injected
clock: once per day; a bad remote -> nothing; the `install.json`
checkout's origin). App side: `session_switch_tests::
the_update_notice_shows_until_dismissed`, glyph screen
`shell:update-notice`.

## Workspace search (`<leader> f` · `<leader> /` · `F3`)

`crates/kludge-core/src/search/`. One shell overlay, reachable from
every tab, that searches the workspace five ways (Files, Text,
Vector, RAG, Ask). It's `App::search:
Option<SearchModal>` beside `palette` / `help` — **per session**, never
on `ChatPane` / `Services`: every result answers "for whom?". Its RAG
mode is the one in-app view of the code graph as the chat sees it:
the same `Index::neighbourhood` + `Neighbourhood::pack` the chat's RAG,
`!agent` and `kludge kg neighbourhood` use, with keys that act on the
rows (open, `!why`, `!design`, to chat).

**Opening.** `<leader> f` (Files) and `<leader> /` (Text) — the shell
resolves them through its `Leader`; the editor, which owns the leader
with a buffer open, posts `TabAction::OpenSearch` for the same chords.
`F3` opens Files from anywhere (`GLOBAL_KEYS`, next to F1 and F4 — an
F-key because Ctrl collides with zellij and Alt with AeroSpace). Also the palette entry and the `search` keymap action.
`:grep <pat>` opens Text mode pre-filled; `:grep --root <dir> <pat>`
over `<dir>` (`TabAction::OpenSearch { root }`, resolved by the shell
against the default root like the `F6` form; a bad one opens at the
default root with a `--root: ...` footer note).

**The root** starts as the active tab's `Tab::search_root()` (editor →
project root, Files → its cwd, Git → the selected repo), else
`find_repo_root(ctx.cwd())` — never the process cwd — and is shown
top-right as `F6 <root>`. `F6` opens the root form (`search/root.rs`,
a `kludge_tab_api::form` with one field): an absolute path, `~` / `~/x`
(`$HOME` — one user, so the daemon's is the client's), or a path
relative to the current root, `..` folded lexically (`resolve_root`,
one `stat`); `Up` / `Down` walk the session's recent roots (last 8,
most recent first); `Enter` calls `SearchModal::set_root` (restarts the
walk, drops Text / RAG / Ask results, re-runs the query); a bad
path keeps the form open with the reason in its title; `Esc` cancels.

**Per-session memory.** `SearchSession { recent_roots, filter }` lives
on `App` (`search_session`), is handed to `SearchModal::with_session`
at open, and copied back after every key — so recent roots and the
`F7` form survive close / reopen, and another terminal starts clean.

**Exclusions** (`kludge_agents::walk::Excludes`): `[search] exclude`
(gitignore syntax, relative to the root) plus the root's
`.kludge/search-ignore`, compiled into one `Gitignore`. Files' walk
and the in-process grep skip them in `filter_entry` (and `.git`); `rg`
gets `--ignore-file <that file>` and `--glob !<pat>` per config
pattern, run with `current_dir(root)`, and every hit is re-checked;
the shared `Index` gets the patterns via `set_search_exclude` (at
`Services::with_embed` and in `sync_config`) for `!index`, and RAG / Ask
drops hits in excluded paths at query time too.

**Include filters** (`search/filter.rs`). Query tokens — whitespace
words `t:<type>`, `g:<glob>`, `!g:<glob>`, `in:<prefix>`; `g` / `!g` /
`t` repeat — are parsed out (`parse_query`; a value-less `t:` mid-typing
is dropped) and the rest is the query text the backend sees. The `F7`
form (types, include globs, exclude globs, path prefix; lists split on
spaces / commas) sets the session's `FilterSpec`; tokens override it
field by field (`FilterSpec::overlay`). `PathFilter` compiles the
result: a glob with a `/` matches the root-relative path (`*` stays in
one directory, `**` crosses), one without matches the file name; types
come from `rg --type-list` (probed once, on the walk thread —
`prewarm_types`) else a built-in map (`builtin_types`, ~35 names; `rs`
aliases rg's `rust`); an unknown type matches nothing and its chip
reads `t:x?`. Files ranks the filtered view (`FilesState::view`,
rebuilt — and the `Ranker` cache reset — when the filter signature or
the walk length changes); Text filters hits before the 500 cap (`in:`
also narrows rg's search path); RAG / Ask filter the neighbourhood
(`rag::filter_to_root` -> `Neighbourhood::retain_hits`, see below). Results are cached / de-duplicated by
`run_key()` = query (tokens included) + the form's signature.

| Mode | Backend | Fires |
| --- | --- | --- |
| Files | `ignore` walk (gitignore-aware, files only, `.git` skipped, cap 200k), streamed in batches from a std thread at open; `nucleo-matcher` ranks top 200 with match indices | every keystroke, in-process |
| Text | `search/grep.rs` (moved from the editor): `rg` if on `$PATH`, else `ignore` + `regex`. A query that isn't a valid regex is a literal (`rg -F` / `regex::escape`). Cap 500 hits | debounced 150 ms |
| RAG | `rag::run_query` on a std thread (`kludge-search-rag`): `Index::neighbourhood(q, { top_k: rag::TOP_K (10), repo })` - one embed for the code and the notes - with `repo` = the canonical root when it is an indexed root (exact), else every repo and `FETCH_FACTOR` (4x) the hits; then `rag::filter_to_root` = `Neighbourhood::retain_hits(is_under root && include filters && exclusions, TOP_K)`. The outcome (`RagOutcome::Found(Box<Neighbourhood>)` / `NoIndex` / `Error`) is cached by `run_key()` for the modal's lifetime; the UI side packs it (`SearchModal::show_rag` / `repack`: `n.pack(rag_budget)`, microseconds) whenever the shown query or the budget changes | debounced 400 ms, ≥ 3 chars |
| Vector | `vector::run_query` on a std thread (`kludge-search-vector`): `Index::nearest(q, CODE_K 50, NOTE_K 25)` (kludge-kg `nearest.rs`) - one embed, then plain cosine KNN over **all** of `coder/index/chunks` (every indexed root, not the modal's root) and `notes/items`; `vector::merge` puts both in one list by similarity (highest first), the include filters narrowing the code rows by repo-relative path. `VectorOutcome::{Found(Vec<VecRow>), Empty, Error}` cached by `run_key()`; the fire calls `EmbeddingClient::begin_load` first when the model is not resident | debounced 400 ms, >= 3 chars |
| Ask | the same `rag::run_query` (`ASK_HITS` 8 as `top_k`), packed to the modal's budget → `build_ask_prompt(question, &Packed)` (each section a source: `[n] <rag::title>` then its body, ≤ 60 lines) → a one-shot `Session` from the shared `Services::agents_registry` (`[search] ask_agent`, else the default agent). `[coder] multihop_retrieval` is no longer read here (it was ignored by the index since 5.0) | Enter only |

The user-facing keys are the mode tables (`search::help_table`:
`files::FILES_HERE`, `grep::TEXT_HERE`, `vector::VECTOR_HERE`,
`rag::RAG_HERE`, `ask::ASK_HERE`) plus `global_help::SEARCH`; the
reference is [`docs/guides/keys.md#global`](../../docs/guides/keys.md#global).
What each key does underneath:

- printable keys, `Backspace`: Edit the query (`j`/`k`/`q`/digits/Space included - in RAG until the rows have the keys)
- `Tab` / `S-Tab`: Cycle Files | Text | Vector | RAG | Ask, keeping the query (`cycle_mode`; the RAG slot is the old Semantic one)
- `Up` / `Down` | `PgUp` / `PgDn`: Move the selection. In RAG the first one from the query only hands the rows the keys (`SearchModal::rag_rows`)
- `S-Up` / `S-Down`: Scroll the preview
- `Enter`: Open in the Editor at the line (`TabAction::OpenAt` semantics). In Ask: submit when the question changed (`should_submit`), else open the selected source. RAG / Ask (`open_section`): a chunk or the definitions at the anchor's line, a hub's manifest in its root (`rag::hub_manifest`: `Cargo.toml` / `pyproject.toml` / `package.json` / `go.mod` / `requirements.txt`, a few `stat`s on the key press) else the anchor (its first dep manifest / entry point), else nothing; a note is `Consumed` with the footer note `notes open in the Notes tab` (`SearchModal::hint`, cleared by the next key)
- `F2` (Ask): Once the answer is `Done`: close, focus chat, and queue the question, answer and sources as context for this session's next turn
- `F2` (RAG): With a pack on screen: `SendToChat(AskContext { label: "RAG (<Packed::summary>)", body: Packed::text() })` - the same queue as Ask's
- `F2` (Text): Project replace (`SearchModal::replace: Option<ReplaceState>`): a `=> replacement` after the query; typing edits it (`$1` groups; regex-crate syntax), `Enter` reviews - the results become `+`/`-` `old -> new` rows, `t` excludes / includes the selected hit (was `Space`: no binding takes the leader key), `Enter` returns `SearchKeyOutcome::Replace(ReplaceSpec)` and the shell calls the Editor's `Tab::apply_replace` and brings it forward; `Esc` steps back (review -> typing -> closed). `R` was the plan's key, but every printable key is query text in this modal. Test: `text_mode_replace_previews_excludes_and_builds_the_spec`; glyph screen `search:replace`
- `F6`: Root form: search another folder (see **The root**)
- `F7`: Filter form: types / include globs / exclude globs / path prefix
- `i` (Vector / RAG / Ask): Only while the results say `no index for <root> (press i to index it)` (Vector: `nothing indexed yet ...`): index the root on a worker (`search/index_job.rs`, `Index::index_repo_with_progress`), footer `indexing N/M files`, then re-run the query / re-ask. Anywhere else `i` is query text
- `F1`: Help: the `?` modal opens **over** the search modal on the current mode's section ("Workspace search - Files / Text / Vector / RAG / Ask", `search::help_title`), in every state (a form, the replace line, RAG's rows); `Esc` there gives the search back as it was. `SearchKeyOutcome::Help(title)` -> `App::open_help` + `HelpState::select_category`. The help takes keys first and draws after the search, so nothing closes. `?` stays query text
- `Esc`: Close (RAG rows: back to the query first)

The modal owns **every** key while open (checked in
`handle_event_inner` right after the palette), so `q`, digits, the
leader, F-keys and modified keys don't leak to the shell or the tab -
`F1` is its own (help on the mode's section, above).
There are no Ctrl or Alt bindings.

**Key hints and help, one table per mode.** Each mode has a `HereKey`
table - `files::FILES_HERE`, `grep::TEXT_HERE`, `vector::VECTOR_HERE`,
`rag::RAG_HERE`, `ask::ASK_HERE`), each wrapped in a `HelpTable`
(`search::help_table`) - that feeds the footer's right side (each
module's `footer_keys`, picked through `search::footer_from`), the `?`
modal's Here while the modal is open and its "Workspace search -
<mode>" section (`global_help::tables`, after `global_help::SEARCH`,
the keys every mode shares), so
the two can't drift; `docs/guides/keys.md` holds them (re-bless it when a
table changes). `F1 help` is the **third hint of every footer**
(`render::mode_footer_keys`, RAG's rows too): Files `F6 folder | F7
filter | F1 help | Tab mode | Enter open | Esc close`; Text `F6 folder
| F7 filter | F1 help | F2 replace | Tab mode | Enter open | Esc
close`; Vector `Tab mode | Up / Down select | F1 help | S-Up / S-Down
scroll | Enter open | Esc close`; RAG `Down / Up rows | F2 to chat | F1
help | Tab mode | Enter open | Esc back / close` (rows: `= / - budget |
w why | F1 help | d design | F2 to chat | Enter open | Esc back /
close`); Ask `Enter ask | F2 to chat | F1 help | F6 folder | Tab mode |
Esc close` (`F2 to chat` only once an answer is done,
`can_send_to_chat`; before: `Enter ask | F6 folder | F1 help | Tab mode
| Esc close`). Most useful first, one rule for every footer (the replace
line's own hints too): `render::fit_hints_right` drops hints from the
right while more than `KEPT_HINTS` (3) are left, keeping the left count
| backend | time whole, then cuts the left for those three, so `F1
help` never goes; with no room for any, the stats alone. Over an
**empty query** (nothing typed, not even a token) Files and Text draw a
dim block of three lines at the top of the results, each cut to the
pane on its own (`render::empty_query_hint` / `empty_query_lines`,
`search::EMPTY_QUERY_HINT`): `type to search  (F1 help)`, `narrow:
in:src/  t:py  g:*.rs  !g:*_test.py`, `F6 another folder  F7 filter
form` - all three whole in the 46-column pane of a 120-column terminal;
in Files the walk's list starts below it, in Text it replaces the old
"type to grep" line. The first key typed takes it away.

**Vector mode (`search/vector.rs`) - the vectors alone.** Rows
(`vector::row_text`, ASCII): `0.62  code  repo:path:start-end  kind
qualname` (the repo is the root's last component; no symbol, no tail)
and `0.58  note  <title>`. The preview is the file at the chunk's first
line (the usual highlighted window through `selection()` /
`vector::target`) or, for a note, its title and body
(`render::render_note_text`). Previews are not masked - RAG's are not
either (files and notes as they are). `Enter`: a code row ->
`SearchKeyOutcome::Open` at the chunk's start line; a note row ->
`SearchKeyOutcome::OpenNote(id)`, which the shell turns into
`open_tab_at("notes", note_target(id, 1))` (the Notes tab forward, the
note selected; a build without Notes does nothing). Degraded lines
(`SearchModal::vector_message`): `indexing N/M files...`; `type 3+
characters ...`; `embeddings: loading model...`; `embeddings
unavailable: <reason>` (`unavailable_reason`); `vector search failed:
<the store's error, whole>` (a table at another dimension names both);
`nothing indexed yet - i indexes this root, kludge notes import adds
notes` (`vector::NOTHING_INDEXED`, both tables empty; `i` indexes the
modal's root); `nothing near that` / `no code or notes pass this
filter`. Footer: `N rows (C code, M notes) | vectors | <ms>` and
`vector::footer_keys()`, from `vector::VECTOR_HERE` - also the `?`
modal's "Workspace search - Vector" section. Tests:
`search::tests::{vector_ranks_both_roots_and_the_notes_by_similarity,
vector_says_why_it_is_empty}`, `search::vector::tests`, the shell's
`search_tests::vector_enter_opens_code_in_the_editor_and_notes_in_notes`.

**RAG mode (`search/rag.rs`) - what the chat would send.** Rows are
the packed sections in pack order (`rag::rows`): a header row `[tag]
title` - `[decision] Decision: retries are capped at 3 (linked)` (the
`(decision)` dropped, ` (linked)` kept), `[note] Onboarding`, `[def]
definitions`, `[hub] api`, `[chunk] api/src/client.py:40-71 method
Client.get` (`rag::row_title` over `rag::title`, the header without its
`--- ` frame and the double space) - then at most `BODY_LINES` (6, and
never more than the pane holds) body lines two spaces in and `  ...
(N more lines)`. Left-out sections are not drawn; the footer counts
them. The selection is a section (`selected` indexes `Packed::
sections`); the preview pane shows the anchored file at its line, or a
note's / anchor-less hub's text. Footer left: `rag::footer` = `<Packed::
summary()> | ~T tokens of B, L left out` (`(no cap)` for budget 0) then
the timing / note; right: `rag::footer_keys` (`= / - budget | w why | F1
help | d design | F2 to chat | Enter open | Esc back / close` in the
rows, `Down / Up rows | F2 to chat | F1 help | Tab mode | Enter open |
Esc back / close` in the query), the first three kept when the line is
tight (the summary is cut for them). The keys come from one `HereKey` table, `rag::RAG_HERE`,
which is also the `?` modal's "Workspace search - RAG" section
(`global_help_sections`; the modal itself owns `?` as query text).

*Rows focus.* Every printable key is query text in this modal, so `j k w
d = -` cannot act while the query has the keys (typing `how` must not
fire `w`). `Down` / `Up` / `PgUp` / `PgDn` from the query sets
`SearchModal::rag_rows` (when there are rows; the query dims); then
`rag_rows_key`: `j` / `k` move by section, `=` / `-` step the budget
(`step_budget`: +500 / -500, floor `BUDGET_FLOOR` 500; from 0 = no cap,
`-` goes to the step under the whole pack; per open, never saved;
`SearchModal::rag_budget` starts at `Config::search_rag_budget()` =
`[search] rag_budget_tokens`, else `[chat] rag_budget_tokens`), `w` on a
chunk or the definitions returns `SearchKeyOutcome::RunChat("!why
<repo>:<path>#<qualname>")` (`rag::why_command`: the anchor's repo name
- the root's last component -, path and symbol through `code_links::
link_text`, exactly what the editor's `<leader> t w` posts; a chunk
without a symbol gives `!why <repo>:<path>`, as the editor does for a
file), `d` returns `RunChat("!design <query text>")` (filter tokens out;
an empty query leaves a footer note), `Esc` / `Backspace` give the query
the keys back, other characters do nothing; `Enter`, `F2`, `F6`, `F7`,
`Tab`, `i` (no index) work as in the query. The shell closes the modal on
`RunChat` and runs it like `TabAction::RunChatCommand` (`App::
run_chat_command`: focus chat, `run_command_external` on this session's
view). Degraded lines (`rag_message`, below), plus
`nothing fits in B tokens (= raises the budget)`; rows on screen win
over a later embedder state.

**Ask → chat (`F2`).** `ask::can_send_to_chat` is true only for a
finished answer: status `Done` (not `Working`, not `Failed`), not a
degraded-state line, non-empty. Then `F2` returns
`SearchKeyOutcome::SendToChat(AskContext)` — label `search ask: <q>`,
body `Question: …` / `Answer: …` / `Sources:` with one `[n]
<rag::title>` per source — and the shell closes the modal, pushes
it as an `Attachment::Text` onto **this session's** `ChatView` queue
(`ChatView::queue_attachment`, the `@`-picker's queue) and focuses the
chat input, which shows `[1 attachment(s) queued …]`. It never touches
`ChatPane` or its lock: nothing enters the shared transcript until the
user sends, and other sessions see nothing queued. Anywhere else (other
modes, still streaming, failed) `F2` is swallowed, so the user's own
`F2 = chat.focus` mapping never fires under the modal. The footer shows
`F2 to chat` while it's available.

**Threading — rules worth keeping:**

- Every backend runs on a std thread and reports over
  `std::sync::mpsc`. `Index::search` `block_on`s internally, so it must
  never run on the UI thread or a tokio worker.
- `SearchModal::poll` is called from `App::run`'s tick, drains every
  channel, fires due debounces and requests the selection's preview; it
  returns true while anything is in flight so the settle window keeps
  painting. `search/render.rs` is pure — it drains nothing and reads no
  file. An idle modal returns false and costs zero redraws.
- Text results carry a generation `u64`; stale ones are dropped
  (`is_current`). Each new query drops the previous receiver.
- Previews are read + highlighted (`kludge_buffer::syntax`) on a worker,
  cached by `(path, window start)` for the modal's lifetime.
- Closing the modal drops every receiver (workers stop on their next
  send) and the `AskJob`, whose `Drop` cancels the agent turn.
- **Ask never touches `ChatPane` or its lock** — going through chat
  would put one terminal's question into every attached transcript.
  It uses `AgentRegistry::spawn`, not `kludge_agents::spawn_session`,
  which only knows the built-in kinds.

**Degraded states** are one-line messages in the results pane that say
*why* it is empty — `SearchModal::vector_message` for Vector (above), `SearchModal::rag_message` for RAG, in this
order: `indexing N/M files...`; `embeddings unavailable: <reason>`
(`EmbeddingClient::unavailable_reason`: a disabled backend's message —
missing bundled model files name `kludge fetch-models` — or the lazy
model's failed load; rows already on screen for a 3+ character query win); `type 3+ characters ...`; `embeddings: loading
model...` (a query in flight while the model loads); `no index for
<root> (press i to index it)` (no indexed root covers this one —
`Index::covering_root`); `no matches under <root> [for this filter]` (no hit and no note); `nothing fits in B tokens (= raises the budget)`.
Ask shows the same no-index line (`AskMsg::NoIndex`, `ask.no_index`)
and "no agent for Ask | set [search] ask_agent". A missing `rg`
silently falls back and the footer says `in-proc`.

**The Semantic (now RAG) root bug (fixed after v3.15.1).** `Index` kept one `repo_meta` row
for every root, so `index_repo(B)` swept every chunk of root A as
stale — index the Editor's project after the chat's cwd and the first
was gone. And the modal kept a hit only when `repo_root ==
canonicalize(root)` as strings. Now: per-root meta, `canonical_root`
on both sides, component-wise `is_under`. Tests:
`semantic_finds_hits_through_a_symlinked_or_subfolder_root`,
`indexing_a_second_root_keeps_the_first_roots_chunks`.

**Layout.** 90% × 80% centred, `Clear`ed. Row 1: mode chips (active
reversed), `F7` + the filter chips (`filter` when none; at most half
the row), then `F6 <root>` right-aligned; row 2: the query; body:
results 45% left, preview 55% right — stacked (preview 40% below) when
the panel is under 100 columns; footer: count | backend (`nucleo` /
`rg` / `in-proc` / `index` / agent name) | elapsed or a `|/-\` spinner
— replaced by `indexing N/M files` while `i` runs, then by its result
(`indexed N file(s), M chunk(s) added` / `index failed: ...`) or a
`--root:` note. The `F6` / `F7` forms draw centred over the panel.
Glyph-guard screens: `search` (Files over an empty query: the hint
block above the walk, Files' keys), `search:text-empty`, `search:help`
(`F1` over the modal), `search:ask-empty` (Ask's keys with no answer),
`search:chips`, `search:root-form`,
`search:filter-form`, `search:rag-empty`, `search:indexing`, `search:rag` (a packed neighbourhood - a linked decision note and two chunks, `rag::sample_neighbourhood` - with the rows focused), `search:vector` (`vector::sample_rows`: two code rows and a note, the note selected with its body in the preview), `search:ask` (an answer over that pack).

Tests: the pure helpers (`Ranker::rank`, `text_pattern`, `due` /
`should_fire`, `is_current`, `filter_to_root`, `rag::rows` / `footer` / `raise_budget` / `lower_budget` / `target` / `why_command` / `design_command` / `chat_context` / `RAG_HERE` + `footer_keys`, `parse_query`,
`PathFilter`, `resolve_root`, `SearchSession::remember`, `build_ask_prompt`,
`should_submit`, `can_send_to_chat`, `chat_context`, `kludge_tab_api::leader`)
are unit-tested; `app.rs`'s
`search_tests` drive a real `App` over `test_support::test_services()`
(an isolated database in a temp dir) for key routing, `OpenAt`,
two-session isolation, Ask → `F2` → chat (queued on this view only),
and `grep_root_and_the_search_session_outlive_one_open`; `search::tests`
drive a `SearchModal` over isolated services with a fake embedder for
the empty states, `i`, `F6`, `F7`, the RAG rows / budget / `Enter` / `w` / `d` / `F2` (`rag_rows_are_the_packed_sections_and_the_budget_repacks`, `rag_enter_why_design_and_f2`; the shell side `rag_keys_run_chat_commands_and_f2_queues_the_pack`), tokens on a monorepo fixture (Files
and Text with both `rg` and in-process) and exclusions. The key hints:
`render::tests::{files_text_and_ask_footers_come_from_their_tables,
tight_footers_cut_hints_from_the_right, the_empty_query_block_is_three_short_lines}`, `search::tests::{the_empty_query_line_shows_only_over_an_empty_query,
every_mode_footer_shows_its_keys, f1_asks_for_the_modes_help_section}`,
the shell's `search_tests::f1_opens_help_on_the_modes_section`. `measure_idle_redraws_with_the_modal_open`
(`#[ignore]`) runs the real session loop against a counting frontend.
`measure_idle_cpu_with_every_tab_built` (`#[ignore]`, run alone in
`--release`) is the idle-cost measurement for background polling: five
configurations (one tab; every tab built with HTTP or the Editor in
front; with and without a file open), `poll_async` ns per call and the
process CPU share (`getrusage`) over 10 s of the real loop. Its 4.1.1
numbers are in the CHANGELOG; a file open in a project shows the index
job's redraws, not idle cost.

## The uniform leader (`App::leader`)

`App::leader: kludge_tab_api::Leader` (per session) runs the global
chords (`GLOBAL_LEADER_TREE`: `f` `/` `c` `s` `i` `p` `?` `1`..`9`,
and the leader again for the tab group, `TAB_LEADER_TREE`: `e` `g` `h`
`c` `n` `s` `f` -> `GlobalChord::GoTab(name)` -> `activate_named`, and `q` -> `GlobalChord::Quit` -> `quit_chord`; the
group's sheet, level `leader/leader`, lists only the tabs this build
has)
in `handle_event_inner`, after the F-key globals and the user keymap's
safe globals: for a tab that doesn't capture input, and for one that
does but `allows_leader()` (then every other key - `q`, digits, `Tab`,
a replayed leader - goes to the tab, not the shell's built-ins).
`Global(chord)` -> `run_global_chord`; `Replay(leader, key)` hands the
tab the leader keystroke, then the key - to the tab only, never to a
shell built-in (`Space !` used to suspend kludge to `$SHELL`; a pinned
sheet's `Pass` is the same); `Esc` cancels. **Esc always gives the keys
back to something on screen**: `App::normalize_focus` runs before and
after every event - a chat or terminal focus on a pane not drawn is
dropped, a maximized chat or terminal without the keys collapses /
hides; tab popups lay out inside their own `area` (the Git commit
editor sat behind the chat pane). Guard: `app_escape_tests.rs` (the
sweep: `Space` + every key from every tab state, 8,932 sequences, each
ending with the keys on something drawn). The
editor owns its own leader in a buffer and posts the same actions
(`GlobalChord::action`). `handle_paste` replays a typed pending leader
first (`Leader::take`). `toggle_which_key` (`keys`) arms the shell's
leader for a tab that allows it, like one that doesn't capture. No tab
binds a bare Space: `key_scan::no_bare_space_bindings` (this crate,
`#[cfg(test)]`) reads every line of `crates/*/src` outside
`kludge-buffer` and fails on a `Char(' ')` used as a key pattern.
Tests: `uniform_leader_tests` (a probe tab that captures and allows /
types; every chord; the sheet's rows in any tab; the HTTP tree vs an
edited URL; Git `<leader> p` is the picker, not a pull; every tab at
rest; the `?` modal lists every moved key), `key_scan`.

## Which-key sheet

`crates/kludge-core/src/whichkey.rs` (the clock, a verbatim port of
plyterm's), `kludge-tab-api`'s `whichkey` module (the rows, the level
transition, the one-line layout `sheet_line`), and `app.rs` (the wiring
+ the draw).

**One line (8.16).** `render_which_key` clears the tab body's last row
and draws `which_key_line(sheet, width, which_key_page)`: the title
(`Space d`), `key word` / `+group` entries, `... n/m  Right more` when
paged, the tail `? keys` / `F1 keys`. `which_key_width` remembers the
row's width for the pager. `which_key_page_key` (first in the key path
while the sheet is up): `Right` / `Left` (`PAGE_NEXT` / `PAGE_PREV`)
turn the page, only with 2+ pages - otherwise the key goes on as
before; the page resets when the level changes. `Backspace`
(`BACK_KEY`): the shell's `Leader` goes back a level itself (the tab
group to the leader's level; the first level cancels);
`which_key_back_key` hands it to the tab when the tab's own level is
pending (`Tab::which_key_back`, the editor). Snapshots (`app.rs`):
`TOP_120` / `TOP2_120` (the leader, 2 pages), `GROUP_120` (the tab
group); glyph screens `shell:which-key-*`,
`shell:which-key-editor-g-paged`.
Spec: `docs/plans/which-key-spec.md`; design: `docs/plans/which-key-sheet.md`.

Three separate pieces, on purpose:

- **The clock** — `WhichKey { delay, due, visible, pinned }` with
  `arm / clear / pin / tick / due`. A pending prefix arms it; when it
  runs out the sheet opens. Arming an *open* sheet is a no-op (walking
  deeper only changes content), so `<leader> d b` typed fast never
  flashes.
- **The rows** — each tab that has chords declares a canonical
  `&[(chord, desc)]` tree with whitespace-separated tokens (`"d b"`)
  plus a group-name table (`("d", "debug")`). `which_key_rows` returns
  one level: direct children as action rows, deeper chords folded into
  one `+name` prefix row, sorted doom's way. `?`'s help sections are
  prose and are deliberately *not* parsed for this.
- **The wiring** — `App::handle_event` reads `which_key_sheet()` before
  and after the real handler and hands the pair to `wk_transition`
  (`Clear` / `Arm` / `Pin` / `Keep`). The shell owns the one clock;
  tabs only report their level through `Tab::which_key`, because a tab
  that captures input owns `<leader>` itself and its pending state is
  invisible from here.

Rules worth keeping:

- **No wake-ups when nothing is pending.** `poll_timeout` only shortens
  the loop's 100 ms poll while `which_key.due()` is `Some`; `tick`
  bumps `last_change` when it opens the sheet so the conditional
  renderer actually draws it.
- **Nothing relayouts.** The tab renders at full size and the sheet is
  `Clear`ed + painted over the last row of the tab-body chunk. The
  maximized chat / terminal branch draws no sheet — there's no tab body
  under it.
- **`Esc` cancels a pending leader** without replaying it, sheet up or
  not (`Leader::feed` -> `Consumed`). It used to replay the leader
  before the sheet was visible; with no tab binding a bare Space there
  is nothing a replayed Space could mean.
- **Test it as a state machine, not through a pty** — `kludge_tab_api::
  leader::Leader` is the pattern. `which_key_rows`, `wk_transition`,
  `sheet_line`, `which_key_line` and `poll_timeout` are all pure.

Config: `[editor] which_key_delay_ms` (300; `0` opens at once). Pinning
is the palette word `keys` / the `which_key.pin` keymap action; no tab
produces a `pin: true` level yet, though `WhichKeySheet` carries the
flag.

## System / process popup (`~`)

A modal overlay available from any tab. CPU% and used-memory%
sparklines across the last 60 samples (1 s tick), the load
averages, total/used memory, and a search-filterable list of
processes sorted by CPU. Designed as a quick-glance tool, not a
full process explorer — no per-thread view, no environment, no
tree.

The popup's keys are `global_help::PROCESS`; the user reference is
[`docs/guides/keys.md#global`](../../docs/guides/keys.md#global).

The sampler runs on the existing tokio runtime via `SysMonitor::spawn`
and samples **only while watched**. Each session's open popup holds a
`sysmon::Watch` (`App::set_process_open`); the first watch wakes the
parked task (a `Notify`), which samples at once and then every second
until the last guard drops. A detached session drops its watch in
`App::tick_attach` and takes it back on reattach, so a popup left open
in a closed terminal costs nothing. `refresh_now()` asks for exactly
one sample without blocking — the chat's `@p` uses it and attaches the
snapshot from `tick` once `refreshes()` moves (5 s cap), never
sampling under the chat lock. The `System` is built on the first
sample, not at server start. Test: `sysmon::tests::samples_only_while_watched`
(nothing for twenty ticks with no watcher; ref-counted; parked after
the last close) and `diet_tests::process_popups_ref_count_the_shared_sampler`.
Kill uses `sysinfo`'s `Signal::Term`.

## Detached sessions shed caches

`App::tick_attach(attached, now)` runs at the top of every loop
iteration. While attached it clears `detached_since`; once detached it
stamps it, and when `[editor] detached_shed_minutes` (5; `0` = never)
has passed it calls `App::shed_caches` **once per detach**: every tab's
`Tab::shed_caches` (editor buffers drop syntax spans / bracket tables /
screen rows / unused fold ranges; the Files tab drops its preview and
reloads it on the next render) and the search modal. The image
`Picker` is kept — it is a few bytes and rebuilding it needs the
client's tty. Standalone (`LocalFrontend`) is always attached, so it
never sheds. The detached -> attached edge (a reattach, a session switch
landing here) calls `Tab::activated` on the tab in front, as `activate`
does for every tab switch: Git re-reads its status. Tests: `diet_tests::detached_sessions_shed_once_and_rebuild_on_reattach`,
`zero_minutes_never_sheds`.

**A day without input** (the memory rule, attached or not):
`App::tick_idle(now)` runs beside `tick_attach`; once
`kludge_idle::MAX_IDLE` (24 h) has passed since the last input
(`note_input`, from `handle_event`) it calls `shed_caches` and then
`Tab::shed_idle` on every built tab, **once per idle spell** (the next
input re-arms it). The session is never ended; nothing the user would
notice changes. Test: `a_day_without_input_sheds_once_and_keeps_the_text`.
What a shed session still holds: `measure_shed_session` (`#[ignore]`,
macOS heap in use, a child process; every tab built, an 8,000-line file
open, cwd under a 31,000-entry `$TMPDIR`): built +13.9 MiB, after the
detach shed +13.5, after the day-idle shed +4.3, dropped +2.6 (the
process-wide tables the first session loaded).

**The sweeper.** `Services::sweeper` (`kludge_idle::Sweeper`) holds the
server-wide jobs `register_sweeps` adds: `docs` (`DocStore::sweep`) and
`chat` (the transcript bound) hourly, `cloud` (`CloudHub::sweep_expired`:
cloud credentials, Vault tokens, the Valkey pool, the table lists) and
`oauth` (`kludge_tab_http::sweep_expired_tokens`: the in-flight refresh
slots) every 5 minutes.
`Services::background_tick` runs `sweeper.tick()`: one `Instant`
comparison per job when nothing is due. A job holds a `Weak` of its
structure, so it ends with it.

**The chat transcript is bounded** (`ChatPane::bound_transcript`, from
the `chat` sweep and before each turn): past `TRANSCRIPT_BYTES_CAP` (8 MB)
or `TRANSCRIPT_ENTRIES_CAP` (5000) the oldest entries down to three
quarters are saved to `chat/transcripts` as `auto-<secs>` (`!load` shows
them again; the chat says `chat: N older entries moved to the store to
bound memory - !load <name> shows them again`); a streaming reply and
everything after it stay; a store that will not take them leaves the
transcript as it was. Tests: `the_bound_holds_and_the_older_entries_come_back_from_the_store`,
`inside_the_bound_nothing_moves_and_a_streaming_turn_stays`.

**Frames to the client are bounded** (`kludge_ipc::frame_queue`): the
session's writer reads a bounded queue; a client that stops reading
costs at most 64 frames / 256k cells, then the queue keeps only the
non-frame messages and raises a repaint, which `WireFrontend::
redraw_requested` answers with `terminal.clear()` (the `Redraw`) and a
full draw. See kludge-ipc's Gotchas.

## Threads

Every std thread kludge starts is named `kludge-*`: `kludge-tokio`
(parks the runtime) and its `kludge-tokio-worker`s (4 workers; the
blocking pool uses the same name), `kludge-shutdown-waker`,
per session `kludge-session-N` (the `App` loop — `App` is `!Send`, it
can't be a task), `kludge-session-N-writer` and, per attached client,
`kludge-session-N-reader`; on demand `kludge-embed-load`,
`kludge-chat-prepare`, `kludge-chat-retrieve`, `kludge-pty-reader`, the
Notes tab's `kludge-notes-vault` (one per `[notes] vault` folder, for
the process; with its `notify` watcher), `kludge-notes-walk` (the
workspace file list for code links, once) and `kludge-notes-import`, and
`kludge-update-check` (once a day), `kludge-clipboard` (Linux: holds
the X11 clipboard for the process; parked for good on a display that
never answers, which must not stall the start), the Files tab's
`kludge-bookmark-{read,save}` and `kludge-files-size`,
`kludge-chat-prepare`, `kludge-chat-retrieve`, `kludge-pty-reader` and
the search modal's `kludge-search-{walk,grep,rag,ask,preview}`
(`search::spawn_named`); with the bundled model loaded, `kludge-embed`
and ONNX Runtime's `kludge-embed-ort` pool; the client process's
`kludge-client-input` (it reads the tty and writes the keys); the index
queue's `kludge-index` (while it has work), one `kludge-watch` per
watched root (8.3: only roots some session's Editor works in) and
`kludge-index-heads` (once per start). Which run at the
background class: "Scrolling: the frame path" above. Foreign ones: `notify-rs fsevents loop` (the
save watcher's, one per watched root) and unnamed
libdispatch workqueue threads macOS parks in any process.
`diet_tests::thread_audit_one_session_one_file` re-runs the test binary
as a child (so other tests' threads don't count), builds `Services` +
one `App` with a TOML file open (no language server), and asserts the
server-equivalent count (the `kludge-*` / `tokio-*` threads the child
gained, `+ 5` for main, shutdown waker and the three session threads)
is ≤ 14 and every name is `kludge-*` / tokio / libtest's own. Unnamed
threads are not counted: they are the libdispatch ones, and macOS adds
more of them under load (counting them failed the test there).

## Quick access from the shell (`cli_out.rs`, `http_cmd.rs`)

`docs/plans/cli-quick-access.md`. **`cli_out.rs` is the contract every
`kl <area> <verb>` follows**; a new verb uses it, not its own printing:

- `Out { stdout, notes, failed, usage, value }`: data on stdout, `notes`
  as stderr lines (verbatim). `Out::data(json, value, text)` picks the
  JSON or the text; `Out::failure(why)` = exit 1; `Out::usage_error(help,
  why)` = exit 2 with the verb's help; `Out::note(line)`; `code()`;
  `emit()` prints (notes first) and returns the code; `cli_out::exit(code)`
  ends the process for a non-zero one. `EXIT_OK` / `EXIT_FAILED` /
  `EXIT_USAGE`, and (7.7) `EXIT_NEEDS_AUTH` 3 - `Out::needs_auth(why)`,
  "it needs auth the caller did not give" (`http import <url>`'s 401 /
  403; usage still wins); `json_text`; `table(rows)` (two-space aligned columns,
  last unpadded); `stdout_is_tty()`.
- `Args::new(&args)`: `flag(&[..])`, `value` / `values` (`--x v`,
  `--x=v`, repeated), `number(&[..], default)`, `common()` -> `Common {
  json, profile }` (`--json`, `--profile` / `--env`), then
  `positionals(min, max)` - an unknown flag left is a `Usage` error; `--`
  ends the flags.
- The default profile is `config.profiles.starting_profile()` (`[profiles]
  active`), read once when the area opens its environment.
- Build gate: the contract is in every build (`kg show`, `profile
  show | set | unset` and `slm` are core verbs: `Out`'s exits, `Args`,
  `Args::number`, `Usage`, `table` run in the slim build). Only what no
  core verb uses - `stdout_is_tty`,
  `Args::common` / `Common` - sits behind `cfg(any(feature = "tab-http",
  feature = "tab-notes", feature = "tab-cloud"))`, so the slim build has
  no dead code; a core verb that starts using one drops its gate. The
  tests module is `cfg(test)`, its addon tests and the PROBE gated the
  same way.
- Shape of an area: a pure `parse_verb(verb, args) -> Result<Cmd, Usage>`,
  an environment struct over an opened store (`http_cmd::CliEnv`: kv, rt,
  cwd, the config parts, a Valkey reader only when the verb needs one,
  `tty`), `exec(env, cmd) -> Out`; `run` parses first (a usage error
  answers before the store opens), then opens and execs. Tests drive
  `run_verb(env, args)` in-process over a temp store.

**`http import --curl`** (`http_cmd.rs`; not a `VERBS` row - `import`
keeps its path form - but the contract: `IMPORT_USAGE` is
`usage_of("import")`, so its usage errors and the completion's flags
come from it; `import --help` / `-h` prints it on stdout, exit 0).
`parse_curl_import` (pure, `Args`: `--curl <cmd|->`, `--collection`,
`--folder`, `--name`, `--replace`, `--dry-run`, `--json`; the options
through `CurlImportOpts::checked`; a command not starting `curl` is a
usage error) -> `curl_text` (`-` = stdin, read only after the parse;
trimmed, checked again) -> `curl_import_out(cmd, text, save)`: a dry run
is `kludge_tab_http::import::preview_curl` (no store, no server); else
`save_curl` - `client::http_curl_import` (`ClientMsg::HttpCurlImport`,
saved before the reply) with a server running, else the store opened
here (`EnvStore::prepare` first) and `import_curl`. Stdout: the path
(`--json`: `{collection, folder, name, path, created_collection}`);
stderr ``http import: added `<name>` in <coll>/<folder>`` (`(new
collection)`, `(through the running server)`); a failure is one
`http import: ...` line, exit 1. No temp file. `run_verb` (tests)
routes `import` here over the fixture's store. `ls --json` rows carry
`collection` / `folder` / `name` (`RequestRow`); the completion's
`folders` / `collections` / `folders_in` read those, never split a path.

**`http import <url>`** (7.7, `http_cmd.rs`; the contract sent to Pluck,
`docs/plans/http-import-url-and-edit-auth.md`): `run` routes `import`
with an `http://` / `https://` argument (`import::url::is_url`) to
`import_url_cli` - `parse_url_import` (pure, `Args`: the URL, `--preset`
/ `--token -` - mutually exclusive, `--token` takes only `-`, `--link`
refused - `--profile`, `--json`; a usage error before anything is read),
`url_auth` (`read_token`: the first stdin line, trimmed; a terminal is
`TOKEN_STDIN_IS_TERMINAL`, empty `TOKEN_EMPTY`, both exit 2), `CliEnv`,
then `import_url_out(env, cmd, auth, save)`: the fetch here
(`fetch_definition_headless`; `FetchError::NeedsAuth` is
`Out::needs_auth` - **exit 3**, `cli_out::EXIT_NEEDS_AUTH`, the one line
`kludge: http import: <url> answered 401 - retry with --preset <PREFIX>
or --token -`; any other failure exit 1, `kludge: http import: ...`),
then `save_spec` - `client::http_url_import` (`ClientMsg::HttpUrlImport`,
the text and URLs only) with a server running, else
`import::import_spec` on the store here (`server::spec_wire` makes the
wire shape). Stdout: `imported <c> from <definition>: N requests (+a ~u
-r, k kept)`; `--json` the `UrlImported` fields; `http import: saved
through the running server` on stderr when it was. `run_verb_in` routes
`import <url>` the same over the fixture's store. Tests:
`http_cmd::url_tests` (`import_url_json_then_again_updates_and_paths_are_ls_paths`,
`a_401_is_exit_3_and_the_token_comes_from_stdin_only`,
`the_url_usage_parses`), `server::tests::http_url_import_is_saved_before_the_reply`,
`completions::tests::http_import_completes_the_curl_flags_collections_and_folders`
(`--preset` / `--token` / `--profile`).

**8.1: `export`, `entries`, `--entry`, the curl match** (`http_cmd.rs`;
the contract sent to Pluck, `docs/plans/http-export-and-entries.md`).
`export` and `entries` are `VERBS` rows (`parse_verb`: `--format` /
`--out` / `--force`, `--json` without a file is exit 2; `entries
<target>` / `entries delete <c> <n>`; `--entry` on `show` / `send` only,
with `--provider` exit 2, carried as `Cmd::entry` -> `HeadlessReq::entry`).
`export_out` calls `kludge_tab_http::export::export_collection_headless`
and writes through `write_export` (a temp file beside the target,
`0644`, then `rename` with `--force`, else `hard_link`, the temp removed
either way); every failure line starts `kludge: http export: ` /
`kludge: http entries: `. `entries delete` goes through the server when
`CliEnv::server` (`client::http_entry_delete`, `ClientMsg::HttpEntryDelete`
-> `server::http_entry_delete`, protocol 23; tests build `CliEnv` with
`server: false`), else `entries::delete` on the store here. `import
--curl` (`parse_curl_import` gained `--entry`, `--profile`) runs
`curl_import_out(cmd, text, run)` over `run_curl`: the decision first
over a read-only open (`curl_store_ro`: the store and `[profiles]
active`; no store = nothing to match) - a dry run stops there, a
nameless match is exit 2 - then the server (`CurlImport { entry, profile
}`; `server::http_curl_import` -> `import_curl_matched`, the reply
`curl_entry_wire` / `curl_request_wire`, mapped back by `from_wire`) or
the store here. `CurlError::Usage` is exit 2 and `Failed` exit 1 (`kludge:
http import: `), `Request` keeps the 7.x `http import: ` lines. The entry's
stdout is `added entry <n> to <c> (matches ...)` (`EntryImported::detail`),
`entry_json` its `--json`; a dry run's request keeps the 7.x preview fields
and adds the decision's. Completions: `--entry` the entries of the path's
collection or `--collection`'s (`Names::entries`, `collection_of`),
`--format` `postman` / `curl` / `hurl` (`CollectionFormat::ALL`), `export` the collections, `entries
delete <c>` its entries. Tests: `http_cmd::entries_tests` (the curl match,
`entries` / `delete`, `show` / `send --entry`, `export` - no secret, 0644,
`--force`, `sh -n`, the re-import), `cli_out::tests` rows,
`server::tests::http_curl_entries_are_saved_and_deleted_through_the_server`,
`completions::tests::http_entry_and_format_complete_the_entries_and_the_formats`.

**HTTP verbs** (`http_cmd.rs`, feature `tab-http`): `ls`, `show`, `send`,
`token`, `curl`, `code`, `hurl`, `history [show]`, `providers [show]` over the
`kludge_tab_http::*_headless` functions (the tab driven without a
terminal - see that crate's CLAUDE.md). `VERBS` holds each verb's usage
(`usage_of`, `print_help` / `help_text`). `send_out` draws a send: the
status line `HTTP 200 OK  12 ms  34 B` and the checks (`ok <line>` / `x
<line>  <detail>`) on stderr, the body on stdout (`SendOutcome::pretty`
on a tty, else as received), `-i` puts the status and headers on stdout
first. **`send --edit -`** (7.3, Pluck): `parse_verb` takes `--edit`
(`Edit::{No, Stdin, Read(RequestEdit)}`; anything but `-`, or no value,
is `EDIT_TAKES_DASH`); `resolve_edit(cmd, &mut dyn QueryInput)` reads
stdin before the store opens (`run` with `RealStdin`, tests through
`run_verb_in` with `stdin_query::tests::Piped`): a terminal is
`EDIT_STDIN_IS_TERMINAL`, never read; the text goes through
`kludge_tab_http::RequestEdit::parse`. Every edit problem is
`edit_error` - exit 2, the one line `edit_line(problem)` =
`EDIT_PREFIX` (`kludge: http send --edit: `) + the problem (the tab
crate's `request_edit::problem` / `EDIT_EMPTY`, or the two consts here;
`usage()` turns a `Usage` carrying the prefix into that one line, not the
help). `exec` calls `send_edited_headless`: `SendError::Edit` (a stray
`********`, a body for a form request) is exit 2 too, `SendError::Send`
exit 1; a send adds `edited_note` (`http send: edited for this send, not
saved: method, headers X-A, body` - names only) first on stderr. `show
--json` carries the tab's `ShownRequest::edit`. `history [--reveal]` / `history show <id> [--reveal]` pass
`reveal` to `history_headless` / `history_entry_headless`, which mask
unless it is set (the tab crate's `masked_header` / `masked_url` /
`masked_body`, `show`'s path); a masked result adds the stderr line
`HISTORY_MASKED_NOTE`, the JSON carries each row's `masked`. The providers verbs and `send --provider` get a
`CloudValkeyReader` over a `CloudHub::new` of the CLI's own (none
without `tab-cloud`: `(needs the Cloud addon)`).

Tests: `cli_out::tests` (`args_take_flags_values_and_positionals`,
`table_aligns_and_codes_follow_the_contract`,
`every_verb_prints_json_and_a_usage_error_exits_2` - one row per verb,
later areas add theirs - and the PROBE `probe_cli_latency`, `#[ignore]`,
release: 20 runs per command against a fixture store with its own
`KLUDGE_DB_PATH` / `XDG_RUNTIME_DIR` / `HOME`, median, p95, peak RSS via
`wait4`; rows added per slice), `http_cmd::tests` (`Fixture`: a SQLite
store in a temp dir, a loopback server counting `/token` calls and
recording bodies, the Adapt mocks behind a `CloudValkeyReader`;
`the_verbs_parse`, `ls_lists_the_tree_in_order`, `show_resolves_and_masks`,
`send_then_history`, `token_is_fetched_once_then_cached`,
`curl_and_code`, `providers_list_show_and_send`,
`providers_without_the_cloud_addon`,
`history_masks_headers_bodies_and_the_query_unless_revealed` (a raw
history row, `put_secret_entry`, with a secret in the query, three
request headers, both bodies and a `Set-Cookie`: plain, `--json`,
`--reveal`, the list and a snippet), `hurl_exports_and_runs_a_fake_hurl`
- a fake `hurl` on the profile's `[env]` `PATH` recording argv, the
variables file, its mode and the child env; `import_curl_flags_parse`,
`import_curl_into_a_new_collection_and_folder`,
`a_taken_name_exits_1_and_replace_overwrites`,
`dry_run_writes_nothing_and_masks`,
`the_import_path_is_the_ls_row_and_ls_json_names_its_parts`),
`http_cmd::edit_tests` (`http_cmd/edit_tests.rs`: the fixture's server
records every request whole - `Seen::wire`, `Wire::header` - plus a
collection `edit` with literal secrets in the URL, a header and a JSON
body; `an_empty_edit_sends_the_saved_request`,
`the_edit_changes_method_url_headers_and_body_and_saves_nothing`,
`a_masked_value_passes_the_saved_one_through` (show's `edit` sent back:
the server got the real values),
`a_mask_that_is_not_the_saved_value_is_refused_and_nothing_is_sent`,
`every_bad_input_is_exit_2_one_line_and_nothing_sent` (the exact lines,
`--edit` without `-`, a terminal stdin, nothing on the wire),
`the_history_row_is_what_was_sent_and_masked`,
`the_parsed_command_never_shows_a_value`,
`show_json_gives_the_editable_fields_unresolved_and_masked`, and under
`tab-cloud` `the_provider_fills_then_the_edit_applies` and
`the_providers_json_shapes_are_pinned` - `providers --json` rows `{name,
saved}`, `providers show --json` `{name, source, body}`),
`http_cmd::tests::providers_save_reads_stdin_and_keeps_the_header` (8.4:
`providers save <name> -` - `resolve_provider_body` reads stdin before
the store opens like `resolve_edit`; `provider_save_out` checks the name
- an entry, else `providers_headless`'s rows - then saves through
`ProviderSaver::of(env)`: `client::http_provider_save` with a server,
`kludge_tab_http::store_provider_entry` without),
`server::tests::http_provider_save_is_saved_before_the_reply`,
`server::tests::http_curl_import_is_saved_before_the_reply` (a
read-only open of the server's store file lists the request the reply
names - what a separate `kludge http ls` sees),
`completions::tests::http_import_completes_the_curl_flags_collections_and_folders`,
`edit_args::tests::kl_http_is_the_tab_and_kl_http_ls_the_subcommand`.

**Notes verbs** (`notes_cmd.rs`, feature `tab-notes`; `cli_out`'s gate is
`any(tab-http, tab-notes, tab-cloud)`): `ls [--category c] [-n 20]`, `show
<title|id> [--raw]`, `search <query> [--related] [-n 20]`, `daily [--raw]`,
`links <title|id>`, all read-only over `kludge_tab_notes::cli`
(`all_notes`, `find_note`, `search`, `related`, `daily`, `backlinks`,
`code_links_of`). `VERBS` / `usage_of` / `help_text` as in `http_cmd`. A
title or a query is every positional joined by a space. `NotesEnv` (kv,
vec, rt, `[notes] templates`, an embedder only for `--related`, `width`,
`now`): `open` reads the config only for `daily` / `--related`
(`Cmd::needs_config`), so `ls` / `show` / `search` / `links` are one store
open; `width` is the terminal's (`crossterm::terminal::size`) when stdout
is one, else 80. `show` renders `cli::document` (`# Title` + body) through
`kludge_buffer::markdown::layout` (rows right-trimmed); `--raw` is
`body_md` verbatim (a newline added when missing). An ambiguous title is
exit 1 with `  <title>  (<id>)` lines on stderr and `value.candidates`.
`--related` embeds the query with `[router.embeddings]` in this process
(`unavailable_reason` first). When the vector half fails - no embedder,
the model down or missing, the embed's error, the vector search's (the
notes another dimension, the table busy re-embedding) - it falls back
to the full-text hits (`related_text_fallback`: `fts_notes`
`search_any` over `kludge_kg::text_terms(query)`, so any word of a
question hits): the same `RelatedMatch` rows scored 0 with `"vectors":
false` added in JSON, `text` in the score column, and one stderr line
`kludge: vectors unavailable: <reason>; text matches only`, exit 0;
nothing on the text side either is `notes search --related: <reason>;
and nothing matches `<query>` in the text`, exit 1 (6.8.1). Tests: `notes_cmd::tests` (`Fixture`: a
temp SQLite store, five notes on the fake model, the last through
`add_note` so `notes/code_links` is the tab's build; `the_verbs_parse`,
`ls_order_and_category`, `show_by_title_case_prefix_and_raw`,
`search_full_text_and_related`, `related_falls_back_to_the_text_hits`,
`links_backlinks_and_code_links`,
`daily_is_the_template_then_the_note`), the notes rows of
`cli_out::tests::every_verb_prints_json_and_a_usage_error_exits_2`, and the
PROBE's `kl notes ls` / `kl notes show` rows (500 notes, `fixture_notes`).

**Cloud verbs** (`cloud_cmd/quick.rs`, feature `tab-cloud`; `docs/plans/
cli-quick-access.md` section 8): `s3 ls [bucket[/prefix]] [--all]`, `s3
get <bucket/key> [-o file]`, `ddb ls`, `ddb scan <table> [-n 50]
[--raw]`, `ddb get <table> '<key json>' [--raw]`, `valkey keys [pattern]
[-n 200] [--conn c]`, `valkey get <key> [--conn c]`, `vault ls [path]`,
`login [profile] [--vault]` (`parse_login` / `run_login`: credentials
only through `CloudCli::creds_for` - the hub's `CredCache`, the path
`check` and every verb use - no AWS call; `--vault` `VaultHub::token(..,
fresh)`, only the lease leaves it). `s3 ls` / `ddb ls` name the key a
scoped list came from (`the buckets named in AWS_S3_BUCKET_PREFIXES`).
`cloud_cmd::run` routes `s3` / `ddb` / `vault` and `valkey keys | get`
(`quick::is_verb`) here; `valkey list | add | rm` stay the connection
manager. `VERBS` holds the usage lines (`usage_of`; `help_lines` feeds
`cloud --help`). `CloudCli { kv, rt, hub, cwd, default_profile,
providers_valkey, tty }` is the environment (`open`: the store directly,
`CloudHub::new` of the CLI's own; tests: `over(..)` with
`CloudHub::with_parts(CredCache, mocks.backends())`). AWS access is
`valkey_reader::profile_env` + `auth::source_in` + the hub's `CredCache`
(as `cloud check`); S3 / DynamoDB lists go through `scoped::list_buckets`
/ `list_tables` (`S3_BUCKETS` / `DYNAMODB_TABLES` honoured, a stderr note
says so) and errors through `scoped::hint`. `s3 get` is `head` + one
`get_range`; `exec` returns a `Reply { out, raw }` so the bytes go to
stdout untouched (refused on a tty when not UTF-8). `ddb get`'s key is
plain JSON (`key_av`: string -> S, number -> N, bool -> BOOL) or
DynamoDB JSON. Valkey goes through `valkey_reader::valkey_access` (the
providers reader's resolver) and `valkey::inspect_typed` (one page per
type, `truncated` in the JSON and a note); `SCAN` pages of 1000 until
`-n` is passed. `vault ls` calls `VaultHub::list` only (never a read) and
prints `path/name`. Only reads are called on the traits.

Tests: `cloud_cmd::quick::tests` (`Fixture`: a SQLite store in a temp
dir, profile `dev` with static keys, the fake Vault, `VALKEY_URL`, an
`[aws]` cache, a stored `cache1`; the mocks behind a hub of its own):
`the_verbs_parse`, `s3_ls_lists_buckets_keys_and_every_page_with_all`,
`s3_get_writes_the_bytes_as_stored`, `ddb_ls_scan_and_get`,
`valkey_keys_respects_n_and_get_reads_every_type`,
`valkey_connection_choice` (stored name, `aws:<name>`, bare cache name,
`profile`, a URL, the `[http.providers] valkey` default; `MockKv::targets`
records the target per `SCAN`; the password never printed),
`vault_ls_prints_paths_never_values` (every value of the fake's sample
checked against stdout and stderr; the fake's request log has no
`/data/` read), `no_verb_writes_even_with_allow_writes`
(`MockS3::writes` / `MockDynamo::writes` stay 0); and the contract row
`cli_out::tests::every_cloud_verb_prints_json_and_a_usage_error_exits_2`.

**`kg show`** (`kg_cmd.rs`, core: no feature): `kl kg show
<name|path#name|repo:path#symbol> [--notes] [--repo <root>] [--json]`
prints exactly the symbol's indexed lines (`Symbol::start..=end`, read
from `<repo>/<path>` as in the file - `line_range`), the location
(`repo/path:a-b  kind qualname`) on stderr; a file shorter than the index
says is a note (`changed since it was indexed`). `--notes` appends `--
notes linking repo:path#qualname:` and `  <title>  (line n[, the
file])` - `notes/code_links` through `kludge_kg::code_links::lookup`,
symbol links then file links, as `kg why` reads them. Resolution is
`resolve_symbols` (shared with `why_out`: `Index::symbol` - exact
qualname, exact name, then the full-text prefix - narrowed by `--repo`
and the target's repo name); none is exit 1, several print the
candidates `repo:path#qualname` and exit 1. It is the `cli_out`
contract inside `kg`: `parse_verb` (pure) -> `KgEnv` (the store opened
directly, `lookup_index`: an `Index` with `NoEmbedder` and the default
index config - no config read, no model, no HTTP client) -> `exec` ->
`Out`; `run` routes `show` before the old `parse`. `kg_cmd::VERBS` holds
every `kg` subcommand's usage (`usage_of`, `help_text` builds `kg --help`
from it). Tests: `kg_cmd::tests::{show_parses,
show_prints_the_indexed_lines_and_the_linking_notes,
the_help_lists_every_verb}` (`indexed_fixture`: the `repo` fixture indexed
into a store of its own), `cli_out::tests::every_kg_verb_prints_json_and_a_usage_error_exits_2`
(ungated: runs in the slim build), `edit_args::tests::kl_kg_show_and_the_completion_words_are_subcommands`.

**Completions** (`completions.rs`, core): `kludge completions
zsh|bash|fish` prints a script (`script`) that completes both names,
`kludge` and `kl`, by running the hidden `kludge __complete <word>...`
(the words after the program name, the last the word being completed;
one candidate per line, narrowed by prefix in any case; none -> the
script falls back to file names). `candidates(names, kl, words)` is
pure over `Names` (the store opened read-only on the first live name -
`SqliteStore::open_read_only`: one `query_only` connection, no schema
work, a missing file is no names - so completing a verb opens nothing).
Verbs come from the areas' tables (`kg_cmd::VERBS`, `http_cmd::VERBS`,
`notes_cmd::VERBS`, `cloud_cmd::quick::VERBS`, plus each area's older
subcommands), the first word from `edit_args::DISPATCH_WORDS` (minus
`env` / `__complete`, the areas this build lacks) and under `kl` the
tabs; flags and whether they take a value from the verb's usage line
(`flags_of`). Live names: request paths (`kludge_tab_http::list_headless`
on a current-thread runtime) and their folders, saved providers
(`saved_provider_names`, never Valkey), note titles / categories
(`kludge_tab_notes::cli::all_notes`), profiles (`EnvStore::list`),
Valkey connections (`ConnStore::list` + `profile`), the profile's
`S3_BUCKETS` / `DYNAMODB_TABLES` (`scoped::configured_*`; the profile is
`--profile` on the line, else `[profiles] active`), `kg` symbols
(`Index::symbol` over `lookup_index`; a `path#sym` / `repo:path#sym`
word goes through `kg_cmd::resolve_symbols` and answers `<head as
typed>#<qualname>`) and indexed roots (`--repo`). An area this build
lacks answers nothing.

**The scripts hand `__complete` unquoted words**: a request
path or note title with spaces / parentheses arrives typed as `a\ \(b`
or `'a (b'`. zsh: `${(@Q)words}`; the current word, when `(Q)` leaves
`compstate[quote]` in it (an unclosed quote), gets that quote closed
first (zsh sets `compstate[quote]` after a closed quote too, so it is
not appended blindly); `compadd -U` without `-Q` quotes the insertion.
bash: `COMP_WORDS` keeps the quoting and breaks on `COMP_WORDBREAKS`
(`:` of `repo:path#sym`, `(`), so `__kludge_split` splits `COMP_LINE` up
to `COMP_POINT` itself (whitespace outside quotes; `\x`, `'...'`,
`"..."` taken off; no `eval`); a reply replaces readline's word (`$2`,
after the last unquoted break character or an open quote), so each
candidate drops the part of its word before `$2` and is `printf %q`'d,
or escaped for the open quote (readline closes it); `complete -o
default` falls back to files (bash 3.2 has no `compopt`). fish:
`commandline -opc` is unescaped already, `-ct` goes through `string
unescape` (no test drives fish: it was not on the dev machine).
Tests: `completions::tests`
(`the_first_word_and_the_verbs_come_from_the_tables`,
`usage_lines_say_which_flags_take_a_value`,
`http_send_completes_the_request_paths` over a read-only open of the
HTTP fixture's store, `notes_show_completes_the_titles`,
`kg_show_completes_the_symbols`, `the_scripts_parse` - `zsh -n`, `bash
-n`, `fish --no-execute`, each skipped without the shell;
`zsh_hands_complete_the_unquoted_words` - `zsh -f` with `compadd` /
`_files` / `compdef` stubbed, set `words` / `CURRENT` /
`compstate[quote]` - and
`bash_hands_complete_the_unquoted_words_and_quotes_the_reply` - set
`COMP_LINE` / `COMP_POINT` / `$2`, each reply put back on the line and
re-read by bash - both over `drive`: a fake `kl` first on a sandboxed
`PATH` logging its argv and printing the fixture names, which hold a
space, parentheses, `:` and `#`). PROBE rows
in `cli_out::probe_cli_latency`: `kl kg symbol`, `kl kg show`,
`__complete http send a` / `col3/`, `__complete notes show`,
`__complete kg show` (the fixture adds `fixture_repo`: 100 files, 2,000
symbols, indexed with the hash embedder).

## The key search (`help_keys.rs`, `keys_cmd.rs`, 7.6)

`docs/plans/help-search.md`. Help needs no model: `kludge keys <query|->
[--tab <t>] [-n 8] [--json]` and every help question to a `help =
"search"` agent (the `kind = "local"` default) answer from an index.

- **Entries** (`KeyEntry { key, what, tab, tab_key, section, source,
  context, questions }`, `entries_in(in_build)`): `help_corpus`'s shipped
  corpus cut to one entry per key line - the reference's `- `key` - what`
  lines (`help_corpus::binding`), the guides' `- `key` - what` / `- `key`:
  what` / `- `key` (...)` list lines (indented continuation lines
  joined), table rows whose first cell is backticked (`table_row`: spans
  whole, `\|` kept), commented `kludge ...` / `kl ...` lines of fenced
  blocks - plus every verb of the areas' `VERBS` (`kg`, `profile`, `db`,
  `config` - its `VERBS` table is new in 7.6 -, `embeddings`, `slm`,
  `keys`, and `http` / `notes` / `cloud` with their features), tab `CLI`.
  Tabs the build lacks dropped as the corpus drops them
  (`help_corpus::names_missing_tab`, `guide_in_build`,
  `tab_key_of_title`). The question index (`help_corpus::question_lines`)
  attaches by source to every entry of its section. `KeyIndex::shipped()`
  builds once per process.
- **Ranking** (`KeyIndex::rank` / `rank_with(KeyParams)`): BM25 over the
  key (a command's literal words only: `command_words`), what, section,
  context and tab, plus the questions' BM25 at `QUESTION_WEIGHT`;
  `key_terms` = `help_corpus::query_terms` (made `Bm25::search_terms`)
  plus `KEY_SYNONYMS` at half weight. With vectors: the entry texts'
  cosine (`VEC_WEIGHT`) and each entry's best question cosine
  (`QVEC_WEIGHT`), min-max over the top `FUSE_DEPTH`, the lexical side
  the rest. An exact key (`key_alternatives`: `zo / zc`, a shared
  prefix for `<leader> <leader> e / g`, `gc{motion}` = `gc`) goes first;
  one entry per (key, what). The tunables are the middle of the plateau
  `help_keys::tests::measure_key_search` swept (`KLUDGE_KEYS_SWEEP=1`).
- **The table** `help/keys` (`KEYS_TABLE`): one row per distinct text
  (entry text = `<what> (<last two headings>)`, the questions too), id =
  the text's sha256 prefix; `vec/meta` records the model, KV `help/meta`
  key `keys` the corpus hash (`KeyIndex::sha`). `table_current` checks
  both; `build_table` drops a table of another model / dimension, embeds
  only the texts it lacks, deletes rows no entry has. **A build cut short
  resumes** (7.6.1): the model is recorded with the first vector, before
  any row is written, and a failure writes the rows embedded so far (the
  partial batch too), so the next build (the CLI's or the slot's) keeps
  them; only the corpus hash is recorded last. A failed embed is tried
  again after each `EMBED_RETRY` pause (0.5 s, 2 s; `build_table_with`
  takes the sleep, so tests never wait); the error ends `(n of m key texts
  embedded; the next build resumes)`. `pending` (reads only) is `(left,
  total)`: the CLI's line is `once per release` for a fresh build,
  `resuming the key index: <left> of <total> texts left` otherwise
  (`keys_cmd::build_line`). Why: 7.6.0 recorded the model last, so a
  build that hit one slow HTTP embed (`timeout_ms` 1500 against an
  aalpaca busy with a 30B prefill) left rows with no record, and every
  rerun dropped them and died on its first slow request.
  `cosines` embeds the query (`BGE_QUERY_PREFIX` when the model is BGE:
  `query_text`) and reads `VEC_K` neighbours. The re-embed pass
  (`reembed.rs`) rebuilds it for a new model like the other tables.
- **The server** (`KeysSlot`, on `ChatPane::keys`, its vector store set
  by `Services` with `set_keys_vec`): `search` checks the table (cached
  per model); missing or stale, it starts one build on a
  `kludge-help-keys` thread (`BUILD_RETRY` after a failure) and answers
  text only meanwhile (`Found::text_only`). `prepare_turn` (the turn's
  worker, never the chat lock) calls it for `chat::wants_key_search`
  targets unless the turn carries context and only general words
  (`is_about_kludge`), and `dispatch_prompt` writes
  `help_keys::chat_answer` (five `` `key` - what (tab > section) `` lines
  and `sources: ...`, ASCII) as that agent's answer with no model call; a
  `help: vectors unavailable: ...; text matches only` line when it was
  text only. `kludge-agents` gives a search agent the compact help
  prompt for its other turns (`help_mode() != Full`); `slm eval --set
  chat` sends a search agent the retrieved excerpts (it measures the
  model).
- **The CLI** (`keys_cmd.rs`, the `cli_out` contract): `parse` (pure;
  `--tab` through `tab_filter`: a tab's name or letter, `global`, `cli`,
  a guide's name) -> `exec(KeysEnv { kv, vec, embedder }, cmd)` (builds
  the table when it is not current, then ranks; a failed embed is the
  `kludge: vectors unavailable: <reason>; text matches only` note);
  `run` opens the config and the store (writable) and prints a line
  before a build. Nothing matching: exit 1. Completions: `keys` in
  `DISPATCH_WORDS`, `--tab` the tabs + `global` / `cli`.

Tests: `help_keys::tests` (entries of both shapes / the verbs / the
questions / the slim build, alternatives, search with the hash
embedder - an exact key, `split`, "make the database file smaller" ->
`kludge db compact` -, the table built / reused / rebuilt per corpus and
model, the text-only line, the CLI rows / JSON / `--tab` / stdin / exits,
the chat answer, the slot's one build,
`a_build_cut_short_resumes_without_re_embedding_the_finished_rows`,
`a_transient_embed_error_is_retried`,
`a_record_without_its_table_starts_over` - a `Flaky` embedder failing
chosen calls, the pauses recorded), `keys_cmd::tests`,
`app_local_chat_tests::a_search_turn_is_answered_by_the_key_search_never_a_model`;
measurement `measure_key_search` (`#[ignore]`, `KLUDGE_KEYS_MODEL_DIR`).

## `kludge ask` (`ask_cmd.rs`, core)

The search modal's Ask from the shell (Pluck calls it): `kludge ask
<question|-> [--agent <name>] [--profile <p>] [--repo <root>] [--k n]
[--budget <tokens>] [--json]`. `parse` (pure, `cli_out::Args`; the
words joined, `-` alone = stdin - a terminal stdin or an empty one is a
usage error, never a prompt; `--k 0` / a non-number is exit 2) ->
`AskEnv::open` (`SqliteStore::open_read_only` at `default_db_path`, the
config through `config_hub::load_snapshot` over it, an `Index` over a
`KgEmbedder` of `[router.embeddings]` in this process,
`app::build_agent_registry` - the addon kinds as the server has them -
and `slm_cmd::configure_local` for a `local` agent) -> `exec(env, cmd,
question, out, err) -> exit code`, writing to the two writers it is
handed (tests pass buffers).

- **Agent** first (cheap to fail): `--agent` (`Config::agent`), else
  `Config::search_ask_agent`; none is exit 1 (`ask: no agent
  configured: ...`). **Profile**: `--profile` (normalized) else
  `[profiles] active`; its `child_env` becomes the agent session's
  (`SessionCtx::set_child_env`); a named profile that does not exist is
  exit 1, the default one missing is an empty env.
- **Code and notes**: `Index::neighbourhood` (`top_k` = `--k` or
  `ASK_HITS` 8, times `SLACK` 2 - room for the dropped files - or
  `FETCH_FACTOR` 4 when `--repo` is not an indexed root itself; `note_k`
  = `--k` or 6; `repo` = `--repo` when it is an indexed root exactly),
  then `Neighbourhood::for_a_model()` (below) and `retain_hits(under
  --repo, k)`. The
  neighbourhood's own text fallback: `vectors_unavailable` prints
  `vectors unavailable: <reason>; text matches only` (bare, the shared
  line); an `Err` (nothing from either side) is `ask: code and notes
  unavailable: <e>` and an empty neighbourhood - the ask goes on.
- **`for_a_model`** (kludge-kg, before packing, so the budget counts the
  masked text; 7.0 - the chat's RAG, `!agent`, `!design` and the search
  modal's RAG / Ask call it too): hits in a secret file and notes /
  links titled like one dropped (`kludge_storage::is_secret_path`, the
  one rule - it replaced this file's `secret_file`; the index no longer
  holds such files at all); a hub's layout lines and entry points naming
  one left out; `mask_text` over every hit snippet, note snippet, symbol
  signature and doc.
- **HTTP** (feature `tab-http`; none without it): `history_headless(kv,
  k, question)` (`kl http history <q>`'s search: every word, or the
  full-text AND), topped up to `k` (default `HTTP_K` 3) by
  `search_any(http/history, kludge_kg::hybrid::text_terms(question))`
  (stop words dropped: a question rarely has every word in a row); each
  row through `history_entry_headless(.., reveal: false)` (`history
  show`'s masking) and masked again: the URL by
  `mask_text` (a secret-named query value, a userinfo password), each
  request header by `kludge_storage::is_secret_header` (`is_masked_var`,
  the credential headers; `********` whole, no scheme), the request (200 chars) and
  response (400) bodies by `masked_body` (JSON: `mask_value` then
  `one_line` then `mask_text`; else `mask_text`). Title `http: GET <url>
  -> 200 (#<id>)`, body `request headers: ...` / `request body: ...` /
  `response: 200 OK` / `response body: ...`. `fit_http` keeps rows while
  they stay within half the budget; the neighbourhood packs to the rest
  (`pack(budget - http)`, 0 = no cap).
- **Prompt**: `search::ask::build_ask_prompt_with(question, &packed,
  &http)` - the modal's `build_ask_prompt` with the HTTP rows numbered
  after the sections; no source at all is the no-context prompt
  (`Nothing in the store (code, notes, HTTP history) matched it`), with
  `ask: nothing in the store matched; answering without context` on
  stderr.
- **Answer**: `search::ask::spawn_answer` (the modal's `stream_answer`
  on a thread: `ASK_TIMEOUT` 180 s, the oneshot's); `Token`s go to
  stdout as they come (flushed), `Error` / a dropped worker is exit 1.
  Plain: the answer, a blank line, `sources:` (`packed_sources`: each
  note section `  note  <title>`, each chunk - the first hits, in order
  - `  code  <repo>:<path>:<a>-<b>  <qualname>`, then `  http  <METHOD>
  <url>  #<id>`; the definitions and hubs are context, not sources;
  none: `sources: none`). `--json`: one object per line, flushed -
  `{"type":"text","text"}` per token, `{"type":"source","kind","ref",
  "root"?,"score"}` (`ref` = the plain line without the kind; `root` - a
  code source only - the hit's absolute `repo_root`, `Source::root`;
  `score` the cosine, 0 for a text-only hit and for http),
  `{"type":"done","agent"}`, or `{"type":"error","message"}` last on a
  failure.
- **`--dry-run`** (`AskCmd::dry_run`; the question optional, `-` never
  read): `run` opens the config only (`open_config`: the read-only store
  and `load_snapshot`, shared with `AskEnv::open`; no index, registry or
  `configure_local`) and calls `dry_run(config, cmd, out, err)` (pure;
  `exec` routes a dry run there too). `resolve_agent` returns the agent
  and its source (`FROM_FLAG` `--agent` / `FROM_ASK_AGENT` `[search]
  ask_agent` / `FROM_CHAT_DEFAULT` `chat default`; an `ask_agent` naming
  no agent is `no agent `x` in [[agents]] ([search] ask_agent)`). Plain:
  `agent     <name> (kind <k>, from <source>)` / `embedder  <backend>
  <model>` (`[router.embeddings]` as configured) / `budget    N tokens`
  (`0 (no cap)`) / `k         code 8  notes 6  http 3` (`--k` for all
  three; http 0 without `tab-http`). `--json`: one `event` line
  `{"type":"plan","agent":{name,kind,source},"embedder":{backend,model},
  "budget":N,"k":{code,notes,http}}`. No agent: `fail` (exit 1, the
  `error` event with `--json`).

Tests: `ask_cmd::tests` (`Fixture`: two roots - `api` with `auth.py`
holding `API_SECRET = "sk-live-..."` and `Passwords.md`, `web` with
`login.js` - indexed with the fake model, three notes incl. one titled
`Passwords`, one history row with `Authorization: Bearer abc123`,
`?api_key=xyz` and a `session_token` in its body; the store reopened
read-only; the `echo` agent with no word delay, so its reply is the
prompt): `the_arguments_parse`, `secret_files_are_named_by_their_last_component`,
`the_prompt_holds_code_notes_and_http_masked_and_the_sources_follow`
(the raw neighbourhood does reach `Passwords.md` and the note: dropped,
not missed), `json_is_text_then_sources_then_done`,
`a_failed_embed_keeps_the_text_matches_and_says_so`,
`no_agent_is_exit_1_with_the_reason`, `nothing_matched_still_asks_the_agent`,
`repo_and_k_narrow_the_code`, `dry_run_prints_the_plan_for_each_source`,
`dry_run_without_an_agent_is_exit_1_with_the_reason` (the JSON test
also checks each code source's `root` and its place after `ref`); `kludge_storage` `mask::tests::mask_text_hides_secret_values_in_free_text`;
`completions::tests::the_first_word_and_the_verbs_come_from_the_tables`
(`ask`'s flags), `help_tests::help_lists_ask`.

## The local model (`slm_cmd.rs`, `fetch-models --llm`, 6.0)

`docs/plans/local-model.md` phase A; the user's walkthrough is
`docs/guides/local-model.md`. The model itself is kludge-agents'
`local` kind (feature `bundled-llm`, forwarded by this crate's
`bundled-llm`, default-on).

- **Settings, not loads.** `slm_cmd::configure_local(&config)` hands
  `[router.local]` and the models dir to `kludge_agents::local::configure`:
  `Services::with_embed` at start, `ChatPane::sync_config` on every reload
  (a settings swap under the chat lock, no I/O), the `slm` verbs before
  they draft. Nothing loads until a local turn.
- **`kludge server status`**: `llm: <model> resident (metal), 2.4 GB` /
  `llm: not loaded` - `local::status_line()`, carried as an extra line of
  `ServerStatus::index` (`server::status_tail`; the wire type unchanged,
  protocol 17), which `client::status_lines` prints line by line. Test:
  `server::tests::status_reports_llm_residency`,
  `client::tests::status_names_sessions_model_and_threads`.
- **`kludge fetch-models --llm [--force] [--model NAME]`**
  (`fetch_models::fetch_llm`): `[router.local] release_asset` - one file
  or parts, each streamed to `<models>/llm/<model>/.part<i>` (never held in
  memory; `[network]` proxy / CA / headers as the embedder's fetch) - then
  `join_check_place(parts, sha256, dest, tarball)`: one sha256 over the
  parts joined in order (a mismatch installs nothing), then extracted (a
  `.tar.gz` holding `model.gguf`, its LICENSE and SOURCE) or joined into
  `model.gguf`; the parts are removed either way (`join_check_place` =
  `check_place` + the removal). `already_present(dir, marker, force)` is
  the embedder's check, generalised. **`--from <file>...`**
  (`parse_args` pure; `--from` needs `--llm`): `install_from(files,
  sha256, dest, force)` - the files must exist, then `check_place` over
  them (the same sha / extract path; tarball by name or the gzip magic,
  so `split`'s `xaa` / `xab` work) and the files are **never** removed.
  **Published models (7.5).** Every install goes through an `LlmPlan {
  name, repo, tag, assets, sha256, dest }`: `llm_plans(cfg, model, force)`
  - with `--model`, that one (`[router.local]`'s own model, or a
  `kludge_config::published_local` one; another name is
  `LlmError::Usage`, exit 2, naming the published ones), else
  `[router.local]`'s model, then every published model a `kind = "local"`
  agent names as its `model` (a dir name; a `.gguf` / `/` path is the
  user's) whose `model.gguf` is missing (all with `--force`; an installed
  one prints "already present"), each from its own `release_tag` /
  `asset` / `sha256` in `[router.local] release_repo`; an agent model
  nobody publishes is one line, skipped, never an error. `from_plan` for
  `--from`: `--model`'s (a published one with its sha), else the
  published model whose `asset` the first file is named
  (`llama3.2-3b-v4.tar.gz` -> v4's dir and sha), else `[router.local]`'s.
  `fetch_llm(cfg, force, model, from, download)` runs each plan through
  `fetch_plan` (a failure does not stop the next; all are reported, exit
  1); `download: &mut Download` is the network in `run`
  (`download_to`) and a closure in the tests. The 404 hint is per plan
  (its tag and asset).
  `[router.local]` defaults to the published `llama3.2-3b-v3` (`models-v3`,
  one tarball, its sha; the repo is private); while it is not installed an
  installed `llama3.2-3b-v2` (`kludge_config::LOCAL_PREVIOUS`) answers, and
  the status line ends `(llama3.2-3b-v3 not installed: kludge fetch-models
  --llm)`. A download that fails with
  404 / 401 / 403 (`DownloadFailed { status }`) adds
  `private_release_hint(status, repo, tag, assets)`: `the release may be
  private: download <asset> yourself (gh release download <tag> -R <repo>
  -p '<asset>', or the release page) and run kludge fetch-models --llm
  --from <asset>` - no token, no `gh` spawned. `FLAGS` feeds
  `completions.rs`. Tests:
  `fetch_models::tests::{fetch_llm_joins_parts_and_checks_the_sha,
  a_part_sha_mismatch_is_refused,
  fetch_llm_from_a_local_tarball_installs_and_keeps_the_source,
  from_with_a_wrong_sha_installs_nothing, from_parts_in_order,
  the_args_parse, a_404_names_the_private_release_route,
  from_a_published_v4_tarball_installs_into_its_own_dir,
  an_agent_model_that_is_published_is_fetched_too,
  an_unknown_agent_model_is_skipped_with_a_line}` (local files in
  temp dirs: the config's `model_dir` set, never `~/.kludge`; a fake
  downloader, never the network),
  `completions::tests::fetch_models_completes_its_flags` (`--model`
  offers the published names).
- **`kludge slm`** (`slm_cmd.rs` + `slm_cmd/{dataset,eval,bench,recall,tests}.rs`),
  the `cli_out` contract (`VERBS`, `usage_of`, `parse_verb` pure, `SlmEnv
  { config, dir, rt, ctx, stamp }`, `exec(env, cmd, json, Io { input,
  display }) -> Out`; usage 2, failure 1). The slm dir is `$KLUDGE_SLM_DIR`
  or `~/.kludge/slm`.
  - `dataset (--repo <root>... | --all) [--since] [--author] [--holdout 30]
    [--max-chars 12000] [--seed 7]`: per commit `git diff <c>^ <c> --stat`
    and the diff with `SECRET_PATHSPECS` (`.env*`, `*.pem`, `*.key`,
    `id_rsa*`, `*.p12`) excluded from both, through the tab's
    `commit_user_prompt` at the **local** budget; the target is the
    message without `Co-Authored-By:` / `Signed-off-by:` / `Change-Id:`.
    Skipped and counted: merge, root commit, another author (`git config
    user.email`), `wip` / `fixup!` / `squash!` / `Merge` subjects, under 10
    characters, only secret paths, over `max_change_lines`, prompt over
    `--max-chars` (never re-truncated). The newest `--holdout` kept commits
    -> `eval.jsonl` (with `commit` and `repo`), the rest 90/10 by a seeded
    sha256 into `train` / `valid`; `manifest.json` (counts, skips by
    reason, holdout hashes, prompt p50 / p95, the system prompt's sha256).
    `<slm dir>/data/<UTC stamp>/` 0700, files 0600. `--all` walks `[git]
    repos` (`configured_repos`, four levels).
  - `eval --set commits|chat|tests --agent <name>... [--repo <root>]
    [--data <dir>] [--n 30] [--no-rate] [--seed 7]`: items are a repo's
    newest `--n` single-parent commits (any author) or a dataset's
    `eval.jsonl` (default: the newest dataset); every agent drafts every
    item through `draft_prompt::draft_once` with `COMMIT_SYSTEM_PROMPT`
    (a `local` agent the local-budget prompt, others the tab's); the
    display (`Io::display`, stderr) shows the stat, the reference and the
    drafts as `A` / `B` / `C` in a seeded order per item - never an agent
    name - and reads `1`..`3` per label from `Io::input` (end of input stops
    rating; `--no-rate` drafts only). `<slm dir>/evals/<stamp>.json`
    (0600): per item the drafts with latency, the label map, ratings; the
    summary per agent (rated, mean, share of 3s, of 2s + 3s, p50 latency)
    and per size bucket (1-50, 51-150, 151-300, over 300).
  - `eval --set chat | tests [--items <file>]` (6.3, `eval_chat.rs`): the
    chat's own turn, headless - an `AgentManager` with the help the pane
    installs (`set_help_text(HELP_REFERENCE)`: the prompt of a session
    with every tab built; `set_help_compact(compact_system_prompt())`),
    a `retrieved` help agent's excerpts from `HelpIndex` over the shipped
    corpus (`sets::cli_index`, embedded in this process with
    `SlmEnv::embedder` = `[router.embeddings]`'s client), one fresh
    session per item (`mgr.reset`), the reply collected by `sets::ask`.
    Chat items show the question, reference answer and source; tests
    items are sent as the selection (`selection | <name>.py:1-n`) with
    `sets::TESTS_PROMPT`, and Python ones run `pytest` on the function +
    the generated tests (imports of it dropped, `pytest_file`) in a temp
    dir when `SlmEnv::pytest` found one on `PATH` (60 s cap), else `not
    run`. Same labels / ratings / file as commits; the summary adds
    `first_p50_ms` and, for chat, per kind (`kludge` / `absent`). An agent
    without the `help` role is counted on the display (never named) and
    listed in the file.
  - `dataset --set chat [--n 800] [--guides <file>] [--seed 7]` (6.3,
    `dataset_chat.rs`; `--n` counts every item: the file items - guides,
    tools train, absent train - come first and the key items fill what is
    left; `DEFAULT_N` 800 since 400 left none once the files held 522, and
    an `--n` the files fill while the reference has key items prints
    `NO_ROOM_FOR_KEYS` - `slm dataset: --n <n> leaves no room for key
    items (the files hold <count>); raise --n` - with `keys: 0` in the
    manifest; test `an_n_under_the_file_items_warns_and_writes_no_keys`): `<slm dir>/data/<stamp>-chat/{train,valid}.jsonl`
    (90 / 10 by a seeded hash) + `manifest.json`; system =
    `compact_system_prompt()`, user = `local::user_message(None,
    [excerpts], q)` through `dataset_chat::messages` - the live turn's
    functions, no copy. Items: the guide / absent lines of
    `chat-train-guides.jsonl` (a near-duplicate of a `chat-eval` question
    - token Jaccard >= 0.8 - is refused naming both), then key items
    generated from the key tables (`help_corpus::binding`: "How do I
    <description> in <place>?" or "What does `<key>` do in <place>?",
    answer "In <place>, press `<key>`: <description>."; a binding whose key
    or description holds a backtick is skipped) up to `--n`, a
    near-duplicate key question skipped and counted. Every line's
    excerpts are first retrieval's (`dataset_index`: the shipped corpus,
    the live tunables, `SlmEnv::embedder`; the same `HelpIndex::excerpts`
    `HelpSlot::excerpts` calls) over a question index without the
    training items' own questions - hidden `--questions queries`
    (default; `Questions::params`: `guide_questions` off,
    `help-queries.jsonl` kept, as `slm recall --questions queries`) - since
    the live index lets every train-guide question find itself (9 misses
    in 360); `--questions all` is the live index (`sets::cli_index`) and
    the old lines. The live server's index is unchanged. A miss is the
    answer's (`answer_missed`): an answer naming backticked keys misses
    when one is not in the packed excerpts or the fixed prompt as a whole
    key (`recall::keys_reach` / `has_key` - `slm recall`'s `keys`, shared,
    not forked), whatever section carries it (all there with the section
    left out: `Excerpts::KeysElsewhere`, its own answer over the real
    excerpts); one naming none falls back to the section. The manifest
    has both `section_misses` and `answer_misses` (the ones acted on);
    the summary names the answer misses. An injection prefers the
    source part, not packed yet, holding the keys the excerpts lack. v3
    (help-accuracy design 6): of the answerable items (keys, guides)
    whose answer misses, `round(--keep-miss x answerable)` (hidden, 0..=1,
    `KEEP_MISS` 0.10; capped by the misses; `kept_misses` picks them by a
    seeded hash) keep the miss - the real excerpts, answer `NOT_COVERED`
    (`Excerpts::KeptMissing`) - and the rest get the source part that
    ranks best injected (`PackAdjust::include`, `Excerpts::Injected`); `0`
    injects every miss, `1` keeps every one. 6.3's deliberate exclusion
    (one in ten built without a source retrieval found) is gone for
    answerable items; absent items keep 6.3's path whole (`absent_example`:
    that exclusion, `PackAdjust::exclude`, and the injection). The
    summary line (`summary_line`, first line of the text, `summary` in the
    JSON / manifest) and the manifest give `answerable`, `retrieved`
    (`in_prompt` included), `injected`, `kept_missing`, `keys_elsewhere`,
    `answer_misses`, `section_misses`,
    `absent` (+ `absent_excerpts`), `embedder` (`SlmEnv::embedder_label`,
    as `slm recall` prints it), `retrieval` (params, `questions`,
    `live_tunables`, `live_index`,
    corpus sha) and `missed` (each injected / kept question). Tests:
    `the_chat_dataset_holds_out_the_eval`,
    `keep_miss_keeps_a_share_of_the_misses_and_leaves_absent_items_alone`,
    `the_chat_dataset_files_are_private_and_split`,
    `the_dataset_index_leaves_the_training_questions_out`,
    `a_key_carried_by_a_neighbour_is_not_a_miss`,
    `a_binding_with_backticks_in_its_description_gives_no_key_item`.
  - **v4 (`docs/plans/local-model-v4.md`, pass 1).**
    - `score.rs`: `score_help(answer, gold, source_text, fixed_prompt,
      absent) -> Label` (`correct` / `wrong_key` / `invented` /
      `refused`; `score_help_with(.., required, ..)` takes the item's
      `required` keys - `ChatItem::required`, `"required": [...]` in the
      set, each checked a whole key of the gold by `sets::required`, none
      on an absent item - and requires only those, the gold's other keys
      still grounded; `None`: every gold key): keys are backticked spans after `norm` (the leader as
      `space`, named keys lower case, `Return` = `enter`, `Ctrl+R` = `C-r` =
      `ctrl+r`, `S-Tab` = `shift+tab`; a letter keeps its case), `s/u`
      alternatives either key; grounded = a whole key (`has_key`) of the
      source text, the fixed prompt or the gold answer's own keys; an
      absent item is correct only as the refusal. `eval --set chat | tools
      | absent` (`TOOLS_EVAL` / `ABSENT_EVAL` shipped; `--items` another)
      labels every draft (`label` in the JSON, `summary.<agent>.labels`
      per kind and `all`, `label_table` first in the text);
      `eval_chat::source_text` is the section's parts with their headings.
    - `dataset --set chat`: `refuse_answerable` (`--refuse-answerable`, or
      a `--keep-miss` given; default off: keep-miss 0), `--absent-train`
      (`absent_items`: the refusal, the real excerpts, `kind
      absent_train`), the tools (`[[chat.help_docs]]` of the run's config:
      `dataset_index_with`, `compact_system_prompt_for`, `TOOLS_TRAIN` /
      `--tools-train`, `tools_items` - a tool not configured skipped and
      counted), ids (`Raw::id`: the file's, else `derived_id("k"|"g", q)`),
      `--emit-prompts` (`prompt_line`), `--gold` (`parse_gold`, `finish`:
      `keys_grounded` against the line's excerpts + fixed prompt, else
      refused and logged; then every line not `correct` under
      `score_help(target, "", excerpts, system, is_refusal)` dropped -
      `dropped_by_score`). `build_with(&Opts)`; `build(...)` is the
      kludge-only test wrapper. Every file item is refused near any eval
      question (`sets::all_eval_questions`: chat, tools, absent).
    - `dataset_pr.rs` (`--set pr`): `release_ranges` (`release_pairs` of
      `version_tags`; target `changelog_section` at the tag, masked),
      `commit_ranges` (`cut_ranges`: `--ranges` (400) seeded windows of
      1-15 first-parent commits a repo, the lengths weighted to 1-3 by
      `LEN_WEIGHTS`; built in that order, a repeated commit set `dup`, a
      docs / CHANGELOG / lockfile-only one `docs_only` (`is_docs_path`),
      until the repo's small + mid ranges give `--max-items` (150) items,
      two a range; the manifest's `per_repo` / `commit_candidates` count
      each), `items_of` (both kinds
      through `draft_prompt::{pr_gather, pr_description_prompt,
      pr_comment_user_prompt}`, masked; `change_size` / `size_bucket`),
      `choose_eval` (per bucket the newest, round-robin by repo, no shared
      commit; `--eval-ranges` pins them), train minus overlapping ranges,
      large -> `large.jsonl`; catches (small and mid ranges only): `fixes`
      (subjects with `fix`, the blamed writers of every old-side hunk
      outside docs / secret files, `old_hunks` / `hunk_function` /
      `blame_commits`) -> `find_catches` (after the head, within the
      longer `CatchWindow` half: `--catch-releases` (3) tags or
      `--catch-commits` (40) first-parent commits; the summary counts eval
      and train reviews with one); `--emit-prompts` / `--gold`
      (refused when `pr_grounded`). Files: `train`, `valid`, `eval`
      (range, bucket, catches, reference), `eval-ranges`, `large`,
      `manifest`.
    - `eval_pr.rs` (`eval --set pr`): items from `--data` / the newest
      `*-pr` dataset's `eval.jsonl` or `--items <ranges>`, rebuilt by
      `items_of`; agents through `draft_once`, `reference` from `--gold`;
      per agent and bucket `grounding` (share with no `pr_grounded`
      reference, the references counted) and catches
      (`review_catches`: the file and a subject word or the function).
    - Tests: `slm_cmd::tests_v4` (fixture repos with tags and a fix, the
      fixture tool `ply`, echo agents; `every_shipped_eval_items_gold_scores_correct`
      over all 120 shipped help eval items).
  - The sets (`sets.rs`): `docs/slm/{chat-eval,tests-eval,chat-train-
    guides}.jsonl` read in with `include_str!`; formats and the source
    forms in its module docs; every line checked (kinds, unique ids,
    sources resolving against the full shipped corpus, a guide answer's
    backticked keys present in its source section), errors naming the
    line. `parse_queries` checks the question index
    (`docs/slm/help-queries.jsonl`, in the binary as
    `help_corpus::HELP_QUERIES`): sources resolve, a non-empty `q` list,
    no question near an eval one (token Jaccard >= 0.8, naming both).
  - `recall [--set dev|eval] [--budget 700] [--seed 7]` (help-accuracy,
    `recall.rs`): the help index as the server builds it (no live tab
    help, no tools), its vectors from `SlmEnv::embedder`, and for every
    sourced item: a hit when any part of its source section is packed at
    the budget (a section in the fixed prompt counts), the best rank in
    the fused order (MRR@20), no excerpt at all (`empty`), and `keys`:
    every backticked key of its reference answer is in the packed text or
    the fixed prompt as a whole key (`recall::has_key`: `s` is not in
    "stage") - another section may carry it, one small part of the right
    one may not; the misses with what came instead. `eval` = `chat-eval.jsonl`'s kludge items (held
    out: reported, never tuned on); `dev` = the train guides' sourced
    lines plus `--keys` (200) key items generated as `dataset --set chat`
    does (seeded, near-eval ones skipped), with `dev-guides` (the guide
    lines alone) as its own row; no `--set`: both. Hidden tuning flags,
    comma lists (every combination a row; one `Memo` embedder, so a sweep
    re-embeds only new chunk texts): `--vec-weight`, `--chunk-words`,
    `--max-bindings`, `--max-excerpts`, `--max-per-section`,
    `--section-tokens`, `--floor`,
    `--questions all|queries|guides|none` (dev's guide items are their
    own questions in `all`: tune dev on `queries`), `--attach all|best`,
    `--budget 700,1000`, `--skip <id,...>` (an `eval-skip` row without
    those items), `--lexical`. Validates the question index first
    (`parse_queries`). Text: one row per set and setting, then the misses
    when one setting ran; JSON: `{sets, skipped, embedder, lexical_only,
    question_index, runs: [{set, params, budget, chunks, items, hits,
    recall, mrr20, empty, semantic, keys_items, keys_hits, misses,
    hit_ids}]}`.
  - `bench --model <gguf> [--commits <repo>] [--n 20] [--runs 3]
    [--compute both|auto|metal|cpu] [--budgets 800,400,200]` (feature
    `bundled-llm`; `aalpaca_lite::Model` directly): load first / reload,
    prompt reading on the commit prompt nearest 3,000 tokens (cache emptied
    per run), per budget the newest `--n` commits within the local limit -
    time to first text and whole draft p50 / p95 of per-commit medians,
    generation tok/s, replies with `<think>` tags - a chat-sized prompt as
    the chat bar's stand-in, resident bytes, and this process's RSS
    (`sysinfo`) before any load, after `configure_local`, loaded and after
    the drop; per path.
  - Tests (`slm_cmd::tests`, temp repos with fixed authors and dates):
    `dataset_keeps_own_commits_and_skips_the_rest`,
    `dataset_strips_trailers_and_secret_paths`,
    `dataset_skips_oversized_prompts_without_retruncating`,
    `holdout_is_the_newest_and_disjoint_from_training`,
    `split_is_deterministic`,
    `every_line_is_a_three_message_chat_with_the_kludge_system_prompt`,
    `dataset_files_are_private`, `the_verbs_parse_and_a_usage_error_exits_2`,
    `eval_labels_are_blind_and_ratings_tally` and
    `eval_commits_from_any_repo_takes_the_newest_n` (two `local` agents on
    two tiny fixture GGUFs: milliseconds, no network),
    `the_shipped_slm_sets_parse` (the three `docs/slm/*.jsonl`, the
    binary's copy = the file), `a_bad_set_line_is_refused_with_its_line`,
    `eval_chat_and_tests_run_headless` (two tiny-fixture local agents with
    `help`: every turn is the overflow notice, labels blind),
    `the_chat_dataset_holds_out_the_eval`,
    `the_chat_dataset_files_are_private_and_split`, the ignored
    `measure_local_chat` (`KLUDGE_SLM_MODEL`), `utc_stamps_and_percentiles`,
    `recall_counts_hits_misses_and_empties` (a fixture corpus: the exact
    recall / MRR / empty counts, the JSON shape),
    `the_queries_set_parses_and_never_near_duplicates_the_eval`; the contract row
    `cli_out::tests::every_slm_verb_prints_json_and_a_usage_error_exits_2`;
    `completions::tests::slm_completes_verbs_and_agent_names` (`--agent`
    from the stored config's `[[agents]]`, `Names::agent_names`).

## The chat's help corpus (`help_corpus.rs`, 6.3)

`docs/plans/local-chat.md`. A `help`-role agent whose `help_mode()` is
`Retrieved` (`kind = "local"`'s default) answers from a short fixed system
prompt plus excerpts retrieved per turn, instead of the whole key
reference (`full`, every other kind, byte-identical to 6.2 - golden
`kludge-agents` `prompt_tests::copilot_prompt_is_unchanged`).

- **The shipped reference** `docs/guides/keys.md` = `keys_md` (a
  generated head, then `keys_body`: `## Global` - the global sections,
  the leader trees from `GLOBAL_LEADER_TREE` / `TAB_LEADER_TREE` /
  `TAB_GROUP_EXTRA`, the search modal, the popups - and one `## <tab>`
  per tab, named by `TabSlot::help_title` (`Files` for the explorer), in
  the default order, holding the tab's `help_sections()`) over every tab
  of the default build in a test `App`
  (`app::help_reference_tests::keys_md_is_current`, gated to the
  default features; `KLUDGE_BLESS=1 cargo test -p kludge-core --bin kludge
  keys_md_is_current` rewrites it, and a tab whose keys change must
  bless it). The `##` headings are stable anchors guides link to
  (`keys.md#files`); `reference_sections` reads `## Global` as `Global
  keys` and `## Git` as `Git tab`, so chunk headings and `ref:` sources
  keep their 6.3 shape. The `help = "full"` agent's prompt is
  `build_help_text` = `full_prompt_head` (what kludge is, naming the
  slots' tabs - no tab list in the file) + `keys_body` over the live
  help; `shipped_help_text` is the same from the shipped file (`slm
  eval`). `HELP_REFERENCE` / `GUIDES` (`docs/guides/*.md` but keys.md)
  are `include_str!`. `guide_scan` fails on a `Key` / `Keys` table in
  any guide but keys.md (`KEY_TABLE_ALLOW` is empty and stays so; a
  stale entry fails).
- **Corpus** (`corpus_chunks(live)`): the reference's `### sections`
  (`MAX_BINDINGS` 6 bindings a chunk - 6.3: 25 -, headed `<tab> tab >
  <section>`, source `ref:...`;
  `Global keys > Global` marked `in_system`: retrieved, never packed),
  a tab the live `Services::tab_help` has replaced by its live sections,
  tabs not in the build dropped (`tab_in_build`; the slim build has no
  HTTP / Cloud / Notes / Settings / DB chunk, guides included), then the
  guides by heading (fences respected), split at ~`CHUNK_WORDS` 80 words
  (6.3: 180), headed `<title> > <heading path>`, source
  `docs/guides/x.md#<last heading>`. `resolve_source` maps a set's
  source to every part of its section. The tunables are the defaults of
  one `RetrievalParams` (`vec_weight` 0.3, `chunk_words` 80,
  `max_bindings` 6, `max_excerpts` 12, `max_per_section` 2,
  `section_tokens` 0, `floor` 0, the question index on,
  `questions_all_parts`, `question_weight` 0.25), chosen with `slm
  recall` on dev
  (docs/plans/help-accuracy.md design 4) by `keys` (the answers whose
  keys all reach the model) with `recall` close to its best: the
  recall-best setting (50 words, one part a section) found 2-3 points
  more sections and 9-10 points fewer answers' keys. `corpus_chunks_with` /
  `HelpIndex::with_params` take another for the sweep.
- **The question index** (help-accuracy design 3): `HELP_QUERIES`
  (`docs/slm/help-queries.jsonl`, `{"source", "q": [...]}`, users' words,
  ~3 a section) and the sourced `guide` questions of `TRAIN_GUIDES`
  (`chat-train-guides.jsonl`, now `include_str!`'d here; `sets` re-exports
  it), `question_lines` -> `attach_questions`: each question onto every
  part of its section (`Chunk::questions`; a source this build lacks is
  skipped). Retrieval text only, never packed: a second BM25 over each
  chunk's questions (`question_text`, `HelpIndex::qbm25`) adds
  `question_weight` times its score to the text's (one field, as first
  built, let a short part sharing its section's questions outscore the
  part holding the answer), and each question is embedded once
  (`HelpIndex::embed_texts` = the chunks, then each question text once;
  the KHV1 blob holds both) - a chunk's cosine is its text's or its best
  question's, whichever is higher. `corpus_sha` covers the questions
  (`CORPUS_VERSION` `help-corpus-2`), so the cached vectors rebuild by
  themselves. Never the eval's: `sets::parse_queries` refuses a question
  near an eval one (token Jaccard >= 0.8), naming both.
- **`HelpIndex`**: BM25 (`k1` 1.2, `b` 0.75; headings counted twice;
  backticked spans kept whole as tokens; light stemming; a small synonym
  table at half weight: switch -> picker, end -> quit ...), the vectors
  (`OnceLock`), `rank_for(query, vec, with_context)` = a weighted score
  fusion (`vec_weight` 0.3: BM25 over its best, cosine min-max over the
  corpus), `pack` = the best chunks whole up to the budget (intro
  counted, at most `max_excerpts` 12, two parts a section, a section's
  parts together in their order; `section_tokens` > 0 grows a packed
  part into its neighbours). **No floor**
  (help-accuracy design 2; 6.3's relevance floor judged "go to
  definition" generic and 8 of 34 eval questions got no excerpt): a turn
  routed to a help agent is a help question, and `Ranked::skip` drops
  the excerpts only when the turn carries a selection / file / tab
  context (`with_context`) and every query word is general programming
  vocabulary (`GENERIC`: write / test / function / code ...), or the
  query has no word at all. `RetrievalParams::floor` keeps 6.3's rule as
  a tunable (`slm recall --floor 0.3`). Label `kludge reference (N
  excerpts, ~T tokens[, lexical only])`.
- **`HelpSlot`** (one per server: `ChatPane::help` = `Services::help`):
  nothing at start; `index()` builds BM25 on the calling worker (a corpus
  whose sha is unchanged keeps the old index), loads the vectors from KV
  `chat/help_vectors` key `<corpus sha256>:<EmbeddingClient::model_id>`
  (`KHV1` blob), else embeds on a `kludge-help-index` thread (chunks the
  previous corpus had keep their vectors), writes the blob, keeps only
  this corpus's and the shipped one's. A turn meanwhile is lexical only.
  `note_tab_help` hands it the live tab help (`set_live`).
- **The fixed prompt** `compact_system_prompt()` = `LOCAL_HELP_PROMPT` +
  this build's tabs (one line each) + the `Global` keys, ~1,000
  estimated tokens (test: at most 1,800); `ChatPane::new` installs it
  (`AgentManager::set_help_compact`).
- **Chat** (`chat.rs`): `prepare_turn` (the `kludge-chat-prepare` worker)
  builds `PreparedTurn::help` for retrieved targets - reusing the
  embeddings router's vector of the same text (`EmbeddingsRouter::
  prompt_vector`, same `model_id`) - and `local_rag` (code RAG at
  `[router.local] chat_rag_tokens`; `wants_rag` no longer covers local
  agents). Rules-routed turns go to the worker when a target retrieves.
  `PrepareJob::with_context` = the turn's tab context has an attachment
  or the view queued one.
  `dispatch_prompt` -> `agent_attachments` per agent; a local agent whose
  `local::user_message` estimate passes `max_prompt_tokens` goes to
  `send_to_fallback` with `local: N-token context > M - via <fallback>
  (send just the function: ...)`. **The sources line** (help-accuracy
  design 5): `HelpSlot::excerpts` returns the packed chunks with the
  index; `help_corpus::sources_line` names their sections best first,
  each once, at most `MAX_SOURCES` 3 (`sources: Git tab > Review view
  (docs/guides/git.md), Git tab - Preview pane (key reference)`, ASCII:
  any other character as `-`), carried as `PreparedTurn::help_sources` /
  `InFlightTurn::help_sources` (a fallback keeps it) and pushed as one
  `Entry::System` line after the agent's `Done` when that agent
  `wants_help_excerpts` - a full-help agent (Copilot) gets none. A `local` agent's `AgentEvent::Error`
  goes through `timeout_fallback` once (`fallback_attempted`); other
  kinds unchanged. `InFlightTurn` keeps `help` / `local_rag` for the
  fallback.
- **Other tools' docs** (`[[chat.help_docs]]`, `docs/plans/help-other-
  tools.md`): `ChatPane::new` / `sync_config` hand the list to the slot
  (`HelpSlot::set_help_docs`, a swap, no I/O) and install
  `compact_system_prompt_for(docs)` (no tools: `compact_system_prompt()`
  byte for byte - golden `src/golden/compact_system_prompt_6_3.txt`; with
  tools, a paragraph naming them after `LOCAL_HELP_PROMPT`'s first, cached
  per list). `HelpSlot::index` - the prepare worker, never the chat lock
  or the session thread - reads them through `DocsReader`: each entry a
  file or a directory's `*.md` (one level, sorted; `CHANGELOG*`,
  `CLAUDE.md`, dot-files skipped), stat'd every turn and re-read only
  when (size, mtime) moved; a file no longer listed leaves the cache;
  over `MAX_DOC_BYTES` (256 KB) skipped, past `MAX_TOOL_BYTES` (1 MB a
  tool) skipped, both counted; a new / changed problem is one server-log
  line. `tool_doc_chunks` chunks them as the guides (`markdown_sections`
  + `split_words`), headed `<tool> > <doc title> > <heading path>`,
  sourced `<tool>:<path under the tool's docs root>#<heading>` (the root:
  the deepest directory holding every entry - a `.md` entry's parent, any
  other entry itself - from the config, not the disk, so a missing file
  moves no other source), `Chunk::tool` set; they
  follow kludge's corpus, the corpus key = the live key + the files'
  signatures, so only new chunks embed. The excerpt intro names the tools
  (`excerpt_intro`). `kludge server status`: `help docs: plyterm 4 files,
  ermine 3 files (1 missing)` / `help docs: not read yet`
  (`HelpSlot::docs_status`, the last read's counts; `server::help_status`
  after the llm line). The `slm` verbs read the run's config's tools
  (`sets::tools_corpus`, `cli_index_with`; `eval --set chat --items` takes
  a tool's name as `kind`, `parse_chat_eval_in`); `slm dataset` stays
  kludge-only. Tests: `help_corpus::tests::{tool_chunks_carry_the_tool_name,
  retrieval_prefers_the_named_tool, an_edited_doc_is_in_the_next_turn,
  the_system_prompt_names_the_tools_and_is_6_3_without_them,
  a_missing_doc_is_counted_not_fatal}`,
  `app_local_chat_tests::help_docs_reach_the_turn_off_the_lock` (reads
  gated: `HelpSlot::gate_reads`, `read_count`, `read_threads`),
  `server::tests::status_names_the_help_docs`,
  `slm_cmd::tests::a_tools_set_resolves_against_the_configured_tools`,
  `the_shipped_slm_sets_parse` (`docs/slm/tools-eval.jsonl` by shape only,
  skipped when absent).
- Tests: `help_corpus::tests` (`retrieval_finds_the_key`,
  `packing_respects_the_budget`, `slim_corpus_drops_tabs_not_built`,
  `the_system_prompt_is_fixed_across_turns`,
  `help_index_builds_lazily_and_caches_vectors`,
  `a_turn_mid_build_is_lexical_only`, the chunking and live-section
  tests, and help-accuracy's `a_help_question_always_gets_excerpts`,
  `questions_lift_their_section` (a `fixture_chunks` corpus),
  `the_corpus_hash_moves_with_the_queries`,
  `the_sources_line_names_sections_once`; the `Counting` / gated
  embedder) and `app_local_chat_tests` (a retrieved echo agent: built on
  first use, off the lock, one fixed prompt; the oversize reason; a local
  error falling back once; the dataset line = the live prompt;
  `a_local_help_answer_ends_with_its_sources`). The echo agent takes
  `env.KLUDGE_ECHO_DELAY_MS` (tests: 0).

## The Valkey reader (`valkey_reader.rs`, feature `tab-cloud`)

`CloudValkeyReader { hub: Arc<CloudHub>, kv, rt, ctx, profile }`
implements `kludge_tab_api::ValkeyReader` for the HTTP tab's providers
list (`tab_slots` hands it over with `HttpTab::with_valkey`; the slim
build passes none). Each call resolves `conn` on a blocking task over
the session's profile (`set_profile`, the HTTP tab's app profile, backed
by `shared`): a `redis[s]://` URL through `ValkeyConn::from_url(..,
Manual)`; else `resolve_conn` - a stored `cloud/valkey` connection or
`profile` (`connections::resolve`), else an `[aws]` cache of the profile
(`elasticache::merge`, `aws:<name>` or the bare name,
`check::aws_env`). An IAM target gets the profile's credentials from the
hub's `CredCache` (`auth::source_in(env, ctx.cwd())`). The commands run
on `hub.backends().kv` (the pool in the server; a `MockKv` in tests) on
the shared runtime: `SCAN` pages of 1000 until done or 10 000 keys,
`GET` / `HGET` (lossy UTF-8), `TYPE`. Errors are `valkey <conn>: <why>`,
a URL's password masked. `profile` with neither `VALKEY_URL` nor
`VALKEY_HOST` in the profile is refused before anything connects: `the
profile sets no VALKEY_URL / VALKEY_HOST; its [aws] caches are: <names>
- name one of those in [http.providers] valkey` (the `merge(own,
shared)` ids without `aws:`; `none - add one to ELASTICACHE_CACHES or a
[manual] connection in the Cloud tab` when empty); an unknown alias ends
`; the connections are: <stored aliases>, <cache names>`.
`valkey_access(hub, kv, profile, conn, cwd)` is that resolution on its
own (the reader's `run` and `kl cloud valkey keys / get` both call it);
`profile_env(kv, name)` is a profile's `CloudEnv` backed by `shared`
(`None` for no such profile); `default_conn` is the CLI's default
(`[http.providers] valkey`, else `profile`). Tests:
`valkey_reader::tests::an_alias_or_a_url_resolves_and_an_unknown_alias_is_named`,
`the_profile_alias_without_keys_names_the_aws_caches`.

## App tests run on a sandboxed session

Every App test builds its session from `test_support::sandboxed_ctx`
(`SessionCtx::with_base_env`): `PATH` is `$TMPDIR/kludge-test-sandbox/bin`
with links to a whitelist of harmless tools (git, sh, python3, rg,
coreutils...) and no `open` / `xdg-open` / editor / `osascript`;
`EDITOR`, `VISUAL` and `SHELL` are a no-op script; the profile's own
env keys win, so a test that needs a program puts a fake one on the
profile's `PATH` (the markdown tests' `fake_bin`). Why: a key sweep in
Oct 2026 pressed the Files tab's `o` on test files and the real `open`
put twelve TextEdit windows on the owner's monitor. Every spawn site
for a user-facing command applies `ctx.child_env()` (the Files `o` did
not); the test `the_sweep_cannot_reach_the_real_os_opener` proves the
sandbox holds. Spawns that still read the process `PATH` on purpose:
LSP / ACP servers (shared), `rg` in the search, `git` in the update
check, kludge-dap's `which` / `xcrun` / `npm`.

## The store's key, file modes, the socket's peer (7.0)

`main` starts with `store_key::install` (no process umask: every child - the inline shell, git, `!sh` - would inherit it and write 0600 files into the user's repos; kludge's own files get explicit modes) (the
storage crate's `platform_provider` - the Keychain, a debug build's
`KLUDGE_TEST_DB_KEY` first -, `server::older_server_version` as the
migration's older-server check, and a fatal hook that prints a pinned
refusal line and exits 1; `__complete` gets no fatal hook, it stays
silent) and `paths::tighten_data_dir(deep)` (7.1.1: for the default
`~/.kludge` every entry - directories `0700`, regular files `0600` with
an owner execute bit kept (`paths::owner_only`: `0755` -> `0700`), only
entries the euid owns (a foreign dir is skipped with its subtree),
symlinks never followed (only `~/.kludge` itself, when it is one), an
owner-only entry not written; `deep` - the daemon and `--standalone` -
walks to the bottom, every other start the top level only (~14 ms over
5,000 files, `measure_tighten_walk`); with `KLUDGE_DB_PATH` set only that
directory and the store's files - `paths::tighten`, tests
`paths::tests`). Then `kludge_lsp::set_stderr_log(~/.kludge/dap.log)`:
only `main` installs it, so a test binary's language servers write no
file (guard `kludge-lsp` `stderr_log_tests`). `legacy_store::
leftover_lines` names an older kludge's plaintext leftovers by name only
(a sled `db/` with `conf`, `config.toml.bak.*`, `config.default.*.toml`,
`imported/`; `LEGACY_LEFTOVER_LINE`, pinned by
`the_leftover_line_is_pinned`): printed by `kludge db list` and logged by
`serve` at start, never opened or deleted. `paths::store_data_dir()`
(8.8.0; was `store_home`) is `None` under `KLUDGE_DB_PATH` (and in
tests), so the legacy config import and `data_move`'s path rewrite never
read the real data dir then; `server_running()` / `server_meta()`
read `paths::runtime_dir_path()` and create nothing. Test binaries never
call `store_key::install`, so they keep the fixed test key; the guard
`store_key::tests::only_main_installs_the_keychain_and_spawned_binaries_get_the_test_key`
fails on a provider installed elsewhere or a file that runs a kludge
binary without `TEST_KEY_ENV`. `client::ensure_server_running` resolves
the key (and encrypts a plaintext store) before it spawns a daemon, so
a refusal is a line in the terminal, not a dead daemon in the log.
`serve` sets `SERVING` before it binds (its own socket is never "an
older server") and closes every connection whose `peer_uid`
(`getpeereid` / `SO_PEERCRED`) is not its euid (`peer_allowed`, pure;
test `server::tests::a_peer_of_another_uid_is_refused`), logging the uid
only. `kludge db list` ends with `SqliteStore::encryption_line`.

`db_transfer.rs` is `kludge db export <file> [--json]` / `kludge db
import <file> [--replace] [--json]` (routed from `db_cmd::run`; usage in
`db_cmd::VERBS`, so completions list them): `parse` (pure) -> `Env { db,
provider, server_running, stamp, older_server }` -> `exec(env, cmd,
&mut dyn PassInput) -> Out` over `kludge_storage::transfer`. The
passphrase (`read_passphrase`): a terminal stdin is prompted on
`/dev/tty` with echo off (`tty::prompt`: termios restored on every path,
SIGINT / SIGTERM / SIGHUP / SIGQUIT included), twice for export; a piped
stdin is one line read byte by byte from fd 0 (no std buffer keeps a
copy), one newline dropped; under 12 characters is exit 2. `import`
refuses while a server answers before it reads anything. Tests:
`db_transfer_tests.rs` (scripted input, a fake provider per "Mac":
export -> import across two, a mismatch / short passphrase, a wrong one
byte-identical, data without `--replace`, `--replace`'s backup under the
old key, a running server, `a_fresh_store_after_a_server_start_counts_as_empty`
over `server::startup_services_on`, the passphrase in no output).

## 7.1: recovery verbs, the key handoff, logs, stdin queries

**`db_recovery.rs`** - `kludge db seal [--check] [--json]`, `db recover
[--json]`, `db unlock [--json]` (routed from `db_cmd::run`, usage in
`db_cmd::VERBS` - completions list them): `parse` (pure) -> `Env { db,
provider, server_running, recipient, key, older_server }` -> `exec(env,
cmd, &mut dyn PassInput) -> Out` over `kludge_storage::recovery`.
`seal` writes the blob now (`resolve_key_unsealed`, then `recovery::seal`)
and prints the `recovery:` line, `--check` reads files only (exit 0);
`db list` ends with `list_line`. `recover` refuses while a server
answers and before a missing blob is asked for a secret; the secret is
read through `db_transfer`'s `TermInput` (`/dev/tty` echo off with
termios restored, else one fd-0 line). `unlock` sets
`key::set_interaction(true)` (in `run`) and runs the opener path:
missing store a no-op, plaintext migrated, the key proved. Tests:
`db_recovery_tests.rs` (a scratch age pair via the `age` dev-dependency,
a fake provider per Mac, a `Locked` provider for `KEY_NEEDS_PROMPT`; an
export leaves the blob behind).

`db_recovery.rs` also has `db unlock --dry-run | --no-migrate |
--keep-rollback | --drop-rollback` (`UnlockMode`, one at a time) and
`db backup --tag <t> [--keep 2]` over `kludge_storage::upgrade` - the
steps `scripts/install.sh`'s safe upgrade runs (stage, dry run, the
prompt, backup, sessions, stop, `--keep-rollback`, install, start,
post-check, `--drop-rollback`; a failure in 7-10 puts the plaintext and
the old binary back). Only `Open` / `NoMigrate` / `KeepRollback` allow
the Keychain prompt. Tests: `the_upgrade_verbs_parse`,
`dry_run_never_asks_the_keychain_and_changes_nothing` (a provider that
fails every call), `no_migrate_mints_the_key_and_leaves_the_store_plaintext`
(an older server running), `keep_rollback_then_drop_rollback_and_a_backup`.

**`key_handoff.rs`** (unix) - `client::spawn_daemon(&key)`: the key the
foreground resolved (`ensure_server_running`; `kludge`, `server start`,
`server restart` all come through it) goes into a pipe (`hand_over`:
both ends `CLOEXEC`, 64 hex digits, write end closed), and the daemon is
`server --daemonize --key-fd N` (`daemon_command`: `CLOEXEC` cleared in
the child only, in `pre_exec`). `main` reads it before
`store_key::install` (`daemon_key`: `read_key_fd` - a zeroed buffer, the
fd closed - then `key_opens`; a bad or wrong one is a log line and the
non-interactive Keychain read). `store_key::install(fatal, daemon,
handed)` sets the prompt policy (`key::interaction_policy`) and wraps
the platform provider in `key::HandedKey`. Tests: `key_handoff::tests`
(the key crosses, the fd is closed, argv / env never hold it; a bad
handoff; the daemon's check).

**`server_log.rs`** - the daemon (`main`, `server --daemonize` only, and
only when stderr is a regular file) routes fds 1 and 2 through a pipe:
the `kludge-log-stamp` thread stamps each line (`stamp_line`: ANSI
stripped, `<stamp> <LEVEL> <text>` by `kludge_log::level_of`, blank /
indented lines left as continuations, pre-stamped lines passed) and
writes under the log writers' lock; `flush` (end of `serve`, `atexit`)
sends a sentinel through the pipe and waits for it (1 s cap).
`install_panic_hook` (after color_eyre's) writes `ERROR panic: <msg> at
<location>` first. `Retention::for_server` (server.log, dap.log, a
configured trace path, this user's `/tmp/kludge-dap.log`, draft.log;
`*.log.1` / `*.log.old` removed in `~/.kludge`) runs at `serve` start and
every `kludge_log::EVERY` (5 min) on the `kludge-bg-tick` thread
(`app::spawn_background_ticker_with`), never in tests. color_eyre gets a
blank theme when stderr is not a terminal; `client::last_error_in`
reads the error through the stamps. The standalone panic hook's
`dap.log` line is a stamped `ERROR` record too. Tests: `server_log::tests`
(stamping, the panic record kept 23 h and gone at 25 h, retention on
start and every 5 minutes with an injected clock),
`client::tests::the_last_error_is_read_through_the_stamps`.

**`stdin_query.rs`** - `kludge notes search -`, `kg search -` / `kg
symbol -` / `kg show -`, `kl http history -`: `query_words` in each pure
parser (`-` alone is the marker, `-` among words `DASH_NOT_ALONE`, exit
2 - kg's old parser maps that one error to exit 2), `resolve` /
`read_query` before the store opens (`STDIN_IS_TERMINAL`, `QUERY_EMPTY`,
exit 2). Completions offer `-` (`after_verb`, the verbs' first
positional; `ask` too). Tests: `stdin_query::tests`, each area's
`*_takes_its_query_on_stdin`, `completions::tests::a_stdin_query_completes_the_dash`.
