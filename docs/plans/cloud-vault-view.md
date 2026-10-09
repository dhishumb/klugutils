# Cloud: Vault view (HashiCorp Vault, AWS IAM auth, KV v2)

## Goal

A fourth Cloud view, `4 Vault`, that logs into HashiCorp Vault with the
**same AWS credentials the Cloud tab already resolves** (static keys,
login command or Ping SSO) through Vault's AWS IAM auth method, then
browses KV v2 secrets: applications, their paths, and the key / value
data, masked like profile secrets. Read-only against Vault; a secret
can be copied into a kludge profile.

## How the login works (Vault's `aws` auth method, `iam` type)

1. Build an STS `GetCallerIdentity` request (`POST
   https://sts.<region>.amazonaws.com/`, body
   `Action=GetCallerIdentity&Version=2011-06-15`) and **SigV4-sign it**
   with the resolved AWS credentials (session token included). When
   the mount requires it, add the header `X-Vault-AWS-IAM-Server-ID:
   <value>` to the signed request. The request is not sent to AWS.
2. `POST <VAULT_ADDRESS>/v1/auth/<mount>/login` with JSON `{"role":
   <role>, "iam_http_request_method": "POST", "iam_request_url":
   base64(url), "iam_request_body": base64(body), "iam_request_headers":
   base64(json headers map)}`. Vault replays it to STS and answers
   `{"auth": {"client_token": "...", "lease_duration": secs,
   "renewable": bool, ...}}`.
3. The role defaults to `<account-id>_<role-name>` derived from the
   role ARN (`CLOUD_ROLE` when it is an ARN, else `arn:aws:iam::<CLOUD_ACCOUNT>:role/<CLOUD_ROLE>`);
   `VAULT_ROLE` overrides. The mount defaults to `aws`; `VAULT_MOUNT`
   overrides. The STS region defaults to `AWS_REGION` then `us-east-1`;
   `AWS_STS_REGION` overrides.
4. Reads use `X-Vault-Token: <client_token>`: `LIST
   /v1/<kv>/metadata/<path>` (method `LIST`, or `GET ?list=true`) for
   folders, `GET /v1/<kv>/data/<path>` for a secret (`data.data` = the
   key / values, `data.metadata` = version, created_time, custom
   metadata), `GET /v1/<kv>/metadata/<path>` for the version list,
   `GET /v1/<kv>/data/<path>?version=N` for an older one. The KV mount
   defaults to `kv2` (`VAULT_KV_MOUNT` overrides). The platform segment
   `VAULT_PLATFORM_FOLDER` sits between the application and the path:
   a secret `tenant01/userName` of application `ap131797` is at
   `<kv>/data/ap131797/<VAULT_PLATFORM_FOLDER>/tenant01/userName`.
5. The token is cached in memory in the shared `CloudHub` per (profile
   fingerprint, Vault address, role) until `lease_duration - 60 s`,
   renewed with `POST /v1/auth/token/renew-self` when `renewable`,
   else re-logged in. Never written to disk or shown.

## Design

- **One profile key**: `VAULT_ADDRESS`. Everything else is either
  derived or typed in the view. Optional overrides exist for odd
  deployments but are never asked for: `VAULT_MOUNT` (`aws`),
  `VAULT_KV_MOUNT` (`kv2`), `VAULT_ROLE` (derived from the role ARN),
  `VAULT_IAM_SERVER_ID`, `VAULT_NAMESPACE`, `VAULT_CACERT`,
  `AWS_STS_REGION`. No platform-folder key: `LIST <kv>/metadata/<ap>/`
  returns it as the first level of the tree. Credentials: the Cloud
  tab's resolved AWS set (`source_for`), nothing new.
- **Three panes.** Left: **applications you typed** - `a` prompts for
  an ap number (`ap131797`), `Enter` lists `LIST <kv>/metadata/<ap>/`
  and adds it to the session's list (remembered for the session; `d`
  forgets); if the top-level `LIST <kv>/metadata/` is permitted, its
  entries are shown too under a `--- all ---` divider, else that line
  reads `(top-level list not permitted; type an ap number)`. `/`
  filters. Middle: the tree under the application (the platform folder
  is just its first level; lazy `LIST` per folder, `Enter` expands a
  folder or opens a secret, `h` collapses, `/` filters loaded nodes,
  `R` reloads). Right: the secret as a `key | value` table (values
  masked `********`, `v` reveals the row, `V` reveals all for this
  secret until it is left; a reveal never persists), header `path
  version N of M  created <date>`, `[` / `]` step versions, `m` shows
  the metadata JSON in the viewer; the table is the read-only vim
  viewer (yank yanks the *real* value of the row under the cursor with
  a status line saying so; `Y` is refused on a masked table).
