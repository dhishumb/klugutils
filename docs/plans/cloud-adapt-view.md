# Cloud: Adapt view (providers across Valkey + DynamoDB)

## Goal

"Adapt" is a template-based API gateway at work: a **provider** is a
record spread over several stores - a Valkey hash (the runtime-ready
copy the gateway reads), a DynamoDB provider store (editable config +
numbered version snapshots), an RBAC store, an install-history store, a
runtime registry (LIVE / STAGING), and an Artifactory ZIP per version.
Today each store is browsable on its own in the Cloud tab; the user
wants one combined view per provider, opened from the Valkey view with
a key, using the connections and credentials already configured.

## Data model (from the user's PROVIDER_DATA_FLOW.md - names are generic
here; the real table names come from the profile)

| Store | Key | Notes |
| --- | --- | --- |
| provider store (Dynamo) | PK `id`, SK `version` (number) | `$LATEST` = the editable record with `version = 9007199254740991`; numbered versions are immutable snapshots. GSIs: `provider-name-index` (`name`), `provider-version-index` (`version`) - query it with the `$LATEST` sentinel to list every provider. Fields: `id name type version latestVersion checksum mappings{schema,datasource,req.j2,res.j2,README,endpoints,...} changeGroup acl workspaces installNotificationList createdAt createdBy updatedAt updatedBy disabled disabledBy disabledAt`. Timestamps are epoch ms. |
| RBAC store | `entityId` = provider id | `{entityId, type, rbac: [{role: ADMIN|READ|EDIT|RELEASE, users: [], activeDirectoryGroups: []}]}` |
| install store | PK install id; GSI `provider-id-index` (`provider_id`, `createdAt`), GSI `install-status-index` (`status`, `createdAt`) | `{provider_id, version, status: IN_PROGRESS|COMPLETED|FAILED|PENDING|ROLLED_BACK, errorMessage, createdAt, metadata{acl, change_group, installed_at, cm_number, emergency_install}}` |
| runtime registry | PK `provider_id`, SK `segment` (`LIVE` / `STAGING`); GSI `segment-index` | `{provider_id, segment, name, install_id, createdAt, metadata{provider_id, version, acl, change_group, installed_at}, mappings}` |
| Valkey | hash at `<live-prefix><providername>` | fields `providername datasource schema req resp readme metadata` |
| Artifactory | ZIP per (provider id, version) | not reachable from kludge: shown as a path only |

Rules from the doc: queries by primary key / GSI, never scans; the stores
are independent (a provider-table row is no proof the runtime or cache
is healthy) - show each subsystem's state separately; a COMPLETED install
is the strongest signal that registry and Valkey are current; `$LATEST`
is an editor record, not an installed version.

## Design

- **Fourth Cloud view, `4 Adapt`** (`views/adapt.rs`), joining the
  `1 Valkey` / `2 S3` / `3 Dynamo` row; `4` and `]` / `[` reach it like
  the others. Also **`A` in the Valkey view** on a key under the live
  prefix opens Adapt with that provider selected; `A` in the Dynamo items
  pane on a provider-store item does the same.
- **Profile keys** (seeded empty, `cloud_keys_v4` marker):
  `ADAPT_PROVIDER_TABLE`, `ADAPT_RBAC_TABLE`, `ADAPT_INSTALL_TABLE`,
  `ADAPT_RUNTIME_TABLE`, `ADAPT_LIVE_PREFIX` (the Valkey key prefix),
  `ADAPT_VALKEY` (the connection alias to use; default: the Valkey view's
  current connection), optional `ADAPT_EXTRA_TABLES`
  (`label:table:keyattr[:gsi],...` - any further table queried by the
  provider id, shown as its own section; the user mentioned five tables,
  the doc names four). Index names default to the doc's
  (`provider-version-index`, `provider-name-index`, `provider-id-index`,
  `segment-index`) with `ADAPT_INDEX_*` overrides. The "not configured"
  screen lists the missing keys.
