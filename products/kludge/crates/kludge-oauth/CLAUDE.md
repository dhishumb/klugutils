# kludge-oauth — OAuth token presets (pure)

The preset engine the HTTP tab uses: a token endpoint configured from
profile keys. **Pure**: no HTTP client (the HTTP tab sends the
request), no storage (the tab caches the token), no UI, no tab crate.
Deps: `serde`, `serde_json`, `sha2` - all already in the tree.

**There is no preset table and no overlay file** (`presets.rs`
and `PRESETS` are gone). A preset *is* a key prefix in the HTTP profile;
every value comes from the profile. Never add a compiled-in default that
names an organisation, a host, a scope or a secret.

- `discover(&BTreeMap<String, String>) -> Vec<PresetId { prefix, name }>`:
  every `<PREFIX>` (`is_prefix`: ASCII `[A-Z0-9_]+`) with a non-empty
  `<PREFIX>_OAUTH_CLIENT_ID`, `_OAUTH_URL`, `_OAUTH_HOST` or
  `_OAUTH_EXTENDS` (`TRIGGER_SUFFIXES`), less the **hidden bases**: a
  prefix another discovered preset names in its `EXTENDS` (directly; a
  self-reference doesn't count) is listed only when `from_profile` on it
  does not fail with `Missing` - a template holding the endpoint and
  client but no credentials disappears, a base that is a complete
  account itself stays, and one that fails `Invalid` (a cycle, a bad
  GRANT) stays too, so the error is visible instead of the preset
  vanishing; sorted by `_OAUTH_ORDER` (an `i64`; absent or
  unreadable sorts after every ordered one), then display name (any
  case), then prefix. `display_name(prefix, map)` = `_OAUTH_NAME`, else
  `title_case(prefix)`: per `_` word, a word with a digit or of at most 3
  characters stays as is (`B2B`, `JWT`, `DX`), the rest get one capital
  (`AZURE` -> `Azure`), joined with a space. `normalize_prefix(stored)`
  uppercases a request's stored value (`Azure` -> `AZURE`, so names
  stored by the old table still resolve) or `None`. `key(prefix, suffix)`.
