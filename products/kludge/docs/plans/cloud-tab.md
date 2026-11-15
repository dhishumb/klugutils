# Cloud tab — Valkey / S3 / DynamoDB viewer

## Goal

Tab 8, **Cloud**: browse Valkey (Redis-compatible), S3 and DynamoDB
from kludge. All three authenticate with IAM credentials derived from
an account user id + password + region taken from the active profile's
env section; Valkey can alternatively take a connection string. This
plan lays the plumbing (crate, auth, clients behind traits, the tab
shell with three views, mock backends and tests); the token-generation
details and the views' features are filled in with the user.

## Design (plumbing)

- **No AWS SDK.** The SDK pulls in dozens of crates and adds minutes
  to the build and megabytes to the binary. kludge already has
  `reqwest` (rustls); S3 and DynamoDB are plain HTTPS APIs (S3 REST
  with XML listings; DynamoDB JSON over `x-amz-target`). Requests are
  signed with **SigV4** implemented in-crate (~150 lines over `sha2` +
  `hmac`; `hmac` is in the tree via rustls' stack — verify, else it's a
  tiny add). Valkey speaks RESP over TCP/TLS (`tokio-rustls` is in the
  tree); ElastiCache IAM auth is a SigV4-presigned URL used as the
  password. *Why:* keeps startup, memory and compile time where they
  are.
- **Credentials come from the profile.** The active profile's env
  section supplies `AWS_REGION`, plus either static keys
  (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`)
  or the account pair (`CLOUD_USER`, `CLOUD_PASSWORD`) that a
  **token provider** turns into temporary IAM credentials. The provider
  is a trait (`CredentialSource`) with two implementations at first:
  `StaticKeys` and `AccountLogin` (the user's flow — details tomorrow:
  endpoint, request shape, token lifetime, refresh). Credentials are
  cached per profile with their expiry and refreshed on a worker
  before use; never written to the store or shown on screen.
- **Valkey connection.** `VALKEY_URL` (`redis://` / `rediss://`, with
  or without password) wins when present; otherwise
  `VALKEY_HOST`/`VALKEY_PORT`/`VALKEY_USER` + IAM auth token.
- **Clients behind traits**, each with a mock for tests:
  `KvBrowser` (Valkey: `SCAN` with pattern, `TYPE`, `GET`/`HGETALL`/
  `LRANGE`/`SMEMBERS`/`ZRANGE`, `TTL`, `INFO`), `ObjectStore` (S3:
  list buckets, list prefix with delimiter, head, get range, put small,
  delete), `TableStore` (DynamoDB: list tables, describe, scan/query
  with pagination, get item, put/delete item). All async on the shared
  runtime, results via channel, merged in `poll`.
- **Tab shell.** Three views switched with `1`/`2`/`3` inside the tab
  (or `]`/`[`): each a two-pane browser (left list / tree, right
  detail) using the same key vocabulary as the rest of kludge
  (`j`/`k`, `Enter`, `h`/`l`, `/` filter, `y` copy, `R` refresh, `?`
  help). A status row shows profile, region, credential state
  (`static` / `token 42m left` / `not configured`) and the last error.
  Until credentials exist the views show what keys to set.
- **Safety rails.** Read-only by default; `[cloud] allow_writes = false`
  gates put/delete, and writes always confirm. Nothing from the cloud
  is cached to disk. Response bodies > 1 MB are windowed like the
  review view.
- **Rules held.** ASCII only (guards), no Ctrl/Alt, per-session
  cursors and credential cache, poll-vs-render, addon crate behind
  `tab-cloud` (default-on), no dependency on other tab crates.

## Design (views — second run)

- **Three panes in every view**: left = the top-level list (S3 buckets,
  DynamoDB tables, Valkey key namespaces / SCAN pattern), middle = the
  drill-down (S3 prefixes and objects under the bucket, Dynamo items
  from a scan or query, Valkey keys matching the pattern with type and
  TTL), right = the detail (object body, item JSON, key value). `[` /
  `]` move between panes, arrows and `h j k l` move within; `Enter`
  drills in, `h`/`Backspace` steps back up.
