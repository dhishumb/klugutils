# Valkey `[aws]` connections discovered from ElastiCache

## Goal

Typing an AWS Valkey endpoint into a form makes no sense when the
account can list its own caches. The `[aws]` section becomes the
ElastiCache list for the active profile's credentials - serverless and
cluster endpoints, detected - connecting with IAM; only user/password
connections stay hand-made in `[manual]`.

## Design

- **ElastiCache client** (`elasticache.rs`, SigV4 `elasticache`, the
  Query API at `https://elasticache.<region>.amazonaws.com/`, XML
  replies parsed with `roxmltree` like S3): `DescribeServerlessCaches`
  (name, endpoint address + port, engine, status, user group ids),
  `DescribeReplicationGroups` (id, configuration / primary endpoint,
  cluster-mode flag, auth-token / transit-encryption flags, user group
  ids, status), and `DescribeUsers` (user id, user name, authentication
  type: `iam` / `password` / `no-password`) to offer the IAM-enabled
  users. Paginated with `Marker`; every call read-only.
- **The `[aws]` list** is that discovery for the active profile +
  region: rows `name  endpoint:port  serverless|cluster  engine  status`,
  cached in Lance (`cloud/valkey_aws`, keyed by profile fingerprint +
  region, 24 h TTL, so it shows offline and loads instantly); `R`
  refreshes. `Enter` connects with IAM: cache name = the serverless
  cache name or the replication group id, `serverless` from which API
  it came, TLS on, user = the profile's `VALKEY_USER` if set, else the
  first IAM-type user of the cache's user group (`DescribeUsers`
  filtered), else a prompt listing the IAM users. The old hand-typed
  `[aws]` rows migrate: on first load, each is matched to a discovered
  cache by endpoint and dropped (its user kept as the profile's
  `VALKEY_USER` if the profile has none); an unmatched one stays as a
  `[manual] (iam)` row so nothing is lost. `n` creates `[manual]` rows
  only; `e` on an `[aws]` row edits only the user.
- **Permissions**: a refused `Describe*` shows `elasticache:Describe*
  denied: <code>` in the section and the cached list, if any, with
  `(cached <age>)`; `kludge cloud check` adds `elasticache` (the
  three describes, counts only).
- Shared via `CloudHub` (the discovery cache per fingerprint + region);
  per session: cursor, selection, prompts. Rules: ASCII, no Ctrl/Alt,
  no bare Space, mocks, nothing but the list cached.

## Files

`crates/kludge-tab-cloud/src/{elasticache.rs (new), views/valkey.rs,
connections.rs, hub.rs, check.rs, lib.rs, mock.rs}`,
`crates/kludge-storage` (the `cloud/valkey_aws` table name),
`crates/kludge-core/src/cloud_cmd.rs`, crate `CLAUDE.md`,
`docs/guides/cloud.md`, `CHANGELOG.md`.

## Tests that must pass

1. XML fixtures for all three describes (with `Marker` paging) parse
   into the rows; the request is SigV4-signed for `elasticache` with
   the right `Action` / `Version`.
2. The `[aws]` list renders from the mock, serverless vs cluster
   detected, cache name and serverless flag reach `elasticache_token`;
   `VALKEY_USER` / first IAM user / prompt order; `R` refreshes; the
   cached list serves offline with its age; a denied describe shows the
   message.
3. Migration: a typed `[aws]` row matching an endpoint is dropped and
   its user kept; an unmatched one becomes `[manual] (iam)`.
4. `kludge cloud check` prints the elasticache line; glyph guard
   screens; `cargo test --workspace`; slim build.

## Measurement

Discovery for 50 caches under 3 round trips per describe page;
opening the Valkey view with a cached list under 5 ms.

## Builder brief

Implement in your worktree on branch `valkey-aws-discovery`; one
commit at the end with the trailer `Co-Authored-By: Claude Fable 5.1
<noreply@anthropic.com>`. Read `CLAUDE.md`,
`crates/kludge-tab-cloud/CLAUDE.md` (connections, CloudHub, Valkey),
`src/s3.rs` for the XML Query-API style, this plan. No `cargo fmt
--all`, no `git stash` / `git checkout --` / `git restore` / `git
reset`; no live binary; no network in tests; no Ctrl/Alt; no bare
Space; ASCII chrome; nothing from the cloud cached but the list; no
secret in any message. Another builder is concurrently changing tab
navigation in kludge-core / kludge-tab-api / kludge-tab-editor - stay in
the cloud crate, storage table-name constants and `cloud_cmd.rs`.
Gates: `cargo test --workspace --no-fail-fast` exits 0, `cargo check
--no-default-features -p kludge-core --tests`. Report: the API calls
made, the list render, the user-selection rule, the migration result,
test counts, deviations, unverified.
