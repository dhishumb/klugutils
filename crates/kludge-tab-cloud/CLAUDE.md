# kludge-tab-cloud - Cloud tab (Valkey / S3 / DynamoDB)

Addon crate behind the `tab-cloud` feature on `kludge-core`
(default-on); `TabRole::Other`. Plan: `docs/plans/cloud-tab.md`
(plumbing, credentials and views runs done). User guide:
`docs/guides/cloud.md`.

**No AWS SDK.** S3 (REST + XML) and DynamoDB (JSON over `x-amz-target`)
go through `reqwest` signed with SigV4 implemented here; Valkey is RESP
over TCP / TLS (`tokio-rustls`, ring provider). Every external crate is
already in the tree: `sha2`, `reqwest`, `tokio-rustls`, `webpki-roots`,
`roxmltree` (via resvg), `serde_json`, `arboard`; in-repo
`kludge-buffer` for the shared JSON viewer. There is **no `hmac`
crate** in the tree, so HMAC-SHA256 is RFC 2104 over `sha2` in
`auth/sigv4.rs` (tested against RFC 4231).

## Layout

| File | What |
| --- | --- |
| `lib.rs` | `CloudTab` (the shell: strip, body, status row, keys, jobs, poll), `Backends`, `SystemClip`, `MemClip` |
| `auth/mod.rs` | `CloudEnv` (profile vars: `env` part, then `http`), `Creds` (redacted `Debug`), `CredInfo`, `AuthError`, `CredentialSource`, `source_for`, `CredCache` |
| `auth/sigv4.rs` | `hmac_sha256`, `uri_encode`, `AmzTime`, `sign` (header form), `presign` (query form), `elasticache_token` |
| `auth/static_keys.rs` | `StaticKeys` |
| `auth/store.rs` | `CredStore` (`cloud/creds`: `load` / `save` / `remove` / `remove_all` / `prune_expired` / `list`), the PBKDF2 row fingerprint, `prepare` (startup prune + compact) |
| `auth/account_login.rs` | `AccountLogin` over a `TokenExchange` (`name` / `inputs` / `exchange(env, region)`); the default exchange is `CommandExchange` |
| `auth/command.rs` | `CommandExchange`: runs `CLOUD_LOGIN_CMD` (credential-process contract), `expand`, `shell_quote`, `parse_output`, RFC3339 helpers |
| `check.rs` | `kludge cloud check`: resolve credentials, probe S3 / DynamoDB / Valkey read-only (`run_with(.., conns, ValkeyPick)`), `Report::render` / `exit_code` |
| `connections.rs` | Valkey connections: `ValkeyConn { name, url, auth: ConnAuth::{Url, Aws} }` (`checked`, `apply`, `display_url` / `mask_url`), `ConnAuth::{section, SECTIONS, infer, parse}` (`aws` / `manual`), `ConnStore` (`cloud/valkey`: `list` / `get` / `save` / `remove` / `replace`), `entries` / `resolve` / `PROFILE_CONN`, `generation()` |
| `aws.rs` | `Access` (env + creds for one call), `AwsRequest` (sign + send), the lazy process-wide `reqwest::Client` |
| `valkey.rs` | RESP `encode` / `decode`, `Target` / `target_from_env`, `KvBrowser`, `inspect`, `RealValkey` |
| `s3.rs` | `ObjectStore`, `parse_buckets` / `parse_list` / `parse_error`, `request` / `list_request`, `RealS3` |
| `dynamo.rs` | `TableStore`, `parse_tables` / `parse_describe` / `parse_items` / `parse_error`, `plain` / `plain_item` / `key_of` / `summary`, `RealDynamo` |
| `jobs.rs` | `ViewId`, `Job`, `Outcome` (incl. partial `Progress` / `KvValueHits`), `execute(job, b, a, cwd, progress)`, page / batch constants, `text_of`, `item_row` |
| `views/` | `View` trait + `Base` (left / mid `Pane`, `detail`, `Focus` = Left / Middle / Detail, loaded, loading, paging, load_all), `Act`, `FormKind`, `count`; `valkey.rs` (namespaces, keys, `ValueSearch`), `s3.rs` (buckets, prefixes with a scroll stack), `dynamo.rs` (tables, items) |
| `window.rs` | `Pane` (windowed list; lowercased `hay` per row; incremental live filter; `only` restriction; `Prompt` row), `sanitize`, `border` |
| `detail.rs` | `Detail`: the response viewer over `kludge_buffer::json_view` (`JsonDoc` + `DocView`), meta line, raw form (`r`), `.` path filter thread, S3 `Ranged` reads; `DetailAct` |
| `export.rs` | `ExportSpec`, `Format`, `run` (create_new / overwrite, cancel, progress), CSV / JSON lines writers, `ExportForm` (path + choices chooser), `Pending`, `resolve`, `file_name` |
| `mock.rs` | `MockKv` (`get_delay`) / `MockS3` / `MockDynamo` (`add_table`), call logs, `Mocks`, `configured_env`, `Down`, `MemStore` (an in-memory `KvStore`), `login_script` / `script_runs` (a counting `CLOUD_LOGIN_CMD`) - not `cfg(test)`: kludge-core's tests and glyph guard use them |