- **Search string at every level.** `/` filters the focused list
  (buckets or tables by name, prefixes/objects by key, items by any
  attribute text, Valkey keys by `SCAN MATCH` pattern), live as you
  type; `n`/`N` step through matches in the detail. Valkey additionally
  gets value search: `?` scans values of the listed keys (bounded, on a
  worker, with a count and a cancel).
- **Detail is the HTTP response viewer**: pretty JSON with folds, `/`
  search, `V`+`y` / `Y` copy, `f` full size, `.` JSON path filter;
  S3 objects: text/JSON shown directly, binary shows headers and size,
  range reads for large objects; Dynamo items: attribute-typed JSON
  (`{"S": ..}` unwrapped to plain JSON for reading, raw with `r`).
- **Export** (`s` in any pane, path form): the current object body;
  the selected item or every item in the current scan/query as JSON
  lines or CSV (prompted); the listed Valkey keys as JSON (`{key, type,
  ttl, value}`) or the one key's value; a bucket prefix listing as CSV.
  Writes go on a worker with progress and never overwrite without a
  confirm.
- **Pagination**: S3 continuation tokens, Dynamo `LastEvaluatedKey` and
  Valkey SCAN cursors drive "load more" on reaching the end of the
  middle pane (`G` keeps loading); counts show `200 of ?`.
- **Performance**: every list is windowed; scans run on workers,
  merged in `poll`, cancellable with `Esc`; detail bodies > 1 MB are
  windowed like the HTTP response view; nothing runs per keystroke
  except the local list filter.

## Files

- `crates/kludge-tab-cloud/` (new): `auth/{mod,sigv4,static_keys,
  account_login}.rs`, `valkey.rs` (RESP client), `s3.rs`, `dynamo.rs`,
  `views/{valkey,s3,dynamo}.rs`, `lib.rs`, `CLAUDE.md`; `Cargo.toml`
  feature; `App::new` registration; config `[cloud]`; docs
  (`docs/guides/cloud.md`, README, root CLAUDE.md), CHANGELOG.

## Tests that must pass (plumbing)

1. SigV4 signs the AWS documentation test vectors byte-for-byte.
2. `StaticKeys` yields the profile's keys; `AccountLogin` is a stub that
   returns "not configured" until the flow is specified, with its
   cache/expiry/refresh logic unit-tested against a fake endpoint.
3. RESP encoder/decoder round-trips arrays, bulk strings, integers,
   errors, nulls; a fake Valkey server answers `SCAN`/`GET`/`HGETALL`.
4. S3 list-objects XML and DynamoDB scan JSON fixtures parse into the
   trait types with pagination tokens.
5. The tab renders all three views with mocks, shows "not configured"
   without credentials, and the glyph guards include its states.
6. Writes are refused with `allow_writes = false` and confirm otherwise.
7. Slim build without `tab-cloud` compiles.

## Measurement

Binary size delta ≤ 1.5 MB; server start unchanged; opening the tab
with mocks under 5 ms; listing a 10k-key mock SCAN windowed at ≤ 1 ms
per frame.

## Tests (views)

8. Three-pane navigation per view with mocks: `[`/`]`, `Enter` drills,
   `Backspace` returns, cursor and scroll preserved per pane.
9. `/` filters each level; Valkey `?` value search returns only
   matching keys and is cancellable.
10. Detail: JSON item/object folds and searches; Dynamo attribute types
    unwrap and `r` shows raw.
11. Export: object body, items as JSON lines and CSV, keys as JSON;
    refuses to overwrite without confirm.
12. Pagination: a 2,500-item mock scan loads in pages on `G`; counts
    read `1000 of ?` then `2500`.
13. Glyph guards for every pane state; probes: list filter ≤ 1 ms per
    keystroke on 10k entries, 2 MB object detail opens < 50 ms.

## Builder brief

Plumbing run only (everything above; `AccountLogin` as a stub with the
trait, cache and refresh in place). Then a second run once the
account-login flow and the views' feature list are specified with the
user. Read `CLAUDE.md`, `crates/kludge-tab-api/CLAUDE.md`,
`crates/kludge-tab-http/CLAUDE.md` (reqwest usage), the add-tab skill,
this plan; do not commit; tree rules; no live binary; no network in
tests. Report: files, the auth trait and SigV4 test results, the trait
surfaces, size/start-time deltas, deviations, unverified.
