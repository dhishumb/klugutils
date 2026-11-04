# Valkey Cluster routing

Source: the owner's work report and spec (2026-11-04), kept as written in
Design; Measurement and Builder brief added.

## Goal

The Cloud tab reaches an ElastiCache Valkey cluster through its
configuration endpoint, but a key owned by another shard answers
`MOVED 9684 adaptv2-valkey-replication-group-0002-001...`, shown as a final
`valkey: ...` error, and `SCAN` lists only the node that took the
connection. Make the in-crate client cluster-aware - follow `MOVED` /
`ASK`, route by slot, split pipelines by node in reply order, scan every
primary - while standalone Redis / Valkey behaves exactly as today. The
saved `clustercfg.*` endpoint is right; the client must discover and route.

## Design

### Topology

- A cluster topology on `RealValkey`, keyed by the existing connection
  fingerprint, discovered lazily with `CLUSTER SLOTS` against the seed.
- Parsed: slot ranges with their primary `host:port`; a sorted, deduplicated
  primary list (for the cluster-wide `SCAN`); a refresh time.
- Primaries only (replicas may be stale and need `READONLY`).
- Cached briefly (60 s); refreshed after an unknown slot or a redirect that
  disagrees with the cache; dropped when the fingerprint changes.
- `ERR cluster support disabled` keeps today's standalone path. Any other
  discovery failure is a visible error, never a silent standalone.
- An empty host in `CLUSTER SLOTS` resolves to the address that answered.
  Malformed ports and overlapping or uncovered ranges are a one-line,
  secret-free error.

### Slots and command routing

- `slot = crc16(key or hash tag) % 16384`, CRC16/XMODEM, the first
  non-empty `{...}` hash tag; a pure helper tested on Redis Cluster's
  published vectors.
- One key-extraction table for every command `KvBrowser` sends: `TYPE`,
  `TTL`, `GET`, `HGETALL`, `HGET`, `HLEN`, `LRANGE`, `LLEN`, `SMEMBERS`,
  `SCARD`, `SSCAN`, `ZRANGE`, `ZCARD`, `XREVRANGE`, `XLEN`, `STRLEN`,
  `OBJECT ENCODING`, `MEMORY USAGE`. No routed key: `PING`, `INFO`,
  `CLUSTER SLOTS`, `SCAN`, `AUTH`, `SELECT`, `ASKING`. An unknown command
  goes to the seed (never guess an argument is a key).
- `RealValkey::run`: route known keys by the cached slot map; group the
  independent commands by node and pipeline each group; restore replies to
  the caller's order; separate list / detail connection slots per physical
  node (the detail never waits behind badges, as today).
- Invariant, documented next to `run`: browser pipelines are independent
  commands, not atomic multi-key operations. A future atomic need gets its
  own API that rejects cross-slot keys.

### Redirects

- Parse only exact `MOVED <slot> <host>:<port>` / `ASK <slot> <host>:<port>`
  server errors, bracketed IPv6 included. Never follow an invalid slot, host
  or port.
- `MOVED`: update that slot's owner, retry the command on the named node,
  refresh the topology.
- `ASK`: on the named node send `ASKING` and the command on the same
  connection; the slot owner is not replaced.
- At most three redirects per command, loops detected; the final error says
  cluster redirect handling was exhausted, may name the slot and the masked
  endpoint, never credentials. Other server errors behave as today.
- A redirect inside a caller's pipeline retries only that command; the other
  replies are kept.

### Connections, TLS, authentication

- A node target is the seed target with only host and port replaced: TLS,
  timeout, user, password, database and IAM settings kept.
- TLS verifies the redirected node's hostname.
- Password / ACL `AUTH` on every new node connection.
- ElastiCache IAM mints a fresh token per new connection with the same
  cache name and user; the redirect host never replaces `VALKEY_CACHE`.
- `SELECT` stays for standalone; cluster mode with a non-zero database
  fails clearly (cluster supports db 0 only).
- Only the failed physical connection drops on an I/O / protocol error; a
  redirect is not an I/O failure and keeps the connection.

### Cluster-wide SCAN

- The `u64` cursor becomes an opaque scan cursor: primary index + that
  primary's cursor. Primaries sorted by `host:port`; start at zero, advance
  within a primary until its cursor is 0, then the next; done after every
  primary returned 0. Empty pages are skipped internally until a key or the
  end.
- Used by `KvBrowser::scan` / `ScanPage`, `Job::KvScan` / `Outcome::KvScan`,
  `ValkeyView`, refresh / watch paging, `kl cloud valkey keys`, value
  search and export, the mocks and the fake server.
- Keys deduplicated across primaries within one listing. A changed primary
  list mid-scan restarts that listing once (deduplicated); repeated changes
  are a clear error.
- `SCAN MATCH` stays server-side per primary with the local filter on top;
  `COUNT` stays a per-node hint; the UI's batch and load-all caps unchanged.

### Out of scope

Writes or transactions across slots; replica reads, `READONLY`, sentinel,
failover policy beyond refresh + redirects; cluster pub/sub; persisting the
topology (it stays in memory, owned by `CloudHub`).

## Files

- `crates/kludge-tab-cloud/src/valkey.rs` - topology, slots, redirects,
  node pools, pipeline partitioning, the scan cursor (split into
  `valkey/cluster.rs` if it helps; valkey.rs is 86k already).
- `crates/kludge-tab-cloud/src/jobs.rs`, `views/valkey.rs`, `lib.rs`,
  `mock.rs`, the fake Valkey server - the cursor and fixtures.
