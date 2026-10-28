# Quick access from the shell (`kl <area> <verb>`)

## Goal

Answer the everyday "what is X" questions from any terminal without
attaching a session: look up code in the knowledge graph, peek at a
note, read cloud data, list HTTP requests and their history, mint the
token a request needs, send it, and hand it to `hurl` as a file. One
command, plain text by default, `--json` for scripts and issei.

## Design

**1. Grow the subcommands that exist; add no new top-level verbs.**
`kludge kg`, `http`, `notes` and `cloud` already exist and own their
areas (`kg_cmd.rs`, `http_cmd.rs`, `notes_cmd.rs`, `cloud_cmd.rs`).
New verbs go under them. Reason: one place per area for help, feature
gates and tests; the slim build's "built without the X tab" errors keep
working unchanged.

**2. `kl` is the quick-access name.** `kl http` (one word, a tab) still
opens the tab; `kl http ls` (two or more words) is the subcommand. That
is today's dispatch in `edit_args::parse_invocation`, so it needs no
change, only a line in each area's help. Reason: the short name already
exists and its one-word rule is the right split between "show me the
tab" and "answer me here".

**3. Reads open the store directly; nothing waits on the server.**
Every command here runs in the CLI process against `~/.kludge/kludge.db`
(WAL), the way `kludge kg search` does. Writes are limited to the OAuth
token cache (`http/oauth_tokens`), which `run_headless` already writes
from the CLI. Reason: the commands work with no server running, and
SQLite WAL gives a consistent read alongside a live server.

**4. Output contract, shared by every new verb.**
- Plain text, ASCII, one record per line, aligned columns, no colour.
  A response body is pretty-printed JSON when stdout is a terminal and
  byte-for-byte as received when piped.
- `--json` prints one JSON value (an array for lists) with stable field
  names. Messages go to stderr, data to stdout.
- Exit 0 on success, 1 when the thing failed (a non-2xx with
  `--fail`, a check failed, not found), 2 on a usage error.
- `--profile <name>` (alias `--env`, which `http run` already uses)
  picks the profile; default is the store's active one, as `cloud
  check` does.

A small `cli_out.rs` module in kludge-core holds the table printer, the
JSON switch and the exit codes. Reason: six areas will print lists, and
`kg_cmd.rs`'s private `Out` is the pattern to lift, not to copy.

**5. HTTP: drive the tab headless, like the runner.**
`runner::run_headless` already builds an `HttpTab` with no terminal,
loads a profile and resolves a `collection/folder/request` path. Add
three public siblings in kludge-tab-http on the same footing:
`send_headless` (one request through the tab's own send path, auth,
scripts and checks included), `token_headless` (run the request's
OAuth2 or preset auth through `ensure_fresh` / `preset_token`, cache
first) and `export_headless` (curl, codegen targets, hurl). Reason: the
CLI must send exactly what the tab sends; a second request builder
would drift.

Verbs:

| Command | Does |
| --- | --- |
| `kl http ls [collection[/folder]]` | The tree as paths: `METHOD  collection/folder/name  url` |
| `kl http show <path>` | The request as it would go on the wire, `{{KEY}}` resolved, secrets masked unless `--reveal` |
| `kl http send <path> [-i] [--fail] [--var K=V ...]` | Send it; status line to stderr, body to stdout; `-i` adds headers; checks print like `http run` |
| `kl http token <path>` | The bearer token the request's auth produces, alone on stdout, for `curl -H "Authorization: Bearer $(kl http token api/users)"`; `--json` adds expiry and source (`cache` / `fetched`) |
| `kl http curl <path>` / `kl http code <path> --lang py\|js\|go\|rust\|httpie` | The tab's `yc` / `yC` output |
| `kl http history [-n 20] [query]` | Recent sends, newest first; a query uses `fts_http_history` (bodies included) |
| `kl http history show <id>` | One entry: request, status, headers, body |
| `kl http hurl <path\|collection[/folder]> [-o file]` | A `.hurl` file (below) |
| `kl http hurl ... --run [-- hurl args]` | Write it to a temp file and run the `hurl` binary on it |
| `kl http providers [filter]` | The provider names, read from Valkey exactly as the tab's providers row reads them (`[http.providers] valkey` / `prefix`), with a saved entry (`http/providers`) marked `saved` |
| `kl http providers show <name>` | The body the tab would fill for that provider: the saved entry's, else the one built from its Valkey schema (`body_from_schema`) |
| `kl http send <path> --provider <name>` | Fill the runprovider request's body from that provider first, then send; `hurl` takes `--provider` too |

**5b. Providers come from Valkey, so the CLI reads them the same way.**
The runprovider request's body is not in the collection: the tab fills
it from Valkey (the names under `[http.providers] prefix`, each one's
`schema_field` turned into a sample body) unless a saved entry in
`http/providers` wins. `http run` already passes `ProvidersConfig` into
`run_headless` (`providers_fill_headless`); the new verbs reuse that
path and the same `ValkeyReader` the tab uses (`CloudValkeyReader` in
kludge-core, behind `tab-cloud`). Reason: a CLI send of
`providers/runprovider` with an empty body would be a wrong request,
not a quick one. In the slim build the verbs say `(needs the Cloud
addon)`, as the tab's row does.

**6. Hurl export keeps the variables as variables.** Hurl's template
syntax is `{{name}}`, the same as kludge's. The export writes requests
with `{{KEY}}` kept, so the file is reusable and holds no secrets. Auth
becomes a header over a variable (`Authorization: Bearer
{{kludge_token}}`, Basic as `[BasicAuth]`). Checks map where hurl has
the same assertion (`status`, header, `jsonpath`, body contains,
duration); a pre-request or post-response script, Digest / NTLM / SigV4
auth and any check without a hurl form become a `#` comment plus one
stderr warning each. `--run` resolves the profile's `[http]` part and a
fresh token, writes them to a temp `--variables-file` (mode 0600,
deleted after), and runs `hurl --test` with `ctx.child_env()` applied.
Reason: secrets never reach argv (`ps`) or the exported file, and the
file the user keeps runs anywhere with their own variables. `hurl` is
an external program found on `PATH`; no crate is added. Missing:
`hurl not on PATH (brew install hurl)`, exit 1.

