# Cloud: DynamoDB query / filter expressions, Valkey serverless + typed views

## Goal

Text search over scanned DynamoDB items is useless for real tables; the
user needs key-condition queries on the table or an index plus filter
expressions. Valkey needs a `serverless` flag on the connection (not a
profile key) and a display that shows hashes as field / value and other
types in their shape.

## Design

### DynamoDB query
- `DescribeTable` (already fetched on open; a refused one no longer
  blocks) supplies the key schema and GSIs / LSIs. `q` in the items pane
  opens a **Query form**: `index` (choice: table, each index by name),
  `partition key = ` (name shown, value typed; strings / numbers
  detected, `"..."` forces string), `sort key` (choice of condition
  `none | = | < | <= | > | >= | begins_with | between`, value(s)),
  `filter` (free text, see below), `limit` (default 100), `order`
  (asc / desc), `consistent` toggle (table only). `Enter` runs `Query`
  on a worker; results replace the items pane with a `(query)` title and
  the condition summarised in the pane footer; `Esc` returns to the
  scan; `n` loads the next page (`LastEvaluatedKey`).
- **Filter expressions typed with literals.** The user types
  `status = "active" AND age > 30 AND contains(tags, "x")`; kludge parses
  it (`filter_expr.rs`: a small recursive-descent parser over the
  DynamoDB grammar - comparisons, `BETWEEN`, `IN`, `AND` / `OR` / `NOT`,
  parentheses, functions `attribute_exists`, `attribute_not_exists`,
  `attribute_type`, `begins_with`, `contains`, `size`; dotted paths and
  `[n]` indexes; literals: `"string"`, numbers, `true` / `false`,
  `null`) and emits the placeholder form (`#n0 = :v0 AND ...`) with
  `ExpressionAttributeNames` / `Values` typed as `S` / `N` / `BOOL` /
  `NULL`. A parse error names the column. `/` in the items pane now
  applies the same filter to a **scan** (`FilterExpression` on `Scan`),
  keeping the old plain-text behaviour when the text does not parse as
  an expression (status line says which).
- Item count and `ScannedCount` / `Count` shown; `s` export honours the
  current query / filter (uses the same request, paginated).

### Valkey
- `ValkeyConn.serverless: bool` (aws + IAM only): form toggle
  `serverless`, CLI `--serverless`, applied as `VALKEY_SERVERLESS=true`
  so the IAM token carries `ResourceType=ServerlessCache`; the profile
  key still works as a fallback for old setups and the form prefills from
  it. JSON v2 field `"serverless"`, absent = false.
- **Typed value display** in the detail pane (a `DocView` / `ViewerPane`
  per the viewer rule, so motions / yank work):
  - header row: `key  type  ttl  encoding  memory` (`OBJECT ENCODING`,
    `MEMORY USAGE` when the server allows; skipped on error);
  - `string`: JSON pretty-printed when it parses, else raw;
  - `hash`: two columns `field | value`, values JSON-pretty inline when
    short, `Enter` on a field opens the value full-size; `/` filters
    fields;
  - `list` / `set` / `zset`: `index | value` (`zset`: `score | member`),
    paged by 200 (`LRANGE` / `SSCAN` / `ZRANGE WITHSCORES`), `n` more;
  - `stream`: `id | fields` for the last 100 entries (`XREVRANGE`);
  - the key list shows a type badge (`str hash list set zset strm`) and
    TTL, both from the existing `TYPE` / `TTL` calls.
- `kludge cloud check <profile> [--valkey <name>]` already exists at
  work (see the pasted repair note): add `--valkey <name>` here too if
  missing, probing only that connection.

## Files

`crates/kludge-tab-cloud/src/{dynamo.rs, filter_expr.rs (new),
views/dynamo.rs, views/valkey.rs, valkey.rs, connections.rs, detail.rs,
check.rs, lib.rs}`, `crates/kludge-core/src/cloud_cmd.rs`,
`crates/kludge-tab-cloud/CLAUDE.md`, `docs/guides/cloud.md`,
`CHANGELOG.md`.

## Tests that must pass

1. `filter_expr`: every operator / function / literal type / nesting
   parses to the expected placeholder expression and attribute maps;
   bad input names the column; reserved words (`status`, `name`,
   `size`...) are always aliased with `#n`.
2. Query form: index choice lists GSIs from a `DescribeTable` fixture;
   each sort-key condition builds the right `KeyConditionExpression`;
   the mock receives `IndexName`, `ScanIndexForward`, `Limit`,
   `ExclusiveStartKey` on `n`; `Esc` restores the scan; export uses the
   query.
3. `/` with an expression sends a `FilterExpression` scan; plain text
   falls back and the status says so.
4. Valkey: `serverless` form toggle / CLI / JSON round-trip / token
   contains `ResourceType=ServerlessCache`; profile-key fallback.
5. Typed views against the fake Valkey server: string JSON pretty,
   hash table + `Enter` full-size + `/` field filter, list / set / zset
   paging, stream; badges and TTL in the key list; glyph guard screens
   for each type.
6. `cargo test --workspace`; slim build.

## Measurement

Filter parse under 50 us for a 10-clause expression; hash view with 10k
fields renders a frame under 1 ms (windowed).

## Builder brief

Implement the Design in full in your worktree on branch
`cloud-query-valkey-views`; one commit at the end with the trailer
`Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>`. Read
`CLAUDE.md`, `crates/kludge-tab-cloud/CLAUDE.md`, `docs/guides/cloud.md`,
this plan. No `cargo fmt --all`, no `git stash` / `git checkout --` /
`git restore` / `git reset`; no live binary; no network in tests (mocks
and the loopback fake Valkey); no Ctrl/Alt; ASCII chrome; nothing from
the cloud written to disk; no secret in any message. Another builder is
concurrently changing key handling (bare `Space` -> `t`, a shared
`Leader`) across tabs including Cloud's `lib.rs`: keep your Cloud edits
in `views/*`, `dynamo.rs`, `valkey.rs`, `connections.rs`, `detail.rs`,
`check.rs`, `filter_expr.rs`, and minimal `lib.rs` wiring; bind nothing
to bare `Space`. Gates before commit: `cargo test --workspace
--no-fail-fast` exits 0, `cargo check --no-default-features -p
kludge-core --tests`. Report: the filter grammar as implemented, the
query form (test render), the Valkey views (one render each), test
counts, measurements, deviations, unverified.
