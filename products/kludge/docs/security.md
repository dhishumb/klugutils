# Security: what leaves kludge, and how

The cross-product baseline (Pluck's `docs/plans/security-baseline.md`)
asks every product for one inventory: every way data leaves the
process, what it carries, and whether the user asked for it. This is
kludge's, written from the code (7.0, 7.1). A change that adds a network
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
| `kludge http import <url>` (7.7) | the URL given, then the definition address its Swagger UI / ReDoc page names (any origin), then the given URL's origin `/openapi.json`, `/v3/api-docs`, `/swagger.json` - GETs only, in the CLI process, over the `--profile`'s `_proxy` / `_tls_verify` / certificates | the command | `--preset`'s token (cached, else fetched from the preset's token URL - see the row above) or `--token -`'s (one stdin line, never argv) as `Authorization: Bearer`, **to the given URL's origin only** (a page naming another origin's definition fetches it without); the token is never stored (the definition's text goes to the server or the store, the token does not), logged or in a `Debug` (`UrlAuth`, `Fetched`, `UrlImport`) - tests `spec_url_tests::a_token_goes_to_its_origin_only_and_is_never_stored`, `http_cmd::url_tests::a_401_is_exit_3_and_the_token_comes_from_stdin_only` | yes |
| `kl http send --edit -` with `auth` (7.7), the HTTP tab's `w` picker | the request's URL (the row above) | that one send | the preset's token or the given bearer as `Authorization: Bearer` (every other `Authorization` dropped); the history row records the preset or `Bearer ********`, never the token; nothing saved | yes |
| HTTP WebSocket (`WS`) | the URL (`ws://` or `wss://`, webpki roots) | Send | frames typed | yes |
| HTTP providers (`[http.providers]`) | Valkey (see Cloud) | `m` / `r` / `Enter` in the providers block | `SCAN` / `GET` | yes |
| Cloud: S3 / DynamoDB / Lambda / CloudWatch Logs | `*.amazonaws.com` (or `S3_ENDPOINT` / `DYNAMODB_ENDPOINT` / `LAMBDA_ENDPOINT` / `LOGS_ENDPOINT`), SigV4 signed | the Cloud tab in front: its first listing, cursor reads (120 ms settle), `w` watch; `kludge cloud check`, `kl cloud ...` | signed reads; writes only with `[cloud] allow_writes` and a confirm | yes / auto while the tab is in front |
| Cloud: Ping SAML login, STS | `CLOUD_LOGIN_URL` and the forms it posts to; `STS_ENDPOINT` else `https://sts.<region>.amazonaws.com/` | the Cloud tab in front with no valid credentials; `kludge cloud check / login` | `CLOUD_USER` / `CLOUD_PASSWORD` to the login form, the SAML assertion to STS | config, then auto |
| Cloud: Vault | `VAULT_ADDRESS` | the Vault view | the AWS IAM login (a signed STS `GetCallerIdentity`), then `X-Vault-Token` on reads; `LIST` and reads only | yes |
| Cloud: Valkey / ElastiCache | the connection's host (RESP over TCP, TLS via rustls + webpki roots) | connect, browsing | `AUTH` (password or an IAM token) | yes |
| Git tab: `gh pr list` | GitHub (gh's own config) | every refresh, at most once a minute, the PRs pane | gh's request | auto while the Git tab refreshes |
| Git tab: push / pull / fetch / `gh` writes | the repo's remotes, GitHub | the user's key | git / gh as usual | yes |
| DAP adapters | `127.0.0.1:<port>` the adapter prints | a debug launch | DAP messages | yes |
| Debug sets, debugpy attach (8.0) | `127.0.0.1:<port>` given with `--app` (or a `[[launch]]` debugpy attach's `connect`): the program's own `debugpy --listen` | `kludge debug --set`, then a retry every 1-5 s while an app is enabled and not attached | DAP messages | yes |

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
| Language servers | `rust-analyzer`, `typescript-language-server --stdio`, `pyright-langserver --stdio`, `gopls`; on macOS through `/usr/sbin/taskpolicy -c utility <resolved path> ...` (8.2: the background QoS class, exec'd in place; `KLUDGE_QOS=off` drops the wrapper) | server env (shared across sessions) | LSP | auto on file open |
| DAP adapters | `lldb-dap`, `codelldb --port 0`, `dlv dap`, `<py> -m debugpy.adapter`, `node ...dapDebugServer.js 0`, or `adapter_command` | child env | DAP | yes (F5) |
| DAP `pre_launch` | `sh -c <pre_launch>` after `${...}` substitution - refused when a variable's value holds a shell character (7.0) | child env | - | yes |
| DAP run without debugger | the launch's program | child env + the launch `env` | `/dev/null` | yes (`r`) |
| Debug a project (8.19) | `<issei> launch <slug> \| --profile <p> [--env e] [--apps ..] (--mode debug \| --debug-apps ..) [--env-policy p] --force --events <file>`, Issei found on the child env's `PATH` (the CLI's: its own), started by its full path in its own process group; `issei list --json` / `profile list --json` for the picker; `issei --version` by the CLI. No secret in argv: names only | child env; 8.19.1: under it, the client's `PATH`, `UV_PROJECT_ENVIRONMENT`, `ISSEI_HOME`, `KLUG_HOME` (only these four, sent in `DebugProjectOpen::client_env`; an unset one is removed; values never logged - its `Debug` names keys) | stdin and stdout `/dev/null`, stderr read as lines into the ISSEI tab | yes (`kludge debug --project`, `<leader> d p`); one SIGTERM on `<leader> d q`, when the tab goes, when the last client's connection ends (not on a switch to another session), at the session's or the server's end (waiting for `down`) and on `kludge debug --project <slug> --stop`; none on `<leader> d l` |
| Rust inside a Python app: the checks (8.21) | `DevToolsSecurity -status`, `id -Gn` (macOS: developer mode and its groups; read only, never `-enable`); `xcode-select -p`, then `xcrun -f lldb-dap` only when that printed a directory (a Mac without the Command Line Tools would otherwise offer them in a window); `ps -o comm= -p <pid>` for the interpreter's path; Linux reads `/proc/sys/kernel/yama/ptrace_scope` and `/proc/self/status` (no process). Each by its full path (`/usr/bin`, `/usr/sbin`, `/bin`), stdin null; none asks anything | server env (CLI env for `--native-check`); `which` lookups read the child env's `PATH` | null | auto before a native attach (an app Issei marks native, or `<leader> d m`) and `kludge debug --native-check` |
| Rust inside a Python app: the debugger (8.21) | `lldb-dap` (or `lldb-vscode`, `codelldb`, the `[native] adapter` path) attached with `{"request": "attach", "pid": <python pid>}` to the app's own interpreter - only after the checks above pass, so no password dialog can appear; or `connect://host:port` to an adapter already listening | child env | DAP | auto for an app Issei marks native (`[native] mode = "auto"`), else `<leader> d m`; detached with `disconnect` (`terminateDebuggee: false`) before debugpy, never killed |
| Rust inside a Python app: the install (8.21) | `<brew> install lldb` (Homebrew found on `PATH` or at its prefixes), never `sudo`; stdin null, its own process group, `HOMEBREW_NO_AUTO_UPDATE=1`, `HOMEBREW_NO_INSTALL_CLEANUP=1`, `NONINTERACTIVE=1`; its output into the debug console; `<leader> d m` cancels (SIGTERM to the group, then SIGKILL). Network: Homebrew's own downloads (about 470 MB) | child env + those three | null | auto once on the first Rust debug with no lldb-dap and `[native] install = "auto"` (the default); `"ask"`: `<leader> d m`; `"off"`: never. A failure or cancel is remembered (KV `editor/native`) and not retried by itself |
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

### D-Bus: the Secret Service (Linux, 8.10.0)

| what | where to | when | what it carries | user asked? |
| --- | --- | --- | --- | --- |
| The store key, read | `org.freedesktop.secrets` on the user's session bus (`keyring` 3, `dbus-secret-service`; gnome-keyring, KeePassXC...) - a search for service `dev.dhishumb.kludge` + the account, then the item's secret | every opener (the CLI, `server start`, which hands the key to the daemon over `--key-fd`); the daemon only when it was not handed one | the 64-hex key back, over the **plain** session (no DH transport encryption: the user's own bus, as Ply and Yoink; any process of the same uid on that bus can ask the service anyway) | auto |
| The store key, written | the same; a new item in the default collection (`login`), label `<account>@dev.dhishumb.kludge:default (keyring v3.6.3)` | a missing store's first open, a plaintext store's migration, `db unlock --no-migrate` (the installer), `db recover`, `db import` - never over an item whose key opens the store | the key, then read back and compared | auto / yes |

Every call runs on a `kludge-keyring` thread, bounded: 5 s for the server
and headless callers (a locked collection is `KEY_NEEDS_PROMPT`: no
unlock prompt is ever waited on there), 120 s for a terminal caller, who
may answer the keyring's unlock prompt. A test binary never reaches the
Secret Service (`a_test_binary_never_reaches_the_secret_service`). No
Secret Service is one line, `kludge: no Secret Service (start
gnome-keyring); the store stays closed`, exit 1: never a key file.

### Clipboard

All copies use `arboard` in the process that owns the session - the
server on the user's own machine (the socket is local). No OSC 52, no
client-side copy. On Linux (8.10.0) the server (and a `--standalone`
process) holds one clipboard handle for its whole life, so on X11 it
keeps serving the last copy - a revealed secret included - until another
program takes the selection or the server stops, as macOS's pasteboard
keeps it until replaced (`clipboard_hold.rs`).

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
| `kludge http export <collection> --out <path>` (8.1; Postman v2.1 or a curl `sh` script; a hurl file with `--format hurl`), the HTTP tab's `X` > Postman | the path given (relative to the CLI's cwd / the session's directory); without `--out`, stdout | `0644` (the tab's `X`: umask): **no secret value in it** - written from the safe copy (`kludge_tab_http::export::safe`): a token preset as `{{P_TOKEN}}`, a literal credential / secret header / query / form / JSON field as a `{{NAME}}` variable, secret vars (the collection's, the profile's it reads, an entry's) with no value, every such name listed in `secrets_omitted`; the profile's vars the file does not read are not written. The CLI writes a temp file beside it, then renames it (`--force`) or hard-links it into place (never over an existing file, even racing); the tab's `X` uses `create_new`. Tests: `kludge-tab-http` `entries_tests::the_export_holds_no_secret_and_imports_back_with_its_entries`, `the_hurl_export_holds_no_secret_and_runs`, kludge-core `http_cmd::entries_tests::export_writes_no_secret_and_never_clobbers` / `export_hurl_writes_no_secret_and_never_clobbers` (every fixture secret searched for in each text) |
| `kludge config bundle export <file>` | the path given | `0600` (it holds secrets) |
| `kludge profile export` | stdout | - (real values) |
| `kl http hurl --run` variables | `$TMPDIR/kludge-hurl-<pid>-<n>/variables` | dir `0700`, file `0600`, removed after |
| `kludge config edit` temp copy | `$TMPDIR/kludge-<doc>-<pid>.toml` | `0600`, never through a planted link (7.0) |
| HTTP script shim | `$TMPDIR/kludge-shim/` | dir `0700` (7.0) |
| Git tab | `.git/COMMIT_EDITMSG`, `.git/KLUDGE_PR_*`, `.git/KLUDGE_SHIP_*`, `.git/kludge-rebase-todo`; reword scripts in `$TMPDIR/kludge-git-*` | umask |
| Test-free fallback trace | `/tmp/kludge-dap.log` when there is no home | (see Data at rest) |

Inside `~/.kludge`, `run/debug/issei-events-<pid>-<n>.jsonl` (8.19, `kludge debug --project`): the directory `0700`, the file `create_new` `0600`; Issei writes the launch's events (the apps' output lines among them) and Kludge tails it, removing it once Issei has exited, and a later launch removes the files of a dead kludge pid.

Inside `~/.kludge`, owner-only since 7.0: `dap.log` and `draft.log`
are created `0600` (and every file and directory is tightened on the server's start, the top level on every other: see Data at rest).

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
- **Retention (7.1, the owner's rule for every product, as Tatami
  1.3.4).** Every line of every log starts with a UTC timestamp and a
  level (`2026-11-05T15:00:00.123456Z  INFO ...`; the DAP trace keeps
  its `[<stamp>] <prefix>` form). The daemon's stdout and stderr go
  through a stamping thread, so any line any crate or inherited child
  writes is dated; a panic leaves a stamped `ERROR panic: <message> at
  <location>` record before the default hook prints. On start and every
  5 minutes, on the server's background ticker, each log - `server.log`,
  `dap.log` (and a configured trace path, and this user's
  `/tmp/kludge-dap.log`), `draft.log` - is trimmed in place (read,
  compute, truncate and write the same inode, all under the `flock`
  every writer takes, so an open append handle keeps appending with no
  gap and no stray file) to the last hour; a record (a stamped line and
  the unstamped lines after it) whose level is `ERROR`, or that holds
  `panicked at `, is kept 24 hours. An `INFO` line that only mentions
  "ERROR" keeps the hour. `*.log.1` / `*.log.old` are deleted (`draft.log`
  no longer rotates). Logs are plain text: ANSI is stripped before a
  log is written (the DAP trace file no longer keeps the program's
  colours; the editor's in-memory console does), and the daemon's
  eyre reports are uncoloured. Code: `kludge-log`, kludge-core
  `server_log.rs`.
- **Redacting `Debug`s** (a log line, an error, a panic): `Creds`,
  `CloudEnv`, `StsCreds`, Vault `Token` / `SecretData`, `ValkeyConn`,
  `kludge_oauth::{PresetConfig, TokenRequest, Token}`, the HTTP tab's
  `CachedToken` / `TokenOutcome` / `Refreshed` (7.0), `EnvEdit`,
  `CurlImport`, and since 7.0: `EnvVar` and `EnvProfile` (keys and
  cookie counts only), `NetworkConfig` (header keys, the proxy's
  password hidden), `OpenAiCompatEmbedConfig` (no `api_key`),
  `AgentConfig` (env keys only), `ClientMsg` / `ServerMsg` / `ClientOp`
  / `NoteDraft` (no document / profile / bundle text, paste, typed key,
  child-env value, note body or screen cells), and since 8.1 the HTTP
  entries' `CurlImported` (protocol 23), `EntryImported` and `Entry`
  (var and header names, the body's length - never a value). Each has a
  test that its `Debug` never shows the value.
- **The chat transcript** (shared by every attached terminal): an ACP
  agent's spawn line names the program only, never its arguments, and
  an agent stderr line that holds a secret shape is replaced by `(agent
  stderr line withheld: looked like a secret)` (7.0).

## Data at rest

- **The store.** `~/.kludge/kludge.db`, with its WAL and `-shm`, is
  SQLCipher 4 (4.19.0 community over SQLite 3.53.4 since 7.3.1, 4.6.1
  before; rusqlite 0.41 `bundled-sqlcipher`).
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
  `dev.dhishumb.kludge`, account `db-key` for `~/.kludge`. On Linux
  (8.10.0) the same service and account in the Secret Service (see "D-Bus"
  above); no Secret Service prints `kludge: no Secret Service (start
  gnome-keyring); the store stays closed`, a locked one
  `KEY_NEEDS_PROMPT` for the server and headless callers.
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
- **A rebuild is a new app to the Keychain (7.1; Ply 3.0.x's finding,
  relayed by Pluck).** A self-signed binary has no team ID, so macOS puts
  the item's partition list on the binary's cdhash: every rebuild, even
  under the same `kludge-codesign` identity, reads with the UI off as
  errSecAuthFailed, and with the UI on asks once ("Always Allow" takes
  the login password). Under `klug update` (klugutils' klug 0.4.0) it
  doesn't: klug asks the login password once per update and, when
  `codesign-lib.sh` signs the staged build (`"${KLUG_GRANT:-:}"`), adds
  its cdhash to the item's partition list. Installed by hand, it asks
  once per build.
  - **UI policy.** The server, and any CLI opener whose stdin and stderr
    are both non-terminals (Pluck runs headless), read the Keychain with
    the UI off (`SecKeychainSetUserInteractionAllowed(false)`) on a
    worker thread, at most 5 s. errSecAuthFailed, errSecInteractionNotAllowed
    or no answer keeps the store closed with `kludge: this build cannot
    read the store key without a prompt (account <account>); run in a
    terminal: kludge db unlock` (exit 1), and never mints a key: the item
    exists, it is only locked to another build. A CLI opener on a
    terminal may prompt.
  - **Handoff.** `kludge`, `kludge server start` and `kludge server
    restart` resolve the key in the foreground and start the daemon with
    `--key-fd N`: a pipe whose read end is the one fd that crosses
    (`CLOEXEC` on the rest, cleared in the child only), holding 64 hex
    digits. The daemon reads it once into a buffer it zeroes, closes the
    fd and proves the key opens the store. Never argv, never env. Without
    `--key-fd` the daemon uses the read above.
  - **Upgrade prompt.** `scripts/install.sh`, after signing and before
    the server restarts, prints `macOS will ask once whether kludge may
    read its store key: enter your login password and choose Always
    Allow` and runs `kludge db unlock` in the foreground (a failure warns;
    the install goes on). So there is one prompt per upgrade, at install
    time. `scripts/upgrade-proof.sh` (two builds with different cdhashes
    over a scratch item) is the proof, run by hand.
- **The safe upgrade (7.1, Pluck's baseline section 2).** With a store,
  `scripts/install.sh` (both modes) runs, and stops with one line naming
  the step and why at any failure:
  1. stage and sign the new binary (a byte copy keeps the cdhash, so the
     Keychain grant carries to the installed copy);
  2. `db unlock --dry-run` - a copy (SQLite's backup API) migrated under a
     throwaway key with every check, no Keychain; the store and the old
     server untouched;
  3. the prompt line, then `db unlock --no-migrate` in the foreground (a
     Deny: "the old server keeps running");
  4. `db backup --tag <version> --keep 2` - `kludge.db.pre-<version>`,
     `0600`, encrypted under the store key, checked;
  5. the running sessions, listed with what the restart loses, and
     `restart now? [y/N]` (Enter is No; no terminal: refused unless
     `--yes`);
  6. a plaintext (6.x) store: stop the old server; 7. `db unlock
     --keep-rollback` in the foreground (the plaintext, checkpointed, kept
     as `kludge.db.rollback-6x`, `0600`, with the `lance.bak-*` dirs);
     8. install; 9. `server start` (the key on `--key-fd`); 10. the
     post-check (`db list` says `store: encrypted`, `server status`
     answers); 11. `db unlock --drop-rollback`. Any failure in 7-10:
     the new server stopped, the encrypted store kept as
     `kludge.db.failed-<version>`, the rollback copy moved back to
     `kludge.db` (byte for byte the plaintext after its checkpoint), the
     old binary restored and its server started, the kept files named;
  6. an encrypted store (a later 7.x): install and `server restart`; on a
     failed post-check the previous binary, and `kludge.db.pre-<version>`
     when the previous binary cannot read the store any more.

  A rollback copy found at a normal start (an install killed halfway) is
  never removed silently: `kludge db list` and the server's log name it
  and `kludge db unlock --drop-rollback`. Proven by a dry harness on
  scratch paths (a scratch HOME, the debug test key, an isolated daemon):
  a plaintext store upgraded and its copy dropped, a later upgrade over
  the running server, and a simulated failed post-check restoring the
  plaintext byte-identical.
- **What a server restart keeps** (from the code; the installer's
  prompt says the same). Kept: files on disk; each project's open-file
  list (`editor/workspaces`, flushed by every session's checkpoint on the
  way out - nothing reopens by itself, opening a file in the project
  brings its buffers back from disk); the HTTP tab's unsaved request
  edits (`http/tabs`, saved by its checkpoint); profiles, notes, history,
  the code index and every other row of the store. Lost: **unsaved
  editor buffers** (the shared document store is memory only; kludge
  cannot count dirty buffers today - `kludge server status --json`'s
  per-session `buffers` counts every open buffer, and a dirty count would
  change the wire type, so the prompt says plainly that unsaved buffers
  are lost); the chat transcript unless `!save`d (an in-flight `!agent`
  run can be `!resume`d); the inline terminal and the programs in it;
  a running `!sh` job's output (the child itself is not killed); split
  layouts; every session, attached or detached.
- **The recovery blob (7.1, Pluck section 2c).** With the user's age
  recipient (`age1...`) in `~/.config/dhishumb/recovery.pub` (or the file
  `$DHISHUMB_RECOVERY_PUB` names), every opener seals the store's 32-byte
  key to it with age (X25519): `<data dir>/db-key.age`, beside
  `db-key.age.recipient` (the recipient's string), both `0600`, written
  as a temp file and renamed. It is resealed whenever the blob is
  missing or the sidecar names another recipient (a rotation), and
  dropped when the store gets a new key (a new store, a migration, an
  import). **Only the holder of the age secret** (`AGE-SECRET-KEY-1...`,
  kept offline, never stored by kludge) can open it: kludge holds only
  the public half, so the blob is no key file a scanner should flag.
  `kludge db recover` reads the secret from the terminal with echo off or
  one stdin line (never argv or env, never printed or logged), proves the
  sealed key opens the store, and writes it into this Mac's Keychain
  under the account rule, replacing an item only when that item's key
  does not open the store. `kludge db export` never includes the blob;
  moving by copying the data dir (`kludge.db` + `db-key.age`) and running
  `db recover` is the other route. An old secret still opens an old copy
  of the blob (a backup). Proof script: `scripts/recovery-proof.sh`.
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
- **Modes (7.1.1).** The server's and standalone's start walks the whole
  of `~/.kludge`, recursively: every directory `0700`, every regular file
  `0600` (an owner execute bit is kept, so `0755` becomes `0700`: the
  debugger's `dap/python` venv still runs). Only entries owned by the
  current uid are changed (a foreign one is skipped with what is under
  it), symlinks are never followed (a link's target outside keeps its
  mode; only `~/.kludge` itself is followed when it is a link), and an
  entry already owner-only is not written. Every other start (a CLI
  opener, the client, `__complete`) tightens the top level only: a `0700`
  directory already shuts what is under it, and the walk costs ~14 ms
  over a 5,000-file tree (`paths::tests::measure_tighten_walk`, release:
  first pass with the chmods 110 ms, then median 14.4 ms, p95 16.3 ms).
  7.0 and 7.1.0 tightened a fixed list, so older entries (`db/`, `dap/`,
  `draft.log`, config backups) stayed `0644` / `0755`. With
  `KLUDGE_DB_PATH`, only that directory and the store's own files
  (`kludge.db`, WAL, `-shm`, `.lock`, backups, `db-key.age` with its
  sidecar) are tightened. There is no process umask, because every child
  (the inline shell, git, `!sh`, builds) would inherit it and write
  `0600` files into the user's repos. kludge's own files get explicit
  modes instead (`install.json`: `0600`, written by `install.sh`).
- **Legacy plaintext leftovers (7.1.1).** Files an older kludge left in
  the data dir are plaintext and may hold an API key. kludge never opens
  or deletes them; it names them, found by name only, one line each in
  `kludge db list` and in the server log at start:
  `legacy: <path> (<what>) is plaintext from an older kludge; remove it
  when you no longer need it`
  (`legacy_store::LEGACY_LEFTOVER_LINE`), where `<what>` is:
  - `a pre-v2 sled store` - a `db/` directory holding `conf`;
  - `an old config backup` - `config.toml.bak.*`;
  - `an old default config` - `config.default.*.toml`;
  - `legacy configs (imported)` - `imported/` (the pre-3.8 config files,
    imported into the store long ago).

  They keep the owner-only modes above; delete them by hand once you no
  longer need them.
- **Tests and `~/.kludge`.** A test never writes the real `~/.kludge`:
  language servers' stderr reaches `dap.log` only through the path the
  binary's `main` installs (`kludge_lsp::set_stderr_log`); a test binary
  installs none and drains it (guard:
  `kludge-lsp` `stderr_log_tests`). The DAP trace likewise: a `debug`
  document with no `trace_path` writes the path `main` installs
  (`kludge_dap::set_default_trace_path`); a test's trace stays in memory
  (guard: `kludge-dap` `default_trace_tests`).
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
| RUSTSEC-2026-0374 | basic-toml 0.1.10 (unmaintained) | 7.1, only inside age's i18n proc macro (i18n-embed-fl -> i18n-config), which parses age's bundled i18n.toml at compile time; not linked into kludge (Pluck ignores it alike) |
| RUSTSEC-2026-0173 | proc-macro-error2 2.0.1 (unmaintained) | 7.1, also only in i18n-embed-fl, a proc macro the compiler runs; not in the binary |

- **RUSTSEC-2026-0459 (7.3.1): a bundled SQLite still affected.** SQLite
  before 3.54.0 can return uninitialized page-cache memory when it opens
  a database with a sibling `-wal` file whose page size differs (CVE
  2026-119375; local, the victim must open the crafted pair). 7.3.1
  moves rusqlite 0.37 -> 0.41.1 and libsqlite3-sys 0.35 -> 0.39.1, which
  the advisory marks patched, so `cargo audit` no longer flags it and no
  ignore is needed. But libsqlite3-sys 0.39.1's `bundled-sqlcipher` pins
  `sqlcipher-src =419.0.6` (SQLCipher 4.19.0 over **SQLite 3.53.4**), and
  the advisory's own text says that build is still affected; the fix
  arrives with a libsqlite3-sys that takes `sqlcipher-src` 420
  (SQLCipher 4.20.0 over SQLite 3.54.1, already published). Residual
  exposure:
  - The store and its `-wal` / `-shm` live in `~/.kludge` (`0700`, every
    entry owner-only, `paths::tighten_data_dir`), or in the directory of
    `$KLUDGE_DB_PATH` (tightened the same way, `paths::tighten`);
    `kludge.db` is created `0600` (`sqlite_store::restrict_file`) and
    SQLite gives its `-wal` / `-shm` the database file's mode. A crafted
    `-wal` there needs write access to the owner's data dir, which
    already means the owner's account.
  - Every other database kludge opens is one it writes itself in that
    directory (`kludge.db.pre-<tag>`, `.before-import-*`,
    `.rollback-6x`, the dry run's copy in a private temp dir), except
    the files at a path the user names: `kludge db import <file>`
    attaches the export wherever it is, and `kludge db export <file>`
    reopens its temp file beside `<file>` to check it. SQLite reads a
    `-wal` it finds beside a database whatever the header's journal
    mode, so a `<file>-wal` planted there would be read too; the pair
    must still open under the passphrase the user types. Import
    exports you made yourself, from a directory only you write.
  - SQLCipher encrypts WAL frames under the store key; the uninitialized
    bytes would surface in query results of the process that opened the
    pair, not on the wire.
- **Added in 7.1.** `age` 0.11.5 (no default features; the version Pluck
  uses) for the recovery blob, with its RustCrypto dependencies
  (x25519-dalek, chacha20poly1305, hkdf, scrypt) and i18n-embed / fluent
  for its messages: 59 new packages in Cargo.lock. The newest, `age`
  0.12.1, was tried first and fails the audit gate: its post-quantum
  recipient type pulls p256 0.13 -> crypto-bigint 0.5.5 (RUSTSEC-2026-0387,
  timing variability, fixed only in 0.7.6, which p256 0.13 cannot take),
  and it adds 17 more packages. The age file format is the same. Its
  i18n proc macro brings proc-macro-error2, whose future-incompat note
  Cargo would print after every build that compiles it;
  `.cargo/config.toml` sets `[future-incompat-report] frequency =
  "never"` so the zero-warning gate counts kludge's warnings only
  (`cargo report future-incompatibilities` still shows it).
- **Pinned crates.**
  - `ort-sys` stays at 2.0.0-rc.9: rc.15's build script needs a TLS
    feature for its binary download.
  - ratatui is held at 0.30.0, as above.
- **Bundled C code.** Each item is checked against its upstream
  advisories; one is known:
  - the SQLite / SQLCipher amalgamation (see "Data at rest"): SQLite
    3.53.4 is affected by RUSTSEC-2026-0459, above;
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
  Search text need not be in argv (7.1): `kludge notes search -`, `kludge
  kg search | symbol | show -`, `kl http history -` and `kludge ask -`
  read it from stdin (a terminal stdin is refused with `kludge: - reads
  the query from stdin, which is a terminal`), since a query can be the
  secret being looked for and argv is visible through `ps`.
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
