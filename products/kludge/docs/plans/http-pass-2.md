# HTTP tab, second pass (vs Bruno)

## Goal

The remaining Bruno gaps from the sweep: cookies you can edit, client
certificates and the other auth types, a searchable history and
response-to-response diff, folder / collection scripts, a data-driven
runner with an exportable report, and the missing import / export /
codegen formats.

## Design

- **Cookies**: the Cookies view (`C` in the sidebar, per profile) lists
  the jar - domain, path, name, value (masked, `v` reveals), expiry,
  flags; `d` deletes one, `D` clears the domain, `X` clears the jar
  (confirm); `e` edits a cookie in a form; `n` adds one.
- **Client certificates and CA**: per-profile `_client_cert` (PEM path
  or PKCS#12 with `_client_cert_password`) and `_ca_cert` (PEM path)
  reserved keys, applied to the reqwest client like `_proxy` /
  `_tls_verify`; the Settings sub-tab shows what is in force.
- **Auth types**: Digest (RFC 7616, `qop=auth`, MD5 and SHA-256, one
  retry on 401 with the challenge), NTLM (type 1 / 2 / 3 over `md4` -
  implement in-crate; ~200 lines, HMAC-MD5 via a small md4 + md5 ...
  check what the tree has: `md-5` / `md4` crates are NOT in the tree -
  implement MD4 in-crate (RFC 1320, ~80 lines), MD5 likewise if absent,
  flag both in the report), AWS SigV4 (reuse `kludge-tab-cloud`'s? no -
  tab crates can't depend on each other; move `sigv4.rs` to a new tiny
  `kludge-sigv4` crate used by both, with region / service / session
  token fields in the auth form).
- **History**: `/` searches it (method, URL, status, date), `f` filters
  by collection, each entry stores the response (body capped at
  `[http] history_body_kb = 256`), `Enter` loads request + response,
  `d` / `X` as today.
- **Diff two responses**: `D` on the response pane opens a picker of
  the last 20 responses of this request (history) and the saved
  examples; the diff renders in the read-only viewer (`similar`,
  already in the tree); `D` again swaps sides.
- **Folder / collection scripts and tests**: `folder.bru` /
  `collection.bru` `script:pre-request` / `script:post-response` /
  `tests` are editable in the sidebar (`e` on a folder / collection
  opens a Settings-like pane: Auth, Headers, Vars, Scripts, Tests) and
  run in Bruno's order (already wired for imported ones - make them
  editable and exported).
- **Runner**: iterations (`n` times), a data file (CSV or JSON array;
  each row's columns become `{{vars}}` for that iteration), delay
  between requests, bail on first failure, and `s` exports the report
  as JSON or JUnit XML; `kludge http run <collection|folder> [--data f]
  [--env p] [--report out.xml]` runs headless with the exit code.
- **Import / export**: Insomnia v4 export JSON and HAR 1.2 import; export
  to Postman v2.1 and OpenAPI 3 (paths from requests, bodies as
  examples) from the collection's `X` menu.
- **Codegen**: `yc` keeps curl; `yC` opens a picker: fetch (JS), Python
  requests, httpie, Go net/http, Rust reqwest - rendered from the
  resolved request (vars substituted, auth applied as headers) and
  copied.
- Keep: no Ctrl/Alt, no bare Space, ASCII, Here tables, `?`, worker
  threads for everything that blocks, secrets masked in every list.

## Files

`crates/kludge-tab-http/src/{cookies.rs, auth/{digest,ntlm}.rs,
history.rs, resp_tools.rs, inherit.rs, runner.rs, import/{insomnia,
har}.rs, export/{postman,openapi}.rs, codegen.rs, lib.rs}`,
`crates/kludge-sigv4` (new, moved from kludge-tab-cloud with its tests;
cloud re-exports), `crates/kludge-core/src/http_cmd.rs` (`run`),
guides, `CHANGELOG.md`.

## Tests that must pass

1. Cookie CRUD through the view and the jar used on the next send.
2. Client cert + CA reach the client builder (a loopback TLS server
   with a test CA accepts / rejects); Digest against a fake server
   challenge (both algorithms); NTLM type-1/2/3 message vectors; SigV4
   vectors still pass from the new crate and a signed send has the
   right headers.
3. History search / filter / stored response reload; diff of two
   responses and example vs response.
4. Folder / collection script edit -> export -> re-import round trip and
   run order; runner with 3 iterations over a CSV, delay, bail, JUnit
   report shape; the CLI exit code.
5. Insomnia and HAR fixtures import; Postman / OpenAPI exports validate
   against their JSON shape (re-import the Postman one).
6. Each codegen target against a fixture request (snapshot strings).
7. Glyph guards; `cargo test --workspace`; slim build (`--no-default-features`
   must still build without kludge-sigv4 if cloud and http are off -
   make the crate optional accordingly).

## Measurement

Send latency unchanged (`probe_send_without_scripts`); history search
over 1024 entries under 2 ms.

## Builder brief

Implement in your worktree on branch `http-pass-2`; one commit at the
end with the trailer `Co-Authored-By: Claude Fable 5.1
<noreply@anthropic.com>`. Read `CLAUDE.md`,
`crates/kludge-tab-http/CLAUDE.md`, `docs/guides/http.md`,
`docs/plans/http-scripting.md`, `crates/kludge-tab-cloud/src/auth/sigv4.rs`,
this plan. No `cargo fmt --all`, no `git stash` / `git checkout --` /
`git restore` / `git reset`; no live binary; no network in tests; no
Ctrl/Alt; no bare Space; ASCII; `CARGO_PROFILE_DEV_DEBUG=0`; new
dependencies only if a hand-rolled MD4 / MD5 would exceed ~150 lines
each (flag either way). Other builders work concurrently in
kludge-tab-explorer, kludge-core (sessions / update check),
kludge-tab-git, kludge-tab-cloud (keep your sigv4 move to adding the
crate and a `pub use` in cloud's `auth/sigv4.rs` so their edits don't
conflict), kludge-tab-notes, the editor stack - stay out of those.
Gates: `cargo test --workspace --no-fail-fast` exits 0, `cargo check
--no-default-features -p kludge-core --tests`. Report: the key table,
the auth types' request shapes, the runner report, the formats
supported, test counts, deviations, unverified.
