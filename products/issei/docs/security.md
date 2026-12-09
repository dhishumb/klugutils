# Security: what issei keeps, and every way data leaves it

The standard this follows is shared by the dhishumb tools (Pluck, Kludge,
Ply, Tatami, Issei, Ermine): a work machine's scanners find nothing to
flag, and nothing leaves a tool that the user did not mean to send.
Checked for 2.0.0 (2026-11-05); the rebuild rule added in 2.0.2.

## The store at rest

| What | Where | How it is kept |
|---|---|---|
| The store (projects, apps, env values for local/dev/qa/prod, onboarding answers, the env values read from each project's gitops folder, the keys taken from its `.env` that gitops lacks (values of `local` and `dit` since 4.0.0, env `*` for a project with neither; flagged secret only when the name says so or the value is a URL with a password since 4.2.0, before that every one), the owner's secret / plain marks per key (`project_key_marks`, schema v15: keys only, no values) and the values typed into the env tab or `issei env set` for any of its environments, the master env list, the copied run / debug configs, run profiles, the launch journal, stories and agent transcripts, settings incl. the Jira token and the token endpoint's client secret, cached bearer tokens) | `~/.klugutils/data/issei/issei.db` (before the move `~/.config/issei/issei.db` or `$XDG_CONFIG_HOME/issei`, never read once issei runs from the new folder); `$ISSEI_HOME` overrides it | **SQLCipher 4** (4.20.0 on SQLite 3.54.1 since 3.1.0 for RUSTSEC-2026-0502, 4.19.0 on 3.53.4 from 2.1.0, before it 4.14.0 on 3.51.3; the amalgamation bundled by `libsqlite3-sys`, CommonCrypto on macOS, no OpenSSL). Raw 32-byte key (`PRAGMA key = "x'…'"`, no KDF), `cipher_memory_security = ON`, WAL on (frames are encrypted). File `0600`, directory `0700`, both tightened on every open. |
| The key | macOS login keychain, generic password, service `dev.dhishumb.issei`, account `db-key` | Made once from `/dev/urandom`, read back before use. The login keychain never syncs to iCloud. The item's ACL trusts the binary that made it; every build is signed with the stable self-signed identity **`issei-codesign`** (`scripts/codesign-lib.sh`, made by `install.sh`; its private key is usable by `/usr/bin/codesign` only), but with no team ID the Keychain still goes by the binary's cdhash (found by Ply), so **every rebuild gets one dialog** when installed by hand ("Always Allow"); `klug update` (klugutils' klug 0.4.0) grants it instead, with the login password typed once per update (`codesign-lib.sh` calls `"${KLUG_GRANT:-:}"` after signing). `install.sh` takes it by opening the store once in the foreground; `issei store unlock` does the same by hand. A `--json` call (a program's) reads with interaction off (`SecKeychainSetUserInteractionAllowed`) and a refused read fails at once with the line that names `store unlock` (`db::key::Refused`), never a dialog nobody answers. Proved on 2026-11-05 with two builds against a scratch account: the second was refused in one second with that line while the first still read. Without a reachable Keychain issei refuses to open the store; there is no plaintext fallback and no key file. The account is `db-key` only for the real folder, old (`~/.config/issei`) or new (`~/.klugutils/data/issei`), under the passwd database's home (never `$HOME` or `$XDG_CONFIG_HOME`), and only while neither `ISSEI_HOME` nor `KLUG_HOME` is set (klug-paths' `key_account`, since 3.3.0). Any other data directory (`ISSEI_HOME`, `KLUG_HOME`, a store under `$XDG_CONFIG_HOME`, tests) uses account `db-key-<12 hex of sha256(canonical dir)>`, so nothing run against a scratch store can touch the real key. Tests use `ISSEI_TEST_KEY`, honoured by debug builds for scratch directories only. |
| The key on Linux (3.4.0) | the Secret Service on the session bus (gnome-keyring, unlocked at login through PAM), item attributes `service` = `dev.dhishumb.issei`, `username` = the account above (keyring 3's names) | The same names and account rule as the Keychain; the secret is the key as 64 hex digits (32 raw bytes also read). Made once from `/dev/urandom`, kept and read back before use, through `keyring` 3 (`sync-secret-service`, as Ply and Yoink). No code signing and no per-binary access list: any process of the user's session may read the collection while it is unlocked, as with any Secret Service item. A program's `--json` call waits at most 5 s (`db::key::BACKGROUND_TIMEOUT`) and then fails with the line naming `store unlock`; a locked keyring is its own line. **With no Secret Service the store stays closed** ("no Secret Service (start gnome-keyring); the store stays closed") and no key is made: no key file, no plaintext fallback (Kludge's rule). `db-key.age` (below) works unchanged. |
| The recovery copy of the key | `<data dir>/db-key.age` + `db-key.age.recipient`, `0600` | The key sealed (age, X25519) to the recipient in `$DHISHUMB_RECOVERY_PUB`, else `~/.klugutils/recovery.pub`, whose secret half the user keeps offline (made by `pluck recovery create`). Sealed on every store open when missing or stale, and by `issei store seal`. `issei store recover` reads the secret from the terminal (echo off) or one stdin line and puts the key into this Mac's Keychain. Useless without the secret half. |
| An export for another Mac | the file `issei store export <file>` names, `0600` | SQLCipher passphrase mode (PBKDF2-HMAC-SHA512, SQLCipher's default), passphrase of 12+ characters from the terminal (asked twice) or one stdin line, never argv or env. The raw key is not in it. `store import` checks it (`integrity_check`, row counts) and re-encrypts under this Mac's own key; `--replace` keeps the store that was here aside, still encrypted. |
| The pre-2.0 plaintext store | gone | The first open of 2.0 copies it into a SQLCipher file (`sqlcipher_export`), checks integrity and row counts, re-reads the key from the Keychain and opens the copy with it, keeps the copy as `issei.db.pre-<version>`, swaps the files and keeps the plaintext as `issei.db.rollback-1x` (0600, its WAL with it) until `issei doctor --apply` (the installer's post-check) or `issei doctor` at a terminal has seen the new issei open the encrypted store and deletes it with one log line (`doctor --json` is a status query and deletes nothing); the installer puts it back in place (with the previous binary; the encrypted store set aside as `issei.db.failed-<version>`) when that check fails. A copy left by an interrupted install is named by `store check` and `doctor`, never deleted silently. Never under another issei (`db::upgrade::holders`: the TUI's lock, a run whose issei is alive), which would keep writing its journal into the old file: the open fails with the `in use by` line and the plaintext stays. A crash before the swap leaves the plaintext in place for the next start. Logged as counts. `issei store check` is the dry run: the same export to a scratch copy, deleted again. |
| The store before a release first changed it | `<data dir>/issei.db.pre-<version>`, `0600` | Kept by the first open of a release that encrypts the store or bumps its schema, encrypted under the same key (`sqlcipher_export`, integrity and counts checked); the newest two stay. The installer prints that it will be kept before it swaps anything, and puts the previous binary back if that open fails. |
| Logs | `<data dir>/logs/issei.log`, `0600`, plain text (no colour) | WARN and above by default (`ISSEI_LOG`). Counts, ids, kinds and paths; never a value, a token or a command line. **Retention**: one hour of records (a stamped line with the unstamped lines after it), a day of `ERROR` records and records holding a panic (a panic hook writes a stamped `ERROR … panic: …` record, since Rust's own line has no stamp), trimmed from the front in place on every start and every five minutes while the TUI runs (`logs::sweep`); any other file in `logs/` is deleted after a day. App output is never written to disk unless the user saves it (`w` on the Run tab, next row); otherwise it lives in the Run tab's in-memory ring, or a headless launch's stdout. The TUI's Logs view is the same stream. |
| Saved app logs | `<data dir>/logs/saved/<slug>-<app>-<stamp>.log`, `0600` in a `0700` dir | Written only by `w` on the Run tab: the shown log (the selected app's or the merged one, filter applied), as the app printed it, so whatever secrets the app prints. Not swept (`logs::sweep` deletes files directly under `logs/` only); the user deletes them. |
| Editor round trips | `<data dir>/tmp/*.env`, `0600` in a `0700` dir | Written for `E` / `A` in the env grid and read back; the file holds the chosen env's values (`A`: all four envs in one `<slug>.<app>.all.env`) while the editor is open. A gitops project's `E` (4.1.0) writes one store env as `<slug>.<app>.<env>.store.env`, made fresh (`0600` whatever was there) and removed when the editor returns on every path (saved, editor failed or exited non-zero, file refused): its non-secret values in plain text, a filled secret as `********` while the grid masks secrets, the secrets' values in plain text after `*` or with *mask secrets* off. The editor gets the path only (`{root}` in the *editor args* setting is the project root as an argument; nothing is written there). A story's text and its plan file are edited inside the TUI (3.0), never through a temp file. |
| Generated launch configs | `<data dir>/launch/`, `0700` | lldb attach entries. |
| Process-wide | | `umask 077` is set on the first line of `main`, so anything issei creates without an explicit mode is the user's alone. |

## What leaves the process

Nothing is sent anywhere unless a setting names the destination or the
user starts the action. No telemetry, crash upload or update check.

| What | Where to | When | What it carries | Asked for by |
|---|---|---|---|---|
| **Apps launched** | processes in the app's directory, own process group | `launch`, the Run tab | argv from the app's stored run/test/debug command with placeholders expanded; env = issei's own environment plus the chosen env's values (store values, placeholders expanded), PATH (`node_modules/.bin` in front for node apps, or the *launch PATH* setting); stdin `/dev/null`; stdout/stderr read by issei | the user |
| **`.env` written into the app's directory** | `<app dir>/.env` (the app's `env_target`), `0600` | at launch; the original moved to `.env.issei.bak` (keeps its own mode) and put back on exit, crash (`issei restore`) or when the launcher dies | the chosen env's non-blank values, and under a merge env policy the app's own file's lines too | the user; journaled in the store |
| App output | issei's Run tab (the running screen in the project-first layout), the stdout of a headless `launch` (`output` events), and the file `launch --events <path>` names (the same JSON lines; created or truncated `0600`, set so before a line is written when it was there) | while an app runs | whatever the app prints. The `output` events carry it as printed (an app that prints its env prints secrets: that is the app's choice). Since 4.2.0 the TUI masks the app's own secret values (its env's secret keys: flagged in the store, or named like one by the wider 4.2.0 name rule, or holding a URL with a password; values of 4 characters or more) in what it keeps and shows of that output (the log, `y` / `w`, the failure box), and a `fail` event's `tail` (the app's last 20 lines) is masked the same way | the user |
| **`.vscode/launch.json`** | each repo in the plan with a debugged app | `w` on the Run tab (debug mode), and every launch with an app in debug mode (`--mode debug`, `--debug-apps`) | attach entries: ports, pids, program paths; env values only when *rust launch fallback* is on | the user |
| Plan file | `<story's first repo>/.issei/<KEY>.md`, kept out of git via the `info/exclude` of the repo the root is in (found by walking up for `.git`; a linked worktree's common dir); a root in no git repo needs nothing | the pick-up flow once the planning questions are answered, `w` on the Story tab, Esc after `e` in the Agent tab's plan pane | the story text, notes and planning answers, the brief (and kludge's related code excerpts when kludge has an index), whatever the user typed into it | the user |
| **`git`** | the repos the user named (and their remotes, as git is configured) | a git URL typed in the pick-up's chat or `p`'s clone prompt (clone), pre-flight (`git ls-files`). Since 3.0 issei never fetches, checks out or makes a branch (`story prep` is gone): branches are made in kludge's Git tab (`b`) | a clone URL the user typed | the user |
| **Jira** | `work: jira url` (TLS, rustls with the OS trust store) | `story add <KEY>`, `story find`, `r` on the Story tab, the stories list's *your Jira* (on the first show of a stories tab and on `f`, only with *jira url* + *jira token*: the same `@me` search), `token test [KEY]` | GET `/rest/api/2/issue/<KEY>` (`token test` without a key: `/rest/api/2/myself`, the credentials' own user); `story find`: `/serverInfo`, `/user/search` (the `@userid` typed), `/search` or Cloud's `/search/jql` (JQL naming the assignee), nothing stored; basic auth (email + API token) or a bearer PAT from the settings | the user |
| **Story API** | `work: story api url` | the same, when set instead of Jira | the story key in the configured body; a bearer token from the token endpoint | the user |
| **`gh` (GitHub's CLI)** | the GitHub host of the gitops repo the user named (github.com or a GitHub Enterprise host), through the user's own `gh` and its login | onboarding with a gitops repo URL (`issei onboard --gitops <URL>`, the TUI's gitops step), `issei refresh` / `r` on a project onboarded that way; only when no clone of that repo is found on disk | `gh api --hostname <host>`: `repos/<org>/<repo>` (the default branch), `…/git/trees/<ref>?recursive=1` (the paths), `…/contents/<path>?ref=<ref>` (the values files only; folder listings when the tree is truncated). stdin closed, `GH_PROMPT_DISABLED=1`, 30 s per call; issei never sees or passes a token (credentials typed into a URL are dropped before anything runs). Nothing is cloned or written to disk: the values are parsed in memory and stored like a folder's. The log has the call's kind, exit code and time, never a path or a repo. Under cargo `ISSEI_GH_COMMAND` names a command that is not there | the user |
| Onboarding output | stdout of `onboard`, `refresh`, `master`, `dbenv` (text or `--json`); the TUI's notice line and log | when asked | keys, counts, paths, GitHub URLs and the gitops (non-secret) values; a secret's value is never printed (`master` / `dbenv` show the mask, reports name the keys only). Reads (nothing leaves): the project's env file (the one chosen at onboarding: `.env`, `.env.local`, …) and its gitops folder's values files (or the repo's, through `gh`, above) | the user |
| Attach configurations (4.2.0) | stdout of `issei debug attach-config` and of `issei launch --mode debug` (text, under the debugger line), the running screen's log, `C`'s clipboard (above) | while a debug run is up | for each listening debugger: host `127.0.0.1`, port, pid, the app's folder, and the name of the project's own attach config on that port (its `launch.json` read, never written); never an env value | the user |
| **The bearer token on stdout** | the pipe `issei token --print` writes to | only when asked with `--print`, and only when stdout is not a terminal (exit 2 otherwise); every other `token` / `settings` output shows state or a mask, never a token or a secret | the story API's bearer token, bare, one line | the user (a script of theirs) |
| **OAuth token endpoint** | `token: url` | before a story API call, when the cached token expired; `issei token` (`--refresh` always), `token test` | client credentials (id + secret from the settings) in the form body; the token comes back and is cached in the store | the user (indirectly) |
| **Local model servers** | `http://127.0.0.1:11435` (aalpaca), `http://127.0.0.1:11434` (Ollama), whatever `work: agent` names; kludge's embedder endpoint from kludge's config | `doctor`, the agent on a story (`auto` / `local`), the brief's related-code search | `/api/tags` probes; `/api/chat` with the brief (story text, notes, repo paths) and the tool results the model asked for (file contents, directory listings, command output from the story's repos); `/api/embeddings` with the brief's text | the user |
| **Local model servers: repo suggestion** | the first of *work: local servers* that answers (`/api/tags`, then `/api/chat`, no tools, not streamed, 90 s bound); never an ACP agent | the pick-up of a story with no repos yet (`s`, a story just fetched or written), with stored projects (`work::suggest`) | the story's key, summary and description (cut at 8000 chars), and per stored project its slug, name, root directory *name* and its apps' ids and kinds; no paths, notes, env values or settings. The answer is read as a JSON array of slugs; only stored slugs are kept and offered in the chat for the user to accept (Enter) or replace | the user, by picking the story up |
| **ACP agent** | the command in `work: agent command` (`copilot --acp` by default), a child on stdio | the agent on a story | the brief as the first message, then the user's chat; file reads/writes and permission requests answered by issei; the env pairs of the *agent env* setting | the user; what the agent itself sends to its own service is the agent's concern |
| The local agent's shell tool | `sh -c <command>` in the story's repo | when the model calls `run` | the model's command; cwd confined to the story's repos, 120 s timeout, output capped | the user, by starting the agent |
| **Editor** | the *editor command* setting | the env grid's editor keys (env values), `o` and *open editor on debug* (the project's folder, run in it; 4.2.0: once per project when its debuggers listen), `w` (launch.json) | the path of a `0600` temp file, the project folder or the file in the repo | the user |
| `ps` | local | `restore`, the TUI's start-up prompt | pid lookups (`lstart`, `command`) | internal |
| **kludge's CLI** | the `kludge` binary on `PATH` (*work: kludge command*), a child on stdio, bounded at 10 s | `doctor`, the pick-up (which roots are indexed), the brief (related code), `issei kludge` / the one-time agents import | `kg roots --json`; `kg search - --repo <root> --k n --json` with the story's query on stdin (never argv); `config export config`, of which only the agent fields are parsed (the text may hold an API key or agent env values: never stored or logged) | the user |
| **kludge's Git tab** | `kludge --tab g` in the foreground on the terminal (issei's TUI suspended until the client exits or detaches) | `b` on the Story tab, on the repo the user picks | nothing but the argv `--tab g` and the cwd (the repo's root); kludge's own session takes it from there | the user |
| kludge's store | `~/.kludge/kludge.db` | only a plaintext file of a kludge older than 7, read in place when no `kludge` is on `PATH`; an encrypted one is never opened (issei never holds kludge's key) and is said so | reads only | the user |
| **Clipboard** | macOS: `pbcopy` found on `PATH`, a child with the text on stdin. Linux (3.4.0): the X11 CLIPBOARD selection through arboard, served by one handle kept for issei's life (any X client may read it while issei runs) | `y` on the Run tab; `C` on the running screen (4.2.0) | the shown app log (filter applied), as the app printed it; `C`: the VS Code attach configuration of each listening debugger (host, port, pid, the app's folder; no env value) | the user |
| Notifications, AppleScript, Accessibility, sockets | none | | | |

