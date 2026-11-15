# Cloud: Lambda list + view

## Goal

A `5 Lambda` view in the Cloud tab: list the account's functions and
read one - configuration, environment (masked), tags, versions /
aliases, the last log lines - with the Cloud tab's credentials. Read
only.

## Design

- **Client** (`lambda.rs`, SigV4 `lambda`, REST JSON API
  `https://lambda.<region>.amazonaws.com/2015-03-31/`): `ListFunctions`
  (paginated `Marker`), `GetFunction` (configuration + code location +
  tags), `ListVersionsByFunction`, `ListAliases`, `GetPolicy` (optional,
  denied -> section note). Logs: CloudWatch Logs `FilterLogEvents` on
  `/aws/lambda/<name>` (service `logs`, JSON `X-Amz-Target`), last
  `[cloud] lambda_log_lines = 200`, denied -> section note. Region per
  service as the others (`AWS_LAMBDA_REGION` override).
- **Three panes**: left = functions (name, runtime, memory, timeout,
  last modified; `/` filters; `LAMBDA_FUNCTIONS` in the profile lists
  names without `ListFunctions`, like `S3_BUCKETS`); middle = sections
  `Config`, `Environment`, `Tags`, `Versions`, `Aliases`, `Policy`,
  `Logs`; right = the read-only viewer (JSON for Config / Tags /
  Policy, `key | value` table for Environment with values masked and
  `v` reveal, a log viewer for Logs with `R` to re-fetch and `/`
  search). `s` exports the section (Environment masked unless revealed
  per the Vault rule).
- No invoke, no writes. Shared `CloudHub` for the client / list cache;
  per-session cursors. `kludge cloud check` gets a `lambda` line
  (`ListFunctions` count, or the configured names' `GetFunction`).

## Files

`crates/kludge-tab-cloud/src/{lambda.rs, views/lambda.rs, jobs.rs,
lib.rs, hub.rs, check.rs, mock.rs}`, `crates/kludge-core/src/{app.rs
(glyph screens), cloud_cmd.rs}`, crate guide, `docs/guides/cloud.md`,
`CHANGELOG.md`.

## Tests that must pass

JSON fixtures for each call with paging; the view's three panes with a
mock; the environment masked / revealed; logs fetched and searched;
`LAMBDA_FUNCTIONS` bypassing the list; denied `GetPolicy` / logs show
the note; export masked; `kludge cloud check` line; `5` selects the
view (Adapt stays `A`-only); glyph guards; `cargo test --workspace`;
slim build.

## Measurement

List of 500 functions renders windowed under 1 ms per frame; opening a
function shows Config under 5 ms with the other sections arriving as
jobs land.

## Builder brief

Implement in your worktree on branch `cloud-lambda`; one commit at the
end with the trailer `Co-Authored-By: Claude Fable 5.1
<noreply@anthropic.com>`. Read `CLAUDE.md`,
`crates/kludge-tab-cloud/CLAUDE.md` (views, CloudHub, Vault as the
closest shape), this plan. No `cargo fmt --all`, no `git stash` / `git
checkout --` / `git restore` / `git reset`; no live binary; no network
in tests; no Ctrl/Alt; no bare Space; ASCII; nothing from the cloud to
disk; no secret in any message; `CARGO_PROFILE_DEV_DEBUG=0`. Another
builder (HTTP) adds a `kludge-sigv4` crate and a `pub use` in
`auth/sigv4.rs` - do not edit that file. Gates: `cargo test --workspace
--no-fail-fast` exits 0, `cargo check --no-default-features -p
kludge-core --tests`. Report: the calls made, the renders, test counts,
deviations, unverified.