- **Copy to profile** `p`: a form (profile, section `http` / `env`,
  key prefix optional) that writes the secret's pairs into that
  profile through `EnvStore` as secret-flagged vars (the profile grid's
  rules), reporting `added N, replaced M`. That is the only write, and
  it is to kludge's store, not to Vault.
- **Export** `s`: the secret as `.env` text or JSON with values
  **masked** unless the form's `reveal` toggle is on (default off; the
  status line counts secrets as the profile export does).
- `kludge cloud check <profile>` gains a `vault` line: login + `LIST`
  the top level (never a secret read), reporting `vault ok <address>
  role <role> lease 59m` or the Vault error (`permission denied`,
  `missing X-Vault-AWS-IAM-Server-ID`...), nothing else.
- **Errors**, value-free: Vault's `errors: [...]` array verbatim
  (Vault never echoes credentials there), HTTP status, the role used,
  the mount - so a wrong mount or server-id header is one message
  away from fixed.
- Shared vs per session: the token cache and the HTTP client in
  `CloudHub` (the singleton item); the open application, tree,
  cursor, reveals and forms per session. No Lance rows beyond what
  the user types into the profile. Rules: ASCII, no Ctrl/Alt, no bare
  Space, poll-vs-render, mocks (a fake Vault over loopback), secrets
  never on screen unless revealed and never in logs / exports by
  default.

## Files

`crates/kludge-tab-cloud/src/{vault.rs (client: login, list, read,
metadata, renew), views/vault.rs, hub.rs (token cache), lib.rs (view 4,
Here tables), check.rs, mock.rs (fake Vault), export.rs}`,
`crates/kludge-core/src/{cloud_cmd.rs, app.rs}`, crate `CLAUDE.md`,
`docs/guides/cloud.md`, `CHANGELOG.md`.

## Tests that must pass

1. The login request: SigV4 over the `GetCallerIdentity` request
   matches a known vector (reuse the SigV4 test harness), the
   server-id header is inside the signed headers when set, the JSON
   body's base64 fields decode to the request, the role derivation
   from an ARN and from account + name, `VAULT_ROLE` override.
2. Fake Vault: login -> token; `LIST` / `GET data` / `GET metadata` /
   `?version=N` / `renew-self` with `X-Vault-Token`; namespace header
   when set; a 403 with `errors` surfaces verbatim; an expired lease
   triggers renew, a non-renewable one re-login; two tabs over one hub
   log in once.
3. View: `a` prompt lists the application, a permitted top-level list shows under the divider and a forbidden one shows the hint, lazy tree, a secret masked, `v` / `V`
   reveal and un-reveal on leaving, version stepping, `m` metadata,
   yank of the real value with the status line, `Y` refused while
   masked; `p` writes secret-flagged vars into the chosen profile
   section; `s` masked by default and real with `reveal`; the glyph
   guard screens (masked and revealed states assert the secret string
   is absent / present on exactly the revealed row).
4. `kludge cloud check` prints the vault line and never a secret.
5. `cargo test --workspace`; slim build.

## Measurement

Login + first `LIST` under 2 round trips beyond what Vault needs; a
500-folder application tree expands lazily with one `LIST` per opened
folder and renders a frame under 1 ms.

## Builder brief

Implement the Design in full in the main tree (no other builder runs
when you start; `CloudHub` from the Adapt rev 2 / pipelining work is in
the tree - build on it). Do not commit. Read `CLAUDE.md`,
`crates/kludge-tab-cloud/CLAUDE.md`, `docs/guides/cloud.md`, the SigV4
module and the Ping login (`auth/ping.rs`, `auth/saml.rs`) for the
request-building style, this plan. No `cargo fmt --all`, no `git
stash` / `git checkout --` / `git restore` / `git reset`; no live
binary; no network in tests; no Ctrl/Alt; no bare Space; ASCII chrome;
nothing from Vault written to disk except through `p` into a profile;
no company names, hostnames or real paths in the tree. Gates: `cargo
test --workspace --no-fail-fast` exits 0, `cargo check
--no-default-features -p kludge-core --tests`. Report: the login
request as built (headers, body shape), the key table, one render per
pane (masked and revealed), test counts, deviations, unverified.