### Not in argv

A secret never goes on a command line issei builds: env values go to
apps through their environment and the `.env` file, tokens go in HTTP
headers or form bodies, passphrases and the recovery secret are read
from the terminal or stdin (`env set` likewise takes the value on stdin
and refuses a terminal). A leading `KEY=value` token in an app's *own*
run command is the user's text and is passed as the environment, not
argv.

## Dependencies

- `cargo audit` (RustSec) on 2026-11-05: **before** 1 vulnerability
  (RUSTSEC-2026-0382, `rustls-webpki` 0.103.15, distrusted
  intermediates accepted) and no warnings; **after** `cargo update`
  (0.103.16) **0 vulnerabilities, 0 warnings** in what was there. The
  `age` crate added for the recovery key brings two advisories that are
  kept, with the reason in `.cargo/audit.toml`:
  - RUSTSEC-2026-0387, `crypto-bigint` 0.5.5 (timing variability),
    reached only through `p256` ← `hpke` ← `age` (age's HPKE / plugin
    recipients). issei seals and opens its key with X25519 only; no
    P-256 code runs. Dropped when age moves to crypto-bigint 0.7.
  - RUSTSEC-2026-0374, `basic-toml` unmaintained, reached only through
    `i18n-config`, a compile-time dependency of age's `i18n-embed`
    proc-macros. No runtime code.

  `scripts/audit.sh` runs `cargo audit --deny warnings` with that file
  and `scripts/check.sh` runs it, so it gates every push.