- **Three panes.**
  - Left: the **provider list** = union of the Dynamo `$LATEST` query
    (`provider-version-index`, `version = 9007199254740991`, paginated)
    and the Valkey `SCAN MATCH <prefix>*` keys, matched by name. Columns:
    name, id (short), latest version, change group, state (`active` /
    `disabled`), runtime (`LIVE v3` / `-`), last install (`COMPLETED 2h` /
    `FAILED` / `-`), cache (`ok` / `missing` / `stale`). The runtime /
    install / cache columns fill in lazily per visible row on the worker
    (`segment-index` for LIVE+STAGING in one go is cheaper: load the
    whole registry once, then per-provider install queries for the rows
    on screen). `/` filters by name / id / change group; `s` cycles sort
    (name, updated, last install).
  - Middle: **sections** for the selected provider: `Overview` (identity,
    ownership, audit, checksum), `Access` (RBAC roles -> users / AD
    groups), `Versions` (all numbered versions: query PK `id`, newest
    first; `Enter` diffs its mappings against `$LATEST` using the diff
    renderer the Git tab has), `Installs` (`provider-id-index`, newest
    first, status coloured, `errorMessage` on `Enter`), `Runtime` (LIVE
    and STAGING rows with install id, version, time), `Cache` (the
    Valkey hash: field list with sizes), `Mappings` (schema / datasource
    / req.j2 / res.j2 / README / other keys, each a separate viewer;
    README rendered as text, not HTML), `Health` (derived flags:
    `$LATEST` newer than LIVE; LIVE version != last COMPLETED install;
    cache missing while LIVE exists; cache `metadata.version` != LIVE
    version; RBAC record missing; disabled provider with a LIVE runtime),
    `Artifact` (the path `<provider id>/<version>.zip` for copying), and
    one section per `ADAPT_EXTRA_TABLES` entry.
  - Right: the **detail viewer** (read-only vim viewer per the rule;
    JSON pretty, `/`, `V y`, `Y`, folds). `f` full size.
- **Loading**: every store is fetched on its own worker job and merged
  in `poll`; a section whose store failed shows the AWS / RESP error in
  place (never blocks the others). `R` refreshes the selected provider;
  `Shift-R`... no - `R` with the list focused refreshes the list. Nothing
  is cached to disk; secrets never appear (ACLs are shown, credentials
  never exist here).
- **Export** `s`: the combined provider JSON (`{provider, rbac, versions,
  installs, runtime, cache, health}`) or the current section, through
  the existing export form.
- **Writes**: none in this pass (the doc's writes are orchestrated by the
  service; the view is read-only even with `allow_writes`).
- Rules held: ASCII, no Ctrl/Alt, no bare Space, per-session state,
  poll-vs-render, mocks for every store, glyph guard screens.

## Files

`crates/kludge-tab-cloud/src/{views/adapt.rs (new), adapt.rs (new:
model, joins, health flags, profile keys), views/mod.rs, views/valkey.rs
(`A`), views/dynamo.rs (`A`), lib.rs (view 4, Here tables), mock.rs
(fixtures), jobs.rs, export.rs}`, `crates/kludge-profiles/src/lib.rs`
(seed keys), `crates/kludge-storage/src/env_store.rs` (`cloud_keys_v4`),
`crates/kludge-core/src/app.rs` (glyph screens), crate `CLAUDE.md`,
`docs/guides/cloud.md`, `CHANGELOG.md`.

## Tests that must pass

1. Model: `$LATEST` sentinel recognised; list join by name with a
   Valkey-only and a Dynamo-only provider both shown and flagged; health
   flags for each rule with fixtures; epoch-ms rendering (`2h ago`, full
   stamp in detail).
2. Queries: the mock asserts each request is a `Query` with the right
   `IndexName` / key condition (never a `Scan`); pagination of the
   `$LATEST` list; runtime registry loaded once via `segment-index`.
3. View: `4` and `A` from Valkey / Dynamo open Adapt on the right
   provider; `/` filter; sections navigate with `[` / `]` / `j` / `k`;
   `Enter` on a version shows the mappings diff; `Enter` on a FAILED
   install shows the message; a failing store shows its error in its
   section while the others render; `s` export writes the combined JSON;
   the read-only viewer vocabulary works in the detail (`V j y`).
4. Not configured: the screen names each missing `ADAPT_*` key; the
   `cloud_keys_v4` seed adds them once.
5. Glyph guards for the list, each section and the error state;
   `cargo test --workspace`; slim build.

## Measurement

Opening the view with a 500-provider mock list renders the first frame
under 50 ms; selecting a provider shows Overview under 5 ms with the
other sections arriving as their jobs land; a 2 MB README opens in the
viewer windowed (< 50 ms).

## Builder brief

Implement the Design in full in your worktree on branch
`cloud-adapt-view`; one commit at the end with the trailer
`Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>`. Read
`CLAUDE.md`, `crates/kludge-tab-cloud/CLAUDE.md`, `docs/guides/cloud.md`,
`docs/plans/cloud-query-and-valkey-views.md` (the query form and typed
views you build on), this plan. No `cargo fmt --all`, no `git stash` /
`git checkout --` / `git restore` / `git reset`; no live binary; no
network in tests (mocks + the loopback fake Valkey); no Ctrl/Alt; no
bare Space; ASCII chrome; nothing from the cloud written to disk; no
company names or real table names anywhere in the tree. Gates before
commit: `cargo test --workspace --no-fail-fast` exits 0, `cargo check
--no-default-features -p kludge-core --tests`. Report: the profile keys
with defaults, the list / section / health renders (test renders), the
query list (table, index, key condition) the view issues, test counts,
measurements, deviations, unverified.