**7. Notes: read-only peeks over `NoteStore`.**

| Command | Does |
| --- | --- |
| `kl notes ls [--category c] [-n 20]` | Title, category, updated, newest first |
| `kl notes show <title\|id>` | The note rendered as plain text through `kludge_buffer::markdown::layout` at the terminal width (80 when piped); `--raw` for the markdown |
| `kl notes search <query>` | Full text (`fts_notes`); `--related` for the vector search, which embeds in the CLI process like `kg search` |
| `kl notes daily` | Today's daily note, or the template's text when none exists |
| `kl notes links <title>` | Backlinks with their lines, and the code links (`notes/code_links`) |

A title argument matches exactly, then case-insensitively, then as a
unique prefix; an ambiguous one lists the candidates and exits 1.
Reason: titles are what the user remembers; ids are for scripts.

**8. Cloud: read-only reads over the existing client traits.**

| Command | Does |
| --- | --- |
| `kl cloud s3 ls [bucket[/prefix]]` | Buckets, or keys with size and modified time (one page; `--all` follows continuation tokens) |
| `kl cloud s3 get <bucket/key> [-o file]` | The object to stdout or a file |
| `kl cloud ddb ls` / `ddb scan <table> [-n 50]` / `ddb get <table> '<key json>'` | Tables, items as JSON lines, one item |
| `kl cloud valkey keys <pattern> [-n 200]` / `valkey get <key>` | SCAN capped at `-n`, then the value by type (string, hash, list, set, zset, stream head) |
| `kl cloud vault ls <path>` | Secret paths only |