- `crates/kludge-tab-cloud/src/check.rs` - `PING` / `INFO` as today, a
  redirected probe where it applies.
- `crates/kludge-core/src/cloud_cmd/quick.rs` (+ `quick/tests.rs`) -
  cluster-wide `valkey keys`, `valkey get` routed.
- `crates/kludge-core/src/valkey_reader.rs` - the `[http.providers]` reader
  goes through the same routing (a provider key on another shard).
- `crates/kludge-tab-cloud/src/tests/{pipeline,refresh,watch,tree}.rs`,
  `crates/kludge-tab-git/src/ship_tests.rs` if the surface change reaches it.
- `docs/guides/cloud.md`, `crates/kludge-tab-cloud/CLAUDE.md`, CHANGELOG
  `[Unreleased]`.

No new crate, no tab-to-tab dependency.

## Tests that must pass

1. Slot hashing matches Redis vectors: plain keys, hash tags, empty braces,
   malformed braces.
2. Redirect parsing accepts `MOVED` / `ASK` with IPv4, DNS and bracketed
   IPv6 and rejects malformed slots and endpoints.
3. A loopback three-server fixture (one seed, two primaries via
   `CLUSTER SLOTS`): a key command gets `MOVED`, is retried on the owner,
   and later calls route directly (the owner's command count proves it).
4. `ASK` sends `ASKING` + the command on one connection; the stable owner is
   unchanged.
5. Redirect loops and repeated topology movement stop at the bound with a
   useful error.
6. A badge pipeline over keys in two slots is split by node and its replies
   come back in the original order; detail and list slots stay separate per
   node.
7. Cluster `SCAN` visits every primary, follows each cursor, keeps `MATCH`,
   deduplicates, ends only after all nodes.
8. A topology change during `SCAN` restarts once with no duplicate rows;
   repeated changes fail instead of looping.
9. Standalone fake Valkey: behavior and connection counts unchanged;
   `ERR cluster support disabled` takes the old path.
10. ACL / password and IAM targets authenticate on redirected node
    connections; logs and errors never contain a secret.
11. The Cloud tab opens a key owned by the second shard without showing
    `MOVED`; refresh, watch, value search, typed detail and export work.
12. `kl cloud valkey keys --conn <cluster>` lists keys from all primaries.
13. Workspace tests, `cargo check -p kludge-core --no-default-features`, a
    plain `cargo build -p kludge-core`, zero warnings (dev and release).

No test opens a network connection beyond loopback fixtures, waits on the
clock, or touches `~/.kludge` or the user's server.

## Measurement

- Steady-state cost on a cluster: after the first redirect, a second open of
  the same key sends exactly one command to the owner and none to the seed
  (fixture counts, test 3).
- Badge pipeline round trips: one pipeline per node touched, not per key
  (fixture counts, test 6).
- Standalone: connection and command counts identical to 6.3.1 on the
  existing pipeline / refresh / watch tests (test 9).
- Real cluster: the owner checks at work - the `MOVED 9684` key opens, and
  `* all keys` count matches `redis-cli --cluster call ... DBSIZE` summed
  over primaries. Not available at home; reported as unverified.

## Builder brief

Implement Valkey Cluster routing in kludge's in-crate Valkey client exactly
as `docs/plans/valkey-cluster.md` (Design) says. Work in your worktree;
don't commit.

- Read first: `CLAUDE.md` (root), `crates/kludge-tab-cloud/CLAUDE.md`,
  `crates/kludge-tab-cloud/src/valkey.rs` (`RealValkey`, `run`,
  `command_on`, `ScanPage`, the fake server), `jobs.rs`,
  `views/valkey.rs`, `crates/kludge-core/src/cloud_cmd/quick.rs`,
  `crates/kludge-core/src/valkey_reader.rs`.
- Constraints: no new crate (CRC16/XMODEM in-crate); no network beyond
  loopback fixtures in tests; tests never wait on the clock (gate on
  channels / fixture state; a 60 s deadline only as a hang-catcher); the
  topology TTL comes from an injectable clock or is driven by the test,
  never slept on; no secret in an error, log line or `Debug`; nothing
  blocking moves into render or the session thread; `.lock()` on shared
  state uses `unwrap_or_else(|e| e.into_inner())`; ASCII-only literals in
  UI strings; no Alt / Ctrl / capital / bare-Space keys (none should be
  needed). Standalone behavior and connection counts stay exactly as now.
- Tests: all thirteen in "Tests that must pass", next to the code they
  cover.
- Gate: `cargo test --workspace`, `cargo build -p kludge-core`,
  `cargo check -p kludge-core --no-default-features`, and zero warnings:
  `cargo build --workspace --all-targets 2>&1 | grep '^warning: ' | grep
  -Evc 'linker stderr|generated [0-9]+ warning'` prints 0, dev and
  `--release`. Never `cargo fmt --all`; never `git stash` / `checkout --`
  / `restore` / `reset --hard`.
- Docs: `docs/guides/cloud.md` (cluster endpoints work: routing, redirects,
  the full scan, db 0 only), `crates/kludge-tab-cloud/CLAUDE.md`, a
  CHANGELOG `[Unreleased]` entry. Don't bump the version.
- Report: files changed; each numbered test's name and result; the
  measurement counts; the gate's pass / fail / ignored counts and warning
  counts; anything unverified (a real ElastiCache cluster is).
