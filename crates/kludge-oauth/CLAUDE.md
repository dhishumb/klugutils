# kludge-oauth — OAuth token presets (pure)

The preset engine the HTTP tab uses: a named token endpoint configured
from profile keys. **Pure**: no HTTP client (the HTTP tab sends the
request), no storage (the tab caches the token), no UI, no tab crate.
Deps: `serde`, `serde_json`, `sha2` - all already in the tree.

- `src/presets.rs` is **the overlay point**: `pub static PRESETS:
  &[Preset]`. Home ships two neutral entries that between them exercise
  every path - `JWT` (client credentials, form, default token path) and
  `Password` (password grant, form, default scope, an optional extra
  field). A private clone replaces only this file and keeps its copy out
  of the shared history. Never put an organisation's name, host, scope
  or secret in the home copy.
- `src/lib.rs` is the policy: `Preset { name, key_prefix, grant:
  Grant::{ClientCredentials, Password}, default_url, default_host,
  default_token_path, default_scope, payload: Payload::{Form, Json},
  extra_fields: &[(&str, Field::{Const, Profile})], fallback_ttl_secs }`;
  `find(name)` (any case), `presets()`.
- `PresetConfig::from_profile(name, &BTreeMap<String, String>) ->
  Result<PresetConfig, MissingKey>`: keys `<PREFIX>_OAUTH_URL` (wins) or
  `_HOST` + `_TOKEN_PATH` (a bare host gets `https://`), `_CLIENT_ID`
  (required), `_CLIENT_SECRET` (required for client credentials,
  optional for password), `_USERNAME` / `_PASSWORD` (password grant),
  `_SCOPE` (optional, over `default_scope`). Empty / whitespace = absent.
  The first missing key is the error; `MissingKey`'s `Display` is `set
  JWT_OAUTH_CLIENT_ID in the HTTP profile` (`no token preset named `x``
  for an unknown name). Check order: URL, TOKEN_PATH, CLIENT_ID,
  CLIENT_SECRET, USERNAME, PASSWORD.
- `request()` / `refresh_request(rt)` -> `TokenRequest { url, method:
  "POST", headers (Content-Type, Accept), body }`: fields in the order
  `grant_type`, grant fields, `client_id`, `client_secret` (when set),
  `scope` (when set), the extra fields; form-urlencoded or a JSON object.
- `parse_response(&[u8]) -> Result<Token { access_token, expires_in:
  Option<u64>, refresh_token: Option<String> }, String>` (the preset's
  TTL fills a missing `expires_in`); `parse_token_response` is the raw
  reader (number or numeric-string `expires_in`; an `error` answer ->
  `token endpoint: <error>: <description>`). Errors never quote the body.
- `cache_key()` = `preset:<name>:<sha256>` over the name, grant, payload
  and every resolved input including the secrets (length-prefixed), so
  configurations that differ anywhere never share a token. Not for
  display. `scrub(text)` masks the secret / password in a server's echo.
- No `Debug` here prints a secret or a token (`PresetConfig`,
  `TokenRequest`, `Token` are hand-written). Nothing reads the process
  environment: inputs are the map the caller passes (a test greps for it).

Tests (`lib.rs`): every preset parses from a complete map; each missing
required key's exact message (absent and blank); URL beats host + path
and the default path; scope default vs override; form and JSON bodies
(a test-only JSON preset) and the refresh body; responses with and
without `expires_in`, errors without the body; `cache_key` changes with
every used input and not with an unrelated key; `Debug` / `scrub`; the
overlay rules (names / prefixes ASCII and unique, prefixes uppercase);
no environment read. `#[ignore]` probe
`probe_resolve_on_a_50_key_profile` (`cargo test -p kludge-oauth
--release probe_resolve -- --ignored --nocapture`): ~1 us resolve, ~3.4
us with the cache key, release; ~19 us debug (gate: 50 us).
