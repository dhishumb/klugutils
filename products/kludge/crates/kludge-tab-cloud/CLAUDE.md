# kludge-tab-cloud - Cloud tab (Valkey / S3 / DynamoDB / Vault / Lambda; Adapt via `A`)

Addon crate behind the `tab-cloud` feature on `kludge-core`
(default-on); `TabRole::Other`. Plan: `docs/plans/cloud-tab.md`
(plumbing, credentials and views runs done). User guide:
`docs/guides/cloud.md`.

**No AWS SDK.** S3 (REST + XML) and DynamoDB (JSON over `x-amz-target`)
go through `reqwest` signed with SigV4 implemented here; Valkey is RESP
over TCP / TLS (`tokio-rustls`, ring provider). Every external crate is
already in the tree: `sha2`, `reqwest`, `tokio-rustls`, `webpki-roots`,
`roxmltree` (via resvg), `base64` 0.22 (kludge-core / the HTTP tab),
`serde_json`, `arboard`, `similar` 2 (kludge-core and three tab crates:
the Adapt view's version diff); in-repo
`kludge-buffer` for the shared JSON viewer. There is **no `hmac`
crate** in the tree, so HMAC-SHA256 is RFC 2104 over `sha2` in
`auth/sigv4.rs` (tested against RFC 4231).

## Layout

| File | What |
| --- | --- |
| `lib.rs` | `CloudTab` (the shell: strip, body, status row, keys, jobs, poll; `new(kv, rt, ctx, hub)`, `over_hub` for tests), `Backends` (`kv` / `s3` / `ddb` + `lists: Arc<hub::ListCache>` + `vault: Arc<vault::VaultHub>` + `lambda: Arc<dyn lambda::LambdaApi>`), `Tags` (`of(job)`: an Adapt / Vault / Lambda job's tag) + `failed_outcome(tags, msg)` (such a job's failure as its answer), `SystemClip`, `MemClip` |
| `lambda.rs` | Lambda + CloudWatch Logs, read-only: `LambdaApi` (`list_functions`, `get_function`, `list_versions`, `list_aliases`, `get_policy` (`None` = no policy), `filter_log_events`) + `RealLambda`, `FunctionSummary` (`from_config`, `row`, `modified_day` / `modified_short`, `known`), `FunctionsPage` / `FunctionInfo` / `Paged` / `LogEvent` / `LogPage` / `LogTail` (`text`), `parse_functions` / `parse_function` / `parse_paged` / `parse_policy` / `parse_log_events`, `error_code` / `error_line` / `is_not_found`, `mask_config` / `mask_code` / `env_pairs` / `env_error`, `lambda_request` / `function_path` / `logs_request` / `filter_body`, `list_all` / `list_functions` (`LAMBDA_FUNCTIONS` or the list) / `all_pages` / `recent_logs` (`LOG_WINDOWS`), `configured_functions`, `short_name`, `log_group`, `window_text`, `PROFILE_KEYS`; tests in `lambda/tests.rs` |
| `views/lambda.rs` | `LambdaView`: `Section` (`ALL`, `label`), `Part::{Loading, Ready, Note, Failed}`, `Open` (the function's parts, `env`, `revealed` / `all`), `open_function` (five jobs), `show` / `redraw`, `section_json`, `detail_for`, `detail_key` (`v V Y`), `yank`, `leave_env`, `merge_part`, `set_log_lines` |
| `mock/lambda.rs` | `MockLambda` (`sample`: `orders-api` with env (`LAMBDA_SECRET`) / tags / versions / alias / policy / 300 recent log lines, `thumbnailer` an image with no policy and no log group, `nightly-report` with 50 two-hour-old lines; `many(n)`; `page` / `log_page` sizes, `deny`, `set_down`, `calls()`), `lambda_config`, `lambda_env`, `LAMBDA_FN` / `LAMBDA_IMAGE_FN` / `LAMBDA_QUIET_FN`; re-exported from `mock`, `Mocks::lambda` |
| `vault.rs` | HashiCorp Vault: `VaultConfig::from_env` (`None` without `VAULT_ADDRESS`), `PROFILE_KEYS`, `derive_role` / `role_from_arn`, `sts_url`, `login_request` -> `LoginRequest { path, body, sts_url, sts_headers, signed }`, `Token` (redacted `Debug`; `fresh_at` / `alive_at` / `left`), `lease_text`, `VaultError { status, text }` (`plain`, `forbidden`), `SecretData` (keys-only `Debug`), `value_text`, `versions_of`, `VaultHub` (the token cache + clients: `token(cfg, a, fresh)`, `list`, `read`, `metadata`, `logins` / `renewals` / `held`, `with_clock`); tests in `vault/tests.rs` |
| `hub.rs` | `CloudHub` (server-wide: `creds()`, `backends()`, `valkey()` pool, `vault()` (the Vault token cache, `Backends::vault`), `http()`; `new(kv)`, `with_parts`, `with_pool`), `ListCache` (`get` / `put` / `invalidate` by `profile_print(env)` + region + service, `LIST_TTL` 60 s), `Listed::{Buckets, Tables}`; `ValkeyOnce` (`Backends::once`: `take`, true once per process - the typed `[aws]` rows' conversion and the obsolete `cloud/valkey_aws` clearing) |
| `elasticache.rs` | ElastiCache caches named in the profile (no ElastiCache call): `PROFILE_KEY` (`ELASTICACHE_CACHES`), `CacheEntry` (`parse`, `text`, `endpoint`, `serverless`, `cache_name`), `derive_name`, `parse_entries` / `entries_value`, `stored_entries` / `set_stored_entries` (an `EnvProfile`'s), `profile_caches(env)` (own, `shared`'s); the rows: `Origin::{Profile, Shared}`, `AwsRow { id, origin, entry }` (`id` = `aws:<name>`, `shown`), `merge(own, shared)`, `to_conn`, `AWS_ID` / `is_aws_id`; tests in `elasticache/tests.rs` |
| `auth/mod.rs` | `CloudEnv` (profile vars: `env` part, then `http`; `with_shared` / `shared_get` / `own`: the `shared` profile's `SHARED_KEYS` - `VALKEY_USER` a fallback of `get`, `ELASTICACHE_CACHES` added to the active one's), `Creds` (redacted `Debug`), `CredInfo`, `AuthError`, `CredentialSource`, `source_for`, `CredCache` |
| `auth/sigv4.rs` | `pub use kludge_sigv4::*` - the `kludge-sigv4` crate (shared with the HTTP tab's AWS SigV4 auth; the test vectors live there): `hmac_sha256`, `uri_encode`, `AmzTime`, `sign` (header form), `presign` (query form), `elasticache_token` |
| `auth/static_keys.rs` | `StaticKeys` |
| `auth/store.rs` | `CredStore` (`cloud/creds`: `load` / `save` / `remove` / `remove_all` / `prune_expired` / `list`), the PBKDF2 row fingerprint, `prepare` (startup prune + compact) |
| `auth/account_login.rs` | `AccountLogin` over a `TokenExchange` (`name` / `inputs` / `exchange(env, region)`); the default exchange is `CommandExchange` |
| `auth/command.rs` | `CommandExchange`: runs `CLOUD_LOGIN_CMD` (credential-process contract), `expand`, `shell_quote`, `parse_output`, RFC3339 helpers |
| `auth/ping.rs` | `PingSamlExchange` (`CLOUD_LOGIN_URL`): `PingSession` (`go`: manual redirects + `Jar`; `saml_response`: the page loop), the hand-rolled HTML reader (`parse_forms` -> `Form` / `Input`, `page_title`, `visible_text`, `decode_entities`), `resolve`, `form_encode`, `sts_endpoint`; tests in `auth/ping/tests.rs` (loopback fake Ping + STS) |
| `auth/saml.rs` | `decode_assertion` (base64), `parse_assertion` -> `Assertion { roles: Vec<SamlRole>, session_duration }`, `pick_role`, `duration_seconds`, `sts_body`, `parse_sts`, `assume_role_with_saml` (unsigned POST) |
| `check.rs` | `kludge cloud check`: resolve credentials, probe S3 / DynamoDB / Valkey read-only (`run_with(.., conns, ValkeyPick)`; `ELASTICACHE_CACHES` entries are `aws:<name>` targets), `Report::render` / `exit_code` |
| `connections.rs` | Valkey connections: `ValkeyConn { name, auth: ConnAuth::{Manual, Aws}, host, port, user, password, tls, iam, timeout_ms, db, cache, serverless }` (`new`, `from_url`, `checked`, `apply`, `display`, `to_json` / `from_json` with the v1 migration), `mask_url`, `PASSWORD_KEPT`, `DEFAULT_PORT` / `DEFAULT_TIMEOUT_MS` / `TIMEOUT_RANGE`, `ConnAuth::{section, SECTIONS, infer, parse}` (`aws` / `manual`), `ConnStore` (`cloud/valkey`: `list` / `get` / `save` / `remove` / `replace`), `entries` / `resolve` / `PROFILE_CONN`, `generation()`, the one-time conversion: `convert_aws_rows(conns, envs)` -> `Conversion` (`note`), `CONVERTED_MARKER` |
| `aws.rs` | `Access` (env + creds for one call; `region()`, `region_for(service)`), `AwsRequest` (sign + send), the lazy process-wide `reqwest::Client` |
| `scoped.rs` | Resource-scoped browsing: `split_names`, `bucket_name`, `configured_buckets` / `configured_tables`, `prefix_account` / `prefix_buckets`, `is_access_denied`, `hint`, `list_buckets` / `list_tables` (what the `S3Buckets` / `DdbTables` jobs run) |
| `valkey.rs` | RESP `encode` / `decode`, `Target` / `target_from_env`, `KvBrowser` (+ `typed_fast` / `meta_fast`, default `None`), `inspect` (JSON body: value search, export), `inspect_typed` (fast path, else `inspect_typed_serial`) / `typed_page` -> `Typed { kind, ttl, encoding, memory, len, shape: Shape, next: Option<PageAt> }`, `meta_batch` (the badges), `badge`, `TYPED_PAGE` (200) / `STREAM_LAST` (100), `Conn::pipeline`, `RealValkey` (the pool: `Slot::{List, Detail}`, `command` / `command_on` / `pipeline`, `connects`, `entries`, `POOL_IDLE`), `typed_on` (the two-pipeline detail); `#[cfg(test)] fake` (the loopback fake Valkey of every type, many connections, `MEMORY` refused; `serve_with(keys, latency)` -> `Fake { port, log, batches, accepts }`); `pipeline_tests`; the cluster routing (`Mode`, per-node `NodeConns`, `run` split by node + redirects, `scan_page` over every primary, `ScanCursor`), `RealValkey::age_topologies` (tests) |
| `valkey/cluster.rs` | Valkey Cluster, pure: `crc16` / `key_slot`, `key_of` (the key table), `Node`, `Redirect` / `parse_redirect`, `parse_slots` -> `Topology`, `TOPOLOGY_TTL`, `MAX_REDIRECTS`; `#[cfg(test)] slots_reply` |
| `valkey/cluster_fake.rs`, `valkey/cluster_tests.rs` | `#[cfg(test)]`: the loopback fake cluster (seed + primaries, layouts, `ASK` / `MOVED` / ring) and the routing tests - see "Valkey Cluster" |
| `filter_expr.rs` | DynamoDB condition expressions typed with literals: `parse` -> `Cond` (`Operand`, `Lit`, `Seg`, `Cmp`, `Func`), `render` with `Placeholders` (`#n` / `:v`, or `#k` / `:k` for a key condition), `compile` -> `Compiled { expression, names, values, cond, source }`, `matches` (evaluates a `Cond` on a DynamoDB-JSON item: the mocks) |
| `s3.rs` | `ObjectStore` (+ `probe`, default over `list`), `parse_buckets` / `parse_list` / `parse_error` / `error_line`, `request` / `list_request` / `probe_request`, `RealS3` |
| `dynamo.rs` | `TableStore`, `TableDesc` (+ `indexes: Vec<IndexDef>`, `attr_types`, `keys_of(index)`, `attr_type`), `ItemSource::{Scan(Option<Compiled>), Query(QuerySpec)}`, `QuerySpec`, `scan_body` / `query_body` (the request bodies; the mock logs them), `parse_tables` / `parse_describe` / `describe_table` / `parse_items` / `parse_error` / `error_line`, `plain` / `plain_item` / `key_of` / `summary`, `RealDynamo` |
| `jobs.rs` | `ViewId` (`Valkey S3 Dynamo Vault Lambda Adapt`; `DIGITS` 5), Valkey's connect sample `Job::KvDiscover { pick }` -> `Outcome::KvDiscover { page, pick }` (one `SCAN` page), Lambda: `Job::Lambda { request, work: LambdaWork::{List, Function, Versions, Aliases, Policy, Logs { lines }} }` -> `Outcome::Lambda { request, work, result: Result<LambdaData::{Functions { list, configured }, Function, Versions, Aliases, Policy, Logs}, String> }` (`lambda_work`, `cached_functions`), Vault: `Job::Vault { request, work: VaultWork::{Top { fresh }, List { path }, Secret { path, version }} }` -> `Outcome::Vault { request, work, result: Result<VaultData::{Top { lease, list }, Keys, Secret { data, meta }}, VaultError> }` (`vault_work`), `Job` (`KvMeta { keys, cancel }`, `KvInspect { key, request }`), `Outcome` (incl. partial `Progress` / `KvValueHits`; `KvMeta { meta, skipped }`, `KvDetail { request, .. }`), `execute(job, b, a, cwd, progress)`, `cached_buckets` / `cached_tables` (the hub's list cache), page / batch constants, `text_of`, `item_row`; Adapt: `Job::Adapt { tag: AdaptTag::{Open, Tables, Part}, work: AdaptWork::{Query, Get, Tables, Hash} }` -> `Outcome::Adapt { tag, result: Result<AdaptData::{Items, Got, Tables, Hash}, String> }` (`adapt_work`) |
| `adapt.rs` | The Adapt model: `Role` (`suffix`, `key`, `label`), `AdaptConfig::from_env` (overrides), `PROFILE_KEYS`, `discover` -> `Tables` (`of`, `failed`), `key_parts`, `Hash` (`provider_id`, `metadata_version`), the requests (`key_query`, `versions_query`, `runtime_query` + `RUNTIME_FIELDS`, `installs_query`, `rbac_key` / `install_key` / `user_key`), `LATEST_VERSION` / `is_latest` / `version_label`, `Runtime` / `Install` / `RoleUsers` / `roles` / `notify_ids`, `Loaded`, `Tags` / `people`, `jwt_claims` / `shown_claims` / `mask_user` / `Person` / `MASKED` / `epoch_ms`, `health` (`Facts` -> `Flag { Level, text }`), `age` / `ago` / `stamp` / `when`, `mapping_keys` / `mapping_text` / `mappings_doc` / `unified`; tests in `adapt/tests.rs` |
| `views/vault.rs` | `VaultView`: `set_config`, `header`, `prompt_app` / `add_app` / `forget_selected`, the tree (`Node`, `walk`, lazy `Folder`s, `expanded`, `visible` via `Pane::set_only`), the secret (`Open`: `revealed`, `all`, `showing_meta`; `secret_text`, `title`, `meta_line`, `meta_doc`, `redraw`), `detail_key` (`v V Y m [ ]`), `yank`, `step`, `leave_secret`, `MASK`, `DIVIDER`, `FORBIDDEN` |
| `mock/vault.rs` | The fake Vault on loopback (std threads, `connection: close`): `vault_fake(VaultState)` -> `FakeVault { address, log, state }` (`lines`, `count`, `logins`), `VaultState` (`sample`: `ap000001` / `ap000002` under `plat/`, a deleted version; `wide(n, per)`; `top_forbidden`, `forbidden`, `lease`, `renewable`, `server_id`, `role`), `vault_env`, `VAULT_SECRET` / `VAULT_ROLE` / `VAULT_ROLE_ARN`; re-exported from `mock` |
| `views/` | `View` trait (+ `initial_act`, `widths`, `moved`, `left_back`, `filter_changed`, `wanted`, `busy`) + `Base` (left / mid `Pane`, `detail`, `Focus` = Left / Middle / Detail, loaded, loading, paging, load_all), `Act` (+ `Batch`, `Show(ViewId)`), `FormKind` (+ `DdbQuery`, `is_write`), `count`; `adapt.rs` (`AdaptView`: `request_open`, `Open` (the provider's stores), `Section`, `Item`, `items_of`, `detail_of`, `diff` / `pop_drill`, `combined`, `header`, `README_WIDTH`); `valkey.rs` (the namespace tree: `NsNode`, `add_to_tree`, `tree_rows` -> `TreeRow`, `glob_escape`; keys, badges per screenful, `request_detail`, `PREVIEW_DELAY`, `ValueSearch`, `key_row`, `meta_line`), `s3.rs` (buckets, prefixes with a scroll stack), `dynamo.rs` (tables, items, `source`, the query form: `qf`, `query_form`, `sync_query_form`, `spec_from_form`, `key_literal`) |
| `window.rs` | `Pane` (windowed list; lowercased `hay` per row; incremental live filter; `only` restriction; `Prompt` row; `footer` on the bottom border), `sanitize`, `border` |
| `detail.rs` | `Detail`: the response viewer over `kludge_buffer::json_view` (`JsonDoc` + `DocView`), meta line, raw form (`r`), `.` path filter thread, S3 `Ranged` reads, a Valkey `KvTable` (`cell`, `TABLE_HEAD`, `CELL_MAX`; `.` row filter, `Enter` zoom, `m` -> `DetailAct::MoreKv`); `DetailAct` |
| `export.rs` | `ExportSpec`, `Format`, `run` (create_new / overwrite, cancel, progress), CSV / JSON lines writers, `ExportForm` (path + choices chooser), `Pending`, `resolve`, `file_name` |
| `mock.rs` | Adapt: `adapt_mocks(n, readme)` (n providers over the five `alpha-adapt-*` tables + their hashes `adaptv2:dev:<name>`, `adaptv2:dev:not-a-provider`, `config:flag`, users `a000001`..`a000003` / `a000005`; the health cases on the first six), `adapt_env`, `adapt_provider`, `adapt_key`, `adapt_user`, `adapt_jwt`, `adapt_table(role)`, `to_item` / `to_av`, `ADAPT_DEPLOYMENT` / `ADAPT_NS` / `ADAPT_NOT_A_PROVIDER`; `MockDynamo::query` honours `ProjectionExpression`, `get_item` logs `GetItem <table> <key>`; `MockKv` logs `TYPE` / `HGETALL` / `HGET`. `MockKv` (`get_delay`; `typed()` adds a stream and 450-element collections; ranges honoured) / `MockS3` / `MockDynamo` (`add_table`, `add_described`, `bodies()`: every `Scan` / `Query` body; a filtered scan and a query evaluated with `filter_expr::matches`, sorted by the sort key, `ScanIndexForward` honoured), `orders_fixture` (a `DescribeTable` with two GSIs and an LSI + 250 items), call logs (`MockS3::writes` / `MockDynamo::writes`: the `Put` / `Delete` / `PutItem` / `DeleteItem` lines in them - kludge-core's CLI verbs assert 0), `Mocks` (`sample`, `typed`), `configured_env`, `Down`, `MemStore` (an in-memory `KvStore`), `login_script` / `script_runs` (a counting `CLOUD_LOGIN_CMD`), `Mocks::once` (the shared `ValkeyOnce`: one "process" per `Mocks`) - not `cfg(test)`: kludge-core's tests and glyph guard use them |

## Credentials

- **Inputs** (`auth::PROFILE_KEYS`): the active profile's `env` part,
  its `http` part as the fallback for a key the env part lacks or leaves
  empty (`CloudEnv::get`). `AWS_REGION` (or its alias
  `AWS_DEFAULT_REGION`: `CloudEnv::region`); `AWS_S3_REGION` /
  `AWS_DYNAMODB_REGION` / `AWS_LAMBDA_REGION` (Lambda and its logs)
  override it per service
  (`CloudEnv::service_region`; `Access::region_for(service)` = the
  override, else `Access::region` = the credentials' region, else the
  profile's) - S3 and DynamoDB build the endpoint host and sign with
  `region_for`; Valkey's IAM token keeps `region()`. Every key the tab
  reads is in `PROFILE_KEYS` (the regions, `S3_BUCKETS` ... included):
  `adopt_env` compares their fingerprint, so a change resets the views.
  Test: `aws::tests::regions_per_service_and_the_session_token` (the
  alias alone, the overrides in the host and the credential scope, and
  `AWS_SESSION_TOKEN` from static keys as `x-amz-security-token`).
- **Source** (`source_for` / `source_in(env, cwd)` — the tab passes
  `ctx.cwd()`): `AWS_ACCESS_KEY_ID` set -> `StaticKeys` (+
  `AWS_SECRET_ACCESS_KEY`, optional `AWS_SESSION_TOKEN`; never expire);
  else `CLOUD_LOGIN_CMD` set -> `AccountLogin` over `CommandExchange`
  (an explicit override); else `CLOUD_LOGIN_URL` set -> `AccountLogin`
  over `PingSamlExchange` (`name` `ping`, `origin` `CLOUD_LOGIN_URL`,
  `label` `ping (CLOUD_LOGIN_URL)` - what `kludge cloud check` prints;
  `CredentialSource::label` / `TokenExchange::label` default to the
  name); else none.
- **"Not configured" guidance** (`auth::not_configured_reason(env)`):
  the case in words, keys only, never a value, ASCII - account fields
  (`CLOUD_USER/...`) set without a login (`... are set but no login is:
  set CLOUD_LOGIN_URL (your Ping SSO URL) or CLOUD_LOGIN_CMD (a login
  command), or AWS_ACCESS_KEY_ID + AWS_SECRET_ACCESS_KEY for static
  keys`); `AWS_ACCESS_KEY_ID` without `AWS_SECRET_ACCESS_KEY`;
  `CLOUD_LOGIN_URL` without `CLOUD_USER` / `CLOUD_PASSWORD` (names which);
  credentials but no `AWS_REGION`; nothing set (`SOURCE_KEYS`: the Ping
  URL, the command, static keys). A missing region rides along on the
  first two; each ends with where the keys go (`[env]` of the active
  app profile, `[http]` read too); empty when nothing is missing. The
  "not configured" screen (word-wrapped), `StaticKeys`' `NotConfigured`
  error (so the status / auth note says it) and `kludge cloud check`'s
  credentials `skip` line all use it.
- **`CommandExchange`** runs `CLOUD_LOGIN_CMD` through `sh -c` on a
  worker (stdin null, `kill_on_drop`, 60 s timeout - both pipes drained as they fill (`drain`), so a timeout keeps the redacted stderr printed so far, e.g. an MFA prompt waiting on /dev/tty; `auth::source_timed` takes another timeout - the profile's env
  part applied, the five resolved values also exported as `CLOUD_*` /
  `AWS_REGION` env vars) with `{user} {password} {region} {role}
  {account}` single-quoted in one pass - except `{password}`, which is
  `"$CLOUD_PASSWORD"` so the password is never in `sh`'s argv (7.0;
  test `the_password_is_never_in_the_command_line`). stdout must be the AWS
  `credential_process` JSON (`AccessKeyId`, `SecretAccessKey`, optional
  `SessionToken`, `Expiration` RFC3339 or epoch; the `{"Credentials":…}`
  shape from `aws sts assume-role` is accepted; key names matched
  ignoring case / `_` / `-` / an `aws` prefix). No `Expiration` ->
  now + `CLOUD_TOKEN_TTL_MIN` (55). Errors carry the exit code and
  stderr tail with the password masked; stdout is never quoted. A
  missing placeholder value is `NotConfigured` naming the key and
  nothing runs. Add an HTTP variant by implementing `TokenExchange`.
- **`PingSamlExchange`** (`auth/ping.rs` + `auth/saml.rs`; inputs
  `CLOUD_LOGIN_URL CLOUD_USER CLOUD_PASSWORD AWS_REGION
  AWS_DEFAULT_REGION CLOUD_ROLE CLOUD_ACCOUNT CLOUD_TOKEN_TTL_MIN
  STS_ENDPOINT`, so any of them in the cache print). Before anything is
  sent: a missing `CLOUD_USER` / `CLOUD_PASSWORD` is `NotConfigured`
  naming it, a URL that isn't `http(s)://` too, a bad
  `CLOUD_TOKEN_TTL_MIN` as for the command. Then, on the worker:
  - **HTTP**: one `reqwest::Client` per login, `redirect::Policy::none()`,
    30 s (`PING_TIMEOUT`), reqwest's default TLS (the system's - native-tls - in the full build, where fastembed turns `default-tls` on; rustls in the slim one; certificates checked either way). `PingSession::go` follows up to
    `MAX_REDIRECTS` (10) by hand - 303, and 301 / 302 after a POST,
    become a GET without body - and keeps a hand-rolled `Jar` (no
    reqwest `cookies` feature): `Set-Cookie` name=value by host,
    `Domain=` widens to subdomains, `Max-Age<=0` / a 1970 `Expires`
    deletes; paths and dates otherwise ignored. A UA and an HTML
    `Accept` are sent. A non-2xx final page is an error with its title.
  - **HTML** (no crate): comments / `<script>` / `<style>` bodies are
    dropped first (`<noscript>` kept: Ping's resume button lives
    there); a flat tag tokenizer (quote-aware); `<form>` (id, name,
    action, method default `get`) collects `<input>` (type default
    `text`, `checked`) and the names of `<select>` / `<textarea>`; an
    unclosed form ends at the next. Entities `&amp; &lt; &gt; &quot;
    &apos; &nbsp;` and numeric decoded. `resolve(base, href)`:
    absolute, `//host`, `/path`, `?query`, relative with `.` / `..`;
    fragments dropped; `javascript:` and other schemes refused.
  - **The page loop** (`saml_response`), on each page in this order: an
    input named `SAMLResponse` -> done (whitespace stripped; empty is an
    error). A form with a password input (`type=password` or `pf.pass`)
    -> post `login_fields` (the password input's name, else `pf.pass`;
    `pf.username` or the first typed text/email field, else
    `pf.username`; every hidden field; an unchecked box left out;
    `pf.ok=clicked`); a password form *after* that is `REJECTED`. An
    identifier-first form (a `subject` field and nothing else typed),
    once, before the password -> `subject=CLOUD_USER`. A second-factor
    page (`second_factor`: a typed field whose name contains `otp
    passcode pingid totp mfa verification token`, a hidden
    `isWebAuthnSupportedByBrowser` / `deviceId` / `device`, a form
    id/name with `otp` / `device`, a `pf.adapterId` form asking for a
    typed field, or page text with `verification code`, `one-time`,
    `approve`, `pingid`, `authenticator`, `passcode`) -> refused. A
    pass-through form (no typed field: Ping's resume / `pf.ok` pages,
    SAML relays) -> submitted with its fields, at most `MAX_HOPS` (6).
    Anything else -> "unexpected Ping page". GET forms submit as a
    query.
  - **SAML**: base64 (the `base64` 0.22 already in the tree) -> XML
    (`roxmltree`); every `Attribute Name=".../SAML/Attributes/Role"`
    value `role-arn,provider-arn` in either order (dupes dropped),
    `.../SessionDuration`. `pick_role(roles, CLOUD_ROLE, CLOUD_ACCOUNT)`:
    the role as a name (case ignored; the last segment or the whole
    `path/name`) or a full ARN, the account with dashes / spaces
    stripped; every key that is set must match; exactly one hit wins,
    neither set and one role offered wins; else an error listing
    `account/name` pairs.
  - **STS**: `POST <endpoint>` form-encoded `Action=AssumeRoleWithSAML
    Version=2011-06-15 RoleArn PrincipalArn SAMLAssertion
    DurationSeconds`, **no SigV4**. Endpoint `STS_ENDPOINT`
    (`aws::split_endpoint`, the tests' fake) else
    `https://sts.<region>.amazonaws.com/` (`.com.cn` for `cn-*`; the
    global one for an empty region). Duration `CLOUD_TOKEN_TTL_MIN`*60,
    else the assertion's SessionDuration, else 3600, clamped to
    900..=43200. `parse_sts`: `AccessKeyId SecretAccessKey SessionToken
    Expiration` (RFC 3339 via `command::parse_rfc3339`) -> `Creds`
    (`Token`, the expiry STS gave); an `<Error>` -> `Code: Message`.
  - **Errors** (`AuthError::Failed`, so shown as `credentials: <msg>`),
    every one passed through `scrub` (the password and the assertion
    masked, non-ASCII -> `?`); page text is cut to 120 chars, URLs
    lose their query (`where_of`), reqwest errors `without_url`:
    `Ping rejected the login (user or password)`;
    `Ping asks for a second factor (form fields: <names>; page: <title>)
    - not supported yet` (or `(form <id>)`, `(page text mentions
    `<marker>`)`); `unexpected Ping page: <title | first 120 chars |
    (empty page)>, form fields: <names | none>`; `Ping login stopped
    after 6 pass-through pages without a SAMLResponse (last: <title>)`;
    `Ping redirected more than 10 times (last: <url>)`; `Ping answered
    HTTP <n> at <url> (<title>)`; `Ping answered HTTP <n> without a
    Location at <url>`; `Ping request to <url> failed: <cause>`; `Ping
    sent an empty SAMLResponse`; `the SAMLResponse Ping sent is not
    base64` / `not UTF-8 XML` / `is not XML (..)`; `the SAML assertion
    is encrypted: ...`; `the SAML assertion offers no AWS role (no
    <attr> attribute)`; `the SAML assertion's N role value(s) are not
    `role-arn,provider-arn``; `the SAML assertion offers N roles: set
    CLOUD_ROLE (a role name or ARN) and/or CLOUD_ACCOUNT to pick one:
    <a/r>, ...`; `N roles in the SAML assertion match: set CLOUD_ROLE
    ... and CLOUD_ACCOUNT to pick one: ...`; `no role in the SAML
    assertion matches <keys>; offered: ...`; `STS AssumeRoleWithSAML
    failed: <Code>[: <Message>]`; `STS AssumeRoleWithSAML answered HTTP
    <n> without XML`; `STS AssumeRoleWithSAML answer (HTTP <n>) has no
    <field>`; `STS AssumeRoleWithSAML request failed: <cause>`.
  - **Unverified**: written against saml2aws's provider and Ping's
    documented pages, not a live Ping; the error texts exist so the
    first real run says what to adapt.
- **The logout counter** a `CredCache` compares is its `generation()`:
  `kludge_storage::cloud_creds_generation` unless a test sets its own
  (`with_generation`, `#[doc(hidden)]`); the tab's `auto_after` reads
  the same. That counter is process-wide, so other tests in the binary
  that remove stored credentials bump it; the login tests give their
  caches a fixed counter (`|| 0`) - a bump between a login and the
  polls after it voids `auto_after` and the memory entry and starts a
  second login (`a_short_token_does_not_loop_the_login` flaked that way
  under full-workspace load).
- **The memory rule's sweep** (`CloudHub::sweep_expired`, the server's
  5-minute `cloud` job): an expired credential set, or one unused for
  24 hours, or one a logout made stale (`CredCache::sweep_expired`;
  `try_lock`, a lookup in progress skips the round); Vault tokens whose
  lease ran out, or a lease-less one older than 24 hours
  (`VaultHub::sweep_expired`); Valkey pool entries idle past `POOL_IDLE`
  and not in use (`RealValkey::sweep_idle`: the socket closes, the next
  call connects again); table lists past `LIST_TTL` (`ListCache::sweep`).
  Before, each went only when the same key was looked up again.
  Secrets are plain `String`s (no zeroize in the tree): a swept value is
  freed, not wiped. Tests: `auth::tests::sweep_drops_expired_and_day_unused_sets_and_keeps_a_used_one`,
  `vault::tests::the_sweep_drops_expired_and_day_old_tokens`,
  `valkey::..::the_sweep_closes_an_idle_pool_entry_and_the_next_call_reconnects`,
  `hub::tests::the_sweep_drops_stale_listings_only`.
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

- **`KvBrowser`**: `ping`, `scan`, `key_type`, `ttl`, `get`, `hgetall`, `hget`
  (default: over `hgetall`; `RealValkey` sends `HGET`),
  `lrange`, `smembers`, `zrange` (WITHSCORES), `info`, and (default
  impls answering an error, so `Down` and older mocks need nothing)
  `object_encoding`, `memory_usage`, `len` (`HLEN` / `LLEN` / `SCARD` /
  `ZCARD` / `XLEN` / `STRLEN` by type), `sscan`, `xrevrange`. `inspect`
  composes TYPE + TTL + the read for the type (collections capped at
  1000): a string as stored, a collection as JSON in server order (hash
  object, list array, set sorted array, zset `[{"member","score"}]`) -
  what the value search and the export use. `inspect_typed` is the
  detail's: TYPE + TTL, then `OBJECT ENCODING` / `MEMORY USAGE` / the
  length (each `.ok()`: a refusal is skipped), then the first page in
  the type's `Shape` - `Text` (`GET`), `Hash` (`HGETALL`, whole), `List`
  / `Zset` from rank 0 (`LRANGE` / `ZRANGE WITHSCORES`, `TYPED_PAGE`
  200), `Set` (`SSCAN COUNT 200`, up to 10 calls to fill a page),
  `Stream` (`XREVRANGE + - COUNT 100`), `Other` (gone / unknown) - and
  `next: Option<PageAt::{List(rank), Set(cursor), Zset(rank)}>`
  (`typed_page` reads the page at one: `m`). A client that pipelines
  answers `typed_fast` / `meta_fast` (`RealValkey`); the mocks and
  `Down` answer `None` and the free functions ask call by call
  (`inspect_typed_serial`, `meta_batch`'s loop) - see "Valkey
  pipelining and the pool".
  Target: `VALKEY_URL` (`redis://` / `rediss://`, `user:pass@`, `/db`)
  wins; else `VALKEY_HOST` / `VALKEY_PORT` / `VALKEY_USER` with the IAM
  token as the `AUTH` password (`VALKEY_CACHE`, default the host's first
  label; `VALKEY_SERVERLESS`; TLS unless `VALKEY_TLS=false`).
  `VALKEY_TIMEOUT_MS` (100..=120000, default 5000; `Target::timeout`)
  bounds the TCP connect, the TLS handshake and every read (was a fixed
  15 s).
  `RealValkey` is the server-wide pool (one per `CloudHub`): an entry
  per connection fingerprint with a list and a detail connection per
  node it reached, reopened after an I/O error (a server error reply,
  a redirect included, keeps it); a cluster is routed per slot - see
  "Valkey Cluster". `scan` takes and returns a `ScanCursor`.
- **`ObjectStore`**: `list_buckets`, `list` (prefix, delimiter,
  continuation), `head`, `get_range`, `put` (<= 5 MB), `delete`,
  `probe` (`ListObjectsV2 max-keys=1`, `kludge cloud check`; the
  default impl is `list` - the mocks' - `RealS3` sends `probe_request`).
  Virtual-hosted endpoint; path-style for dotted bucket names and for
  `S3_ENDPOINT`.
- **`TableStore`**: `list_tables`, `describe`, `scan` (with an optional
  `&Compiled` filter), `query` (`&QuerySpec`), `get_item`, `put_item`,
  `delete_item`. Items stay DynamoDB JSON on the trait; `plain_item`
  for display. `DYNAMODB_ENDPOINT` overrides. The bodies are
  `scan_body` (`FilterExpression` + names + values when filtered) and
  `query_body` (`KeyConditionExpression`, names, values,
  `ScanIndexForward`, `Limit`, + `IndexName`, `FilterExpression`,
  `ConsistentRead`, `ProjectionExpression` (`QuerySpec::projection`,
  `#p..` names), `ExclusiveStartKey` when set).
- **Errors** are one line, `s3 <status> <METHOD path>: <Code>: <Message>
  (request id <id>)` (`s3::error_line`: the `x-amz-request-id` header,
  else the body's `<RequestId>`) / `dynamodb <status> <Op>: <Code>:
  <message> (request id <id>)` (`dynamo::error_line`, the
  `x-amzn-requestid` header). Nothing else from the response is quoted.

## Resource-scoped browsing (`scoped.rs`)

For a role that may read some buckets / tables but not list them.
`named_buckets` / `named_tables` (`Named { names, key }`) is the one
resolver: `S3_BUCKETS` (comma or newline separated, `split_names`;
`bucket_name` drops `s3://` and `/`; repeats dropped), else
`AWS_S3_BUCKET_PREFIXES` expanded - each prefix `<prefix>-<account>-
<region>` (`ACCOUNT_KEYS` = `AWS_S3_ACCOUNT`, `AWS_SAML_ACCOUNT`,
`CLOUD_ACCOUNT`, the first set, dashes / spaces dropped; region
`AWS_S3_REGION`, else `us-east-1`); a prefix that cannot expand is the
error, never a listing. Tables: `DYNAMODB_TABLES`, else
`AWS_DYNAMODB_TABLES`. Only a profile naming none gets `ListBuckets` /
`ListTables` (20 pages); refused, `bucket_listing_error` /
`table_listing_error` name both keys (v5.18.0: the prefixes and the
legacy tables used to apply only after a refused listing, and a work
role must never list). Every caller goes through it:
`scoped::list_buckets` / `list_tables` (the `S3Buckets` / `DdbTables`
jobs - the panes - and Adapt's table discovery), `check`, `kl cloud s3
ls` / `ddb ls`, completions. The outcomes are
`Outcome::S3Buckets { buckets, configured }` / `DdbTables { page,
configured }`; the views keep `configured` and the left title reads
`buckets N (configured)` / `tables N (configured)` (one space: the
left pane is 24 cells at 120 columns). Opening goes through the
normal calls, each error through `scoped::hint(err, permission,
resource)` (appends `- hint: the role needs <perm> on <res>` on an
access refusal only): `S3List` `s3:ListBucket` on the bucket, `S3Open`
(`HEAD` + ranged `GET`) `s3:GetObject` on `s3://b/k`, `DdbOpen` scan
`dynamodb:Scan`. A refused `DescribeTable` in `DdbOpen` is not fatal:
a `TableDesc` with no keys (status `?`, `raw` names the refusal) and
the scan goes on; another describe error stops it. `kludge cloud
check` (`check::run_with`): named buckets -> `ObjectStore::probe`
on the first (`ListObjectsV2 s3://<b> (<KEY>, first of N): K
key(s)`, `<KEY>` the key that named them), named tables -> `describe`
of the first (`DescribeTable <t> (<KEY>, first of N): <status>, <n>
items`), failures hinted; a bad prefix fails the s3 line. The keys are profile keys (`PROFILE_KEYS`)
and `S3_BUCKETS` / `DYNAMODB_TABLES` are seeded empty
(`CLOUD_SEED_KEYS`; `EnvStore::seed_cloud_keys`' `cloud_keys_v3`
marker adds them to older profiles once). `MockDynamo::describe` logs
`DescribeTable <t>`. Tests: `scoped::tests::*` (parsing, the prefix
expansion with each account key and the default region, configured
lists never calling the listing, the `AccessDenied` fallbacks and
another error surfacing, the hint), `tests::configured_buckets_and_
tables_list_without_listing`, `tests::a_refused_configured_resource_
names_the_permission`, `check::tests::configured_resources_are_probed_
instead_of_the_lists`, `s3::tests::error_lines_carry_the_code_and_
request_id`, kludge-core's `cloud_cmd::tests::valkey_cache_flag_and_
the_scoped_check`.

## Valkey connections (`connections.rs`)

Rows in `cloud/valkey` (key = the lowercase alias; `profile` is taken),
entered field by field (the Redis VS Code extension's shape), v2:
`{v: 2, name, auth: "aws"|"manual", host, port, tls, timeout_ms}` plus
`user`, `password` (not with `iam`), `db` when set, `iam` (bool) on
`aws` rows only, and `cache` (string) on `aws` + `iam` rows that set
one - omitted when `None`; a row without it reads `None` (no version
bump: the field is optional). **Migration:** a v1 row `{name, url, auth:
"url"|"aws"}` (no `host`) is read by `ValkeyConn::from_url` (manual:
`valkey::parse_url`; aws:
`[rediss://|redis://][user[:password]@]host[:port]`, TLS forced on) -
lazily: the next save writes v2; nothing is rewritten on read. A v1
`aws` row gets `iam = true` exactly when it has a user and no password
(that row minted an IAM token before; a v1 aws url could not hold a
password), else `false`; a v2 row without `iam` reads `false` (its
password, if any, kept); `iam` on a `manual` row is ignored.
`from_url` itself always gives `iam = false` (the CLI's `--iam` sets
it). `checked()`: alias (profile-style name, lowercase, not
`profile`), host (non-empty, no `://` / `/` / `@` / whitespace), port
!= 0, timeout in `TIMEOUT_RANGE`; empty user / password / cache -> none;
a cache with `/ @ :` or whitespace is refused (`cache name: ...`);
`aws` drops db and sets `tls`, and drops the password when `iam`;
`manual` clears `iam`; no `iam` drops the cache. A connection is applied as an **override of the
profile's `VALKEY_*` keys** (`ValkeyConn::apply` ->
`CloudEnv::with_overrides(drop, add)`), so `target_from_env`,
`needs_creds`, `RealValkey` and the checks see one `CloudEnv` and
nothing downstream changed: `manual` -> `VALKEY_URL` built from the
fields (`redis[s]://`, user / password percent-encoded, `/db`; every
other `VALKEY_*` dropped); **`aws` without `iam` (the default)** -> the
same `VALKEY_URL` path, `rediss://` always (TLS forced even on a
hand-built row), user / password optional (a password alone -> `AUTH
password`; both empty -> no `AUTH`), no AWS credentials (`needs_creds`
false: the session token is for S3 / DynamoDB only); **`aws` + `iam`**
-> `VALKEY_HOST` / `VALKEY_PORT` / `VALKEY_TLS=true`, `VALKEY_USER`
from the connection, else the profile's (else an error naming both),
the profile's `VALKEY_CACHE` dropped and the connection's `cache`
added as `VALKEY_CACHE` when set (so `target_from_env` signs
`sigv4::elasticache_token` for it; without one, the host's first
label - the pre-`cache` behaviour), `VALKEY_SERVERLESS` kept from the
profile; the IAM token is the
existing presign. All set `VALKEY_TIMEOUT_MS`. A user with no password
is written `u:@` (a lone `u@` is a bare password in a URL) and
`parse_url` reads an empty password as none, so it sends no `AUTH`.
`display()` = `host:port[/db][ tls][ iam][ cache <name>][ serverless]` (the list
row; never a secret; `Debug` neither). **`serverless`** (`aws` + `iam`
only; `checked()` drops it otherwise; JSON `"serverless": true`
written only when on, absent = false, no version bump) adds
`VALKEY_SERVERLESS=true` in `apply` (the token gets
`ResourceType=ServerlessCache`); off, the profile's
`VALKEY_SERVERLESS` is kept - the fallback for old setups. The form's
`serverless` toggle is index 10 (`conn_field::SERVERLESS`, disabled like
`cache name`), prefilled on `n` from the profile's flag; the CLI is
`--serverless` (`--aws --iam` only; `list` appends `serverless`).
Tests: `connections::tests::serverless_signs_a_serverless_token`,
`tests::the_connection_form_takes_serverless_for_aws_iam`,
kludge-core's `cloud_cmd::tests::valkey_serverless_flag`. Test:
`connections::tests::the_cache_name_reaches_the_iam_token` (cache name
!= the host label reaches the token, an old row falls back, non-IAM
rows drop it, bad names refused). The profile's own
`VALKEY_URL` / `VALKEY_HOST` (+ port / user) is the implicit `profile`
connection - legacy: `VALKEY_URL` is no seeded key any more, so it shows
only when the profile really sets one (`CloudEnv::get` reads an empty
value as unset) - (`entries` lists it first; `resolve(env, conns,
"profile")` is the env as is).

**Since v3.32 the stored rows are `[manual]` ones**; the `[aws]`
section is the profile's `ELASTICACHE_CACHES` (see "ElastiCache caches
are named in the profile" below). What follows
about stored `aws` rows is how such a row still reads and connects
until the one-time conversion removes it (`convert_aws_rows`), and what
`ValkeyConn` with `ConnAuth::Aws` + `iam` still is: the connection an
`[aws]` row makes (`elasticache::to_conn`).

**Two sections.** `ConnAuth::Aws` is `[aws]` (ElastiCache, TLS always:
the typed password - the cluster's auth token -, or with `iam` the IAM
token signed with the profile's cloud credentials), `ConnAuth::Manual` is
`[manual]` (user / password typed, TLS toggle; no AWS); the stored
`auth` is `"aws"` / `"manual"` (`parse` takes the v1 `url` too).
`ConnAuth::infer(url)` (the CLI's url form without a flag):
`user:pass@` or a `redis[s]://` URL with no user = manual; a bare
`host[:port]` or `scheme://user@host` (the IAM user) = aws.
`ConnEntry.auth` is a `ConnAuth`; the `profile` entry's is `Manual` for
`VALKEY_URL`, `Aws` for `VALKEY_HOST`.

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
focuses the keys (the same connection again hands the new view the group
listed now, `ValkeyView::prefer_group`; see "What a connect lists"); the
status row adds `valkey:<name>`. The view
(`ValkeyView::set_conns`) lists, whenever there is any entry, `[aws]  N`
and `[manual]  N` headers (`LeftRow::Section`, both always shown, in
`ConnAuth::SECTIONS` order) each followed by its `  @ name  shown` rows,
then - connected, or with no connection list at all - `* all keys` and
the namespaces (`LeftRow::{Section, Conn, Ns}`); the cursor starts on a
connection, not a header (`Enter` on a header is a note). Nothing
connected focuses the left pane and the middle says `(not connected)
Enter on a connection connects  n adds one`. Keys on the left pane: `n`
(the form, fields in `conn_field` order: `alias`, `section` (a
`Form::choice` aws | manual, prefilled from `selected_section()` - the
header or connection under the cursor -, else manual), `host`, `port`
(6379), `user`, `password` (masked), `timeout ms` (5000), `TLS` (a
`Form::toggle`), `IAM auth` (a toggle, off), `cache name` (index 9,
after the toggles so the older indices hold); `sync_conn_form` after
every key, in aws: forces + disables `TLS` ("aws: always on"), enables
`IAM auth`, disables `password` ("- IAM token -") while it is on and
`cache name` ("IAM auth only") while it is off;
in manual: re-enables `password` / `TLS`, turns `IAM auth` off and
disables it and `cache name` ("manual: n/a" - `Form` has no hidden
fields); `conn_from_form` takes the cache only with IAM on (test:
`tests::the_connection_form_takes_a_cache_name_for_aws_iam`);
`conn_from_form` validates (port / timeout parse, IAM with an empty
user -> `user: IAM auth signs the token for a user - type it`,
`checked()`, a taken alias) and an error goes to `Form::set_status`
with the form kept open;
the note is `saved Valkey connection <name> [<section>]`), `e` (the
same form prefilled, the password as `PASSWORD_KEPT` - submitted
unchanged it keeps the stored one; `db` is not in the form and is kept;
on `profile`: `TabAction::OpenTabAt` to Settings), `d` (`Mode::ConnDelete`, `y`),
`Enter`. With stored connections the Valkey view never shows the "not
configured" screen (a connection's problem goes to the status line);
without any it says `No Valkey connection yet.`, explains `n` and the
two sections (and the CLI) - not profile keys - and keeps `e` (the
profile, for its cloud credentials). Every "not configured" screen takes
`e` (open the profile in Settings) and says so.

`check::aws_env(env, row)` (the env an `[aws]` row connects with) is
public: kludge-core's `valkey_reader.rs` resolves an `[aws]` alias with
it.

`kludge cloud check` probes the profile's own connection, else the first
stored one (`ValkeyPick::Default`), `--valkey <name>` (`Named`) or
`--all-valkey` (`All`: one `valkey:<name>` line each); `Line::what` is a
`String` now. With no connection at all the skip reads `not configured
(no connection: n in the Cloud tab's Valkey view, or kludge cloud valkey
add <name> --aws|--manual --host <h>)`. The CLI (`kludge-core`'s
`cloud_cmd.rs`, `valkey_add`): `add <name> --aws|--manual --host <h>
[--port <p>] [--user <u>] [--password-stdin] [--iam [--cache <name>]]
[--tls|--no-tls] [--timeout <ms>] [--db <n>]` (the password's first
stdin line; aws refuses `--no-tls`, `--db`; `--iam` is aws only and
refuses `--password-stdin`; `--cache` needs `--aws --iam`), or `add
<name> <url> [--aws|--manual] [--iam [--cache <name>]]`
(`from_url`; `--url` = an alias of `--manual`; no flag = `infer`; field
flags override the url's, `--host` with a url is refused). `list`
prints alias, section, `host:port[/db]`, `tls` / `-`, `iam` / `-`, user,
then `cache <name>` when set - never the password.

**Terminal paste** (`handle_event`, `Event::Paste`): the forms and the
export form take the first line; otherwise the focused pane's prompt
(filter / value search), else the detail's filter or search line
(`Detail::paste`).

## ElastiCache caches are named in the profile (`elasticache.rs`, the `[aws]` section)

One source per kind: **`[aws]`** = the active profile's
`ELASTICACHE_CACHES` + the `shared` profile's; **`[manual]`** = the
`cloud/valkey` rows. **Nothing calls ElastiCache.** The `Describe*`
discovery (v3.32: `DescribeServerlessCaches` /
`DescribeReplicationGroups` / `DescribeUsers`, the `cloud/valkey_aws`
cache, the IAM-user prompt) was removed: the accounts it was for never
allow `elasticache:Describe*`. The rule is S3's / DynamoDB's / Lambda's
with the listing call gone: the profile names the caches, as
`S3_BUCKETS` / `DYNAMODB_TABLES` / `LAMBDA_FUNCTIONS` name theirs.

- **The key** `ELASTICACHE_CACHES` (not seeded; not in `PROFILE_KEYS`,
  so an entry edit does not reset the views): split like `S3_BUCKETS`
  (`scoped::split_names`), `[name=]host[:port]` each (`CacheEntry::parse`;
  port 6379 by default), `rediss://` / `redis://` and a trailing `/`
  dropped, bad entries skipped, an endpoint once. Serverless when the
  host has `.serverless.`. The IAM token's cache name is `name`, else
  `derive_name`: serverless = the label before `.serverless.` without
  its `-<id>`; `clustercfg.` / `master.` / `replica.` + `<name>`; else
  the first label. The `shared` profile's `ELASTICACHE_CACHES` and
  `VALKEY_USER` reach every profile (`CloudEnv::with_shared`, loaded
  with the active profile in `load_env`; `kludge cloud check` too).
- **Rows** (`sync_valkey_rows`, on every profile load / connection read
  / connect): `elasticache::merge(own, shared)` - one per endpoint (the
  profile's wins), ids `aws:<name>` (`aws:<name>@<host>` on a name
  clash) - spliced after the implicit `profile` entry as `ConnEntry {
  auth: Aws }` rows (`AwsRow::shown`: `host:port  serverless|cluster
  (profile)|(shared)`; the view strips `aws:` from the name). The header
  is `[aws]  N`; with no `[aws]` row (and the sections shown: some
  connection is listed) `AWS_NONE` = `[aws]  none` - the pane is 24
  cells at 120 columns, so the key and the entry format are named by
  the "No Valkey connection yet" screen and `?` (`set_conns_with`).
  `R` in the left pane re-reads the connections and the profile
  (`env_wanted`). With rows the "No Valkey connection yet" screen is not
  shown; it explains both sections.
- **Connect** (`connect` -> `aws_conn` -> `to_conn(row, user).apply`):
  IAM, TLS, `cache` = the entry's `cache_name`, `serverless` from the
  host. **The user**: an entry has no user field, so it is the
  profile's `VALKEY_USER` (`CloudEnv::get`: the active profile's, else
  `shared`'s); none -> the connect fails with `aws cache <name>: no IAM
  user - set VALKEY_USER in the profile (or in shared)` on the status
  row. There is no pick prompt.
- **Edits** (the same `ConnForm`; `sync_conn_form` in aws disables
  user / password / timeout / TLS (on) / IAM (on) / cache name /
  serverless with notes): `n` with the section `aws` -> `submit_entry`:
  `[alias=]host[:port]` validated by `CacheEntry::parse`, appended to the
  active profile's `ELASTICACHE_CACHES` through `EnvStore`
  (`write_profile`, a std thread; a repeated endpoint refused; the
  http-part copy dropped so the env one is read) - no store row; the
  profile generation moves, `poll` reloads it. `e` on a row ->
  `entry_form` (section disabled, `old` = the row id; writes the row's
  profile), `d` -> `Mode::EntryDelete` (`y`). The `[manual]` form is
  unchanged.
- **Once per process** (`hub::ValkeyOnce`, `Backends::once`, taken on
  the first connection read of a process whose tab has a connection
  store; also `kludge cloud valkey` with no server running for the
  conversion): `ConnStore::clear_obsolete_aws_lists` empties
  `cloud/valkey_aws` when it has rows (best effort), and - with a
  profile store - **the one-time conversion**
  (`connections::convert_aws_rows`): unless the `valkey_aws_converted_v1`
  row is in `cloud/valkey`, every stored `aws` row: IAM -> an entry of
  `shared`'s `ELASTICACHE_CACHES` (`name=` = its `cache` when that
  differs from `derive_name(host)`; endpoints deduplicated; `shared`
  made when missing), the first user -> `shared`'s `VALKEY_USER` when
  unset in either part (others dropped, named in the note); password ->
  a `[manual]` row, TLS on, same alias. Then the IAM rows are removed
  and the marker written; with no `aws` row nothing is written. The
  note `valkey: converted N aws connection(s) into ELASTICACHE_CACHES
  (shared), M into [manual]` goes to the status row once.
- **`kludge cloud check`**: no `elasticache` line. Valkey targets add
  the profile's entries (`aws:<name>`; `--valkey <cache name>`; the
  default when nothing else), signed as `VALKEY_USER` (`aws_env`; none
  -> `fail: aws cache <name>: no IAM user - set VALKEY_USER in the
  profile`).
- **CLI** (`kludge-core`'s `cloud_cmd.rs`): `add --aws --iam` writes
  `<name>=host:port` (`--cache` = the name; `name=` dropped when it is
  the derived one) to the active profile's `ELASTICACHE_CACHES` (+
  `VALKEY_USER` from `--user` when the profile has none) - directly, or
  `client::env_put` when a server runs; `add --aws` with a password = a
  `[manual]` TLS row; `list` appends the profile's entries; `rm` falls
  back to the active profile's entry of that cache name.

Tests: `elasticache::tests::*` (`CacheEntry` in every form,
`derive_name` for both shapes, `the_merged_list_has_the_profile_and_shared`,
cache name + serverless reaching `elasticache_token`),
`connections::tests::typed_aws_rows_convert_once`, `tests::aws::*`
(`the_aws_section_lists_the_profile_names_and_makes_no_requests` - two
profile entries + one `shared` = three tagged rows, no call on any mock
through polls and `R`, the user rule; `no_names_shows_the_hint`;
`n_e_d_in_aws_edit_the_profile_key`; `typed_aws_rows_convert_on_the_first_read`
- incl. the `cloud/valkey_aws` row cleared), `tests::three_views_render_with_mocks`
(the empty header), `check::tests::elasticache_caches_are_valkey_targets`,
kludge-core's `cloud_cmd::tests::valkey_cli_converts_typed_aws_rows_once`
and the `valkey_*` CLI tests.

## The Adapt view (`adapt.rs`, `views/adapt.rs`)

Plan: `docs/plans/cloud-adapt-view.md` (revision 2). **One provider**,
opened by `A` on its Valkey hash in the keys pane (no digit, no `]` /
`[` cycling; the view row shows `1 Valkey  2 S3  3 DynamoDB  4 Vault
5 Lambda` and appends ` Adapt ` after `5 Lambda` only while it is open). `Esc` on the sections with nothing to
close and `[` from them go back to the view it was opened from
(`adapt_from`, `enter_adapt` / `leave_adapt`). **Read-only always.** No
company or real table names anywhere: the tables are discovered; the
fixture's are `alpha-adapt-*`, its keys `adaptv2:dev:<name>`, its users
`a000001`.., emails `@example.com`.

- **Entry** (`open_in_adapt`): `A` runs `Job::Adapt { tag: Open { key,
  request }, work: Hash { key } }` (`HGETALL` on the Valkey view's
  connection - `adapt_valkey_target` = `valkey_target`); the view's
  merge opens the provider when the hash's `metadata` (JSON) has a
  `provider_id` (`Act::Show(ViewId::Adapt)`), else the status line says
  `A: not an Adapt provider hash (no metadata.provider_id)` (`A: <key>
  is no hash: ...` for a missing / non-hash key, `A: <key>: <error>` on
  a failure) and the tab stays. An older `request` is dropped. The
  header row above the panes reads `Adapt: <name> (<env>)  valkey
  <conn>  provider_id <pid>  key <key>` (`key_parts`: the key's last
  segment and the one before; `<conn>` the connection the hash was read
  over - `AdaptTag::Open::conn`, filled by `run` from
  `adapt_valkey_target` (`Job::set_adapt_conn`), `Open::conn`; an
  `[aws]` row without `aws:`, the profile's own `profile` - placed
  before the long id so a 120-column row shows it). An open whose answer
  lands after another connect (`Done::conn_epoch` != `valkey_epoch`) is
  dropped in `merge_done` as the Valkey view's results are - the Adapt
  view's `loading` still counted down, the note `STALE_ADAPT_OPEN` (8.14).
  Which connection is resolved is unchanged. `R` re-reads the hash and every store (`refresh` ->
  `request_open`; the table list too: the tab invalidates the hub's
  list cache, the view its memo).
- **Tables are discovered** (`adapt::discover(names, cfg, env)`): each
  `Role` (`Provider Rbac Install Runtime User`) has a suffix
  (`-adapt-provider-store`, `-adapt-rbac-store`,
  `-adapt-provider-install-store`, `-adapt-runtime-registry`,
  `-adapt-user-store`). The names come from `AdaptWork::Tables`
  (`jobs::cached_tables`: the hub's list cache, else
  `scoped::list_tables` - `DYNAMODB_TABLES` when set, else `ListTables`),
  asked once per session (`AdaptView::table_list`, kept across opens)
  and only when a role is not overridden (`AdaptConfig::needs_list`).
  **The rule:** every match's prefix (the name minus the suffix) is a
  candidate deployment; the one covering the most roles wins (ties: the
  one with a `-` / `_` / `.` word equal to the key's environment, then
  the alphabetically first); each role takes its match sharing the
  longest common prefix with it; one match is taken as is. Several
  matches -> the status line `Adapt: N deployments match; using
  <prefix>-adapt-* (K of 5 roles; also: ..)` (`Tables::note`). No match
  -> that role's section reads `no table ending <suffix>` and the rest
  load. A failed list -> `the table list failed: <e> (or set <KEY>)`.
  **Overrides** `ADAPT_PROVIDER_TABLE ADAPT_RBAC_TABLE ADAPT_INSTALL_TABLE
  ADAPT_RUNTIME_TABLE ADAPT_USER_TABLE` (+ `ADAPT_INDEX_INSTALL`, default
  `provider-id-index`) win when set (`adapt::PROFILE_KEYS`, in
  `auth::PROFILE_KEYS`; none is seeded - `cloud_keys_v5` removed the
  v3.29 seed). `ADAPT_LIVE_PREFIX` / `ADAPT_VALKEY` /
  `ADAPT_EXTRA_TABLES` are gone.
- **The join** (one job per store, `AdaptTag::Part { generation, part }`;
  all `Query` / `GetItem`, never a `Scan`): `pid` = `metadata.provider_id`;
  `Versions` = Query `id = pid` on the provider store, newest first, 100
  (`LATEST` sorted first); `Rbac` = GetItem `{entityId: pid}`; `Runtime`
  = Query `provider_id = pid` (`RUNTIME_FIELDS`, no mappings); `Installs`
  = Query `provider_id = pid` on the install index, newest first, 50;
  then (`follow_ups`, after each answer) `RuntimeInstalls(ids)` = GetItem
  `{install_id}` for each id the registry names (asked once each: a LIVE
  row resolves even when the index page lacks it) and `Users(ids)` =
  GetItem `{userId}` for each id met not asked yet (`Open::people`:
  `createdBy` / `updatedBy` / `disabledBy` / `installNotificationList`
  split on `,` of the LATEST record, every install's `installedBy`, the
  RBAC users). GetItem one by one (no BatchGetItem on the trait). A
  store's error is its section's (`Loaded::Failed`); a missing table
  `Loaded::Skip(<why>)`.
- **Layout** (`widths` `18 38 44`): sections (`Provider N`, `Access N`,
  `Installs N`, `Runtime LIVE vN`, `People N[ !| ...]`, `Cache N`,
  `Health K!|ok`; `...` pending, `!` failed, `-` no table) | the
  section's items (`items_of`) | the item's detail (`detail_of`, the
  read-only viewer). `j` / `k` on the sections (`moved(Left)` ->
  `show_items`) refill the middle, on the items (`moved(Middle)` ->
  `show_item`) the detail; `/` on the sections moves the cursor
  (`filter_changed`). A store's answer relabels the sections and
  refills the shown section (`refresh(touched)`); the detail is rebuilt
  only when a store it reads moved (`Item::reads` -> `revs`) and kept
  (folds, cursor) when its text is the same. Items:
  - Provider: versions `LATEST` / `v3` .. (`<label> <ago>  by <who>`);
    detail = the record as pretty JSON with `"mappings": {` **folded**
    (`fold_mappings`; `z a` opens); `d` on a numbered version (items or
    detail) diffs its `mappings_doc` against LATEST's (`unified`, over
    the detail; `Esc` / `h` back: `drill`).
  - Access: one row per RBAC role (`ADMIN    1 user`) and `BU / acl`;
    detail = the role's users through the user store (`Person::line`:
    `a000001  Given Family  dept  email`, `(not in the user store)`) and
    its groups; `BU / acl` = LATEST's `acl` / `changeGroup` / `workspaces`
    and each role's groups.
  - Installs: `STATUS  vN  <ago>  by Given Family (id)[  !]`; detail =
    `errorMessage` first when present, status / version / installed /
    id, then the record.
  - Runtime: `LIVE     v3    install <id>  <ago>` / `STAGING  (none)`
    (`short_id`: 8 chars + `..` past 10); detail = the registry record
    and `== install <id> ==` with the resolved install record (or `no
    install record ...`).
  - People: `id  name  tags` (`Tags::label`: `created updated disabled
    installed xN <ROLE..> notify`); detail = `user_text` from the
    **masked** record (`Person::from_record` -> `mask_user`): `apiKey`
    and any key named like a token / secret / password -> `********
    (hidden)`; the session's `jwt` -> `jwt_claims` (`shown_claims`:
    `name email department employeeid exp expired groups_count groups`,
    a JWT string's payload base64url-decoded, never the token or other
    claims); dates with `EXPIRED`. A user id with no row: `not in the
    user store`.
  - Cache: the hash's fields `field  size  preview`; detail =
    `JsonDoc::build` (JSON pretty), `README` rendered
    (`kludge_buffer::markdown::layout(v, README_WIDTH = 100).text`).
  - Health (`adapt::health`, seven flags in order): LATEST's
    `latestVersion` newer than LIVE (or no LIVE row / no LATEST); the
    LIVE install not COMPLETED; LIVE != the cache's `metadata.version`;
    no RBAC record / no ADMIN user; disabled with a LIVE runtime; a
    runtime `install_id` with no install record; an installer or admin
    whose API key / session has expired (`Person::expired`, dates only).
    `Level::{Ok, Warn, Unknown}` (`[ok]` / `[warn]` / `[?]`): a check
    whose store is not in says which (`runtime failed: ..`).
- **Export** (`s`, any pane): `Pending::Adapt { provider, section }`,
  choice `what` (`provider` = `combined()`: `{key, name, env,
  provider_id, tables, versions, rbac, runtime, installs,
  runtime_installs, users (masked records / {missing}), cache: {key,
  field_sizes, metadata}, health}` - the hash's values never; `section`
  = what the detail shows).
- **Not done**: the status words are not coloured (the viewer has no
  per-line style); versions / installs are one page; the README is laid
  out at a fixed width.

## The Vault view (`vault.rs`, `views/vault.rs`)

Plan: `docs/plans/cloud-vault-view.md`. `4 Vault` in the view row (`4`
selects it; `ViewId::Vault` is index 3, Adapt moved to 4 and still has
no digit). **Strictly read-only**: no write, no export (`s` / `D` / `P`
say `read-only`), no copy-to-profile. Nothing from Vault is written to
disk: the token and the values live in memory (the `VaultHub` in the
`CloudHub`, the session's `VaultView`); `Debug` of `Token`,
`SecretData`, `LoginRequest` (none) never shows a token or a value.

- **Config** (`VaultConfig::from_env`): `VAULT_ADDRESS` (trailing `/`
  and `/v1` dropped; must be `http(s)://`, else the not-configured
  screen says why); `VAULT_MOUNT` (`aws`), `VAULT_KV_MOUNT` (`kv2`),
  `VAULT_ROLE` (else `derive_role`: `CLOUD_ROLE` as an ARN - `role/`,
  a `role/path/name`, `assumed-role/` - or `arn:aws:iam::<CLOUD_ACCOUNT>
  (dashes / spaces dropped):role/<CLOUD_ROLE>` -> `<account>_<name>`),
  `VAULT_IAM_SERVER_ID`, `VAULT_NAMESPACE` (`X-Vault-Namespace` on every
  call), `VAULT_CACERT` (a PEM root; its own client), `AWS_STS_REGION`
  (else `AWS_REGION`, else `us-east-1`; `global` = `sts.amazonaws.com`
  signed for `us-east-1`; `cn-*` -> `.amazonaws.com.cn`). All in
  `auth::PROFILE_KEYS` (a change resets the view); none is seeded.
- **Login** (`login_request`): `POST https://sts.<region>.amazonaws.com/`
  body `Action=GetCallerIdentity&Version=2011-06-15`, signed (service
  `sts`) over `content-type: application/x-www-form-urlencoded;
  charset=utf-8`, `host`, `x-amz-date`, the session token and, when
  set, `x-vault-aws-iam-server-id`. Posted to `/v1/auth/<mount>/login`
  as `{role, iam_http_request_method: "POST", iam_request_url,
  iam_request_body, iam_request_headers}` (the last three base64; the
  headers a JSON map `Name -> [value]`: `Content-Type`, the server id,
  `X-Amz-Date`, `X-Amz-Security-Token`, `Authorization` - no `Host`,
  Vault takes it from the URL). Never sent to AWS from here.
- **Tokens** (`VaultHub::token`): keyed by `hub::profile_print(env)`,
  address, mount, role; a tokio mutex held across the login, so
  concurrent reads (two sessions, the secret's data + metadata) share
  one. Used while `now + 60 s < obtained + lease` (`LEASE_MARGIN`;
  lease 0 = no expiry); past that, a renewable one still alive is
  renewed (`POST auth/token/renew-self`; a renewed lease <= 60 s logs in
  instead), else a new login; `fresh` (`R` on the applications) always
  logs in. Errors: `vault login <status> (auth/<mount>, role <r>):
  <errors>`, `vault <status> LIST kv2/metadata/<p>: <errors> (role
  <r>)`, `GET kv2/data/..`, `GET kv2/metadata/..`, `vault renew-self ..`,
  `vault <req>: the request failed: <reqwest error without url>` - Vault's
  `errors` joined `; ` (`(no message)`), never a token.
- **Reads**: `LIST` as `GET <kv>/metadata/<path>?list=true` (`data.keys`;
  404 = empty), `GET <kv>/data/<path>[?version=N]` (`parse_secret`:
  `data.data` key order, a non-string value compact JSON; a 404 with
  `data.metadata` = a deleted / destroyed version, no pairs),
  `GET <kv>/metadata/<path>` (`data`: `current_version`, `versions`,
  `custom_metadata`). Path segments percent-encoded (`enc_path`).
  `VaultWork::Secret` runs data and metadata together (`tokio::join!`);
  a refused metadata keeps the data (`M` = `?`).
- **HTTP client** (`VaultHub::client`): the process-wide one
  (`aws::http_client`); plain `http` on loopback (a dev server, the
  fake) gets a process-wide client with `no_proxy` and no built-in TLS
  roots - loading the native roots took ~14 s on first use on this
  machine, which made every fake-Vault test slow; `VAULT_CACERT` a
  client of its own per path, cached in the hub.
- **The view** (`widths` `30 30 40`; a header row `Vault: <address>  role
  <role>  lease 59m` once the login answered): entry runs `Top { fresh:
  false }` = the login + `LIST <kv>/metadata/` (two requests). Left:
  `* ap000001` (typed, `*` = open), `--- all ---`, then the top level
  (`  ap000001/` ...), or `FORBIDDEN` (two rows: `(top-level list not
  permitted;` / ` type an ap number)`) on a 403, `(listing the top
  level...)`, `(the login failed: R retries)`, `(nothing at the top
  level)`. `a` (lists, `Prompt::App`, lead `ap `) -> `add_app` (trimmed,
  `/` stripped, no whitespace) -> `open_app` -> `LIST <ap>/`, focus
  Middle; `d` forgets a typed one (closes it when open); `Enter` on a
  top-level `x/` opens it as an application, on a top-level secret
  opens the secret. Middle: every loaded node is a row (`{indent}{+|-}
  name/[  ...|  !]`, secrets `{indent}  name`; the hay is the path);
  collapsed ones hidden by `set_only(visible)`, lifted while `/` is
  typed. `Enter` on a folder: listed -> expand; not listed -> `Loading`
  + one `LIST`; on a secret -> `open_secret` (focus Detail). `h`
  (`up_mid`): collapse the folder, else its parent (cursor to it), at
  the top the left pane. Answers carry `request` (`top_req`,
  `tree_req`, `secret_req`): an answer for an older open is dropped.
  `R`: left = `Top { fresh: true }` + the open application again;
  middle = the application and every expanded folder; detail = the
  secret again.
- **The secret** (`Open`): `JsonDoc::plain` of `key | value` (the key
  column padded to the widest key, max 40; a rule; one row per key,
  `detail::cell` for a revealed value, `MASK` otherwise), title
  `(masked) <path>` / `(1 of 3 revealed) <path>` / `(revealed) <path>` /
  `metadata <path>` (state first: a narrow pane cuts the path), meta
  `version N of M  created YYYY-MM-DD HH:MM:SS`; the cursor starts on
  the first row (`TABLE_HEAD` 2). The tab routes, before the viewer and
  only while no count / chord / query is pending: `v` (the row), `V`
  (all; `v` on a row then leaves "all", keeping the others), `Y`
  (refused while `masked_any`, else the pairs as pretty JSON with the
  real values, `Act::CopyAs`), `m` (metadata JSON: the endpoint's, else
  the version's own with the refusal; reveals cleared); `[` / `]` in
  the detail (ahead of `move_focus`) = `step` (1..=`current_version`,
  else the version shown; `version 1 is the oldest` / `.. is the
  newest`). A viewer copy (`yy`, `y{motion}`) over the table becomes
  `yank`: the cursor row's real value when revealed (`copied the real
  value of `k` (N bytes)`), else `y: `k` is masked - v reveals it
  first`, on the header `y: move to a row`. `leave_secret` (any reveal
  -> masked, redrawn) runs on `DetailAct::Back`, `move_focus` off the
  detail, `switch` away from Vault, and every new open / version step
  starts masked. `Act::Error` (new) puts a view's error on the status
  line.
- **Here**: `CLOUD_VAULT_APPS_HERE`, `CLOUD_VAULT_TREE_HERE`,
  `CLOUD_VAULT_SECRET_HERE` (the table; the metadata / a deleted
  version use `CLOUD_DETAIL_HERE`), `CLOUD_VAULT_PROMPT_HERE`;
  not configured `CLOUD_UNSET_HERE` titled `Here: Vault not configured`.
  Help section `Cloud Vault`.
- **`kludge cloud check`** (`check::probe_vault`, only when
  `VAULT_ADDRESS` is set, so older reports are unchanged): `vault ok
  <address> role <role> lease 59m, top level: N entries` (`1 entry`, or
  `not permitted (type an ap number in the view)`), `fail: <the login
  error>`, `fail: <head>, but <the LIST error>`; no credentials -> the
  AWS services' skip / fail wording.
- **Measured** (`tests::vault::measure_vault_tree`, `#[ignore]`,
  release): see the plan's Measurement; entry is the login + one LIST,
  a 500-folder application costs one LIST per opened folder.
- **Not done**: `VAULT_ADDRESS` is not seeded into profiles; a 403 on a
  read with a held token does not retry with a new login (`R` on the
  applications does); the STS endpoint is regional unless
  `AWS_STS_REGION=global` - a Vault whose `sts_endpoint` is the global
  one needs that; written against Vault's documented API and its Go
  client's request shape, not a live Vault.

## The Lambda view (`lambda.rs`, `views/lambda.rs`)

Plan: `docs/plans/cloud-lambda-view.md`. `5 Lambda` in the view row
(`ViewId::Lambda` is index 4; Adapt moved to 5 and still has no digit).
**Strictly read-only**: the client has no invoke and no write call;
`D` / `P` say `read-only`. Nothing from Lambda is written to disk but
what `s` exports; the function list lives in the hub's `ListCache`
(memory, 60 s), the rest in the session's view.

- **Calls** (REST JSON, SigV4 service `lambda`, `https://lambda.<region>
  .amazonaws.com/2015-03-31/...`): `GET functions/?MaxItems=50[&Marker]`,
  `GET functions/<name>` (`Configuration`, `Code`, `Tags`,
  `Concurrency`), `GET functions/<name>/versions` / `/aliases`
  (`MaxItems` 50, `Marker`, `NextMarker`), `GET functions/<name>/policy`
  (the `Policy` JSON string parsed; 404 `ResourceNotFoundException` =
  `None`). The name is a name or an ARN, `uri_encode`d; a non-S3 REST
  API signs every path segment **encoded twice**
  (`AwsRequest::send_double_encoded` / `double_encoded_path` /
  `signed_headers_for` in `aws.rs`: the wire path `%3A`, the canonical
  `%253A`). Logs: `POST /` on `logs.<region>.amazonaws.com`,
  `x-amz-target: Logs_20140328.FilterLogEvents`, `application/x-amz-json-
  1.1`, `{logGroupName: /aws/lambda/<short name>, startTime, limit:
  10000, nextToken}`. Region: `region_for("lambda")` / `("logs")` =
  `AWS_LAMBDA_REGION`, else the credentials' / profile's;
  `LAMBDA_ENDPOINT` / `LOGS_ENDPOINT` override the hosts. Errors
  `lambda <status> <Op>: <Code>: <message> (request id <id>)` (`Code`
  from `x-amzn-errortype`, else the body's `__type` / `code` / `Type`;
  `AccessDenied` for a bare 403) / `logs ...`; refusals get
  `scoped::hint` (`lambda:GetFunction` ...).
- **The log tail** (`recent_logs(api, a, fn, n, now)`): `FilterLogEvents`
  reads forward, so each of `LOG_WINDOWS` (5m, 1h, 1d, 7d) is read page
  by page (`LOG_PAGES` 10) into a ring of the last `n`; the first window
  holding `n` wins, else the widest; a window past its page cap is
  `truncated` (the meta line says the newest may be missing). `n` =
  `[cloud] lambda_log_lines` (200; `config_changed` ->
  `LambdaView::set_log_lines`, kept across a profile reset).
- **The list** (`Job::Lambda { work: List }` -> `cached_functions` ->
  `lambda::list_functions`): `LAMBDA_FUNCTIONS` (`scoped::split_names`;
  names or ARNs; `FunctionSummary::named`, row `(configured)`, filled in
  from `GetFunction` when opened) never calls `ListFunctions`; else every
  page (`LIST_PAGES` 50), sorted by name; a refusal -> the error plus
  `- hint: the role needs lambda:ListFunctions, or name the functions in
  LAMBDA_FUNCTIONS`. Rows `{*| } {name:<w} {runtime:<10} {mem:>6}
  {timeout:>5} {YYYY-MM-DD}` (`w` the widest name, 8..=28; `*` = open);
  the hay is name + runtime. Title `functions N` / `functions N
  (configured)`. `R` on the left invalidates the hub's lists (as S3 /
  DynamoDB) and lists again.
- **Opening** (`Enter` / `l` on a function, `open_function`): a new
  `Open` with every `Part::Loading` and a fresh `request`, five jobs at
  once (`Function`, `Versions`, `Aliases`, `Policy`, `Logs`), focus on
  the middle, Config in the detail (`loading...` until `GetFunction`
  lands). An answer whose `request` is not the open's is dropped; a
  failure answers its section (`failed_outcome` via `Tags`), never the
  status line - except `GetFunction`'s (`Act::Error`). Middle rows
  (`section_label`): `Config`, `Environment  N`, `Tags  N`, `Versions
  N`, `Aliases  N`, `Policy` (`  none`), `Logs  N`, with `  ...`
  loading / `  !` failed / `  -` a note. `moved(Middle)` shows the
  section under the cursor; `Enter` focuses the detail; `R` on the
  middle opens the function again (cursor and section kept); `R` in the
  detail re-reads only the shown section (`Logs`: one `FilterLogEvents`
  run, no `GetFunction`).
- **The detail** (`detail_for`): Config = `mask_config(Configuration)` +
  `Code` (`mask_code`: the presigned query -> `?(presigned query
  hidden)`) + `Concurrency`, pretty JSON, meta `runtime  memory  timeout
  modified`; Tags = the object; Versions = every version through
  `mask_config` (ListVersionsByFunction returns each version's
  environment); Aliases = the array; Policy = `{Policy, RevisionId}`, or
  `(no resource-based policy)`; Logs = `LogTail::text` (`stamp(ms)
  <message>` oldest first), meta `N lines, last 5m (R re-reads, /
  searches)`, empty `(no log lines in the last 7d)`; Environment = the
  Vault table (`key | value`, key padded to 40 max, `TABLE_HEAD` 2,
  `cell` for a revealed value, `MASK` else; title `(masked) env <fn>` /
  `(1 of 3 revealed) env` / `(revealed) env`; meta `N variables (v
  reveals a row, V all)` + `Environment.Error`), the cursor on the first
  row. A note / failure section is its text (`not permitted: the role
  needs <perm> on <resource>` + the error; `no log group /aws/lambda/<fn>
  (never invoked, or it logs elsewhere)` for a missing group).
- **Reveal** (the Vault rule; the tab routes before the viewer, only
  while no count / chord / query is pending and `table_shown`): `v` the
  row, `V` all (`v` on a row then leaves "all"), `Y` refused while
  `masked_any`, else the pairs as JSON with the real values; a viewer
  yank (`yy`, `y{motion}`) over the table -> `yank` (the cursor row's
  real value when revealed, else `y: `k` is masked - v reveals it
  first`). `leave_env` (mask, redraw) on `DetailAct::Back`,
  `move_focus` off the detail, `switch` away from Lambda; `show` of
  another section, another function and a `GetFunction` answer start
  masked.
- **Export** (`s`): left = the list as JSON (`lambda-functions.json`);
  middle / detail = the shown section as `ExportSpec::Text` -
  `section_json` (masked) / the log text (`<fn>-logs.log`) / the
  environment object with only the revealed rows real (title `... (masked
  values stay masked)` while any is masked); `<fn>-<slug>.json`. Not
  gated by `allow_writes` (a local file).
- **Here**: `CLOUD_LAMBDA_LEFT_HERE`, `CLOUD_LAMBDA_SECTIONS_HERE`,
  `CLOUD_LAMBDA_ENV_HERE` (the table), `CLOUD_LAMBDA_LOGS_HERE`,
  `CLOUD_LAMBDA_DETAIL_HERE` (Config / Tags / Versions / Aliases /
  Policy); not configured `CLOUD_UNSET_HERE` titled `Here: Lambda not
  configured`. Help section `Cloud Lambda`; the `Cloud` section's views
  row is `1 / 2 / 3 / 4 / 5`.
- **`kludge cloud check`** (`check::probe_lambda`, after the Valkey
  lines): `lambda ok ListFunctions: N functions`; with `LAMBDA_FUNCTIONS`
  `GetFunction a, b (LAMBDA_FUNCTIONS): 2 of 2 ok` (a failure lists the
  failing names with the hint); a refused `ListFunctions` = `skip:
  lambda:ListFunctions denied (name the functions in LAMBDA_FUNCTIONS):
  <error>`; no credentials = the AWS skip / fail wording.
- **Measured** (`tests::lambda::measure_lambda_view`, `#[ignore]`,
  release, the mock): a 500-function list, frame median 0.25 ms, max
  2.1 ms (36 rows built); `Enter` -> Config drawn, median 1.8 ms, max
  5.1 ms (20 opens).
- **Not done**: no live tail (the log read is a snapshot; `R` again);
  `LAMBDA_FUNCTIONS` is not seeded into profiles; a qualified ARN
  (`...:function:f:live`) there is passed as is (the log group drops the
  qualifier) and untested; written against the documented
  Lambda / Logs APIs and botocore's request shapes, not a live account.

## What a connect lists (`views/valkey.rs`, `jobs.rs`)

A connect never lists every key (since 6.6.0 that walks every primary of
a cluster). `ValkeyView::initial` is `Job::KvDiscover { pick: true }`:
**one** `SCAN 0 MATCH * COUNT 1000` (`SCAN_COUNT`; `KvBrowser::scan`
once: on a cluster `scan_page` stops at the first page holding a key,
so the first primary with keys answers it and the seed is never asked;
its skip loop only goes on past empty pages - an empty primary, or one
whose first page held only expired keys) -> `Outcome::KvDiscover {
page, pick }`. Its merge counts the keys into the tree (the `*  all
keys` count is the sample's until something walks further), sets the
`ONE_NODE` footer / the scan note as a `KvScan` does, and - with `pick`
and nothing chosen meanwhile (`ns` empty) - `default_group`: the
preferred group (`prefer`, set by `CloudTab::connect` for a reconnect to
the connection in use: `ValkeyView::group()` of the old view) when it is
a row of the new tree, else the first tree row (a top-level node);
`list_group` opens its ancestors, puts the left cursor on it and runs
`SCAN MATCH <glob_escape(prefix)>*` (paged as ever). No group (no `:` in
the sample, an empty keyspace): `ns` / `pattern` stay empty, nothing is
listed, the focus moves Middle -> Left, the keys pane's title is `keys`
and its hint `PICK_GROUP` (`pick a group, or * for all keys`). An empty
`pattern` means "nothing listed" everywhere: `scan()` is then a
`KvDiscover { pick: false }` (`R`, a watch tick: the sample again, no
walk, no pick), `Esc` / an emptied `/` in the keys `unlist` instead of
scanning. `*  all keys` stays the second row and behaves as before when
picked (`Enter`). `kl cloud valkey keys` is unchanged (`*`, `-n 200`).
Tests: `tests::connect::*` over the RESP fakes (which page by 10, so a
full walk is more than one `SCAN`):
`a_connect_lists_the_first_group_after_one_sample_page` (one `SCAN 0
MATCH * COUNT 1000`, `a:*` listed, no `b:*`; `*` then walks all 13),
`no_group_lists_nothing_and_says_so` (15 flat keys / none: one `SCAN`,
the hint, `R` samples again, `*` lists them),
`a_reconnect_keeps_the_group_and_another_connection_starts_on_its_first`,
`a_cluster_connect_samples_once_and_lists_the_first_group_on_every_primary`;
the glyph guard's `cloud:valkey-first-group` / `cloud:valkey-pick-group`,
kludge-core `cloud_login_tests::r_in_each_valkey_pane_keeps_the_focus_and_the_cursor`
(a connect is two SCANs). The tab tests that need
every key pick `*` first (`tests::all_keys`).

## The Valkey namespace tree (`views/valkey.rs`)

The left pane's namespaces are a tree over every `:` segment of the keys
seen (`add_to_tree` per new key into `namespaces: BTreeMap<prefix,
NsNode { count, direct }>`, incrementally; the counts are of the keys
the SCANs returned, no extra SCAN). `tree_rows(nodes, expanded)` walks
the prefixes in order (sorted prefixes are a preorder) twice with a
stack: child counts, then the rows - a node with no keys of its own and
one child is merged into that child's row (`adaptv2:rest:` is one row;
`label` is the prefix past the drawn parent's), `depth`, `visible`
(every drawn ancestor in `expanded`). Rows: `*  all keys  N`, then
`{indent}{+|-| } {label}  {count}` (`+` collapsed with children, `-`
expanded). Every node is a row; the collapsed ones are hidden through
`Pane::set_only(visible)`, lifted while a `/` filter is typed
(`View::filter_changed` -> `apply_tree_filter`), so `/` finds any node.
`Enter` / `l` on a collapsed node with children expands it (focus
stays); on an expanded or leaf node it lists the keys under the full
prefix (`SCAN MATCH <glob_escape(prefix)>*`, focus Middle) and opens
the node's ancestors (a node found through a filter stays in view).
`h` / `Left` on the left (`View::left_back`) collapses the node, or its
drawn parent (cursor to it). The left title counts the top-level rows.
The tree **follows a re-read** (`R`, a watch tick): the `KvScan` merge
of a `keep` listing records `prune = (pattern, the keys listed before
that the first page lacks)`; each appended page of that pattern takes
its keys out; once the listing is complete (`cursor == 0`) the rest are
gone - `forget_keys` takes them out of `seen` (`*  all keys`), the
tree (`remove_from_tree`: counts down, a node at 0 removed) and the
badges. An incomplete re-read prunes nothing until paged to the end (a
later page may hold the keys). `rebuild_left` keeps the cursor's row by
identity (`left_row_for`); a node that is no row any more goes to the
row it merged into (its one child's), else its parent, up to `*` -
never the first connection.
Tests: `tests::tree::the_tree_counts_every_segment` (`a:` 3 -> `b:` 2,
`c:` 1, `q:` 1, merged chains, a merged run under a parent),
`the_namespace_tree_in_the_valkey_view` (expand, `SCAN MATCH a:b:*`
lists exactly its keys, `h`, `/`), the glyph guard's
`cloud:valkey-tree` / `-tree-expanded`; probe `measure_namespace_tree`
(10k keys); `tests::refresh::a_gone_namespace_leaves_the_tree_and_the_cursor_goes_up`.

## Valkey pipelining and the pool (`valkey.rs`, `views/valkey.rs`)

- **`Conn::pipeline(&[&[&[u8]]])`** encodes every command into one
  buffer, writes it once and reads the replies in order (`call` is a
  pipeline of one). Each `Conn` remembers `no_encoding` / `no_memory`
  after the server's first error reply to `OBJECT ENCODING` / `MEMORY
  USAGE` and skips them afterwards.
- **`RealValkey` is a pool**: `HashMap<fingerprint, Arc<Entry { list,
  detail: tokio::Mutex<Option<Conn>>, used }>>` (fingerprint = sha256 of
  the target label, user, password, db, the credentials' key id, TLS,
  timeout - in memory only). `run(slot, a, cmds)` takes the entry (the
  std pool lock only for the lookup, `unwrap_or_else(into_inner)`),
  then the slot's async mutex for the network call; an I/O error drops
  that connection. Entries idle past `POOL_IDLE` (10 min) and not in use
  are swept on the next lookup (a new IAM token or an edited connection
  is a new fingerprint). `connects()` / `entries()` count for tests.
- **Badges**: the key list no longer reads `TYPE` / `TTL` for a whole
  SCAN page. `View::wanted` (polled for the front view) returns one
  `Job::KvMeta { keys, cancel }` for the rows on screen not read or asked
  yet (`badge_job`; before the first frame a screenful is 50 rows);
  `valkey::meta_batch` sends it as one pipeline (`meta_fast`) on the list
  connection. Read badges are kept for the list's lifetime
  (`ValkeyView::meta`, used when rows are rebuilt; `R` and a watch tick
  mark them `stale`: the rows on screen are asked again while the old
  badges stay drawn - nothing blanks; a gone key's badge is dropped).
- **The detail**: a cursor move in the keys (`moved(Middle)`) sets
  `preview = (now + PREVIEW_DELAY (120 ms), key)`; `wanted` asks for it
  once due (`request_detail(key, focus = false)`; `Enter` asks at once
  with focus). `request_detail` bumps `detail_req` (`Job::KvInspect {
  key, request }`; an `Outcome::KvDetail` of an older request is
  dropped) and cancels the badge batches not started yet (their keys,
  answered as `skipped`, are asked again when on screen). The detail
  reads on its **own connection** (`Slot::Detail`) in two pipelines
  (`typed_on`: `TYPE TTL [OBJECT ENCODING] [MEMORY USAGE]`, then the
  length + the value: `GET` / `HGETALL` / `LRANGE 0 199` / `ZRANGE ..
  WITHSCORES` / `SSCAN 0 COUNT 200` (more SSCANs fill a page) /
  `XREVRANGE + - COUNT 100`). `View::busy` (a due preview) keeps `poll`
  reporting activity. `m` pages stay on the list connection.
- **Measured** (`valkey::pipeline_tests::measure_pipelined_badges_and_detail`,
  `#[ignore]`, release; the fake at 20 ms per round trip): a 40-row
  screen's badges + one hash detail, call by call on one connection
  (the v3.29 client) 1981 ms; pipelined on the two slots 45 ms.
- Tests: `valkey::pipeline_tests::a_pipeline_round_trips_in_one_write`
  (the fake's `batches`: 10 commands in one, the badges `TYPE` / `TTL`
  interleaved in one), `the_detail_has_its_own_connection_and_skips_what_was_refused`
  (two accepts, two batches, `MEMORY USAGE` asked once, a set filled
  over SSCANs, a gone key), `tests::pipeline::badges_are_one_batch_per_screenful_and_cached`,
  `a_settled_cursor_opens_the_detail_and_a_newer_one_wins`,
  `a_detail_request_cancels_the_pending_badges`.

## Valkey Cluster (`valkey/cluster.rs`, `valkey.rs`)

`docs/plans/valkey-cluster.md`. An ElastiCache cluster is reached
through its configuration endpoint (the **seed**); the client discovers
and routes, the saved connection never changes.

- **Pure half** (`valkey/cluster.rs`): `crc16` (XMODEM) / `key_slot`
  (the first non-empty `{tag}`), `key_of` - the **one key table** for
  every command `KvBrowser` sends (`TYPE TTL GET HGETALL HGET HLEN
  LRANGE LLEN SMEMBERS SCARD SSCAN ZRANGE ZCARD XREVRANGE XLEN STRLEN`
  at argument 1, `OBJECT ENCODING` / `MEMORY USAGE` at 2; anything else,
  unknown commands included, has no key and goes to the seed: an
  argument is never guessed to be a key), `Node` (`addr()`: `host:port`,
  IPv6 bracketed), `parse_redirect` (exactly `MOVED|ASK <slot 0..16383>
  <host:port | [v6]:port>`, a valid DNS name or IP, port 1..65535; else
  not followed), `parse_slots` (`CLUSTER SLOTS`: primaries only, an
  empty host = the seed's, overlapping / uncovered slots and bad ports
  are one-line errors) -> `Topology { owners, primaries (sorted by
  addr), at, epoch }` (`route`, `owner`, `moved`), `TOPOLOGY_TTL` 60 s,
  `MAX_REDIRECTS` 3.
- **The pool** (`valkey.rs`): an `Entry` per fingerprint holds `nodes:
  HashMap<addr, NodeConns { list, detail }>` (the seed is one of them),
  `mode: ModeState { Option<Mode::{Standalone, Cluster(Arc<Topology>)}>,
  stale }` and a `discover` async mutex (never held with a connection's
  lock). `mode()` = cached, else `CLUSTER SLOTS` on the seed's
  connection of the caller's slot (no extra connection): `ERR ...
  cluster support disabled` -> standalone (never asked again for the
  entry); `NOPERM` or `unknown command` / `unknown subcommand`
  (`unreadable`) -> **`Mode::Limited(Learned { why, owners })`, "no
  topology"**: a release is never worse than 6.3.1 - key commands go to
  the seed (or a slot owner a `MOVED` taught: `Entry::moved` inserts
  into `owners`), redirects are followed under the same bound and loop
  check, never refreshed, `SELECT` applies as on one server (`one_db`),
  `SCAN` lists the seed with `ScanPage::note` = `limited_note(why)`
  (`cluster topology not readable (<why>): listing one node only`; the
  view shows it once per connection - `ValkeyView::scan_note` - plus
  the keys pane's footer `ONE_NODE`; `kl cloud valkey keys` prints it on
  stderr); any other error -> `valkey: cluster discovery (CLUSTER
  SLOTS): <err>`, never a silent standalone. A cluster with `db` other than 0 is
  refused. `connect` only authenticates (password / ACL, or an IAM token
  minted per connection for the **seed's** cache name and user); the
  pool `SELECT`s on a standalone server per connection (`Conn::db`).
  `Target::on(node)` swaps host and port only; TLS verifies the node's
  name.
- **`run(slot, a, cmds)`**: route each command (`key_of` -> the slot's
  primary, else the seed), one `Hop` per node, every hop's pipeline at
  once (`join_all`, a `poll_fn` - no `futures` crate), replies put back
  by index. Then the redirect rounds: `MOVED` updates the cached owner
  and retries on the named node, `ASK` sends `ASKING` + the command in
  one pipeline there (owner kept); per command at most three, a `MOVED`
  back to a node already seen is a loop; either ends as that command's
  `Resp::Error("cluster redirect handling exhausted for slot N ...")` -
  the other replies kept. A `MOVED` from a "standalone" entry asks again
  first. After any `MOVED`, `refresh` (best effort). An I/O error drops
  only that node's connection and marks the map stale. **Invariant**
  (doc on `run`): a caller's pipeline is independent commands, never an
  atomic multi-key operation.
- **`typed_pipelined`**: the key's node's detail connection; `MOVED`
  follows like `run` (`TypedErr::Redirect` from `server_reply`), `ASK`
  falls back to `inspect_typed_serial` (each call routed and `ASKING`ed).
- **`ScanCursor`** (opaque; `START` is start and end, as `0` was;
  `single(n)` / `server()` for one server and the mocks; `more()`;
  `Display` is the number for one server, so the mocks' `SCAN 0 *` logs
  stand): a cluster's is `(primary index, that primary's cursor, epoch
  of the primary list, restarted)`. `scan_page` walks the primaries in
  order, each to 0, skipping empty pages until a key or the end; a
  changed epoch restarts the listing once (`restarted`), twice is
  `changed twice during one SCAN`. Consumers drop repeats: `Job::KvScan`
  sorts + dedups its batch, `ValkeyView::set_keys` skips a key already
  listed, the CLI / reader collect into a `BTreeSet`.
- `check.rs` is unchanged: `PING` / `INFO` have no key and go to the
  seed (after discovery, so a refused `CLUSTER SLOTS` shows there).
- **Tests**: `valkey::cluster::tests` (Redis' slot vectors, the key
  table, redirect parsing, `CLUSTER SLOTS` validation),
  `valkey::cluster_tests` over `valkey::cluster_fake` (`#[cfg(test)]`: a
  seed + N primaries on loopback, `published` / `then` / `actual`
  layouts, `migrating`, `ring`, `slots_error`, per-node log / batches /
  accepts): `a_moved_key_is_retried_on_its_owner_and_then_routed_there`
  (the steady-state count: one command to the owner, none to the seed),
  `ask_sends_asking_and_the_command_together_and_keeps_the_owner`,
  `redirect_loops_and_endless_moves_stop_at_the_bound`,
  `a_badge_pipeline_is_split_by_node_and_kept_in_order`,
  `a_cluster_scan_visits_every_primary_to_the_end`,
  `a_topology_change_restarts_a_scan_once_and_twice_is_an_error` (the
  TTL driven by `RealValkey::age_topologies`, never slept on),
  `standalone_is_unchanged_and_other_discovery_failures_show`,
  `every_node_connection_authenticates`; no topology:
  `a_refused_cluster_slots_on_one_server_is_6_3_1` (`fake::serve_refusing`:
  NOPERM / unknown command / unknown subcommand give the same commands
  and connections as `cluster support disabled`, plus the note),
  `a_cluster_without_a_readable_topology_follows_and_learns_moves`,
  `no_topology_mode_keeps_the_redirect_bound`; the tab:
  `tests::cluster::the_tab_opens_a_second_shard_key_and_everything_works`,
  `an_unreadable_topology_lists_one_node_and_says_so_once`;
  kludge-core `cloud_cmd::quick::tests::valkey_keys_and_get_over_a_cluster`,
  `valkey_keys_and_get_without_a_readable_topology`
  and `valkey_reader::tests::a_provider_key_on_another_shard_is_read_there`
  (a small `MiniCluster` of their own: the fake above is `cfg(test)`
  here). The standalone fakes answer `CLUSTER` like a real standalone
  server (`ERR This instance has cluster support disabled`).

## Watch (`w`, `views/valkey.rs`)

`w` in the Valkey keys (middle pane only: in the detail `w` is the
viewer's word motion, so it is not bound there) toggles
`ValkeyView::watch: Option<Watch { every, next }>` - per-session view
state, never on the `CloudHub`. `every` is `[cloud] valkey_watch_secs`
(5; `CloudTab::valkey_watch_secs` from `config_changed`, which also
moves a running watch to a new interval or stops it at 0); `0` refuses
the toggle (`watch is off: [cloud] valkey_watch_secs = 0`), so does an
unconfigured view (`watch: not connected`). Notes `watch: every 5s (w
stops)` / `watch off`; `mid_title` ends `  watch 5s`.
`ValkeyView::watch_tick(now)` is called from `CloudTab::poll` only (with
the other `wanted` work: the Valkey view in front, configured, listed,
no login waited on) - never from `render`, and never in the background
(`polls_in_background` stays `false`, so a watch is not serviced while
another tab is in front and resumes on return). Once `now >= next`:
`next = now + every` (a pause owes one tick, not a backlog); with
`base.loading > 0` or a page in flight the tick is skipped; else it
runs **what `R` in the keys runs** (below): `refresh_keys()` and
`reread_detail(false)`. Leaving the view (`switch`) sets `watch =
None`; a connect resets the whole view. Tests: `tests::watch::*` (the
tick with `valkey_watch_due_now` and the mock's `set_live` /
`scan_hold` semaphore - never a sleep; `a_tick_rereads_a_filtered_value_and_keeps_the_hits`),
kludge-core `cloud_login_tests::the_valkey_watch_ticks_only_with_the_tab_in_front`,
the glyph guard's `cloud:valkey-watch`.

### Refresh levels (`R`, `ValkeyView::refresh`)

`R` never moves the focus, a cursor, a scroll position, a `/` filter, the
SCAN pattern (the namespace in force), the expanded nodes or the open
value and its view. Each pane refreshes its own level:

1. **Keys (middle)** - `refresh_keys()`: `stale` = every badge read (no
   `meta.clear()`), then `rescan()` (`keep = pattern`). The `KvScan`
   merge of that non-append first page: `set_rows_with(.., keep)` keeps
   the pane's cursor index and `top`, then `select_row`s the key by name
   (a gone key leaves the cursor on its row); the `/` filter is the
   pane's and stays; a value search's hits (row indexes) are carried by
   key name to the new rows (`set_only`); the tree follows (`prune`,
   see the tree section). Plus `reread_detail(false)` for the open value.
   Paging is unchanged: a re-read lists the first page (`G` / `m` go on
   from there).
2. **Detail** - `reread_detail(true)` (`force`: even with a preview due):
   `Job::KvInspect` with `reread = Some(request)`; the old detail stays
   drawn (`rereadable()` is only `!loading` now - a `loading` detail is
   never put in place of a shown value), and the merge builds the new
   one and calls `Detail::keep_view(old)`: the table's row filter on the
   new rows, a zoomed row by `KvTable::ident` (field / index / stream
   id; a set / zset's member) with its new value (gone: back on the
   table, note `<field>: gone from the value`), the `.` path filter
   re-run on the new value on a `kludge-cloud-filter` thread
   (`PathFilter::rerun`: the old result shown until the new one lands,
   which keeps the place; a path the new value lacks keeps the filter
   with `(filter <p>: no such path in this value)` as the body), a
   half-typed `.` / `/`, and `carry_view` (cursor, top, column,
   hscroll, closed folds, the `/` search found again, a `v` / `V`
   selection, full size, clamped). A gone key (`TYPE` = `none`) is the
   one change: title `<key>  (key gone)`, status `<key>: (key gone)`
   (`KEY_GONE`, once).
3. **Left (connections + tree)** - `CloudTab` sets `conns_wanted` and
   `env_wanted` (the stored connections and the profile are read
   again), then the view does level 1. Nothing changed -> nothing else:
   `adopt_env` resets only on a `PROFILE_KEYS` change, and
   `merge_conns` drops the pick only when it is neither stored nor an
   `[aws]` row (`aws_row`) - and says so (8.14): `valkey: connection
   <name> is gone (removed elsewhere); using <what valkey_target picks
   now> now` (or `nothing connected - Enter on a connection connects`). Through v5.7.0 it looked for an `[aws]` pick
   (`aws:<name>`, the profile's `ELASTICACHE_CACHES`, never stored) in
   the store, so every connection re-read (`R` on the left, any
   `connections::generation()` move) reconnected to the profile's own
   connection and reset the view - the "refresh resets everything" report.

Tests: `tests::refresh::*` (each pane against a mock whose data
changed: focus / cursors / top / filter / pattern / expansions kept,
badges never blank after the SCAN merged, tree counts shrink, one SCAN
per `R` and no connect (`valkey_epoch`), the detail's `.` filter, row
filter, search and zoom re-applied, `(key gone)`), kludge-core
`cloud_login_tests::r_in_each_valkey_pane_keeps_the_focus_and_the_cursor`
(through the shell, an `[aws]` connection, a connection stored
meanwhile), the glyph guard's `cloud:valkey-key-gone`.

## The CloudHub (`hub.rs`): shared per server

(Also `ValkeyOnce`, in `Backends::once`: the once-per-process flag of
the typed-row conversion and the obsolete `cloud/valkey_aws` clearing -
see "ElastiCache caches are named in the profile".)

One `Arc<CloudHub>` per process (`kludge-core`'s `Services::cloud`,
built in `Services::with_embed` - server and standalone; no I/O, no
thread), handed to every session's `CloudTab::new(kv, rt, ctx, hub)`;
`kludge cloud check` builds its own (`CloudHub::new` in `cloud_cmd::run`).
It holds the `CredCache` (with the `cloud/creds` store; keyed by profile
+ inputs and checked against `cloud_creds_generation`, so one login
serves every session on a profile and `kludge cloud logout` voids it
for all), the Valkey pool (`RealValkey`), the clients (`Backends`
cloned into each tab), the process-wide HTTP client (`aws::http_client`)
and the `ListCache`: S3 buckets / DynamoDB tables per `(profile_print(env)
= profile + the PROFILE_KEYS fingerprint, region, service)` for
`LIST_TTL` (60 s), read by `jobs::cached_buckets` / `cached_tables`
(the S3 / DynamoDB lists and the Adapt discovery); `R` on those lists
or in Adapt `invalidate`s the profile's entries. Per session stay the
active profile (which entry / cred a session uses), cursors, filters,
forms, the open view, the login state machine (`login_rx`,
`auto_after`). Tests: `tests::hub::two_sessions_share_the_login_and_a_logout_voids_it_for_both`
(one login for two tabs, one `ListBuckets`, `R` re-lists, a logout ->
`resident` none for both, one new login), `two_sessions_share_the_valkey_pool_but_not_their_views`
(one accept for both key lists, one more for the detail slot, shared;
b's filter / pattern / detail untouched by a).

## Keys: the help tables

The keys are written once, in the `HelpTable` consts at the end of
`src/lib.rs` (`CLOUD_TABLES`, the Valkey keys first: one table per pane
or popup - the Valkey keys / connections, the detail, S3 buckets /
objects, DynamoDB tables / items / the `Q` form, the Vault applications
/ tree / secret / `a` prompt, the Lambda functions / sections / detail /
environment / logs, the Adapt sections / items / detail, the `/` `?`
line, the connection / put / export forms, the confirm and the three
"not configured" screens). Rows several tables share (`VIEWS`, `PANES`,
`LOAD`, the `DV_*` viewer rows) are consts written once. Everything else
is derived from them: the `?` modal's Here section (`CloudTab::here`
picks the focused pane's table, `Tab::here_table`) and categories, the
"most used" list (the Valkey keys' head), the chat's key reference and
the generated `docs/guides/keys.md#cloud`. A key change edits the table
and the handler together and re-blesses keys.md (`KLUDGE_BLESS=1 cargo
test -p kludge-core --bin kludge keys_md_is_current`). In the Valkey view
a bare `?` is the value search (from either list; in the detail it
searches the value backward); `F1` opens help there. Tests:
`tests::the_help_is_derived_from_the_tables`,
`tests::lambda::five_selects_the_view_and_help_lists_every_new_key`.

## The tab

- **Three panes per view** (`views/`, `Base`): left = Valkey connections
  (above) then the namespace tree (below), S3 buckets, DynamoDB tables,
  Vault applications, Lambda functions, Adapt sections;
  middle = keys (labels get `type  ttl` from the badge batches below),
  a bucket's prefixes + objects under `prefix`, a table's scan items,
  an application's folders and secrets, a function's sections, a
  section's items;
  right = `Detail`. Valkey starts focused on the middle, the others
  on the left. `]` / `[` move focus (Left -> Middle -> Detail, the
  detail only once open; no wrap) - they do **not** switch views any
  more (`1`..`5`, claimed via `claims_digit_key`, do; Adapt has no
  digit - `A` in Valkey opens it, and `[` from its sections leaves it;
  in the Vault secret `[` / `]` step versions instead).
  Each view sets its pane widths (`View::widths`: `22 33 45`; Adapt's
  `18 38 44`). `Enter` / `l`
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
  painter from `kludge_buffer::json_view`. It is a **read-only vim
  viewer** (the root `CLAUDE.md` rule): `Detail::key` takes its own keys
  first - `f` full size, `q` (full size), `.` (path filter), `r` (raw
  form; DynamoDB items carry plain + raw docs, built from the loaded
  item), `m` (`DetailAct::More(Ranged)` -> `Job::S3Range`: the next 1 MB
  appended to the bytes read and re-laid on the worker, up to
  `DETAIL_MAX` 16 MB; JSON once complete), `Backspace` and `h` / `Left`
  at column 0 with nothing selected (`DetailAct::Back`), `Home` / `End`
  - unless a count, a chord or a `/` query is half typed; everything
  else is `DocView::handle_key` over **what is shown** (`Detail::doc()`:
  the `.` filtered doc when one is in force, else raw / plain), so after
  a `.` filter or on a `?` value-search hit the motions (`h j k l w b e
  W B E 0 ^ $ gg G { } %`, counts, `PgUp` / `PgDn`, `zz`), `v` / `V` +
  `y`, `yy` (`DetailAct::Copy(text, "N line(s)")`), `Y` (`the whole
  value (size)`), `/` `?` `n` `N` (`hits_message`) and the `z` folds
  act on exactly that text. `Esc`: the selection / a pending chord
  (the viewer), then the search, the filter (`filter cleared`), full
  size, then back. While the detail has the focus it claims every digit
  (counts) and `?` (backward search) - `CloudTab::detail_focused`,
  `claims_digit_key` / `claims_help_key`, and `normal_key` routes digits,
  `?` and any key while the viewer is pending straight to it - so `1`..`5`
  switch views from the lists (`[` leaves the detail first). The value
  search `?` is a list-pane key now. `.` runs `json::value_range` on a
  `kludge-cloud-filter` thread drained in `poll` (`Detail::poll`).
  `f` full size draws the detail over the whole body; `captures_input`
  is true then (so `q` reaches it), and so is `Tab::allows_leader`
  while no modal / prompt / `/` / `.` line is up: the shell's global
  `<leader>` chords still work over the full-size detail. The form and
  export toggles / choices flip with `t` / `Left` / `Right` (never
  `Space`, the leader everywhere). Every doc is laid out on a worker
  (`jobs::object_doc`, `JsonDoc::build`) except DynamoDB items (one
  item, on merge). Titles keep the state (`L3/40 json read-only | /q
  1/2 | raw`; `VISUAL read-only` / `V-LINE read-only` while selecting)
  and shorten the name. The cursor is a reversed cell; `v` / `V`
  selections are blue (`body_lines`).
- **Typed Valkey values** (`views/valkey.rs`, `detail.rs`): `Job::KvInspect`
  runs `inspect_typed`; a collection becomes a `KvTable` (`cols`:
  `field | value`, `index | value` for a list / set, `score | member`,
  `id | fields` for a stream with each entry's fields as a JSON object)
  whose text (`KvTable::doc`, `JsonDoc::plain`: the column names, a
  rule, a row per shown row; the left column padded to its widest, max
  40) is laid out on the worker; a string is `JsonDoc::build` (pretty
  JSON). `cell`: a multi-line JSON value compacted (one-line JSON kept
  as written, key order too), `\n` `\r` `\t` escaped, other control
  chars `.`, cut at `CELL_MAX` 80 with `...`. The meta line is
  `meta_line`: `type  ttl  encoding  size  N fields|items|members|
  entries|bytes`. Detail keys on a table (ahead of the viewer, not while
  a count / chord / query is pending): `Enter` -> `zoom_in` (the row's
  value via `JsonDoc::build`, full size; the table's doc and view kept
  in `Zoom`), `.` -> the row filter (`filter_input` reused; `Enter`
  applies `KvTable::set_filter`, case-insensitive on the left column;
  prompt `rows `), `m` -> `DetailAct::MoreKv(key, at, len)` ->
  `Job::KvMore` -> `Outcome::KvMore { shape, next }` ->
  `Detail::more_rows` (appended, cursor kept). `Esc`: the selection /
  chord, the search, a path filter, the zoom, the row filter, full
  size, back. The title adds `| 200 of 450 (m more)`, `| .ro 1/4`, or
  `| field prefs (Esc table)`. Everything else is the viewer over the
  table text (`V j y` copies table lines). The key list's rows are
  `key_row`: `{badge:<4} {key}  {ttl}` (`badge`: `str hash list set
  zset strm`; blank until `KvMeta` answers; the search text stays the
  key).
- **DynamoDB queries** (`views/dynamo.rs`): `DynamoView::source:
  ItemSource` says what the middle lists (`Scan(None)` = the plain scan,
  `Scan(Some(compiled))` = `/` with an expression, `Query(spec)`).
  `Job::DdbItems { table, keys, source, start }` (`start: None` = the
  first page, replacing) -> `Outcome::DdbItems { .., source, append }`,
  dropped unless `source == self.source` (a stale page of another
  query). `jobs::batch`: a scan gathers `ITEMS_BATCH` through its
  filter; a query is one request of its `limit`. `counts` sums `Count`
  / `ScannedCount`; `update_footer` puts `{count}/{scanned} scanned[
  n more]  {scan | filter <text> | query <summary>}` on the middle
  pane's bottom border (`Pane::footer`). `Q` (`View::query`; the tab's
  `normal_key`) -> `Act::Form { kind: FormKind::DdbQuery { table, desc } }`
  (not a write: `FormKind::is_write`), the last form of the table
  again when there is one (`last_query`). Form fields (`qf`): `index`
  (choice: `table`, then each index), `<pk> =`, the sort condition
  (choice `SK_OPS`, label = the sort key), `value`, `and`, `filter`,
  `limit` (`QUERY_LIMIT` 100), `order`, `consistent`; `sync_query_form`
  after every key (the tab calls it in `Mode::Form` for `DdbQuery`):
  labels follow the index's keys, no sort key -> the condition disabled
  (`no sort key`), `value` disabled for `none`, `and` unless `between`,
  a GSI's `consistent` off and disabled. `spec_from_form` builds the
  key condition as a `Cond` (`key_literal`: `"..."` -> S, else the
  `AttributeDefinitions` type, else a number when it parses) rendered
  with `#k` / `:k`, merges the filter's `#n` / `:v`, and the summary;
  an error goes to the form's status line, the form stays. `submit_query`
  notes `query <summary>` and runs it. `/` + `Enter` in the items
  (`filter_done`): `filter_expr::compile` ok -> `Scan(Some(c))` (the
  local text filter cleared; note `filter expression (scan): <expr>`),
  else the local filter stays and the note says `plain-text filter of
  the loaded items (not an expression: col N: ..)`. `Esc` (`clear`):
  the text filter, then the source back to the scan (`query cleared:
  the scan` / `filter cleared: the scan`). `n` in the DynamoDB middle is
  `m` (the next page). `refresh` re-runs a non-scan source. Export:
  `Pending::DdbItems` / `ExportSpec::DdbItems` carry the `source`; the
  export pages `scan(filter)` or `query` (limit at least `ITEMS_PAGE`).
  Not done: `/` while a query is in force replaces it with a filtered
  scan (it does not refine the query).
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
  export, value search, load-all); then the detail's digits / `?` /
  pending viewer keys (`detail_key`); then `1`..`5`, `[` on the Adapt
  sections (`leave_adapt`), `]` / `[`, `d` (Adapt items / detail:
  `AdaptView::diff`), `A` (Valkey middle: `open_in_adapt`), `s`,
  `w` (Valkey middle: `toggle_watch`, see "Watch"),
  `R` (`refresh(focus)`; S3 / DynamoDB / Lambda left and Adapt also invalidate
  the hub's list cache; Valkey: "Refresh levels" under "Watch"), `D`,
  `P`, `?` (Valkey); then `list_key` (which
  calls `View::moved` after a cursor move; `h` on the left is
  `View::left_back`) or `detail_key` (Adapt: `Back` -> `pop_drill`
  first; Lambda: `v` / `V` / `Y` over the environment table, a yank ->
  `LambdaView::yank`, `Back` -> `leave_env`). No Ctrl / Alt. `q`, `i`
  stay the shell's.
- **Writes**: `[cloud] allow_writes` (default `false`,
  `Tab::config_changed`) gates `D` / `P` in `CloudTab::act` and again in
  `run`; with it on, every write goes through a `render_confirm` (`y`
  runs, anything else cancels). `P` on S3 is a two-field form (local
  file relative to `SessionCtx::cwd`, key prefilled with the prefix),
  on DynamoDB a one-field DynamoDB-JSON form prefilled with the selected
  item. A write's `Outcome::Written` re-reads the middle pane.
- **Automatic login** (`ensure_login` / `merge_login` in `poll`; the
  shell polls every built tab, but this one answers
  `Tab::polls_in_background` with `false`, so nothing runs while it is
  not in front):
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

`auth::ping::tests` (`auth/ping/tests.rs`: PingFederate-shaped login /
pass-through / OTP fixtures parsed, decoys in a script and a comment
skipped, `resolve` cases, the `Jar`; a loopback fake Ping + STS - a
cookie set by the first 302 required on the login page and the POST,
the pass-through form's relative action and hidden fields required,
STS checking the form - for the whole flow (creds with the fake's
expiry, SessionDuration, `CLOUD_TOKEN_TTL_MIN` winning), a wrong
password, an OTP page, an unknown page, the hop limit, a redirect loop,
an STS error, a role not offered; every error asserted free of the
password and the assertion), `auth::saml::tests` (three roles over two
accounts: by name / path / ARN / account / both, the ambiguous and
no-match errors, the single-role default; the duration order and
clamp; the STS body; STS success / error / non-XML answers),
`auth::sigv4::tests` (plan test 1: the vectors above, HMAC RFC 4231,
the ElastiCache token shape, dates), `auth::tests` (plan test 2:
`account_login_cache_expiry_and_refresh` against a fake exchange with a
moving clock, the stub, static keys env-over-http and redaction;
`stored_fingerprint_is_pbkdf2`; `stored_credentials_are_shared_and_survive_a_restart`
over `MemStore`, its caches on the test's own logout counter
(`with_generation`; `remove` is checked to move the process-wide one,
which other tests only add to): a second cache and a `fresh_copy` reuse the row without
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
`[manual]` sections and their order, `n`'s field form prefilled from
the cursor's section - aws: a password, `IAM auth [ ]`, TLS locked -, `t` on
the section to manual, a bad port keeping the form open with the
message, TLS flipped by `n` / `y` / `t` and not by typing, the
stored fields, an aws one from a host alone (no IAM, no password), a taken alias refused;
`e` prefilled with `********` and the password kept when untouched;
the profile entry
under [manual], a `url` connection connects without credentials and an `aws` + `iam` one
with the IAM target and the profile's keys - `MockKv::targets` - the
form, edit, `e` on `profile`, `d`), `the_aws_form_iam_toggle_locks_the_password_and_needs_a_user` (aws: a
password saved and connected over `rediss://` with no credentials; IAM
on -> `- IAM token -`, an empty user refused in the form; off again;
`e` to IAM with a user drops the password, the row says ` iam`),
`not_configured_e_opens_settings_and_n_adds_a_connection`,
`the_legacy_profile_entry_appears_only_when_set` (empty `VALKEY_URL`: no
entry; `VALKEY_HOST`: under `[aws]`), `connections::tests::the_section_is_inferred_from_the_url`,
`connections::tests` (CRUD round trip, checks and masking, the field
checks, `v1_rows_migrate_into_fields` (a v1 manual / aws row into the
fields, the v2 JSON, round trips, a stored v1 row rewritten by a save),
the auth path per mode incl. manual TLS + user + password (percent-encoded)
and plain, `aws_without_iam_authenticates_with_the_password` (a password
alone, user + password, a user alone -> no AUTH, nothing, TLS forced,
the same row with `iam` -> the IAM target), the iam migration cases in
`v1_rows_migrate_into_fields`, the profile entry), `valkey::tests::a_silent_server_times_out_at_the_connections_timeout`, `check::tests::valkey_connections_are_checked_by_pick`; every screen asserted ASCII
and free of the mock secret). The viewer rule (plan test 6):
`detail::tests::the_filtered_doc_is_a_vim_viewer` (after a `.` filter
`j j w` / `$` move the column, `V j y` copies exactly the shown lines,
`Y` the whole filtered doc, `/` finds inside it and not outside, `?`
back, `v e y` a word, `i` inert, the title says `json read-only`) and
`tests::value_search_hits_open_in_a_vim_viewer` (a `?` hit opens in
the detail, which claims digits and `?`; `2jkw$`, `V j y`, `Y`, `/`,
`v e y`, `y e`, `Esc Esc` back); `tests.rs`'s `switch` helper leaves the
detail (`[`) before a view digit, as a user does. `detail::tests`, `export::tests` (CSV quoting and
columns, the chooser). Queries / expressions / typed values (plan
`cloud-query-and-valkey-views.md`): `filter_expr::tests` (plan test 1:
every operator, function, literal type, nesting and grouping, paths,
backtick names, reserved words aliased, errors by column, the
evaluator), `views::dynamo::tests` (test 2's form half: the index
choice from the fixture, labels, each sort condition's
`KeyConditionExpression`, typed values, the filter merged, the body;
form errors), `tests::query_form_runs_pages_exports_and_esc_restores_the_scan`
(test 2: `IndexName` / `ScanIndexForward` / `Limit` / `FilterExpression`
in the mock's body, `ExclusiveStartKey` on `n`, the export through the
query, `Esc` back to the scan), `tests::slash_expressions_filter_the_scan_and_plain_text_stays_local`
(test 3), `connections::tests::serverless_signs_a_serverless_token` +
`tests::the_connection_form_takes_serverless_for_aws_iam` (test 4),
`tests::typed_values_against_a_fake_valkey` (test 5: `RealValkey`
against `valkey::fake`: badges / TTL, zset / list / set paging, stream,
string, hash table + `.` + `Enter`, `MEMORY USAGE` refused and
skipped), `detail::tests::a_kv_table_filters_zooms_and_pages`, the
glyph guard's `cloud:valkey-hash*`, `-list`, `-list-more`, `-set`,
`-zset`, `-stream`, `cloud:dynamo-scan-counts`, `-query-form`,
`-query-index-form`, `-query-results`, `-filter-expression`,
`-filter-plain`; measured by `tests::measure_hash_view_and_filter_parse`
(`#[ignore]`). kludge-core: the glyph guard's `cloud:*` screens
(every pane, prompts, value hits, folded / searched / full detail, raw
item, export forms, overwrite and delete confirms, put form; the login
states `cloud:logging-in`, `cloud:creds-token`, `cloud:creds-stored`,
`cloud:login-failed`), `app` digit routing,
`app::cloud_login_tests::a_second_session_reuses_the_stored_login` (two
`App`s over one `Services`; no run while another tab is in front) and
`cloud_cmd::tests::valkey_connections_from_the_cli` (field flags and
the url form store the same row, the refusals, `list` without the
password),
Adapt (plan `cloud-adapt-view.md` revision 2): `adapt::tests`
(`tables_are_discovered_by_suffix` - one deployment, two with one
partial and the note, two complete with the env tie-break and the
alphabetical one, a missing suffix, an override, the failed list;
`the_key_names_the_provider_and_its_environment`,
`the_requests_name_the_right_keys`, `a_user_record_is_masked_and_its_claims_shown`,
`people_are_gathered_with_their_tags`, `each_health_rule_flags_its_case`
(all seven), the time and diff helpers), `tests::adapt`
(`a_opens_the_provider_from_its_hash` - the status line on a hash
without `provider_id` and on a string, every request a Query / GetItem
with its keys and no Scan, `ListTables` once per session;
`the_registry_install_resolves_without_the_index_page`;
`the_sections_render_from_the_fixture` - LATEST first, mappings folded,
`d` diff and back, `V j y`, roles with people, the installs' line and
`errorMessage` first, runtime with its install, People masked and `not
in the user store`, the README rendered, Health;
`each_health_flag_from_the_fixture`; `a_failing_user_store_and_the_masked_export`
(People's error, the rest intact; the export holds no apiKey / raw jwt);
`two_deployments_and_a_missing_store`;
`the_header_names_the_connection_and_a_stale_open_is_dropped` (the
header over `profile` and a stored connection, an open overtaken by a
connect dropped with the note, a removed pick named on the status
line); `adapt_is_left_by_esc_or_bracket`
(`4` inert, `R`); `every_adapt_state_is_ascii`; the probe
`measure_adapt_view`, `#[ignore]`), kludge-storage's
`the_adapt_keys_are_unseeded_once_and_a_set_one_kept`, the glyph
guard's `cloud:adapt-*` screens and `cloud:view-row-adapt-closed` /
`cloud:view-row-adapt-open`.
`cloud_cmd::tests::check_uses_stored_credentials_and_logout_removes_them`
(a real store; `stored, 54m left`, logout, `--all`, the startup prune). Probes (`#[ignore]`, release, `CARGO_TARGET_DIR=
target/probe`): `measure_open_tab_with_mocks`,
`measure_ten_thousand_key_frames`, `measure_list_filter_keystrokes`
(<= 1 ms per keystroke on 10k rows), `measure_two_mb_object_detail`
(< 50 ms), `measure_adapt_view` (`A` to the Provider section drawn:
median 5.5 ms, max 13; a 2 MB README in Cache: median 27 ms, max 28),
`measure_namespace_tree` (10k keys: median 3.5 ms, max 4.8; the `R` merge over 10k listed, 1000 gone and 1000 new: median 3.7 ms, max 4.0 - 2.8 ms before the tree followed the listing),
`measure_pipelined_badges_and_detail` (above), `measure_vault_tree`.
Vault (plan `cloud-vault-view.md`): `vault::tests` (test 1:
`the_login_request_is_signed_and_encoded` - the canonical request,
string to sign and signature against a vector computed independently
with Python's `hashlib` / `hmac` from the AWS suite's credentials and
time, the session token and server id signed and replayed, the body's
base64 fields, the STS region / `global` / `cn-`; `the_role_is_derived`;
`the_config_comes_from_the_profile`; test 2 against the fake:
`reads_against_a_fake_vault` - the exact request lines, the token on
every read, the namespace header, versions, a deleted version,
`Debug` value-free -, `vault_errors_surface_verbatim` - a missing
server-id header, a 403, an unknown role, no credentials (nothing
sent) -, `the_lease_renews_or_logs_in_again` - a moving clock: reuse,
`renew-self`, past the lease a login, non-renewable a login, `fresh`),
`tests::vault` (test 3: `a_lists_an_application_and_the_tree_is_lazy`
- entry = 2 requests, `a`, `--- all ---`, one LIST per opened folder,
`h`, `/`, `d` -, `a_forbidden_top_level_shows_the_hint`,
`a_secret_is_masked_until_revealed_and_again_when_left` - the value on
exactly the revealed row, `yy` / `Y` refused while masked, the real
value copied with its status line, `V`, masked again on `h` and on a
view switch, the chat context value-free -,
`versions_step_and_m_shows_the_metadata`, `no_write_or_export_key_exists`,
`every_vault_state_is_ascii` (not configured, three sizes, full size,
a refused login and `R`), `two_tabs_over_one_hub_log_in_once`,
`a_wide_application_lists_one_folder_per_open`; probe
`measure_vault_tree`), Lambda (plan `cloud-lambda-view.md`): `lambda::tests`
(`fixtures_parse_with_paging` - every call's JSON with its marker /
token, the row; `errors_are_one_line_and_masking_hides_values`;
`the_log_tail_widens_its_window_and_keeps_the_newest` - one window, the
widest, no log group, pages capped; `the_real_client_against_a_fake_pages_and_scopes`
- a loopback fake: `Marker` followed, paths, an ARN encoded, a missing
policy `None`, a refusal's line, logs signed for `logs` with the
target; `an_arn_path_signs_double_encoded`), `tests::lambda`
(`the_three_panes_render_from_the_mock` - the five reads on open,
every section, masked JSON, read-only `D` / `P`, the chat context;
`the_environment_is_masked_until_revealed`;
`logs_are_fetched_searched_and_re_fetched`;
`lambda_functions_bypass_the_list`; `a_refused_policy_and_logs_show_the_note`;
`the_export_is_masked`; `five_selects_the_view_and_help_lists_every_new_key`;
`every_lambda_state_is_ascii`; the probe `measure_lambda_view`),
`check::tests::the_lambda_line_lists_or_gets_the_named_functions`,
kludge-core's `cloud_cmd::tests::check_reports_and_exit_codes` (the
lambda line), `app::cloud_tests` (`5` is the view) and the glyph
guard's `cloud:lambda-*` screens (the list, the filter prompt, every
section, the environment masked / one row / all revealed, the logs full
size, the export form, refused sections, a refused list, not
configured; the secret only on the revealed ones, never the code
location's token).
`check::tests::the_vault_line_logs_in_and_lists_the_top_level`
(test 4), kludge-core's `cloud_cmd::tests::check_reports_and_exit_codes`
(the vault line through the CLI) and the glyph guard's `cloud:vault-*`
screens (top level, `a` prompt, tree, masked / one row revealed / all
revealed, a deleted version, metadata, left again, the top level
forbidden, a refused login; the value on screen only in the revealed
ones, never a token). No test touches the network: backends are mocks or a
loopback fake.