The Valkey verbs take `--conn <name>`, resolved like the tab's
providers reader: a stored `cloud/valkey` connection's name, an `[aws]`
cache (`aws:<name>`), `profile` (the profile's own `VALKEY_*`), or a
`redis://` / `rediss://` URL (password masked in every message). With
no `--conn` they use `[http.providers] valkey`, then `profile`.
`kludge cloud valkey list` (today's connection manager) names the
choices.

All go through `ObjectStore`, `TableStore` and `KvBrowser` with the
profile's credentials, exactly as `cloud check` resolves them. None
write, whatever `[cloud] allow_writes` says. **Vault prints paths,
never values**: the Vault view is "strictly read-only, no export", and a
CLI that prints a value is an export. Reason: the rule was the user's,
and a shell history or a pipe is where secrets leak.

**9. Knowledge graph: one new verb.** `kg search`, `symbol`, `hub`,
`deps`, `links` and `why` exist. Add `kl kg show <name|repo:path#sym>`:
the symbol's source lines from disk (the `start..end` the index holds),
with `--notes` appending the linking notes' titles. Reason: "where is
it" is `symbol`; "let me read it" is the missing step.

**10. Shell completion with live names.** `kludge completions
zsh|bash|fish` prints a script; the script calls a hidden `kludge
__complete <area> <verb> <prefix>` that answers from the store
(request paths, note titles, tables, buckets come from the cache
only, never the network). Reason: quick access is mostly typing a
request path or a note title; without completion the verbs are slow
to use. The completer must answer in under 50 ms warm (Measurement).

**Slices** (one builder each, parallel worktrees; every slice is a
minor release):

1. `cli_out.rs` + HTTP `ls / show / send / token / curl / code /
   history`.
2. Hurl export and `--run`.
3. Notes verbs.
4. Cloud verbs.
5. `kg show` and completions (needs 1-4 merged for the names).

## Files

- `crates/kludge-core/src/cli_out.rs` (new): table printer, JSON
  switch, exit codes, `--profile` / `--json` parsing helpers.
- `crates/kludge-core/src/http_cmd.rs`: the new HTTP verbs and help.
- `crates/kludge-tab-http/src/runner.rs` or a new `headless.rs`:
  `send_headless`, `token_headless`, `export_headless`, sharing
  `run_headless`'s profile loading.
- `crates/kludge-tab-http/src/export/hurl.rs` (new) and
  `export/mod.rs`: the hurl writer and its `Format` variant.
- `crates/kludge-tab-http/src/history.rs`: a public read of the history
  list and one entry.
- `crates/kludge-core/src/notes_cmd.rs`: the notes verbs.
- `crates/kludge-tab-notes/src/store.rs`: public list / get-by-title /
  search helpers if `NoteStore` lacks them.
- `crates/kludge-core/src/cloud_cmd.rs`: the cloud verbs.
- `crates/kludge-tab-cloud/src/{s3,dynamo,valkey,vault}.rs`: public
  constructors the CLI needs, if `check` does not already expose them.
- `crates/kludge-core/src/kg_cmd.rs`: `kg show`.
- `crates/kludge-core/src/completions.rs` (new) and `main.rs`:
  `completions`, the hidden `__complete`.
- Docs: root `CLAUDE.md` (the Client / server command table), each
  touched crate's `CLAUDE.md`, `docs/guides/` page for the CLI,
  `README.md`, `CHANGELOG.md`.

## Tests that must pass

Every test builds its own store under a temp dir (`KLUDGE_DB_PATH`) and
never touches the user's.

- **Output contract**: for every new verb, `--json` output parses as
  JSON and a usage error exits 2 with the verb's help on stderr
  (`cli_out::tests`, one table over all verbs).
- **HTTP**: `http ls` lists a two-folder fixture collection in tree
  order; `http show` resolves `{{KEY}}` from the chosen profile and
  masks a secret key unless `--reveal`; `http send` against a local
  test server (a tokio listener the test owns) prints the body to
  stdout and the status to stderr, `-i` adds headers, `--fail` on a
  500 exits 1; `http token` against a fake token endpoint returns the
  token, a second call within expiry hits the endpoint zero more times
  (counted by the fake server), and `--json` says `cache`;
  `http history` lists the send just made, and a query matches a word
  from its response body. Providers, over `MockKv` with the Adapt
  fixture (`adapt_mocks`): `http providers` lists the names under the
  prefix and skips `adaptv2:dev:not-a-provider`; a saved entry is
  marked and its body wins in `providers show`; `http send
  providers/runprovider --provider <name>` sends the filled body (the
  test server records it).
- **Valkey connection choice**: `--conn` with a stored name, `aws:<name>`,
  `profile` and a URL each reach the expected target; no `--conn` uses
  `[http.providers] valkey`; a URL's password never appears in output.
- **Hurl**: a golden file for a fixture holding a JSON body, a bearer
  preset, a header and three checks (status, jsonpath, header) matches
  byte for byte; a request with a script and one with SigV4 auth export
  as comments and warn once each on stderr; the exported file contains
  no value from the profile's secret keys. `--run` with a fake `hurl`
  first on a sandboxed `PATH` (it records its argv and the variables
  file) gets `--test`, a variables file of mode 0600 holding the token,
  and no secret in argv; the file is gone afterwards. With a real
  `hurl` on PATH, an `#[ignore]` test runs the golden file against the
  local test server.
- **Notes**: `notes ls` order and `--category`; `notes show` by exact,
  case-insensitive and prefix title, and an ambiguous prefix exits 1
  listing both; `--raw` is the stored markdown; `notes search` finds a
  word from a body; `notes links` lists a backlink with its line.
- **Cloud**: through the kludge-tab-cloud mocks: `s3 ls` buckets and
  keys, `s3 get` bytes equal, `ddb scan -n 2` prints two items,
  `valkey keys` respects `-n`, `vault ls` prints paths and a test
  asserts no secret value from the mock appears in stdout or stderr.
  No verb calls a write method on the mocks (the mocks count writes).
- **kg show** prints exactly the indexed line range of a fixture
  symbol; `--notes` appends a linking note's title.
- **Completion**: `__complete http send api/` lists the fixture's
  request paths; `__complete notes show Mee` lists matching titles;
  the zsh script passes `zsh -n` when zsh is on PATH.
- **Dispatch**: `kl http` (one word) still opens the tab and
  `kl http ls` is the subcommand (`edit_args` tests).
- **Slim build**: `cargo check --no-default-features -p kludge-core`
  passes, and each addon area's verbs print the "built without" error.
- The whole gate: `cargo test --workspace`, a plain `cargo build -p
  kludge-core`, the slim check, zero warnings dev and release.

## Measurement

Quick access only works if it is quick. An `#[ignore]` PROBE test
(`cli_out::probe_cli_latency`) runs the release binary 20 times per
command against a fixture store of 500 notes, 300 HTTP requests and an
indexed repo of 2,000 symbols, and prints median and p95 wall time:

| Command | Target, warm median |
| --- | --- |
| `kludge --version` | baseline |
| `kl http ls` | < 60 ms |
| `kl notes ls` / `notes show` | < 60 ms |
| `kl kg symbol <name>` / `kg show` | < 80 ms |
| `kludge __complete http send a` | < 50 ms |

It also records peak RSS for `notes ls` and `http ls` to prove the
bundled embedding model does not load for a non-semantic verb (target:
within 10 MB of `--version`).

Noise to control: release build, no `cargo` build or test running, no
builder agents compiling, the same fixture store, one warm-up run
discarded, the user's daemon left alone (the probe sets its own
`KLUDGE_DB_PATH` and `XDG_RUNTIME_DIR`). Network verbs (`send`,
`token`, cloud) are measured against the local fake servers only, and
reported but not targeted.

## Builder brief

You are implementing one slice of `docs/plans/cli-quick-access.md` in
the kludge repo (Rust workspace). Read, in order: the root `CLAUDE.md`
(rules for tests, keybindings, warnings, the daemon), this plan in
full, and the `CLAUDE.md` of every crate you touch. Your slice is named
in the message that launched you; do only that slice.

What exists and must be reused, not duplicated:

- CLI dispatch is `crates/kludge-core/src/main.rs` (the `match
  args.first()` block); each area has its own `*_cmd.rs` with a `run`
  and a `print_help`. `kg_cmd.rs` shows the output pattern (`Out`, a
  `--json` switch) to lift into the new `cli_out.rs`.
- `kludge_tab_http::runner::run_headless` builds an `HttpTab` with no
  terminal, loads a profile (`load_profiles_now`), resolves a tree path
  (`resolve_run_target`) and runs it. Build the new headless functions
  next to it on the same footing; send through the tab's own job
  builder (`live_job` in `lib.rs`), never a second request builder.
  Auth tokens come from `oauth.rs` (`ensure_fresh`, `preset_token`,
  `cached_token` / `store_token`). curl and code come from `curl.rs` and
  `codegen.rs`. Exports live in `export/` (`write_file`, `Format`).
- Notes live in `NoteStore` (`crates/kludge-tab-notes/src/store.rs`);
  full text is `fts_notes`; rendered markdown is
  `kludge_buffer::markdown::layout`.
- Cloud clients are the `ObjectStore`, `TableStore` and `KvBrowser`
  traits in kludge-tab-cloud, with mocks in `mock.rs`; `cloud_cmd.rs`'s
  `check` already resolves a profile's credentials and builds clients.
- The code index is `kludge_kg::Index` (`symbol`, the `Symbol` struct
  with `repo`, `path`, `start`, `end`).

Rules you must not break:

- Every new verb is read-only, except the OAuth token cache write that
  `run_headless` already does. Cloud verbs never call a write method.
  `cloud vault` prints paths, never secret values, in any mode.
- Secrets never go into argv of a child process or into an exported
  file. `hurl --run` passes variables through a 0600 temp file that is
  removed afterwards.
- A process you spawn gets the profile's `[env]` part through
  `kludge_tab_api::apply_env`, as the root `CLAUDE.md` describes.
- Stdout carries data, stderr messages; exit 0 / 1 / 2 as the plan says;
  `--json` on every verb.
- No new crate dependency. `hurl` is an external program found on
  `PATH`.
- Tests use a temp store (`KLUDGE_DB_PATH`), local fake servers the
  test owns, and a sandboxed `PATH` for any spawned program. They wait
  on state the test controls, never on the clock, and never open a
  window. Never touch the user's running server or `~/.kludge`.
- Gate each on its own exit status, never piped: `cargo test
  --workspace`, `cargo build -p kludge-core`, `cargo check
  --no-default-features -p kludge-core`, and zero compiler warnings in
  dev and release with the root `CLAUDE.md` command.
- Update the root `CLAUDE.md` command table, the touched crates'
  `CLAUDE.md`, the area's `print_help`, and an `[Unreleased]` entry in
  `CHANGELOG.md`. Do not bump the version, tag or commit.

Do not run `git stash`, `git checkout --`, `git restore` or `git reset
--hard`. Log to a scratch subfolder named after your slice.

Report back in under 60 lines: files touched, each verb with one
example of its output, test names, the gate's counts (passed / failed /
ignored, warnings dev / release), the PROBE numbers if your slice has
verbs in the Measurement table, and anything you left out with the
reason.
