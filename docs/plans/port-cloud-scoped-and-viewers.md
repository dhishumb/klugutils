# Port: resource-scoped AWS browsing, Valkey cache name, read-only vim viewers

## Goal

Two ports from the work clone (v3.25.1, v3.25.2-v3.25.5) plus one rule the
user set after using them: resource-scoped roles that cannot list
buckets / tables must still browse the ones they know; ElastiCache IAM
must sign the cache name, not the hostname label; and **every text pane
in kludge - a viewer as much as an editor - answers vim motions, visual
selection, yank and search**, so filtered Cloud results can be copied
without any edit / save.

## Design

### Cloud credentials and regions (`kludge-tab-cloud`)
- `AWS_DEFAULT_REGION` is accepted as an alias of `AWS_REGION`;
  `AWS_S3_REGION` / `AWS_DYNAMODB_REGION` override it per service
  (`aws.rs` region selection takes the service).
- Static keys accept `AWS_SESSION_TOKEN` (already) - verify and test.
- Source priority unchanged: static keys > `CLOUD_LOGIN_CMD` >
  `CLOUD_LOGIN_URL`.

### Resource-scoped S3 / DynamoDB
- `S3_BUCKETS` (comma- or newline-separated; `s3://` prefix and trailing
  `/` normalised) lists those buckets without calling `ListBuckets`.
- Without `S3_BUCKETS`: call `ListBuckets`; on `AccessDenied`, if
  `AWS_S3_BUCKET_PREFIXES` is set, expand each prefix to
  `<prefix>-<AWS_S3_ACCOUNT | AWS_SAML_ACCOUNT | CLOUD_ACCOUNT>-<AWS_S3_REGION
  | us-east-1>`; any other failure is shown, never replaced.
- `DYNAMODB_TABLES` likewise bypasses `ListTables`; absent + `AccessDenied`
  falls back to `AWS_DYNAMODB_TABLES`.
- The list pane header says `(configured)` when the list came from the
  profile; a bucket / table that then fails to open shows the AWS error
  code + request id (no secrets) and a one-line hint naming the permission
  (`s3:ListBucket`, `s3:GetObject`, `dynamodb:Scan`).
- `kludge cloud check`: when `S3_BUCKETS` / `DYNAMODB_TABLES` are set,
  probe the first configured bucket (`ListObjectsV2` max-keys 1) / table
  (`DescribeTable`) instead of the account-wide list, and say so.
- Seed `S3_BUCKETS` and `DYNAMODB_TABLES` as empty cloud keys
  (`CLOUD_SEED_KEYS`, a `cloud_keys_v3` marker so existing profiles get
  them once).

### Valkey IAM cache name
- `ValkeyConn` gains `cache: Option<String>`; the form shows `cache name`
  for aws + IAM connections; CLI `--cache <name>`; applied as
  `VALKEY_CACHE` for `sigv4::elasticache_token`; old rows fall back to
  the endpoint's first hostname label (today's behaviour).

### Read-only vim viewers - the rule
- **Rule (root `CLAUDE.md`, Code conventions):** every pane that shows
  text answers the same vim vocabulary. Editors are `kludge_buffer::Buffer`.
  Viewers are either a read-only `Buffer` (`Buffer::readonly`) or
  `kludge_buffer::json_view::DocView`, and both must support: motions
  `h j k l w b e W B E 0 ^ $ gg G { } %`, counts, `PgUp` / `PgDn` / `zz`
  (the Ctrl-less page keys), `/` `?` `n` `N` search, visual `v` (char),
  `V` (line) with `y` yank to the clipboard and `Y` for the whole text,
  `yy` for the line, and `Esc` to drop a selection. No edit keys in a
  viewer (`i a o d c x p u` are inert and the modeline says `read-only`).
  A new viewer must use one of the two; the glyph guard and a
  `viewer_vocabulary` test in `kludge-buffer` enforce the key set on both.
- Apply it now to: Cloud detail **including the `.` path-filtered doc
  and the `?` value-search results** (the filtered doc is a `DocView` too
  and must answer the same keys), the HTTP response viewer, the Git
  Preview pane and review diffs (yank a hunk / lines), the DB view's
  Detail pane, the Notes detail pane, the Files preview pane. Where a
  pane is already a `DocView`, add the missing motions to `DocView` once;
  where it is bespoke (`Paragraph` with a scroll offset), swap it for a
  read-only `Buffer` fed the same text (windowed for > 1 MB as today).
