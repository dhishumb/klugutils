# Cloud: Adapt view, revision 2 (one provider, joined from its Valkey hash)

## Goal

Revision of the v3.29 Adapt view after the first use at work. The
first version listed every provider and needed seven profile keys; the
user wants neither. The view is **for one provider**: select its Valkey
hash, press `A`, and see everything the five DynamoDB tables know about
it - joined by the provider id in the hash's `metadata`, the install ids
in the runtime registry, and the user ids on every record. No profile
keys, no Lance rows, no provider list. Also fixes the Valkey namespace
pane, which groups keys by their first `:` segment only.

## What the data looks like (from the user's screenshots; names generic)

- **Valkey** key `adaptv2:<env>:<ProviderName>` (e.g. `adaptv2:rest:X`,
  `adaptv2:dev:X`) -> hash with fields `datasource`, `metadata`,
  `schema`, `req.j2`, `resp.j2`, `README`; `metadata` is a JSON string
  `{"provider_id": "<uuid>", "version": N, "acl": {..}, "change_group":
  "..", "installed_at": <ms>}`.
- **Provider store** (table name ends `-adapt-provider-store`): PK
  `id` (uuid) + SK `version` (number; the editable record uses the
  `$LATEST` sentinel 9007199254740991). Fields: `name type version
  latestVersion checksum createdAt createdBy updatedAt updatedBy
  changeGroup acl{BU:[..]} workspaces[] installNotificationList[]
  mappings{README datasource req.j2 res.j2 schema}`, optional
  `disabled disabledBy disabledAt`.
- **RBAC store** (`-adapt-rbac-store`): PK `entityId` (= provider id):
  `{entityId, type, rbac: [{role: ADMIN|RELEASE|EDIT|READ, users: [ids],
  activeDirectoryGroups: []}]}`.
- **Install store** (`-adapt-provider-install-store`): PK `install_id`:
  `{install_id, provider_id, status, installedBy, createdAt, updatedAt,
  metadata{acl, change_group, installed_at, provider_id, version},
  errorMessage?}`; GSI `provider-id-index` (`provider_id`, `createdAt`).
- **Runtime registry** (`-adapt-runtime-registry`): PK `provider_id` +
  SK `segment` (`LIVE` | `STAGING`): `{provider_id, segment, name,
  install_id, createdAt, metadata{..version..}, mappings{..}}`.
- **User store** (`-adapt-user-store`): PK `userId` (the corporate id
  also found in `createdBy` / `updatedBy` / `installedBy` / RBAC
  `users`): `{userId, apiKey, apiKeyExpiresAt, session{expiresAt,
  jwt{aud, companyname, department, email, employeeid, exp, family_name,
  given_name, groups[]}}}`. `apiKey` and the raw `jwt` are secrets.
- Timestamps are epoch milliseconds.

## Design

### Valkey namespace tree (bug fix)
- The left pane's namespaces become a **tree over every `:`
  segment**: `adaptv2:` (734) expands to `dev:` (N) / `rest:` (M) / ...;
  `Enter` / `l` expands or selects, `h` collapses, `/` filters the
  tree; selecting a node lists the keys under that full prefix in the
  middle pane (`SCAN MATCH <prefix>*`). Counts per node come from the
  one SCAN already done for the top level (keys are split in memory).
  `*  all keys` stays. Nodes with one child collapse into one row
  (`adaptv2:rest:`) so a deep single path is not five clicks.

### Adapt, revision 2
- **Entry**: `A` on a Valkey key whose hash has a `metadata` field with
  a `provider_id`. Any other key: status `A: not an Adapt provider hash
  (no metadata.provider_id)`. The view is titled `Adapt: <ProviderName>
  (<env from the key>)`. `Esc` / `[` return to Valkey. No `4`, no row
  entry when closed (as v3.29.1).
- **Tables are discovered, not configured.** On first open per session
  the tab takes the DynamoDB table list it already has (`DYNAMODB_TABLES`
  when set, else `ListTables`) and picks, for each role, the table whose
  name ends with the suffix above. Several matches -> the one sharing
  the longest common prefix with the others wins and a status line
  names the choice; none -> that section reads `no table ending
  -adapt-<x>` and the rest still load. Override, optional, for the odd
  deployment: `ADAPT_<ROLE>_TABLE` keys are honoured **if present** but
  are no longer seeded; the v3.29 seed is reversed once
  (`cloud_keys_v5`: remove the seven `ADAPT_*` rows where empty).
  `ADAPT_LIVE_PREFIX` / `ADAPT_VALKEY` / `ADAPT_EXTRA_TABLES` are gone.
- **The join** (all Query / GetItem, never Scan):
  1. hash `metadata.provider_id` -> `pid`.
  2. provider store: Query PK `id = pid` (every version, newest first;
     the `$LATEST` row shown first as `LATEST`).
  3. RBAC: GetItem `entityId = pid`.
  4. runtime registry: Query PK `provider_id = pid` (LIVE / STAGING).
  5. install store: Query GSI `provider-id-index` `provider_id = pid`
     newest first (50); plus GetItem by each `install_id` the registry
     names, so a LIVE row always resolves to its install record even if
     it fell off the page.
  6. user store: BatchGetItem (or GetItem each) for the distinct ids in
     `createdBy`, `updatedBy`, `installedBy`, `disabledBy`, RBAC
     `users`, `installNotificationList` (split on `, `).
  7. Valkey: the hash itself (already loaded).
  Each store is its own worker job; a failure shows in its section.
