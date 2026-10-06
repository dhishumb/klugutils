# HTTP scripting pass (vs Bruno)

## Goal

Make imported Bruno collections work as they do in Bruno: scripts,
tests and asserts run, tokens refresh themselves, dynamic variables
and path params resolve, and request docs are visible.

## Design

- **`bru` shim for the external runners.** Scripts keep running as
  external `node` / `python3` processes (the user's constraint). Each
  run gets a prelude injected ahead of the user script that defines
  Bruno's API over the JSON protocol kludge already speaks on stdout
  (`set_vars` / `set_headers` / ...): `bru.setVar/getVar/setEnvVar/
  getEnvVar/getProcessEnv/setNextRequest/sleep/cwd`, `req.getUrl/
  setUrl/getMethod/setMethod/getHeader(s)/setHeader/getBody/setBody/
  getName/getTimeout/setTimeout`, `res.getStatus/getHeader(s)/getBody/
  getResponseTime/status/body/headers`, `test(name, fn)` with a
  minimal chai-style `expect` (`to.equal/eql/be.a/have.property/
  include/match/be.oneOf/be.above/below/true/false/null/undefined/
  not`). Test results come back as `tests: [{name, pass, message}]` and
  show in the Assert sub-tab next to the declarative asserts, and in
  the runner report. The Python prelude mirrors the same names
  (`bru.set_var` and `bru.setVar` both). Unknown Bruno API calls raise
  with a clear name so the user sees what is missing.
- **Bruno import completeness**: `assert` blocks become declarative
  asserts (Bruno's `res.status: eq 200` grammar -> `asserts.rs` rules;
  the operators Bruno supports: eq neq gt gte lt lte in notIn contains
  notContains length matches notMatches startsWith endsWith between
  isEmpty isNull isUndefined isDefined isTruthy isFalsy isJson isNumber
  isString isBoolean isArray), `vars:pre-request` set before the
  request, `vars:post-response` evaluated after (a `res.body.token`
  path grammar: `res.body`, `res.headers`, `res.status`, dotted / `[n]`
  paths) - no script needed, `params:path` imported and `:id` in the
  URL resolved from path params, `tests` blocks run through the shim,
  `docs` shown. Collection- and folder-level `script:pre-request` /
  `script:post-response` / `tests` from `collection.bru` / `folder.bru`
  run around each request in Bruno's order (collection pre, folder pre,
  request pre, request, request post, folder post, collection post).
- **OAuth2**: add the `refresh_token` grant; on send, when
  `expires_at - 30 s` has passed and a refresh token exists, refresh on
  the worker before the request (one refresh in flight per auth
  config); when there is no refresh token, re-run the configured grant
  for client-credentials / password; auth-code still asks. Status line
  says `token refreshed`. Fix `crates/kludge-tab-http/CLAUDE.md`'s
  grant list to match.
- **Dynamic vars**: `{{$timestamp}}` `{{$isoTimestamp}}` `{{$uuid}}`
  `{{$guid}}` `{{$randomInt}}` `{{$randomInt(min,max)}}`
  `{{$randomString(n)}}` `{{$randomEmail}}` `{{$randomName}}`,
  evaluated per send in `interpolate` after profile vars; Postman's
  `{{$randomUUID}}` alias.
- **Docs sub-tab** in the request pane (`REQUEST_TABS` gains `Docs`):
  shows `SavedRequest::notes` as text with `[[` wiki-link colouring
  off, `e` edits it in the body editor; exported back to `docs`.
- **Here / docs mismatch**: remove the "Timeline" mention from
  `HTTP_RESPONSE_HERE` (or add a Timeline tab showing the redirect
  chain, final URL, timing total / TTFB from reqwest - do this only if
  it stays under 150 lines; else remove the text).

## Files

`crates/kludge-tab-http/src/{scripts.rs (preludes as `include_str!`
assets `assets/bru.js`, `assets/bru.py`), asserts.rs, interpolate /
vars, lib.rs (Docs tab, path params), oauth.rs, runner.rs, import/
bruno.rs, inherit.rs}`, `crates/kludge-tab-http/CLAUDE.md`,
`docs/guides/http.md`, `CHANGELOG.md`.

## Tests that must pass

1. Shim: a Bruno-style JS script using `bru.setVar`, `req.setHeader`,
   `res.getBody().token`, `test("...", () => expect(res.getStatus())
   .to.equal(200))` runs under the node runner (skipped with a clear
   message if `node` is absent on the test host), sets the var, adds
   the header, reports the test pass and a failing test's message;
   the Python prelude equivalent likewise (skip if `python3` absent).
2. Import: the `bruno-users-api` fixture (and a new fixture with
   `assert`, `vars:post-response`, `params:path`, `docs`, folder and
   collection scripts) imports with none of those falling into notes;
   `:id` resolves; `res.body.token` sets the profile var after a mock
   response; asserts evaluate with every operator.
3. Script order: collection pre -> folder pre -> request pre ->
   request -> request post -> folder post -> collection post (recorded
   by a script that appends to a var).
4. OAuth2: expired token + refresh token -> one refresh call then the
   request (fake token endpoint); client-credentials re-fetch; two
   concurrent sends refresh once; `refresh_token` grant appears in the
   auth form.
5. Dynamic vars: each helper produces the right shape; two sends give
   different `$uuid`; `$randomInt(1,6)` within range.
6. Docs tab renders notes; `e` edits; export round-trips `docs`.
7. Glyph guards; `cargo test --workspace`; slim build.

## Measurement

Send latency without scripts unchanged (the existing probe); a script
run adds only the process start (node ~40 ms) - measure before/after
with the prelude to confirm it adds < 5 ms over the bare script.

## Builder brief

Implement the Design in full, in your worktree, on branch
`http-scripting`; commit once at the end (trailer `Co-Authored-By:
Claude Fable 5.1 <noreply@anthropic.com>`). Read `CLAUDE.md`,
`crates/kludge-tab-http/CLAUDE.md`, `docs/guides/http.md`,
`docs/plans/http-maturity.md`, this plan. Do not run `cargo fmt --all`,
`git stash`, `git checkout --`, `git restore`, `git reset`. No live
binary. No network in tests (fake endpoints on loopback). Report: each
design item done / partial / dropped with reason, the shim's API
coverage table, test counts, the latency numbers, deviations,
unverified.