- Shared implementation: the motion resolution lives in
  `kludge_buffer::vim` already; `DocView` gets a `handle_motion(key) ->
  bool` that uses it over the laid-out lines and a `Selection` the
  renderer highlights; yank goes through the same clipboard abstraction
  the editor uses (`RegisterClipboard` / `arboard`), so `"+` and the
  registers work in viewers too.

## Files

`crates/kludge-tab-cloud/src/{aws,s3,dynamo,connections,check,lib}.rs`,
`crates/kludge-tab-cloud/src/views/{s3,dynamo,valkey}.rs`,
`crates/kludge-tab-cloud/src/detail.rs`, `crates/kludge-profiles/src/lib.rs`
(seed keys), `crates/kludge-storage/src/env_store.rs` (`cloud_keys_v3`),
`crates/kludge-core/src/cloud_cmd.rs`, `crates/kludge-buffer/src/{json_view,
buffer,vim}.rs` (+ `viewer.rs` if a shared trait helps),
`crates/kludge-tab-http/src/response.rs`, `crates/kludge-tab-git/src/{lib,
review/*}.rs`, `crates/kludge-tab-db/src/lib.rs`, `crates/kludge-tab-notes/
src/lib.rs`, `crates/kludge-tab-explorer/src/lib.rs`, root `CLAUDE.md`
(the rule), crate `CLAUDE.md`s, `docs/guides/{cloud,keybindings}.md`,
`CHANGELOG.md`, `work/PORTED.md`.

## Tests that must pass

1. Region: `AWS_DEFAULT_REGION` alone works; per-service overrides pick
   the right endpoint host in the signed request (mock).
2. `S3_BUCKETS` parsing (commas, newlines, `s3://`, trailing `/`); the
   list pane shows `(configured)` and never calls `ListBuckets` (mock
   asserts); `AccessDenied` + prefixes expands with each account key in
   priority order and the default region; another error surfaces;
   `DYNAMODB_TABLES` and the legacy fallback likewise; failing to open a
   configured bucket shows the code + hint.
3. `kludge cloud check` probes the configured bucket / table and says so.
4. Valkey `cache`: form field, CLI flag, `VALKEY_CACHE` reaches the token
   (sigv4 test vector with cache name != host label), old rows fall back.
5. Viewer vocabulary: a table-driven test runs every key in the rule
   against a `DocView` and a read-only `Buffer` and asserts the cursor /
   selection / clipboard outcome; the edit keys are inert and the
   modeline says `read-only`.
6. Cloud detail: after a `.` filter and after a `?` value search, `w`
   `$` `V j y` yank exactly the shown lines; `Y` yanks the whole filtered
   doc; `/` finds within the filtered doc.
7. HTTP response, Git preview / review, DB detail, Notes detail, Files
   preview: one test each that `V j y` yanks two lines and `i` does
   nothing.
8. Glyph guards (new screens for selection highlights); seed marker test;
   `cargo test --workspace`; slim build.

## Measurement

Cloud detail open on a 2 MB object unchanged (< 50 ms probe); a motion
in a 100k-line `DocView` under 1 ms; no new per-render work.

## Builder brief

Implement the Design in full in your worktree on branch
`port-cloud-viewers`; one commit at the end with the trailer
`Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>`. Read
`CLAUDE.md`, `crates/kludge-tab-cloud/CLAUDE.md`,
`crates/kludge-buffer/CLAUDE.md`, `docs/guides/cloud.md`,
`work/port-from-work.md`, this plan. No `cargo fmt --all`, no `git
stash` / `git checkout --` / `git restore` / `git reset`; no live binary;
no network in tests; no Ctrl/Alt; ASCII chrome; nothing from the cloud
written to disk; no secret in any message. Gates before commit:
`cargo test --workspace --no-fail-fast` exits 0, `cargo check
--no-default-features -p kludge-core --tests`. Report: each design item
done / partial / dropped with reason, the viewer key table as
implemented and which panes now use which type, the measurement numbers,
test counts, deviations, unverified.