- `PresetConfig::from_profile(prefix, &map) -> Result<PresetConfig,
  PresetError>`. The keys (empty / whitespace = absent):

  | suffix | required | default |
  | --- | --- | --- |
  | `CLIENT_ID` | always | |
  | `URL` | this or `HOST` | wins over host + path |
  | `HOST` | this or `URL` | `https://` added to a bare host; one with a scheme is kept |
  | `TOKEN_PATH` | no | `/oauth2/token` (`DEFAULT_TOKEN_PATH`) |
  | `GRANT` | no | `password` when USERNAME and PASSWORD are both set, else `client_credentials`; anything else is an error |
  | `PAYLOAD` | no | `form`; or `json` |
  | `CLIENT_SECRET` | client credentials | optional for password |
  | `USERNAME` / `PASSWORD` | password | |
  | `SCOPE` | no | none |
  | `AUDIENCE` | no | none; sent as `audience` |
  | `EXTRA` | no | none: `k=v,k2=v2` body fields; `\,` a literal comma, blank items skipped, `{{KEY}}` (anywhere in a value) = `KEY` from the same map (a key of the preset's own chain: see service accounts below) |
  | `TTL_SECS` | no | `3600` (`DEFAULT_TTL_SECS`) when the answer has no `expires_in` |
  | `NAME` / `ORDER` | no | display only (not in the cache key) |
  | `EXTENDS` | no | none: another prefix (any case, `normalize_prefix`) whose keys fill every one this preset leaves absent |

  **Service accounts: a preset extends another.** One endpoint and
  client, three accounts - set the shared keys once and one small preset
  per account:

  ```
  B2B_OAUTH_URL        = https://login.example/oauth2/token
  B2B_OAUTH_CLIENT_ID  = app
  B2B_OAUTH_SCOPE      = api
  B2B_ADMIN_OAUTH_EXTENDS  = B2B
  B2B_ADMIN_OAUTH_USERNAME = svc-admin
  B2B_ADMIN_OAUTH_PASSWORD = ...
  B2B_READER_OAUTH_EXTENDS = B2B
  B2B_READER_OAUTH_USERNAME = svc-reader
  B2B_READER_OAUTH_PASSWORD = ...
  ```

  The picker shows `B2B Admin` and `B2B Reader` (`B2B` is hidden: a
  template). Every suffix is looked up on the preset, then its base,
  then the base's base (`extends_chain` + `lookup`; at most
  `MAX_EXTENDS_DEPTH` = 8 hops) - except `NAME`, `ORDER` and `EXTENDS`
  (`NOT_INHERITED`: own only). A blank own value falls through. Each
  account is its own prefix, so its own cache key and token. In an
  inherited `EXTRA`, `{{<Q>_OAUTH_<S>}}` with `<Q>` the preset or any
  prefix in its chain means *this* preset's `<S>` through the same
  lookup (`resolve_ref`: `user={{B2B_OAUTH_USERNAME}}` on `B2B` is the
  admin's user when resolving `B2B_ADMIN`); any other `{{KEY}}` is a
  plain read of the map.

  Check order: EXTENDS (the chain), CLIENT_ID, URL (or HOST), GRANT, PAYLOAD, CLIENT_SECRET
  (client credentials) or USERNAME, PASSWORD, EXTRA, TTL_SECS; the first
  problem is the error. `PresetError`'s `Display` names the key, never
  the value, and always the key **of the preset asked for**, never a
  base's (`set B2B_ADMIN_OAUTH_PASSWORD in the HTTP profile`, even when
  the base set the GRANT): `Missing` -> `set JWT_OAUTH_CLIENT_ID in the
  HTTP profile` (a missing URL and HOST asks for `_URL`; an `EXTRA`
  `{{KEY}}` naming an absent key asks for `KEY`, a chain key for this
  preset's); `Invalid` -> `set JWT_OAUTH_GRANT to client_credentials or
  password in the HTTP profile` (`PAYLOAD`: `form or json`; `EXTRA`:
  `k=v,k2=v2`; `TTL_SECS`: `a number of seconds`; `EXTENDS`: `a preset
  prefix` when the target can't be one, `a preset that does not extend
  back to it` for a cycle, a self-reference or a 9th hop - these two
  name the `EXTENDS` key that holds the bad target, e.g. `B_OAUTH_EXTENDS`
  for `A -> B -> A` asked from `A`);
  `BadName` -> ``no token preset named `x` `` (not a prefix even
  uppercased). Accessors: `prefix()`, `name()` (display), `grant()`,
  `payload()`, `url()`, `scope()`, `ttl_secs()`.
- `request()` / `refresh_request(rt)` -> `TokenRequest { url, method:
  "POST", headers (Content-Type, Accept), body }`: fields in the order
  `grant_type`, grant fields, `client_id`, `client_secret` (when set),
  `scope` (when set), `audience` (when set), the `EXTRA` fields;
  form-urlencoded or a JSON object.
- `parse_response(&[u8]) -> Result<Token { access_token, expires_in:
  Option<u64>, refresh_token: Option<String> }, String>` (`TTL_SECS`
  fills a missing `expires_in`); `parse_token_response` is the raw
  reader (number or numeric-string `expires_in`; an `error` answer ->
  `token endpoint: <error>: <description>`). Errors never quote the body.
- `cache_key()` = `preset:<PREFIX>:<sha256>` over the prefix, grant,
  payload and every resolved input - URL, client, secret, scope, user,
  password, audience, TTL, the `EXTRA` pairs (after `{{KEY}}`) -
  length-prefixed, so configurations that differ anywhere never share a
  token. Not for display. `scrub(text)` masks the secret, the password
  and every `EXTRA` value (3+ chars) in a server's echo.
- No `Debug` here prints a secret or a token (`PresetConfig` - `EXTRA`
  shows its keys only -, `TokenRequest`, `Token` are hand-written).
  Nothing reads the process environment: inputs are the map the caller
  passes (a test greps for it).

Tests (`src/tests.rs`): discovery from each trigger key, blanks /
other suffixes / bad prefixes ignored, `ORDER` then name; the
display-name rule; each grant with its defaults and overrides (explicit
GRANT both ways); URL beats HOST + PATH, a host with and without a
scheme; form / JSON; `EXTRA` with spaces, `\,`, `{{KEY}}`, a missing key
and malformed items; `AUDIENCE`; `TTL_SECS` and a bad one; every missing
key's exact message (absent and blank); bad GRANT / PAYLOAD (the value
never quoted); responses; `cache_key` changes with every input incl.
`EXTRA` (and through its `{{KEY}}`), not with NAME / ORDER / an
unrelated key; `Debug` / `scrub`; no environment read. `EXTENDS`:
discovery through it (a template base hidden, a complete / `Invalid`
base kept, a cycle and a self-reference listed, a middle link, ORDER on
children), each suffix inherited and beaten by an own value, a blank own
value falling through, NAME / ORDER not inherited, a chain of three,
self / cycle / the 8-hop limit / a bad target, EXTENDS checked first,
errors naming the child's key, the `{{KEY}}` chain rewrite (and a
non-chain key left alone), cache keys per account (a child with the
base's inputs still differs: the prefix is hashed), Debug secret-free.
`#[ignore]` probe `probe_resolve_on_a_50_key_profile` (`cargo test -p
kludge-oauth --release probe_resolve -- --ignored --nocapture`; gate: 50
us with the cache key, for a plain preset and a 2-hop chain).