## Credentials

- **Inputs** (`auth::PROFILE_KEYS`): the active profile's `env` part,
  its `http` part as the fallback for a key the env part lacks or leaves
  empty (`CloudEnv::get`). `AWS_REGION` (or `AWS_DEFAULT_REGION`).
- **Source** (`source_for` / `source_in(env, cwd)` — the tab passes
  `ctx.cwd()`): `AWS_ACCESS_KEY_ID` set -> `StaticKeys` (+
  `AWS_SECRET_ACCESS_KEY`, optional `AWS_SESSION_TOKEN`; never expire);
  else `CLOUD_LOGIN_CMD` set -> `AccountLogin` over `CommandExchange`;
  else none.
- **"Not configured" guidance** (`auth::not_configured_reason(env)`):
  the case in words, keys only, never a value, ASCII - account fields
  (`CLOUD_USER/...`) set without `CLOUD_LOGIN_CMD` (what the command is
  and the static-keys alternative); `AWS_ACCESS_KEY_ID` without
  `AWS_SECRET_ACCESS_KEY`; credentials but no `AWS_REGION`; nothing set
  (the old `SOURCE_KEYS` sentence). A missing region rides along on the
  first two; each ends with where the keys go (`[env]` of the active
  app profile, `[http]` read too); empty when nothing is missing. The
  "not configured" screen (word-wrapped), `StaticKeys`' `NotConfigured`
  error (so the status / auth note says it) and `kludge cloud check`'s
  credentials `skip` line all use it.
- **`CommandExchange`** runs `CLOUD_LOGIN_CMD` through `sh -c` on a
  worker (stdin null, `kill_on_drop`, 60 s timeout, the profile's env
  part applied, the five resolved values also exported as `CLOUD_*` /
  `AWS_REGION` env vars) with `{user} {password} {region} {role}
  {account}` single-quoted in one pass. stdout must be the AWS
  `credential_process` JSON (`AccessKeyId`, `SecretAccessKey`, optional
  `SessionToken`, `Expiration` RFC3339 or epoch; the `{"Credentials":…}`
  shape from `aws sts assume-role` is accepted; key names matched
  ignoring case / `_` / `-` / an `aws` prefix). No `Expiration` ->
  now + `CLOUD_TOKEN_TTL_MIN` (55). Errors carry the exit code and
  stderr tail with the password masked; stdout is never quoted. A
  missing placeholder value is `NotConfigured` naming the key and
  nothing runs. Add an HTTP variant by implementing `TokenExchange`.
