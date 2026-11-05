# Security: what leaves kludge, and how

The cross-product baseline (Pluck's `docs/plans/security-baseline.md`)
asks every product for one inventory: every way data leaves the
process, what it carries, and whether the user asked for it. This is
kludge's, written from the code (7.0). A change that adds a network
call, a spawned process, a clipboard write, a listener or a file written
outside `~/.kludge` adds its row here.

Short version:

- **No telemetry, no crash upload, no analytics.** The one automatic
  call home is the daily update check, which asks only the install
  checkout's own git remote (below).
- **TLS certificates are checked everywhere.** The only way to turn a
  check off is the HTTP tab's `_tls_verify = false` profile key, set by
  the user for their own requests (an imported collection can no longer
  set it).
- **Model calls carry what the user typed plus context kludge adds.**
  The context is listed exactly below; secret files never go as content
  and secret values are masked on every path a model reads.
- **Every process kludge starts gets its arguments from code or from
  the user's own config.** No secret kludge holds goes in an argv. The
  table below says what each child gets.

## Egress table

`user asked?`: **yes** = a key or command the user gave for this;
**config** = the user configured it once and it then runs by itself;
**auto** = kludge does it on its own.

### Network: models and embeddings

| what | where to | when | what it carries | user asked? |
| --- | --- | --- | --- | --- |
| Chat turn, `ollama` agent | `[[agents]] endpoint` (default `http://localhost:11434`) `POST /api/chat` | a chat turn routed to it; a `[router] fallback` resend | system prompt + one user message: the context block (below) and the text typed. No history (one system + user pair per turn) | yes |
| Chat turn, ACP agent (`claude-code-acp`, `gh-copilot-acp`, aider...) | a child process (see Processes); the agent then talks to its own service | first turn to that agent spawns it; each turn | JSON-RPC on its stdin: `[system] <prompt>`, the context block, the text. The agent keeps its own history | yes |
| Chat turn, `azure-oauth` agent (feature `agent-azure`) | `[[agents]] endpoint` + `/deployments/<model>/chat/completions` | a chat turn | `Authorization: Bearer $AZURE_GW_TOKEN` (or `api-key`), `AZURE_HEADER_*` headers, the messages. **https only** (plain http refused unless loopback, 7.0) | yes |
| Chat turn, `local` agent | nowhere: the in-process model (`vendor/aalpaca-lite`) | a chat turn | nothing leaves the process | yes |
| `kludge ask` | the agent named by `--agent` / `[search] ask_agent` / the chat default | the command | the question, the packed context (code / notes / HTTP history, secret files dropped and every text masked), the profile's `[env]` part in the spawned agent's env (7.0) | yes |
| Search modal Ask (`F3`, Ask mode) | the `[search] ask_agent` | `Enter` | the question and the RAG pack (secret files dropped, masked; 7.0) | yes |
| Git commit / PR drafts | the `commit` / `pr_comment` role holders in config order, then an ollama rescue (the first `kind = "ollama"` agent, else `localhost:11434`) | opening the commit editor, PR approve / comment / create, the ship pipeline's commit / PR step | `git diff --cached --stat` and the staged diff (commit, ship), `gh pr diff` (PR comment), the review range's diff and subjects (PR create). Secret files' hunks withheld (`(secret file - diff withheld)`), kept in the stat (7.0) | yes (the draft starts with the editor) |
| Fallback resend | `[router] fallback` (default `ollama`) | a turn that timed out, or a local turn that failed / was too long | the same turn and context | auto (the user picked the first agent, not this one) |
| Embeddings, `bundled` backend | nowhere: in-process ONNX | - | - | - |
| Embeddings, `ollama` / `openai_compat` backend | `[router.embeddings]` endpoint (`/api/embeddings`, `/embeddings`); `openai_compat` sends `Authorization: Bearer` / `api-key` from `api_key_env` / `api_key`, and `[network] extra_headers` | indexing (auto-index on the first file open in a project, the 30 s git watch, the server's upgrade and re-embed passes), every note save / import, search queries, chat prompts (routing, RAG, help retrieval), agent descriptions, the help corpus, the `?` modal's bindings and queries | code chunks (secret files never indexed, 7.0), note titles and bodies, the queries and prompts as typed | config, then auto |
| `kludge models refresh <agent>` | the agent's endpoint `GET /api/tags` (ollama) or `/models` (azure, with the bearer token) | the command | the token for azure: **https only** unless loopback (7.0) | yes |
| `kludge fetch-models [--llm]`, `kludge init` (when the fetch is accepted) | `https://github.com/<release_repo>/releases/download/<tag>/<asset>`, then GitHub's CDN | the command | nothing but the request; `[network] extra_headers` are **not** sent to GitHub (7.0). The embedder tarball is checked against `release_sha256` (pinned, 7.0) before it is unpacked; the LLM against `[router.local] sha256` | yes |

What a chat turn's **context block** holds (`render_context_block`):

- the tab in front's `chat_context` (`[chat] attach_active_tab`, on by
  default):
  - Editor / Files inline edit: a clean buffer as its path only; a dirty
    one as its text - a secret file (`kludge_storage::is_secret_path`)
    as `(secret file - content withheld)` (7.0);
  - HTTP: method, URL, enabled headers / params, the body, the last
    response's headers - masked as `kl http show` masks (credential
    headers, secret query values, JSON secret fields, `mask_text` for
    other bodies; 7.0);
  - Settings: the document name and the cursor row - a secret row's
    value masked (7.0); a profile: names and counts only;
  - Notes: the open note's markdown (user-directed: listed, not masked);
  - DB view: the masked row; Cloud: key names only (Vault: never a
    value); Git: a commit's sha / author / subject or a file path;