- **Layout: three panes** - sections | items of the section | detail
  (read-only vim viewer):
  - `Provider`: items = versions (`LATEST`, `v3`, `v2`, ...); detail =
    the record, `mappings` collapsed by default; `d` on a numbered
    version diffs its mappings against `LATEST`.
  - `Access`: items = RBAC roles (`ADMIN  1 user`, `RELEASE  0`, ...)
    and a `BU / acl` row; detail = the users of that role resolved
    through the user store: `a123456  Given Family  dept  email`.
  - `Installs`: items = installs newest first `COMPLETED  v30  2h ago
    by Given Family (a123456)`; detail = the record with `errorMessage`
    first when present.
  - `Runtime`: items = `LIVE  v3  install 7e9a..  2h ago` /
    `STAGING ...` / `(none)`; detail = the registry record plus the
    resolved install record beneath it.
  - `People`: every distinct user id met, with role tags
    (`created`, `updated`, `installed x3`, `ADMIN`, `notify`); detail
    = the user-store record **with `apiKey` masked and the raw `jwt`
    replaced by its claims** (`name`, `email`, `department`,
    `employeeid`, `exp` rendered as a date and `expired` flag,
    `groups` count with the list below). A user id with no row reads
    `not in the user store`.
  - `Cache`: the Valkey hash as the typed hash view (`field | value`),
    `metadata` pretty-printed, `README` rendered as markdown.
  - `Health`: flags - `LATEST` newer than LIVE; LIVE install not
    COMPLETED; LIVE version != cache `metadata.version`; no RBAC
    record / no ADMIN user; provider `disabled` with a LIVE runtime;
    runtime `install_id` with no install record; an installer or admin
    whose API key / session has expired (dates only).
- `s` exports the joined JSON (secrets masked as on screen); `y` in a
  detail yanks (viewer rule); `R` reloads the provider; `?` Here table
  per pane.
- Rules held: ASCII, no Ctrl/Alt, no bare Space, per-session state,
  poll-vs-render, mocks for every store, no secret in any rendered
  text or export (`apiKey`, `jwt` string), nothing to disk.

## Files

`crates/kludge-tab-cloud/src/{adapt.rs, views/adapt.rs, views/valkey.rs
(namespace tree), valkey.rs, lib.rs, jobs.rs, mock.rs, export.rs,
tests/adapt.rs}`, `crates/kludge-profiles/src/lib.rs` (seed keys back
to 9), `crates/kludge-storage/src/env_store.rs` (`cloud_keys_v5`
unseed), `crates/kludge-core/src/{app.rs, profile_cmd.rs}` (counts,
glyph screens), crate `CLAUDE.md`s, `docs/guides/cloud.md`,
`CHANGELOG.md`.

## Tests that must pass

1. Namespace tree: keys `a:b:x a:b:y a:c:z q:w` build `a:` (3) -> `b:`
   (2), `c:` (1); `q:w` -> `q:`; single-child chains collapse;
   selecting `a:b:` lists exactly its keys via `SCAN MATCH a:b:*`.
2. Table discovery: a `ListTables` mock with two deployments' tables
   picks the consistent set and reports it; a missing suffix yields the
   section message; an `ADAPT_PROVIDER_TABLE` override wins when set;
   the seed test expects 9 keys and `cloud_keys_v5` removes empty
   `ADAPT_*` rows once, never a set value.
3. `A` on a hash with `metadata.provider_id` opens the view on that
   provider; on a hash without it, the status line; every request is a
   Query / GetItem / BatchGetItem with the right keys (mock asserts, no
   Scan); the registry's `install_id` resolves even when the install
   page is empty.
4. Sections render from fixtures: versions with `LATEST` first and `d`
   diff; roles with resolved people; installs line format; runtime
   with its install record; People with masked `apiKey`, no raw `jwt`,
   claims shown, `not in the user store`; Cache with README rendered;
   each Health flag.
5. A failing user store leaves People with the error and the other
   sections intact; export masks the same fields (assert the secret
   strings are absent from the file).
6. Glyph guards for the tree and every section; `cargo test
   --workspace`; slim build.

## Measurement

`A` to Provider section drawn under 50 ms with mocks; the Valkey tree
over 10k keys builds under 5 ms; a 2 MB README in Cache under 50 ms.

## Builder brief

Implement the Design in full in the main tree (no other builder runs);
do not commit. Read `CLAUDE.md`, `crates/kludge-tab-cloud/CLAUDE.md`,
`docs/guides/cloud.md`, this plan; the v3.29 `adapt.rs` /
`views/adapt.rs` are the starting point - replace the list and the
config, keep what fits (health flags, the viewer, export). No
`cargo fmt --all`, no `git stash` / `git checkout --` / `git restore` /
`git reset`; no live binary; no network in tests; no Ctrl/Alt; no bare
Space; ASCII chrome; nothing from the cloud written to disk; no company
names, real table names, user ids, emails or hostnames anywhere in the
tree (fixtures use `a000001`-style ids and `example.com`). Gates:
`cargo test --workspace --no-fail-fast` exits 0, `cargo check
--no-default-features -p kludge-core --tests`. Report: the discovery
rule as implemented, the request list, one render per section and of
the namespace tree, test counts, measurements, deviations, unverified.