- **`CredCache`** (per session, `Arc` shared with the workers; the tab's
  and `kludge cloud check`'s are `with_store(CredStore)`): two levels.
  Keyed by profile + `CredCache::print` = `name:fingerprint`
  (`CredentialSource::fingerprint`; `AccountLogin` also hashes the env
  part), so a profile edit logs in again. `get`: **memory** (print
  matches, `expires_at > now + REFRESH_MARGIN` (5 min), and - with a
  store - the entry's `cloud_creds_generation` is current), else the
  **store** (`CredStore::load` on `spawn_blocking`: the store is sync
  and `block_on`s, never call it inside a task), else the **source**;
  a fresh `Token` set is written back (`save`, replacing the row);
  static keys never are. The tokio mutex is held across the whole
  lookup, so concurrent jobs share one refresh. A failure is not
  cached. `resident(profile, print)` (`try_lock`; what `get` would
  answer without calling out) drives the tab's automatic login; `peek`
  feeds the status row; `fresh_copy` = same store and clock, empty
  memory (a restart). `Creds::stored` / `CredInfo::stored` mark a set
  read back from the store. `Creds` / `CloudEnv` `Debug` name keys,
  never values; status and chat context show `static` / `token 42m
  left` / `token 42m left (stored)` / `not configured`.
- **`CredStore`** (`auth/store.rs`, table `cloud/creds`): one JSON row
  per profile (key = name): `{v: 1, profile, kind: "token",
  access_key_id, secret_access_key, session_token, region, expires_at,
  obtained_at (unix s), fingerprint: {salt, rounds: 4096, hash}}`. The
  in-memory print hashes the profile's values (the password among
  them), so on disk it is PBKDF2-HMAC-SHA256 with a random 16-byte salt
  (tested against the published vectors), not the bare hash - which is
  why the key is the profile alone, not `(profile, fingerprint)`: a
  salted fingerprint can't be looked up, and a mismatching row is
  removed on `load` anyway, so there is never more than one per
  profile. `load` returns a set only while it is valid past the margin;
  a row from other inputs or one that does not parse is deleted; an
  expiring one is left for `save` to replace. `remove` / `remove_all`
  bump `kludge_storage::cloud_creds_generation` after deleting (as do
  `db_cmd::perform` and the DB tab for deletes / drops of the table).
  `prepare(kv, now)` (`server::startup_services`): `prune_expired`,
  then a compaction when anything went. The DB browser masks the
  table's values (`kludge_storage::MASKED_TABLES`).

## SigV4

`sign(key, region, service, req, time)` and `presign(..., expires)`
over a `Request { method, host, path (already encoded), query (raw
pairs), headers (extra to sign), payload_hash }`. Canonical query:
encode then sort; headers: lowercase, trimmed, inner spaces collapsed,
duplicates comma-joined. `host`, `x-amz-date` and the session token are
added here; `AwsRequest::signed_headers` also signs
`x-amz-content-sha256` (S3 requires it). Tests: the AWS SigV4 test
suite vectors (aws-c-auth / botocore) byte for byte - canonical
request, string to sign, signature: `get-vanilla`, `get-vanilla-query`,
`get-vanilla-query-order-key-case`, `get-vanilla-query-unreserved`,
`post-vanilla-query`, `post-x-www-form-urlencoded` (both the botocore
and the signed-body variant), `get-vanilla-with-session-token`, and the
query form of `get-vanilla` / `post-x-www-form-urlencoded`.
`elasticache_token` = `presign` of `GET <cache>/?Action=connect&User=<u>`
(`ResourceType=ServerlessCache` for serverless), service `elasticache`,
900 s, scheme stripped.

## Clients (behind traits, with mocks)

All three traits return `BoxFut` (they're used as `dyn`), take an
`&Access`, and are called only from jobs on the shared runtime.

- **`KvBrowser`**: `ping`, `scan`, `key_type`, `ttl`, `get`, `hgetall`,
  `lrange`, `smembers`, `zrange` (WITHSCORES), `info`; `inspect` composes
  TYPE + TTL + the read for the type (collections capped at 1000): a
  string as stored, a collection as JSON in server order (hash object,
  list array, set sorted array, zset `[{"member","score"}]`).
  Target: `VALKEY_URL` (`redis://` / `rediss://`, `user:pass@`, `/db`)
  wins; else `VALKEY_HOST` / `VALKEY_PORT` / `VALKEY_USER` with the IAM
  token as the `AUTH` password (`VALKEY_CACHE`, default the host's first
  label; `VALKEY_SERVERLESS`; TLS unless `VALKEY_TLS=false`).
  `RealValkey` keeps one connection per session, reopened when the
  target / credentials change or after an I/O error (a server error
  reply keeps it).
- **`ObjectStore`**: `list_buckets`, `list` (prefix, delimiter,
  continuation), `head`, `get_range`, `put` (<= 5 MB), `delete`.
  Virtual-hosted endpoint; path-style for dotted bucket names and for
  `S3_ENDPOINT`.
- **`TableStore`**: `list_tables`, `describe`, `scan`, `query`,
  `get_item`, `put_item`, `delete_item`. Items stay DynamoDB JSON on
  the trait; `plain_item` for display. `DYNAMODB_ENDPOINT` overrides.

## Valkey connections (`connections.rs`)

Rows in `cloud/valkey` (key = the lowercase name; `profile` is taken),
`{v: 1, name, url, auth}`. A connection is applied as an **override of
the profile's `VALKEY_*` keys** (`ValkeyConn::apply` ->
`CloudEnv::with_overrides(drop, add)`), so `target_from_env`,
`needs_creds`, `RealValkey` and the checks see one `CloudEnv` and
nothing downstream changed: `url` -> `VALKEY_URL = url` (every other
`VALKEY_*` dropped); `aws` -> `VALKEY_HOST` / `VALKEY_PORT` /
`VALKEY_TLS` from `[rediss://|redis://][user@]host[:port]` (TLS unless
`redis://`; a password in it is refused), `VALKEY_USER` from the URL,
else the profile's (else an error naming both), `VALKEY_CACHE` dropped
(the cache is the host's first label), `VALKEY_SERVERLESS` kept from the
profile; the IAM token is the existing presign. The profile's own
`VALKEY_URL` / `VALKEY_HOST` (+ port / user) is the implicit `profile`
connection - legacy: `VALKEY_URL` is no seeded key any more, so it shows
only when the profile really sets one (`CloudEnv::get` reads an empty
value as unset) - (`entries` lists it first; `resolve(env, conns,
"profile")` is the env as is).

**Two sections.** `ConnAuth::Aws` is `[aws]` (the host only; the token
is signed with the profile's cloud credentials), `ConnAuth::Url` is
`[manual]` (credentials in the URL, no AWS); the stored `auth` stays
`"aws"` / `"url"` (`parse` takes `manual` too). `ConnAuth::infer(url)`
picks one when none was given: `user:pass@` or a `redis[s]://` URL with
no user = manual; a bare `host[:port]` or `scheme://user@host` (the IAM
user) = aws. `ConnEntry.auth` is a `ConnAuth`; the `profile` entry's is
`Url` for `VALKEY_URL`, `Aws` for `VALKEY_HOST`.

In the tab: `conn_store` (from `CloudTab::new`'s kv; tests
`set_conn_store`), `conns` read on a `kludge-cloud-valkey` thread on
first `poll`, after a write here (`connections::generation()` moved) and
on `R` in the Valkey left pane (a CLI write from another process);
writes run on the same kind of thread (`write_conn`) and re-read. The
pick is **per session**: `valkey_conn` (`None` = the profile's own when
it names one, or nothing to show when there are stored ones but no
profile connection), `valkey_target()` -> `(name, Result<env>)`. `run`
gives a Valkey job `Access { env: <the connection's env>, .. }` while
credentials are still fetched for the profile's env (so the
`CredCache` print is unchanged). `connect(name)` (`Act::Connect`, from
`Enter` on a connection row) bumps `valkey_epoch` (results of the old
connection, tagged `Done::conn_epoch`, are dropped), resets the view and
focuses the keys; the status row adds `valkey:<name>`. The view
(`ValkeyView::set_conns`) lists, whenever there is any entry, `[aws]  N`
and `[manual]  N` headers (`LeftRow::Section`, both always shown, in
`ConnAuth::SECTIONS` order) each followed by its `  @ name  shown` rows,
then - connected, or with no connection list at all - `* all keys` and
the namespaces (`LeftRow::{Section, Conn, Ns}`); the cursor starts on a
connection, not a header (`Enter` on a header is a note). Nothing
connected focuses the left pane and the middle says `(not connected)
Enter on a connection connects  n adds one`. Keys on the left pane: `n`
(the form: `name`, `url / host`, `section: aws | manual` prefilled from
`selected_section()` - the header or connection under the cursor -;
empty = `infer`; the url masked while `url_has_password`; the note is
`saved Valkey connection <name> [<section>]`), `e` (edit; on `profile`:
`TabAction::OpenTabAt` to Settings), `d` (`Mode::ConnDelete`, `y`),
`Enter`. With stored connections the Valkey view never shows the "not
configured" screen (a connection's problem goes to the status line);
without any it says `No Valkey connection yet.`, explains `n` and the
two sections (and the CLI) - not profile keys - and keeps `e` (the
profile, for its cloud credentials). Every "not configured" screen takes
`e` (open the profile in Settings) and says so.

`kludge cloud check` probes the profile's own connection, else the first
stored one (`ValkeyPick::Default`), `--valkey <name>` (`Named`) or
`--all-valkey` (`All`: one `valkey:<name>` line each); `Line::what` is a
`String` now. With no connection at all the skip reads `not configured
(no connection: n in the Cloud tab's Valkey view, or kludge cloud valkey
add <name> <url> --aws|--manual)`. The CLI (`kludge-core`'s
`cloud_cmd.rs`): `add <name> <url> [--aws|--manual]` (`--url` = an alias
of `--manual`; no flag = `infer`), `list` prints the section.

**Terminal paste** (`handle_event`, `Event::Paste`): the forms and the
export form take the first line; otherwise the focused pane's prompt
(filter / value search), else the detail's filter or search line
(`Detail::paste`).

## The Here section

`CloudTab::here` per pane / popup (`CLOUD_*_HERE`): a form, a confirm,
"not configured" (Valkey's with `n`), a prompt, the detail, the Valkey
connections / keys, S3 buckets / objects, DynamoDB tables / items -
titled `Here: <pane>`. In the Valkey view a bare `?` is still
the value search; `F1` opens help there.

## The tab

- **Three panes per view** (`views/`, `Base`): left = Valkey connections
  (above) then namespaces (`ns:*`, from every key seen; `*` = all), S3 buckets, DynamoDB tables;
  middle = keys (labels get `type  ttl` from a `KvMeta` follow-up job),
  a bucket's prefixes + objects under `prefix`, a table's scan items;
  right = `Detail`. Valkey starts focused on the middle, S3 / DynamoDB
  on the left. `]` / `[` move focus (Left -> Middle -> Detail, the
  detail only once open; no wrap) - they do **not** switch views any
  more (`1`..`3`, claimed via `claims_digit_key`, do). `Enter` / `l`
  drill (`open_left` / `open_mid`); `h` / `Left` / `Backspace` in the
  middle is `up_mid` (S3: a prefix up, reselecting the child prefix and
  restoring the parent's `top` from `tops`) or, at the top, focus Left.
  Each view keeps its panes when you switch views.
- **`/` live filter** (`Pane::prompt = (Prompt::Filter, q)`): every
  keystroke calls `Pane::set_filter` - a query that extends the last
  narrows `shown` in place, else one pass over `hay` (lowercased at
  `set_rows_with` / `extend_with`, never per keystroke). `Enter` keeps
  it (`View::filter_done`; Valkey: `SCAN MATCH` = `ns*q*` or `q` when it
  has glob chars, local filter kept on top); `Esc` clears. Search text:
  names (S3 the part after the prefix), DynamoDB items' compact plain
  JSON. `Esc` on a list (`View::clear`): value-search hits, then the
  filter (Valkey: and the pattern, re-scanning).
- **`?` value search** (Valkey, `Prompt::Values`): `start_value_search`
  takes the listed keys (`shown_rows`), caps at `value_search_max`
  (`[cloud] value_search_max_keys`, 2000), runs `Job::KvValueSearch`
  with an `Arc<AtomicBool>`; the worker `inspect`s each key, sends
  partial `KvValueHits` every 50 keys, the final one `done`; merged
  hits go to `Pane::set_only`. Notes in the status row; the title says
  `?q: N hits`. `Tab::claims_help_key` is true in the Valkey view (help
  stays on `F1` / `<leader> ?`).
- **Detail** (`detail.rs`): the HTTP response viewer's model and
  painter from `kludge_buffer::json_view`, with the same keys, plus `r`
  (raw form; DynamoDB items carry plain + raw docs, built from the
  loaded item) and `m` (`DetailAct::More(Ranged)` -> `Job::S3Range`:
  the next 1 MB appended to the bytes read and re-laid on the worker,
  up to `DETAIL_MAX` 16 MB; JSON once complete). `h` at hscroll 0 and
  `Backspace` are `DetailAct::Back`. `.` runs `json::value_range` on a
  `kludge-cloud-filter` thread drained in `poll` (`Detail::poll`).
  `f` full size draws the detail over the whole body; `captures_input`
  is true then (so `q` reaches it). Every doc is laid out on a worker
  (`jobs::object_doc`, `JsonDoc::build`) except DynamoDB items (one
  item, on merge). Titles keep the state (`L3/40 json | /q 1/2 | raw`)
  and shorten the name.
- **Pagination**: `View::next_page` (SCAN cursor / continuation token /
  `LastEvaluatedKey`); `Base::paging` makes it ask once; `maybe_more`
  runs it when `j` / `Down` / `PgDn` reach the end of the middle; `G`
  sets `load_all` (+ `load_until` = rows + `LOAD_ALL_MAX` 100k) and
  `continue_load_all` chains pages from `merge_done`; `Esc` stops.
  DynamoDB pages are batches of 1000 items (`ITEMS_BATCH`, up to 20
  requests); titles `1000 of ?` (`views::count`).
- **Export** (`s`, `export.rs`): `View::export(focus)` builds an
  `ExportForm` (`Pending::Fixed(spec)`, `DdbItems` with `items` all /
  selected + `format` jsonl / csv, `KvKeys` with `format` json / jsonl;
  the path's extension follows the format). Submit ->
  `Job::Export { overwrite: false, cancel }`; the worker opens with
  `create_new` and answers `Outcome::ExportExists` when the file is
  there -> `Mode::Confirm` (`y` re-runs with `overwrite`). Progress as
  partial `Outcome::Progress`; `Esc` sets the cancel flag
  (`export_cancel`), the partial file is removed. Not gated by
  `allow_writes` (`Job::is_write` is cloud writes only; `Act::Confirm`
  gates only those).
- **Keys** (normal mode, `normal_key`): a prompt or a typing detail
  takes every key; then `Esc` cancels running work (`cancel_running`:
  export, value search, load-all); then `1`..`3`, `]` / `[`, `s`, `R`
  (`refresh(focus)`), `D`, `P`, `?` (Valkey); then `list_key` or
  `detail_key`. No Ctrl / Alt. `q`, `i` stay the shell's.
- **Writes**: `[cloud] allow_writes` (default `false`,
  `Tab::config_changed`) gates `D` / `P` in `CloudTab::act` and again in
  `run`; with it on, every write goes through a `render_confirm` (`y`
  runs, anything else cancels). `P` on S3 is a two-field form (local
  file relative to `SessionCtx::cwd`, key prefilled with the prefix),
  on DynamoDB a one-field DynamoDB-JSON form prefilled with the selected
  item. A write's `Outcome::Written` re-reads the middle pane.
- **Automatic login** (`ensure_login` / `merge_login` in `poll`; the
  shell polls only the tab in front, so nothing runs while it is not):
  once the env is adopted and there is a source, when
  `CredCache::resident` is `None` (first entry, a profile change - the
  epoch reset clears the login state -, a logout, under the margin)
  and no login is running or held, `cache.get` runs on a worker and
  answers `(epoch, Result<CredInfo, AuthError>)` (a stale epoch is
  dropped). Status: `creds:logging in (<origin>)...`
  (`CredentialSource::origin`: `CLOUD_LOGIN_CMD` for the command, none
  for static keys) / `token 54m left` / `token 54m left (stored)` /
  `static` / `login failed` (+ the error) / `not configured`
  (`NotConfigured` -> `auth_note`). A failure sets `login_hold` (no
  retry loop); `R` clears it (and, if the view never listed, lets
  `poll` list after the login). `auto_after` (print, generation, time)
  stops a token shorter-lived than the margin from logging in on every
  poll: the next automatic login waits for `expires - margin`, or the
  expiry itself when that is already past. The front view's first
  listing waits while a login runs or is held, when it needs
  credentials from a source with an origin (static keys don't wait).
- **Profiles**: `profile_changed(name)` -> `poll` loads the profile
  from `EnvStore` on a `kludge-cloud-env` thread, and again when
  `env_generation()` moves; `adopt_env` resets the views only when a
  key this tab reads changed.
- **poll vs render**: `poll` drains the job channel (`merge_done`:
  partial results keep `loading`; page results clear `paging` and
  chain `G`), each view's detail filter thread, and starts the front
  view's first listing once per profile (when configured); `render`
  only draws (it keeps cursors in view - the only state it touches). A
  worker that dies still answers (`Reply`'s `Drop`), so nothing spins
  on "loading".
- **Windowed**: `Pane::render` builds only the rows on screen (`built`);
  `DocView::body_lines` builds only the detail's window
  (`Detail::view.built`).
- **ASCII**: every list cell through `sanitize`, the detail through
  `body_lines(.., ascii = true)` (non-ASCII -> `?`, control -> `.`);
  `y` copies the real text. Popups clear through `overlay::clear`
  (`Form`, `ExportForm`, `render_confirm`).

## Tests

`auth::sigv4::tests` (plan test 1: the vectors above, HMAC RFC 4231,
the ElastiCache token shape, dates), `auth::tests` (plan test 2:
`account_login_cache_expiry_and_refresh` against a fake exchange with a
moving clock, the stub, static keys env-over-http and redaction;
`stored_fingerprint_is_pbkdf2`; `stored_credentials_are_shared_and_survive_a_restart`
over `MemStore`: a second cache and a `fresh_copy` reuse the row without
an exchange, the row holds neither the password nor the print, inside
the margin the source runs and the row is replaced, a profile edit
removes the old row, `remove` drops a memory copy too, `remove_all`;
`static_keys_are_not_stored_and_expired_rows_are_pruned`),
`valkey::tests` (plan test 3: RESP round trips incl. partial input,
RESP3 null / map, depth cap; `real_client_against_a_fake_server` on
loopback: AUTH, a paged SCAN, GET / HGETALL via `inspect`, a server
error keeps the connection; URL / target parsing), `s3::tests` and
`dynamo::tests` (plan test 4: fixtures with pagination tokens, endpoints),
`aws::tests` (a signed request carries what it signed), `window::tests`,
`tests.rs` (plan test 5: `three_views_render_with_mocks`,
`not_configured_names_the_keys`, `login_command_inputs_are_named`; plan
test 6: `writes_are_refused_when_read_only`,
`writes_confirm_when_allowed`; `filter_more_and_copy`,
`digits_are_claimed_only_outside_popups` (+ `claims_help_key`),
`a_ten_thousand_key_list_is_windowed`; views run: plan test 8
`three_pane_navigation_per_view`, 9
`slash_filters_every_level_and_value_search` (incl. a cancel against
`MockKv::get_delay`), 10 `detail_folds_searches_and_shows_raw`, 11
`exports_and_overwrite_confirm`, 12 `pagination_loads_pages_on_g`, 13
`every_pane_state_is_ascii`; login:
`entering_the_tab_logs_in_and_a_second_session_reuses_it` (status
sequence, the listing waits, a second tab over the store and a restart
say `(stored)` with one command run), `poll_refreshes_before_expiry`
(moving cache clock; not polled = nothing runs; the row replaced),
`a_failed_login_is_shown_and_retried_on_r`,
`a_short_token_does_not_loop_the_login`; connections:
`valkey_connections_list_connect_add_edit_remove` (the `[aws]` /
`[manual]` sections and their order, `n` prefilled from the cursor's
section and a bad section refused, `manual` landing under `[manual]`,
an emptied section inferred from the url; the profile entry
under [manual], a `url` connection connects without credentials and an `aws` one
with the IAM target and the profile's keys - `MockKv::targets` - the
form, edit, `e` on `profile`, `d`), `not_configured_e_opens_settings_and_n_adds_a_connection`,
`the_legacy_profile_entry_appears_only_when_set` (empty `VALKEY_URL`: no
entry; `VALKEY_HOST`: under `[aws]`), `connections::tests::the_section_is_inferred_from_the_url`,
`connections::tests` (CRUD round trip, checks and masking, the auth
path per mode, the profile entry), `check::tests::valkey_connections_are_checked_by_pick`; every screen asserted ASCII
and free of the mock secret). `detail::tests`, `export::tests` (CSV quoting and
columns, the chooser). kludge-core: the glyph guard's `cloud:*` screens
(every pane, prompts, value hits, folded / searched / full detail, raw
item, export forms, overwrite and delete confirms, put form; the login
states `cloud:logging-in`, `cloud:creds-token`, `cloud:creds-stored`,
`cloud:login-failed`), `app` digit routing,
`app::cloud_login_tests::a_second_session_reuses_the_stored_login` (two
`App`s over one `Services`; no run while another tab is in front) and
`cloud_cmd::tests::check_uses_stored_credentials_and_logout_removes_them`
(Lance; `stored, 54m left`, logout, `--all`, the startup prune). Probes (`#[ignore]`, release, `CARGO_TARGET_DIR=
target/probe`): `measure_open_tab_with_mocks`,
`measure_ten_thousand_key_frames`, `measure_list_filter_keystrokes`
(<= 1 ms per keystroke on 10k rows), `measure_two_mb_object_detail`
(< 50 ms). No test touches the network: backends are mocks or a
loopback fake.