- queued attachments: `!file` (the whole file; a secret file is refused,
  7.0), `!grep` / `!sh` output (32 KB each), `!attach` (path only), `@p`
  (top processes), the Editor's `<leader> t a` selection, the search
  modal's F2;
- RAG for `help`-role agents: the code graph's neighbourhood packed to
  `[chat] rag_budget_tokens` - secret files dropped, every chunk / note /
  signature through `mask_text` (`Neighbourhood::for_a_model`, the rule
  `kludge ask` used, now shared: chat RAG, `!agent`, `!design`, the
  search modal's RAG / Ask; 7.0);
- help excerpts for a `retrieved` help agent: the shipped key reference
  and guides, plus `[[chat.help_docs]]` files.

### Network: tabs

| what | where to | when | what it carries | user asked? |
| --- | --- | --- | --- | --- |
| HTTP tab send, runner, `kl http send`, `kludge http run` | whatever URL the request names (http or https) | `s`, a run, the CLI | the request as built: headers, auth, cookies, body; Digest / NTLM / SigV4 computed in-crate | yes |
| HTTP OAuth token endpoint, token presets | the configured token URL (`*_OAUTH_URL` / `_HOST`, https added to a bare host) | `f`, a send whose token is due, `kl http token` | client id / secret, user / password per the grant | yes |
| HTTP WebSocket (`WS`) | the URL (`ws://` or `wss://`, webpki roots) | Send | frames typed | yes |
| HTTP providers (`[http.providers]`) | Valkey (see Cloud) | `m` / `r` / `Enter` in the providers block | `SCAN` / `GET` | yes |
| Cloud: S3 / DynamoDB / Lambda / CloudWatch Logs | `*.amazonaws.com` (or `S3_ENDPOINT` / `DYNAMODB_ENDPOINT` / `LAMBDA_ENDPOINT` / `LOGS_ENDPOINT`), SigV4 signed | the Cloud tab in front: its first listing, cursor reads (120 ms settle), `w` watch; `kludge cloud check`, `kl cloud ...` | signed reads; writes only with `[cloud] allow_writes` and a confirm | yes / auto while the tab is in front |
| Cloud: Ping SAML login, STS | `CLOUD_LOGIN_URL` and the forms it posts to; `STS_ENDPOINT` else `https://sts.<region>.amazonaws.com/` | the Cloud tab in front with no valid credentials; `kludge cloud check / login` | `CLOUD_USER` / `CLOUD_PASSWORD` to the login form, the SAML assertion to STS | config, then auto |
| Cloud: Vault | `VAULT_ADDRESS` | the Vault view | the AWS IAM login (a signed STS `GetCallerIdentity`), then `X-Vault-Token` on reads; `LIST` and reads only | yes |
| Cloud: Valkey / ElastiCache | the connection's host (RESP over TCP, TLS via rustls + webpki roots) | connect, browsing | `AUTH` (password or an IAM token) | yes |
| Git tab: `gh pr list` | GitHub (gh's own config) | every refresh, at most once a minute, the PRs pane | gh's request | auto while the Git tab refreshes |
| Git tab: push / pull / fetch / `gh` writes | the repo's remotes, GitHub | the user's key | git / gh as usual | yes |
| DAP adapters | `127.0.0.1:<port>` the adapter prints | a debug launch | DAP messages | yes |

### Network: kludge itself

| what | where to | when | what it carries | user asked? |
| --- | --- | --- | --- | --- |
| Update check (`[ui] update_check`, default **on**) | `git ls-remote --tags origin` in the install checkout (`~/.kludge/install.json`), or `[ui] update_remote` | once a day per server, from a session's poll; `kludge --check-update` | git's own request to the user's own remote; no kludge data | auto - a **listed exception** to "no update check": it is the owner's feature and contacts only their own git remote. Turn it off with `[ui] update_check = false` |
| Telemetry / crash reports | none | - | - | - |

### TLS and proxies

- **Certificate checks.** On for every client. The full build has
  reqwest's `default-tls` (fastembed -> hf-hub turns it on), so a plain
  `reqwest::Client` uses the system's TLS (Security.framework: the login
  keychain's roots, MDM / corporate roots included); the slim build is
  rustls with webpki (Mozilla) roots. A client given a client
  certificate or a CA file (`_client_cert`, `_ca_cert`) is rustls.
  Valkey and WebSocket TLS are rustls with webpki roots. Verified either
  way; which store depends on the build.
- **The one opt-out** is the HTTP tab's `_tls_verify = false` (or `no`
  / `0` / `off`) in the active (or `shared`) profile's `[http]` part:
  `danger_accept_invalid_certs` for that profile's sends. Since 7.0 a
  collection import never sets it (nor `_proxy` or the certificate keys:
  they are dropped with a line). Vault's plain-http loopback client has
  no TLS roots because it speaks no TLS.
- **Plain http** is the user's choice of URL for the HTTP tab, ollama,
  an embeddings endpoint, Valkey (`redis://`, TLS off), Vault
  (`VAULT_ADDRESS`), Ping (`CLOUD_LOGIN_URL`) and the AWS endpoint
  overrides. A bearer token to an azure / models gateway is refused over
  plain http to a non-loopback host (7.0).
- **Proxies.** An explicit proxy where configured (`[network] proxy`
  for fetch-models / models / embeddings, `_proxy` for the HTTP tab);
  otherwise reqwest's system proxy: `HTTPS_PROXY` / `HTTP_PROXY` /
  `ALL_PROXY` / `NO_PROXY` from the **server's** environment and, in the
  full build, the macOS system proxy settings. Vault's loopback client
  uses no proxy. Valkey (raw TCP) and WebSocket use no proxy. The chat
  agents (ollama, azure) do not read `[network]` - a known gap, below.

### Processes

`child env` = the server's environment plus the active profile's
`[env]` part (`kludge_tab_api::apply_env`: a value overrides, empty
unsets). `server env` = the environment of the terminal that first
started the daemon. Nothing calls `env_clear`.

| what | program / argv | env | stdin | when / who |
| --- | --- | --- | --- | --- |
| Inline terminal | `$SHELL` (the client's) in a pty | child env, `TERM` | the pty | yes (`<leader> s`) |
| `!` suspend, `SuspendAndRun` (`$EDITOR` for `:open` / Files `e`, the markdown viewer, DAP installers) | the program, in the client process | the client's env + child env | the tty | yes |
| Files `/` | `rg --column ...` / `grep -rn` piped into `fzf` | client env | pipe | yes |
| `!grep` | `rg -n -S <pat>` / `grep -rn <pat> .` | server env | null | yes |
| `!ship` file list | `git diff / log --name-only`, `git rev-parse` | server env | inherit | yes |
| `!sh`, `!apply` steps | `sh -c <cmd>` (`!apply`: LLM-written commands, a `y/n` per step unless `--yolo`) | child env | inherit | yes |
| Coder test command | the configured / derived test argv | child env | inherit | yes (`!agent`, `!ship`) |
| `kludge config edit` (no server) | `sh -c '$EDITOR "$1"' sh <0600 temp file>` | CLI env | tty | yes |
| Update check | `git ls-remote --tags -- <remote>` (a remote starting `-` refused, 7.0) or `git -C <checkout> ls-remote --tags origin` | server env + `GIT_TERMINAL_PROMPT=0`, ssh `BatchMode` | null | auto (daily) |
| Search, filters | `rg --version`, `rg ... -- <pat>`, `rg --type-list` | server env | - | yes / auto probe |
| `!why`, `kg why` | `git -C <root> log -S<name>` / `-- <rel>` | env | null | yes |
| `slm` verbs | `git -C <repo> ...`; `pytest` on model-generated tests (`slm eval --set tests`) | CLI env | null | yes |
| ACP agents | `[[agents]] command` argv | server env + `[[agents]] env` (not the profile's: shared across sessions); `kludge ask` adds the profile's `[env]` part (7.0) | JSON-RPC (the prompts) | first turn |
| Language servers | `rust-analyzer`, `typescript-language-server --stdio`, `pyright-langserver --stdio`, `gopls` | server env (shared across sessions) | LSP | auto on file open |
| DAP adapters | `lldb-dap`, `codelldb --port 0`, `dlv dap`, `<py> -m debugpy.adapter`, `node ...dapDebugServer.js 0`, or `adapter_command` | child env | DAP | yes (F5) |
| DAP `pre_launch` | `sh -c <pre_launch>` after `${...}` substitution - refused when a variable's value holds a shell character (7.0) | child env | - | yes |
| DAP run without debugger | the launch's program | child env + the launch `env` | `/dev/null` | yes (`r`) |
| DAP discovery / installs | `npm root -g`, `which`, `xcrun -f`, `<py> -c "import debugpy"`; `go install dlv@latest`, `uv tool install debugpy` / pipx / venv pip, js-debug `curl ... | tar` (pinned version, no checksum) | server env / child env | null / tty | F5 / after a prompt |
| Git tab | `git ...`, `gh pr list / view / diff / create --title T --body-file F`, `gh pr review / comment --body-file`, `gh api ... --input <file>` / `-F body=@-`; an inline review comment `gh api ... -f body=<text>` | child env (+ `GIT_EDITOR`, `GIT_SEQUENCE_EDITOR` for rewords, `GIT_TERMINAL_PROMPT=0` for PR fetches) | mostly none | yes; `git status` auto on refresh |
| Git custom commands | `sh -c <[git] commands entry>`, placeholders single-quoted | child env | - | yes |
| Editor git gutter | `git -C dir rev-parse / show :<path> / apply --cached / blame --contents -` | child env | the patch / buffer text | auto on open / index change |
| Files / tree delete | `trash <abs path>` | child env / server env | null | yes |
| Files `o`, `gx`, `O` | `open` / `xdg-open <path or URL>`, `[ui] markdown_viewer` | child env | null | yes |
| Image preview | `chafa --version`, `chafa ... <img>` | server env | - | auto (cursor on an image) |
| HTTP scripts | `node -e <shim>` / `python3 -c "import kludge_bru_<hash>"` (the shim in an owner-only `$TMPDIR/kludge-shim`, 7.0) | child env + `KLUDGE_CTX` (see gaps) | JSON `{ctx, segments}` | a send with scripts (an imported collection's too) |
| `kl http hurl --run` | `hurl --test --variables-file <0600 file in a 0700 dir> --file-root <cwd> [args] <file>` | child env | null | yes |
| Cloud login command | `sh -c <CLOUD_LOGIN_CMD>` with `{user}` `{region}` `{role}` `{account}` single-quoted and `{password}` as `"$CLOUD_PASSWORD"` (7.0: never in `sh`'s argv) | child env + `CLOUD_USER` / `CLOUD_PASSWORD` / `AWS_REGION` / `CLOUD_ROLE` / `CLOUD_ACCOUNT` | null | config, then auto (Cloud tab in front) |
| `kludge server stop` | `ps -o comm= -p <pid>` | env | - | yes |
| The daemon | `kludge server --daemonize` (`setsid`) | the first client's whole env | null | auto (first `kludge`) |

No kludge code calls the Keychain (`security`), `pbcopy`, `osascript`
or a notification API.

### Clipboard

All copies use `arboard` in the process that owns the session - the
server on the user's own machine (the socket is local). No OSC 52, no
client-side copy.

| what | when |
| --- | --- |
| Vim yanks in every `Buffer` and viewer (unnamed, `+`, `*`) | `y` and friends |
| Cloud detail copies; Vault / Lambda real values | only after `v` reveals them; `Y` refused while any row is masked |
| Editor debug variables / watches, Files path, Git branch / path / SHA, the created PR's URL (automatic after `gh pr create`) | the key; the PR URL by itself |
| HTTP URL parts, the OAuth authorize URL (auth-code grant, automatic), `yc` / `yC` (the request as curl / code, `{{KEY}}` resolved: credentials included) | the key |
| Profile grid `y`, Settings `Y` on a profile (every value, secrets in plain text) | the key |
| Reads: HTTP `I` (curl from the clipboard), Settings `p` / `P`, the profile grid's `p` | the key |

### Local socket and listeners

- `$XDG_RUNTIME_DIR/kludge/server.sock`, else `~/.kludge/run/server.sock`:
  the directory `0700`, the socket `0600`. Anyone who connects gets a
  full session (the file system, profiles, the vault viewer), so only the
  same uid (and root) can. The server closes any connection whose peer uid
  (`getpeereid` / `SO_PEERCRED`) is not its own, logging the uid only.
- No TCP listener in kludge: no OAuth redirect listener (the auth-code
  grant copies the URL and takes the code pasted back), no debug port.
  DAP adapters bind their own loopback ports.

### Files written outside `~/.kludge`

| what | where | mode |
| --- | --- | --- |
| Editor `:w`, Files ops, edit sessions | user paths | the user's umask |
| Notes vault (`[notes] vault`) | `<vault>/<category>/<slug>.md`, both ways | umask |
| Notes `O` | `$TMPDIR/kludge-notes/<slug>.md` (kept) | umask |
| Exports: HTTP `s` / `X`, `kludge http run --report`, Cloud `s`, `kl cloud s3 get -o` (overwrites), `kl http hurl -o`, notes export | the path given | umask; `create_new` except `s3 get -o` / `--report` |
| `kludge config bundle export <file>` | the path given | `0600` (it holds secrets) |
| `kludge profile export` | stdout | - (real values) |
| `kl http hurl --run` variables | `$TMPDIR/kludge-hurl-<pid>-<n>/variables` | dir `0700`, file `0600`, removed after |
| `kludge config edit` temp copy | `$TMPDIR/kludge-<doc>-<pid>.toml` | `0600`, never through a planted link (7.0) |
| HTTP script shim | `$TMPDIR/kludge-shim/` | dir `0700` (7.0) |
| Git tab | `.git/COMMIT_EDITMSG`, `.git/KLUDGE_PR_*`, `.git/KLUDGE_SHIP_*`, `.git/kludge-rebase-todo`; reword scripts in `$TMPDIR/kludge-git-*` | umask |
| Test-free fallback trace | `/tmp/kludge-dap.log` when there is no home | (see Data at rest) |

Inside `~/.kludge`, owner-only since 7.0: `dap.log` and `draft.log`
are created `0600` (and every file and directory is tightened on start: see Data at rest).

## Logs and `Debug`

- **Server log** (`~/.kludge/server.log`, the daemon's stderr): session
  and control events by id, counts and names - a profile edit names the
  key, a `kludge db` op names the table, an import its summary. No
  value, prompt or note text. The update check's error line is masked
  (`mask_text`, 7.0), so a credential in a remote URL never lands there.
- **`dap.log`** (the DAP trace, on by default): protocol messages, the
  program's output. Since 7.0 every `env` object in a message (the
  launch request's child env, js-debug's `startDebugging`) is logged
  with its values as `********`, keys kept - in the file and the
  editor's protocol view. The program's own output is logged as it
  prints it (the user's program).
- **`draft.log`** (Git drafts): stages, agent names, prompt sizes,
  failure reasons; never a prompt or a diff. `0600` since 7.0.
- **Redacting `Debug`s** (a log line, an error, a panic): `Creds`,
  `CloudEnv`, `StsCreds`, Vault `Token` / `SecretData`, `ValkeyConn`,
  `kludge_oauth::{PresetConfig, TokenRequest, Token}`, the HTTP tab's
  `CachedToken` / `TokenOutcome` / `Refreshed` (7.0), `EnvEdit`,
  `CurlImport`, and since 7.0: `EnvVar` and `EnvProfile` (keys and
  cookie counts only), `NetworkConfig` (header keys, the proxy's
  password hidden), `OpenAiCompatEmbedConfig` (no `api_key`),
  `AgentConfig` (env keys only), `ClientMsg` / `ServerMsg` / `ClientOp`
  / `NoteDraft` (no document / profile / bundle text, paste, typed key,
  child-env value, note body or screen cells). Each has a test that its
  `Debug` never shows the value.
- **The chat transcript** (shared by every attached terminal): an ACP
  agent's spawn line names the program only, never its arguments, and
  an agent stderr line that holds a secret shape is replaced by `(agent
  stderr line withheld: looked like a secret)` (7.0).

## Data at rest

- **The store.** `~/.kludge/kludge.db`, with its WAL and `-shm`, is
  SQLCipher 4 (4.6.1 community, rusqlite `bundled-sqlcipher`).
  - Crypto: CommonCrypto on macOS, with no libcrypto linked
    (`otool -L` shows the Security framework only). Other targets
    vendor OpenSSL.
  - Every connection's first statement is `PRAGMA key` with a raw
    32-byte key (no passphrase KDF). The WAL frames are encrypted too.
  - `cipher_memory_security` is off: it costs +94% on vector search and
    +127% on open.
  - Each connection gets a 64 MiB page cache, which keeps encrypted KNN
    and FTS within 25% of plaintext.
  - sqlite-vec is compiled against the SQLCipher header.
- **The key.** 32 random bytes in a Keychain generic password: service
  `dev.dhishumb.kludge`, account `db-key` for `~/.kludge`.
  - Any other data dir (`KLUDGE_DB_PATH`, an isolated daemon, a scratch
    run) uses `db-key-<first 12 hex of sha256(canonical dir)>`, so a
    scratch run can never touch the real item.
  - The item lives in the **login keychain**. It is never iCloud-synced,
    and its ACL trusts the creating binary's signature (`kludge-codesign`).
    `WhenUnlockedThisDeviceOnly` needs the data-protection keychain and a
    `keychain-access-groups` entitlement, which a self-signed binary
    cannot hold. kludge tries it first, then falls back to the login
    keychain on `errSecMissingEntitlement`. This deviation from the
    baseline was accepted by Pluck as the standard.
  - There is no key file on disk, and no plaintext fallback. With no
    Keychain (another OS, SSH, a locked keychain, a denied prompt) every
    opener prints `kludge: the store key is in the macOS Keychain, which
    is unavailable here (<why>); the store stays closed` and exits 1.
  - A key is minted only for a missing or a plaintext store. It is
    written, then read back, before use. An encrypted store with no key,
    or with a key that does not open it, fails with a `kludge db
    recover` / `kludge db import` hint, and the item is never
    overwritten.
- **Signing.** `scripts/install.sh` signs the installed binary with the
  stable self-signed identity `kludge-codesign`, created once by
  `scripts/codesign-lib.sh`. The identity's private key is importable by
  `/usr/bin/codesign` only: no `-A`, no `-T /usr/bin/security`. Otherwise
  any app could sign itself as kludge and read the store key without a
  prompt. An unsigned build, such as `cargo run`, gets a Keychain
  prompt.
- **Migration.** The first opener of a plaintext store (the server or
  any CLI verb) migrates it under a `flock`:
  1. Refuse if an older server still runs (`... run: kludge server
     restart`).
  2. Checkpoint the WAL, mint and read back the key.
  3. `sqlcipher_export` into a temp file.
  4. Check `integrity_check`, `cipher_integrity_check`, per-table row
     counts with shadow tables, one KNN and one FTS query.
  5. fsync, then rename into place.
  6. Remove the plaintext `-wal` / `-shm` and every `lance.bak-*`
     backup.

  It logs counts only. A crash at any step leaves the plaintext and
  retries next time.
- **Moving to another Mac.** `kludge db export <file>` writes a
  passphrase-encrypted copy (SQLCipher's default KDF; 0600; the raw key
  is never exported). `kludge db import <file> [--replace]` re-keys it
  under the new Mac's key. The passphrase comes from the tty with echo
  off, or as one stdin line; never argv or env.
- **Modes.** Every start makes `~/.kludge` and its `run/`, `models/`,
  `slm/` and `imported/` `0700`, and the store, its WAL, `server.log`,
  `server.json`, `dap.log` and `install.json` `0600`. With
  `KLUDGE_DB_PATH`, only that directory is tightened. There is no
  process umask, because every child (the inline shell, git, `!sh`,
  builds) would inherit it and write `0600` files into the user's repos.
  kludge's own files get explicit modes instead.
- **Legacy configs.** `~/.kludge/imported/*.toml` holds the pre-3.8
  config files, which were imported into the store long ago. They are
  plaintext and may hold an API key. kludge leaves them in place, with
  `0600` / `0700` modes; delete them by hand once you no longer need
  them.
- **Proof.** `scripts/keychain-proof.sh`, run 2026-11-05 on a scratch
  data dir with the signed release build and the real login keychain:
  - 30 tables and 395 rows migrated;
  - the header was no longer `SQLite format 3`;
  - `db rows` and `notes ls` answered;
  - an export / import into a second data dir gave identical counts;
  - a wrong passphrase was refused;
  - the two scratch items `db-key-<hash>` were created and removed;
  - `db-key` was never touched.

## Dependencies

`scripts/audit.sh` runs `cargo audit --deny warnings` and is a release
gate. Its exit status is the gate.

- **Audit results.** Before 6.15.1: 15 vulnerabilities and 11 warnings,
  in rustls, rustls-webpki, webpki-roots, quinn-proto, h2,
  crossbeam-epoch and quick-xml. After `cargo update` (6.15.1): 0
  vulnerabilities.
- **Accepted warnings.** The warnings kept are listed in
  `.cargo/audit.toml`; cargo-audit reads only `.cargo/`, never a root
  file. Each has a reason:

| advisory | crate | why it stays |
|---|---|---|
| RUSTSEC-2025-0141 | bincode 1.3.3 (unmaintained) | the kludge-ipc wire codec and syntect's dumps; frozen 1.x, local socket frames only |
| RUSTSEC-2025-0119 | number_prefix (unmaintained) | via indicatif via hf-hub: a download progress bar formatting byte counts |
| RUSTSEC-2024-0436 | paste (unmaintained) | a proc-macro: runs at build time only |
| RUSTSEC-2026-0206 | rustybuzz (unmaintained) | via resvg / usvg: the Files tab's SVG preview of local files |
| RUSTSEC-2026-0192 | ttf-parser (unmaintained) | the same SVG preview path: system fonts and local SVGs |
| RUSTSEC-2024-0320 | yaml-rust (unmaintained) | syntect's bundled syntaxes and user-chosen collection / OpenAPI imports; no network input |
| RUSTSEC-2026-0253 | lru 0.16.4 (unsound) | via ratatui-widgets 0.3.0. ratatui stays at 0.30.0 because 0.30.2 deprecates `Cell::skip`, which kludge-ipc uses; moving to `CellDiffOption` lifts this ignore |

- **Pinned crates.**
  - `ort-sys` stays at 2.0.0-rc.9: rc.15's build script needs a TLS
    feature for its binary download.
  - ratatui is held at 0.30.0, as above.
- **Bundled C code.** Each item is checked against its upstream
  advisories; none is known:
  - the SQLite / SQLCipher amalgamation (see "Data at rest");
  - `vendor/sqlite-vec` 0.1.10-alpha.4, an alpha that RustSec does not
    track;
  - `vendor/aalpaca-lite`, the owner's own MIT engine;
  - `vendor/edtui` 0.11.3 with KLUDGE-PATCH hunks, which is pure Rust.

## Secret scan of git history

`scripts/secret-scan.sh` scans every added line of `git log -p --all`
for AWS key ids (`AKIA` / `ASIA`), private-key headers, GitHub tokens
(`ghp_` / `gho_` / `ghu_` / `ghs_` / `ghr_` / `github_pat_`), `sk-`
keys, Slack tokens (`xox[bpas]-`), JWTs (`eyJ...eyJ...`) and
`password|secret|token = <literal of 8+ chars>` (a quoted literal, or a
bare value in a config-shaped file; template placeholders skipped). It
prints `commit path kind` - never the matched value - and exits 1 on any
hit (`SECRET_SCAN_SUMMARY=1` prints counts only).

Result on 2026-11-05 (532 commits, every ref): **22 hits, all test
fixtures with fake values; no real secret.**

| kind | hits | what they are |
| --- | --- | --- |
| private-key | 2 | `crates/kludge-tab-http/tests/fixtures/tls/{client,server}.key`: EC P-256 keys of the "kludge test CA" (`CN=localhost`), made for the mTLS tests; they protect nothing |
| assign | 20 | fake values in tests and docs: `tok-...`, `rt-...`, `pw-SECRET`, `at-SECRET`, `hunter2...`, `s3cret`, `sample-...`, `stage-...`, `db-token-...`, `sk-live-...` (the `kludge ask` fixture), format strings (`tok-{who}`) - in `*_tests.rs` / `tests.rs` / `mock/vault.rs` / `insomnia-v4.json`, `profile_cmd.rs` / `http_cmd.rs` / `db_cmd.rs` test modules, `mask.rs` tests and `crates/kludge-core/CLAUDE.md` |

`.gitignore` covers `target/` and `dist/`, and since 7.0 `*.db` (with
`-wal` / `-shm`), `*.sqlite*`, `.env` / `.env.*`, `*.pem`, `*.key`,
`*.p12`, `*.pfx` - the TLS test fixtures excepted by name.

## Known gaps (listed, not fixed)

- **ACP agents inherit the daemon's environment** (the documented rule:
  they are shared across sessions and need `HOME`, `PATH` and their own
  auth). Whatever the first terminal exported (`GITHUB_TOKEN`, `AWS_*`)
  reaches them; language servers likewise (rust-analyzer runs build
  scripts on open). A denylist is possible later; trimming now risks
  breaking agent auth.
- **The chat agents ignore `[network]`** (ollama, azure): env proxies
  only. Changing the proxy behaviour could break the work azure path.
- **native-tls vs rustls** depends on the build (above); certificates
  are verified either way.
- **The `?` help modal** embeds every binding and each query through an
  HTTP embeddings backend when one is configured (not the user's data).
- **Fallback resend**: a local turn that fails or is too long goes to
  `[router] fallback` with its context; the transcript says so.
- **`gh` titles and inline review comment bodies are in argv** (user
  text, not secrets).
- **Notes**: the open note's markdown goes to chat with the tab's
  context, unmasked - the user opened it and asked.
- **Untrusted PR diffs** (someone else's PR) go to a tool-capable ACP
  agent for the review comment draft: a prompt-injection path.
- **`draft.log`** records draft stages while it is on (no prompt text).
- **`KLUDGE_CTX`** (HTTP scripts' environment) carries the resolved vars
  and the response; it duplicates stdin but is a documented script API
  (`os.environ["KLUDGE_CTX"]`), so it stays; anything a script spawns
  inherits it.
- **Clipboard copies of secrets** happen only on explicit keys (`yc`,
  the profile grid's `y`, Settings `Y`, revealed Vault / Lambda rows).
- **kludge's own argv**: `kludge cloud valkey add <name> redis://user:pass@...`,
  `kl cloud ... --conn redis://user:pass@...`, `kl http ... --var K=V`
  and `kludge http import --curl '<cmd>'` put what the user typed in
  argv (the field forms, `--password-stdin` and `--curl -` read stdin).
  The Cloud login's `{password}` still lands in the login tool's own
  argv when the user's template passes it as an argument.
- **Code from elsewhere runs**: imported collections' scripts run on
  send; `slm eval --set tests` runs model-written pytest with the full
  env; `.vscode/launch.json` / `settings.json` choose what F5 runs;
  rust-analyzer runs build scripts. No workspace-trust step.
- **Unverified downloads**: the js-debug install has no checksum; `dlv`
  and debugpy installs are unpinned (`@latest`). An LLM fetch with an
  emptied `[router.local] sha256` is not checked.
- **Plain http for credentials when configured so**: Ping's form
  actions, a remote `VAULT_ADDRESS`, Valkey without TLS, the AWS endpoint
  overrides. The HTTP tab's OAuth token clients use the default client
  (env proxy, no `_ca_cert`).
- **`kludge kg neighbourhood --json`** prints the raw neighbourhood (the
  user's own CLI output, not a model's input); callers that feed it to a
  model should mask.
- **`!why --explain`** packs the symbol's source as the index holds it
  (secret files are no longer indexed, so their symbols are not there).
