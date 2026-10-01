# kludge-tab-cloud - Cloud tab (Valkey / S3 / DynamoDB)

Tab 8. Addon crate behind the `tab-cloud` feature on `kludge-core`
(default-on); `TabRole::Other`. Plan: `docs/plans/cloud-tab.md` (this is
the plumbing run; the account-login flow and the views' features come
next). User guide: `docs/guides/cloud.md`.

**No AWS SDK.** S3 (REST + XML) and DynamoDB (JSON over `x-amz-target`)
go through `reqwest` signed with SigV4 implemented here; Valkey is RESP
over TCP / TLS (`tokio-rustls`, ring provider). Every external crate is
already in the tree: `sha2`, `reqwest`, `tokio-rustls`, `webpki-roots`,
`roxmltree` (via resvg), `serde_json`, `arboard`. There is **no `hmac`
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
| `jobs.rs` | `ViewId`, `Job`, `Outcome`, `execute` |
| `views/` | `View` trait + `Base` (pane, detail, focus, loaded, loading), `Act`, `FormKind`; `valkey.rs`, `s3.rs`, `dynamo.rs` |
| `window.rs` | `Pane` (filterable, windowed list), `Detail` / `TextDoc` (line offsets), `sanitize` |
| `mock.rs` | `MockKv` / `MockS3` / `MockDynamo` (call logs), `Mocks`, `configured_env` - not `cfg(test)`: kludge-core's glyph guard uses them |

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
  TYPE + TTL + the read for the type (collections capped at 1000).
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

- Keys (normal mode): `1`/`2`/`3` views (the tab claims them through
  `Tab::claims_digit_key`; `<leader> N` still jumps tabs), `]`/`[`, `j/k`
  `g/G` `PgDn/PgUp` (list, or the detail when focused), `Enter`/`l`
  open, `h`/`Esc` back to the list / up a level, `/` filter (Valkey:
  the `SCAN MATCH` pattern, a bare word becomes `*word*`; S3 / DynamoDB:
  a local substring filter), `y` copy (row / whole detail), `R` re-read,
  `m` next page, `D` delete, `P` put. No Ctrl / Alt. `q`, `i`, `?` stay
  the shell's.
- **Writes**: `[cloud] allow_writes` (default `false`,
  `Tab::config_changed`) gates `D` / `P` in `CloudTab::act` and again in
  `run`; with it on, every write goes through a `render_confirm` (`y`
  runs, anything else cancels). `P` on S3 is a two-field form (local
  file relative to `SessionCtx::cwd`, key prefilled with the prefix),
  on DynamoDB a one-field DynamoDB-JSON form prefilled with the selected
  item. A write's `Outcome::Written` re-reads the level.
- **Profiles**: `profile_changed(name)` -> `poll` loads the profile
  from `EnvStore` on a `kludge-cloud-env` thread, and again when
  `env_generation()` moves; `adopt_env` resets the views only when a
  key this tab reads changed.
- **poll vs render**: `poll` drains the job channel (`merge_done`) and
  starts the front view's first listing once per profile (when
  configured); `render` only draws (it keeps the cursor in view - the
  only state it touches). A worker that dies still answers (`Reply`'s
  `Drop`), so nothing spins on "loading".
- **Windowed**: `Pane::render` builds only the rows on screen (`built`
  counts them); `Detail` slices lines out of a `TextDoc` by offset. The
  HTTP tab's response model isn't reachable (tab crates don't depend on
  each other), so this is a local model of the same shape. S3 previews
  read at most 1 MB (`PREVIEW_BYTES`); binary bodies show a hex dump.
- **ASCII**: every cell goes through `sanitize` (cloud data is the
  user's: non-ASCII -> `?`, control -> `.`); `y` copies the real text.
  Popups clear through `overlay::clear` (`Form`, `render_confirm`).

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
`not_configured_names_the_keys`, `account_login_stub_is_shown`; plan
test 6: `writes_are_refused_when_read_only`,
`writes_confirm_when_allowed`; `filter_more_and_copy`,
`digits_are_claimed_only_outside_popups`,
`a_ten_thousand_key_list_is_windowed`; every screen asserted ASCII and
free of the mock secret). kludge-core: the glyph guard's `cloud:*`
screens and `app` digit routing. Probes (`#[ignore]`, release):
`measure_open_tab_with_mocks`, `measure_ten_thousand_key_frames`.
No test touches the network: backends are mocks or a loopback fake.
