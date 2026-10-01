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
| `auth/account_login.rs` | `AccountLogin` over a `TokenExchange` (`name` / `inputs` / `exchange(env, region)`); the default exchange is `CommandExchange` |
| `auth/command.rs` | `CommandExchange`: runs `CLOUD_LOGIN_CMD` (credential-process contract), `expand`, `shell_quote`, `parse_output`, RFC3339 helpers |
| `check.rs` | `kludge cloud check`: resolve credentials, probe S3 / DynamoDB / Valkey read-only, `Report::render` / `exit_code` |
| `aws.rs` | `Access` (env + creds for one call), `AwsRequest` (sign + send), the lazy process-wide `reqwest::Client` |
| `valkey.rs` | RESP `encode` / `decode`, `Target` / `target_from_env`, `KvBrowser`, `inspect`, `RealValkey` |
| `s3.rs` | `ObjectStore`, `parse_buckets` / `parse_list` / `parse_error`, `request` / `list_request`, `RealS3` |
| `dynamo.rs` | `TableStore`, `parse_tables` / `parse_describe` / `parse_items` / `parse_error`, `plain` / `plain_item` / `key_of` / `summary`, `RealDynamo` |
| `jobs.rs` | `ViewId`, `Job`, `Outcome` (incl. partial `Progress` / `KvValueHits`), `execute(job, b, a, cwd, progress)`, page / batch constants, `text_of`, `item_row` |
| `views/` | `View` trait + `Base` (left / mid `Pane`, `detail`, `Focus` = Left / Middle / Detail, loaded, loading, paging, load_all), `Act`, `FormKind`, `count`; `valkey.rs` (namespaces, keys, `ValueSearch`), `s3.rs` (buckets, prefixes with a scroll stack), `dynamo.rs` (tables, items) |
| `window.rs` | `Pane` (windowed list; lowercased `hay` per row; incremental live filter; `only` restriction; `Prompt` row), `sanitize`, `border` |
| `detail.rs` | `Detail`: the response viewer over `kludge_buffer::json_view` (`JsonDoc` + `DocView`), meta line, raw form (`r`), `.` path filter thread, S3 `Ranged` reads; `DetailAct` |
| `export.rs` | `ExportSpec`, `Format`, `run` (create_new / overwrite, cancel, progress), CSV / JSON lines writers, `ExportForm` (path + choices chooser), `Pending`, `resolve`, `file_name` |
| `mock.rs` | `MockKv` (`get_delay`) / `MockS3` / `MockDynamo` (`add_table`), call logs, `Mocks`, `configured_env`, `Down` - not `cfg(test)`: kludge-core's glyph guard uses them |

## Credentials

- **Inputs** (`auth::PROFILE_KEYS`): the active profile's `env` part,
  its `http` part as the fallback for a key the env part lacks or leaves
  empty (`CloudEnv::get`). `AWS_REGION` (or `AWS_DEFAULT_REGION`).
- **Source** (`source_for` / `source_in(env, cwd)` — the tab passes
  `ctx.cwd()`): `AWS_ACCESS_KEY_ID` set -> `StaticKeys` (+
  `AWS_SECRET_ACCESS_KEY`, optional `AWS_SESSION_TOKEN`; never expire);
  else `CLOUD_LOGIN_CMD` set -> `AccountLogin` over `CommandExchange`;
  else none (the views name `SOURCE_KEYS`).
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
- **`CredCache`** (per session, `Arc` shared with the workers): keyed by
  profile + `CredentialSource::fingerprint` (`AccountLogin` also hashes
  the env part; in memory only), so a profile edit logs in again. `get` returns a cached set
  while `expires_at > now + REFRESH_MARGIN` (5 min), else fetches -
  holding the tokio mutex across the fetch, so concurrent jobs share
  one refresh. A failure is not cached. `peek` (`try_lock`) feeds the
  status row. Nothing is written to the store; `Creds` / `CloudEnv`
  `Debug` name keys, never values; status and chat context show
  `static` / `token 42m left` / `not configured`.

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

## The tab

- **Three panes per view** (`views/`, `Base`): left = Valkey namespaces
  (`ns:*`, from every key seen; `*` = all), S3 buckets, DynamoDB tables;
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
moving clock, the stub, static keys env-over-http and redaction),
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
`every_pane_state_is_ascii`; every screen asserted ASCII and free of
the mock secret). `detail::tests`, `export::tests` (CSV quoting and
columns, the chooser). kludge-core: the glyph guard's `cloud:*` screens
(every pane, prompts, value hits, folded / searched / full detail, raw
item, export forms, overwrite and delete confirms, put form) and `app`
digit routing. Probes (`#[ignore]`, release, `CARGO_TARGET_DIR=
target/probe`): `measure_open_tab_with_mocks`,
`measure_ten_thousand_key_frames`, `measure_list_filter_keystrokes`
(<= 1 ms per keystroke on 10k rows), `measure_two_mb_object_detail`
(< 50 ms). No test touches the network: backends are mocks or a
loopback fake.
