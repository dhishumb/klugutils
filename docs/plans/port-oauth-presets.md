# Port: OAuth token presets (`kludge-oauth`) — work v3.25.2-v3.25.5

## Goal

Re-implement, from the work-side handoff spec, the named OAuth token
presets the HTTP tab gained at work, so the two clones stop diverging.
Home ships the **generic engine** and a neutral preset table; the
organisation's preset table (names, endpoint defaults, scopes, payload
shapes) is a single file the work clone overlays and keeps in its own
stash. Nothing organisation-specific lands here.

## Design

- **New workspace crate `crates/kludge-oauth`** (no dependency on any
  tab crate; depends on `serde`, `serde_json`, `sha2` only - no reqwest:
  the HTTP tab performs the request).
  - `Preset` table: `pub static PRESETS: &[Preset]` in
    `src/presets.rs` - **the overlay file**. Each `Preset { name, key_prefix,
    grant: Password | ClientCredentials, default_url: Option<&str>,
    default_host: Option<&str>, default_token_path: Option<&str>,
    default_scope: Option<&str>, payload: Form | Json, extra_fields:
    &[(&str, Field)], fallback_ttl_secs }`. Home ships two neutral entries
    that exercise every code path: `JWT` (client credentials, form) and
    `Password` (password grant, form, needs USERNAME/PASSWORD). The file
    header says it is the overlay point and lists the rules an overlay
    must keep (names ASCII, unique, key prefix uppercase).
  - `PresetConfig::from_profile(name, &BTreeMap<String,String>) ->
    Result<PresetConfig, MissingKey>`: keys `<PREFIX>_OAUTH_URL` (full
    URL wins) or `<PREFIX>_OAUTH_HOST` + `<PREFIX>_OAUTH_TOKEN_PATH`,
    `<PREFIX>_OAUTH_CLIENT_ID`, `<PREFIX>_OAUTH_CLIENT_SECRET`,
    `<PREFIX>_OAUTH_SCOPE`, `<PREFIX>_OAUTH_USERNAME`,
    `<PREFIX>_OAUTH_PASSWORD`; empty = absent; errors read `set
    JWT_OAUTH_CLIENT_ID in the HTTP profile`. Required/optional per grant
    exactly as the spec's table.
  - `PresetConfig::request() -> TokenRequest { url, method, headers,
    body }` (form or JSON per preset) and `parse_response(&[u8]) ->
    Result<Token { access_token, expires_in: Option<u64>, refresh_token:
    Option<String> }, String>` (standard OAuth JSON; fallback TTL when
    `expires_in` is absent).
  - `PresetConfig::cache_key() -> String`: `preset:<name>:<sha256 of
    every resolved input incl. secrets>` - distinct configurations never
    share a token; identical ones do. Never printed.
  - Policy (defaults, grants, payload shapes, TTLs) lives only in this
    crate; the HTTP tab holds none of it.
- **HTTP tab integration** (`crates/kludge-tab-http`):
  - Profile values come from the merged **active HTTP profile** with
    `shared` as fallback (the existing `{{var}}` resolution order), never
    `std::env`.
  - **Auth -> OAuth 2.0** gains a `Preset token` row: `Space` cycles
    `off -> <each configured preset> -> off`; only presets whose required
    keys resolve are offered (others listed greyed with the missing key).
  - **Headers** gains a masked virtual `Authorization` row at the top
    when any preset is configured: `Space` enables / cycles / disables the
    preset; the row reads `Authorization  Bearer ********  (JWT preset)`.
  - `f` fetches explicitly; a send fetches a missing or expiring (30 s
    margin) token first on the worker, one fetch in flight per cache key
    (reuse the v3.23 OAuth refresh machinery). The request gets
    `Authorization: Bearer <token>`; UI rows, history, status, debug and
    errors keep it masked.
  - Shared token cache table `http/oauth_tokens` keyed by `cache_key()`
    (manual OAuth configs get a config-hash key too); `o` on the request
    clears its stored tokens and the cache entry.
  - `SavedRequest` stores the selected preset name; Bruno export writes
    it as a `kludge:oauth_preset` meta line and import reads it back.
- **Daemon rules**: the cache table is shared state (generation-bumped
  like `env/profiles`); which preset a request uses is request state;
  the merged profile is per session.

## Files

`crates/kludge-oauth/{Cargo.toml,src/lib.rs,src/presets.rs,CLAUDE.md}`,
`Cargo.toml` (workspace member; `kludge-tab-http` dep),
`crates/kludge-tab-http/src/{lib.rs,oauth.rs,import/bruno.rs}`,
`crates/kludge-tab-http/CLAUDE.md`, `docs/guides/http.md` (a "Token
presets" section + how the work overlay is applied), `CHANGELOG.md`,
`work/PORTED.md` (ledger line).

## Tests that must pass

1. `kludge-oauth`: every `PRESETS` entry parses from a complete map; each
   missing required key yields its exact message; URL beats host+path;
   scope default vs override; form vs JSON body shape; response parse
   with and without `expires_in`; `cache_key` differs when any input
   differs and is stable otherwise; a test asserts no preset name or key
   prefix is non-ASCII and all are unique (so an overlay is checked too).
2. HTTP tab: Auth row cycles only configured presets; Headers virtual row
   appears / cycles / disables; a send against a fake token endpoint +
   fake API injects `Bearer`, reuses the cached token on the second send,
   refreshes after expiry, and `o` clears; the token never appears in the
   rendered screen, status, history row or error text (assert on the
   TestBackend screen and on `Debug` output); `std::env` is not read
   (grep guard test on the crate source for `env::var`).
3. Bruno export / import round-trips the preset name.
4. Glyph guards (`http:auth-preset-row`, `http:headers-virtual-auth`);
   `cargo test --workspace`; slim build.

## Measurement

Send path without a preset unchanged (`probe_send_without_scripts`);
preset resolution on a 50-key profile under 50 us (new micro-probe).

## Builder brief

Implement the Design in full in your worktree on branch
`port-oauth-presets`; one commit at the end with the trailer
`Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>`. Read
`CLAUDE.md`, `crates/kludge-tab-http/CLAUDE.md`, `docs/guides/http.md`,
`work/port-from-work.md` (why this is a port), this plan. No
`cargo fmt --all`, no `git stash` / `git checkout --` / `git restore` /
`git reset`; no live binary; no network in tests; no Ctrl/Alt; ASCII
chrome. The preset table must stay neutral (no company names). Gates
before commit: `cargo test --workspace --no-fail-fast` exits 0,
`cargo check --no-default-features -p kludge-core --tests`. Report: the
crate API, the two UI rows (test render), the cache-key inputs, test
counts, deviations, unverified.