- 2026-11-09 (2.1.0): RUSTSEC-2026-0459 (CVE-2026-119375) against
  `libsqlite3-sys` ≤ 0.38: SQLite before 3.54.0 can return
  uninitialized page-cache memory when a database is opened together
  with a `-wal` file whose page size differs from the database's; a
  local attacker who can write both files to a victim's disk can read
  stale bytes of the victim's process. Fixed by moving to rusqlite 0.41
  / `libsqlite3-sys` 0.39.1, which the advisory marks patched. **Read
  the small print:** the `bundled-sqlcipher` build issei uses bundles
  SQLCipher 4.19.0 on SQLite **3.53.4**, which the advisory's own text
  says is still affected; only the plain `bundled` SQLite is 3.54.1.
  issei's exposure is what it opens: its own `issei.db` and `-wal` (0600
  in a 0700 directory, written by issei alone), the scratch copies it
  makes itself, and, for kludge < 7 only, the user's own plaintext
  `kludge.db` read-only. Someone who can write those files already has
  the user's account. Kept in view: the SQLCipher bump to SQLite ≥ 3.54
  will be taken when `sqlcipher-src` ships it.
- Bundled C: SQLCipher **4.19.0** (SQLite **3.53.4**) from
  `libsqlite3-sys` 0.39.1 (`sqlcipher-src` 419.0.6); `vendor/sqlite-vec`
  **0.1.10-alpha.4** (kludge's vendored copy; flat KNN only, DiskANN and
  rescore compiled out), built against the same `sqlite3ext.h` API.
- `age` 0.12 (X25519 only, no plugins, no ssh), `keyring-core` 1 +
  `apple-native-keyring-store` 1 (the legacy login keychain, as pluck).

## Git history

Scanned the whole history (`git log -p --all`, 48 commits) for key and
token shapes (`api_key|secret|token|password=…`, AWS, PEM, `sk-`,
`ghp_`, `xox…`): nothing but test fixtures and the word `token` in code.
No `.env`, database or key file has ever been tracked; `target/`,
`debug/` and `dist/` are ignored, and the fixtures' `.env.example`
files hold placeholders only.
