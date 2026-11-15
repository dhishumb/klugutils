# Pluck: Kludge source (HTTP, Notes, Code search, Cloud, DB) with nested menus

## Goal

A sixth launcher entry (asked for by the user 2026-10-29): Kludge's
command-line quick access as menus and submenus. The user's words:
"kl http ls gives a list of all http commands; there are shortcuts for
cloud, notes, db, vector search. wanted those created in pluck as menu
submenu." (An earlier reading, Kludge's keybinding cheatsheet, was
wrong and is dropped.) Later the same day: "if you run kl kg --help a
list will come", "submenus have their own help. just use judgement. i
dont mean to replace commandline but sometimes it is useful to have a
menu driven thing". So each Kludge group's menu mirrors the verbs its
`--help` lists (read-only ones acting in the panel, anything
interactive or long-running in a terminal), and each group has a
`Help` row. Then: "cloud login and oauth can be their own items right",
"you generate them and store them before and then rest is fast": a
Login item for Cloud and a Tokens item for HTTP, which fetch and store
credentials up front so the other items are quick (decision 8c). Nested levels in the launcher are new and
generic (the launcher plan reserved them, decision 11). Version becomes
3.7.0.

## Facts (measured 2026-10-29, Kludge 5.16.2, `~/.local/bin/kludge`, `kl` → `kludge`)

Every quick-access verb is read-only, takes `--json`, writes data to
stdout and messages to stderr, exits 0 ok / 1 failed / 2 usage.

- `kludge http ls --json` (53 ms): `[{method, path, url}]`, `path` =
  `collection/folder/…/name` (collection names contain spaces and
  parentheses; split on `/`). `http show <path> [--json]`: the request
  as it would go on the wire, secrets masked. `http send <path> [-i]`:
  sends it (status to stderr, body to stdout); some requests hit real
  AWS ("costs money" is in a collection name). `http curl <path>`: a
  curl command. `http token <path>`: the bearer token.
- `kludge notes ls -n 0 --json` (45 ms): `[{id, title, category,
  tags, pinned, created_at, updated_at, updated}]`, newest first;
  categories are paths `a/b/c`, often empty. `notes show <id> [--raw]`,
  `notes search <q> [--related] --json` (`--related` = vector search).
- `kludge kg search <query> [--k n] --json`: hybrid (vector + text +
  symbol) code search: score, `repo/path:start-end`, kind, qualname.
  Embeds in-process (the first call loads the bundled model; time it).
  `kg show <repo:path#symbol>`: the symbol's source.
- `kludge cloud s3 ls [bucket[/prefix]] --json`, `cloud ddb ls
  --json`, `cloud ddb scan <table> -n 50 --json`, `cloud valkey keys
  [pattern] --json`, `cloud valkey get <key> --json`, `cloud vault ls
  [path] --json`: all read-only. On this machine they fail in ~40 ms with
  `profile local has no AWS credentials: …` (exit 1).
- `kludge db list` (74 ms): a text table `TABLE ROWS SIZE` (no `--json`;
  check), then the full-text indexes and the file size. The other `db`
  verbs are destructive and are not exposed.

## Design

### Shape

```
root            Kludge               Kludge › HTTP                 Kludge › HTTP › cfaas-local › …
▸ Clipboard     ▸ HTTP        41     ▸ cfaas-aws (REAL AWS…)  12    ▸ POST start addition   https://…
  …               Notes       57       cfaas-local            22      GET  get result         https://…
▸ Kludge          Code index (kg)      curl                    7    Enter details  Ctrl+Enter send in terminal
                  Cloud                                               Ctrl+c copy curl  Left back  Esc
                  DB
```

### Decisions

1. **Nested levels are generic.** A source can be a tree whose
   children may load lazily and asynchronously. `View::In` gains a path
   stack. `Enter` or `Right` on a group descends; `Left` (empty query)
   or `Esc` goes up one level; up from the source's top goes to the root
   when opened from the root, else hides. Each level remembers its
   selection and scroll. A level whose children are loading shows a dim
   `loading…` row; a level whose load failed shows the error's first
   line as a dim row (and the full text in the detail view on `Enter`).
   Children are cached per open of the source, and reloaded with
   `Ctrl+r`. Flat sources are depth-one trees and behave exactly as
   before. The search hint is the breadcrumb, `Search Kludge › HTTP ›
   cfaas-local`, truncated from the left with `…`. Group rows show a dim
   count when known.

2. **Search inside a level filters what is loaded below it.** Typing
   lists matching leaves from the current level's loaded subtree (each
   hit's hint ends with its path in dim). Levels whose rows come from a
   query (Code search, note text search) use the typed text as the
   query instead (decision 6). Root search includes Kludge's HTTP
   requests and note titles (loaded on first root open, cached for 60
   s), up to 20 hits, prefixed `Kludge`.

3. **Detail view.** `Enter` on a leaf that has no stronger action opens a
   detail level: multi-line, scrollable text (`Up`/`Down`, `PgUp`/
   `PgDn`) in the rows area, title in the header, `Ctrl+c` copies the
   whole text, `Left` or `Esc` returns. Long CLI output is capped at
   1 MiB with a dim `… truncated` line.

4. **Running Kludge.** Find `kludge` like Tatami (PATH,
   `~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin`); the entry is
   in the root only when found. Every call runs off the UI thread with
   a timeout (5 s for listings and shows, 30 s for code search's first
   call, then 10 s), never through a shell, with `--json` where it
   exists. Output is never logged (it can hold secrets); log the verb,
   exit code and time.

5. **HTTP.** Children of `HTTP`: the tree from `http ls --json`,
   collection → folders → requests. Request row: `METHOD name`, hint the
   url. `Enter`: detail view of `http show <path>` (resolved, secrets
   masked). `Ctrl+Enter`: send it in a terminal (`kludge http send
   <path> -i`) through `terminal::open` with the window held open after
   the command finishes (see decision 9), so the response can be read;
   never sent from `Enter`, because some requests cost money. `Ctrl+c`
   copies `http curl <path>`; `Ctrl+t` copies `http token <path>`
   (footer `token copied`; the token is not shown or logged).

6. **Notes.** Children of `Notes`: a `Search text…` row and a `Related
   (vector)…` row, then the category tree from `notes ls -n 0 --json`
   (category path `a/b/c` → groups; notes without one at this level),
   pinned first then newest. Note row: title, hint category and
   `updated`. `Enter`: detail view of `notes show <id> --raw`.
   `Ctrl+c` on a note copies its raw text. `Search text…` and `Related
   (vector)…` open query levels: typing runs `notes search <q> --json`
   (`--related` for the second), debounced 300 ms, results as note rows.

7. **Code index (kg), mirroring `kl kg --help`.** Children, in the
   help's order: `Search` (the vector/hybrid search), `Symbol`, `Show`,
   `Why`, `Neighbourhood`, `Links`, `Hub`, `Deps`, `Roots`, `Index`,
   then `Help`.
   - `Search`, `Symbol`, `Show`, `Why`, `Neighbourhood`, `Links` are
     query levels: typing runs the verb with the typed text (`kg search
     <q> --k 20 --json`, `kg symbol <q> --json`, …), debounced 400 ms,
     an older call killed when a newer one starts. Until something is
     typed one dim row names what to type (`type to search the code
     index`, `type a symbol name`, `type repo:path#symbol`). Search and
     symbol hits are rows (qualname; hint `kind  repo/path:start-end`,
     plus score for search); `Enter` on a hit shows `kg show
     <repo:path#symbol>` in the detail view; `Ctrl+Enter` opens the file
     at the line in Kludge's editor in a terminal (`kludge <abs
     path>:<line>`; the repo root from `kg roots --json`); `Ctrl+c` copies
     `path:line`. `Show`, `Why`, `Neighbourhood`, `Links` put the verb's
     output straight into a detail view (`Enter` runs it for the typed
     text).
   - `Hub`, `Deps`, `Roots` are lists: `hub --all --json` repos (Enter:
     that repo's hub in the detail view), `deps --json` edges, `roots
     --json` roots (Enter: `hub <root>`).
   - `Index`: rows `Index all roots` and one per root; `Ctrl+Enter` runs
     `kg index <root>` / `--all` in a held terminal (it is long and
     writes the index, so never from `Enter`, which shows what it will
     do).
   - The first `search` / `neighbourhood` call loads the embedding model
     in-process; time it and allow 30 s, later calls 10 s.

8. **Cloud and DB.** `Cloud` has `S3`, `DynamoDB`, `Valkey`, `Vault`
   groups, all lazy and read-only. S3: buckets → prefixes/keys (one
   level per `/`, `s3 ls bucket/prefix`), key row hint size and
   modified, `Enter` on a key shows `s3 get` as text in the detail view
   (refuse with a dim line when not UTF-8 or over 1 MiB). DynamoDB:
   tables → `ddb scan <table> -n 50` items, each a row (the key fields
   as text), `Enter` the item's JSON pretty-printed. Valkey: `valkey keys
   --json` → `Enter` shows `valkey get`. Vault: paths from `vault ls`,
   folders descend, a leaf shows only its path (Vault values are never
   read, as Kludge itself refuses). When credentials are missing, each
   group's error row shows Kludge's message. `DB`: `db list` rows as
   leaves (table, hint rows and size); `Enter` shows the full `db list`
   output. No destructive DB verb is exposed.

8b. **Every group has a `Help` row**, last: its detail view is that
    group's `kludge <group> --help` (`http`, `notes`, `kg`, `cloud`,
    `db`), so the menu and the CLI stay one step apart. The top Kludge
    level also has `Help` (`kludge --help`) and `Open Kludge` (runs `kl`
    in a terminal, `Ctrl+Enter` or `Enter`).

8c. **Profile, Login and Tokens.**
    - **Profile.** The top Kludge level starts with `Profile: <name>`
      (`kludge profile list`: local, dev, qa, prod, sandbox here; the
      `([profiles] active)` one is the default). `Enter` lists the
      profiles; picking one is saved as config `kludge_profile` (empty =
      Kludge's active profile) and passed as `--profile` to every HTTP
      and Cloud verb. The breadcrumb shows it: `Search Kludge (dev) ›
      Cloud`. Cached children are dropped when the profile changes.
    - **Cloud › Login** (first row of Cloud). `Enter` runs `kludge cloud
      check --profile p` in a held terminal: it resolves the profile's
      credentials, runs the profile's login command when needed (it may
      prompt or open a browser, hence the terminal) and stores the
      temporary credentials in Kludge, then probes each service. Its
      hint shows the stored state when known (`stored, 54m left`, parsed
      from the last check's output, or `not logged in`). After the
      terminal closes, the Cloud levels reload. `Cloud › Logout` runs
      `kludge cloud logout --profile p` (stays in the panel, footer
      reports). With stored credentials the S3/DynamoDB/Valkey/Vault
      listings need no login and are fast.
    - **HTTP › Tokens** (first row of HTTP). Lists the requests whose
      auth produces a bearer token (OAuth 2.0, a token preset, Bearer;
      the builder finds how to tell from `http show --json` or Kludge's
      collection data, read-only), with the hint from `http token <path>
      --json`: expiry and source (`cache`, `fetched`, `request`), never
      the token itself. `Enter` fetches and stores it (`http token`),
      `Ctrl+Enter` runs the same in a held terminal for logins that need
      a browser or prompt, `Ctrl+c` copies the token (footer `token
      copied`). A `Fetch all` row fetches every listed token in turn and
      reports `3 fetched, 1 failed` in the footer. Kludge caches the
      tokens, so later sends use them.
    - Neither the credentials nor the tokens are shown in rows, the
      detail view or the log.

9. **Terminal hold.** `terminal::open` gains a `hold` flag: after the
   command ends, the window prints `[exit N] press Enter to close` and
   waits, then closes as now. Used for HTTP send; Kludge's editor is
   interactive and needs no hold.

10. **Footer key names spelled out everywhere.** The shared footer tail
    still uses glyphs (`← back  esc`), and Processes shows `↵ TERM`.
    Replace them with `Left back  Esc` and `Enter TERM`, and check every
    other footer and hint for ⏎ ↵ ← → ⌘ ⌃ ⇧ ⌫.

11. **Registry order and hotkey.** Clipboard, Notes, Processes,
    Tatami, Containers, Kludge, then Menu. `kludge_hotkey`, default
    empty (disabled), blank stays blank, like `tatami_hotkey`.

12. **Out of scope.** Writing anything through Kludge (no `notes add`,
    `http import`, `db delete`, cloud writes), `http run`, the
    keybinding cheatsheet. The menus complement the CLI, they do not
    replace it: anything with many flags stays on the command line.

## Files

- `src/sources/mod.rs`: tree API with async children, `Descend`.
- `src/sources/kludge.rs` (new, may split into `kludge/{http,notes,
  code,cloud,db}.rs`): discovery, CLI runner, JSON parsing, trees.
- `src/app.rs`: path stack, per-level state, breadcrumb, async level
  loading, query levels, detail view, footer key names.
- `src/terminal.rs`: `hold`.
- `src/config.rs`, `src/settings.rs`: `kludge_hotkey`, `kludge_profile`.
- Docs: README, USER_GUIDE ("Kludge", nested levels in "The launcher"),
  DEVELOPER (tree sources, decisions), CHANGELOG 3.7.0, Cargo.toml.

## Tests that must pass

- `cargo test --release`, all existing tests, plus:
  - Tree navigation in `app::tests`: descend two levels and back,
    selection restored per level, `Esc` from the source's top returns
    to the root when opened from there, a loading level then its rows,
    an error level, subtree filtering at a middle level with paths, a
    flat source (Processes) unchanged.
  - Kludge parsing on fixtures copied from real output (`http ls`,
    `notes ls`, `kg search`, `db list`, an `s3 ls` and `ddb ls` shape
    from Kludge's own tests or source, the no-credentials error): the
    HTTP tree from paths with spaces and parentheses, the notes
    category tree with uncategorised notes, pinned first, hit rows.
  - Query levels: debounce, cancellation of an older call (a fake
    runner), the empty-query row.
  - `terminal::tests`: the hold tail.
  - Breadcrumb truncation; no hint or footer contains a key glyph.
  - `config::tests`: `kludge_hotkey` missing or blank stays disabled.
- `cargo build --release` with no warnings, clippy and fmt clean.

## Measurement

- Kludge → HTTP shows the same collections and request counts as `kl
  http ls`; `Enter` on a request shows `http show`; `Ctrl+c` puts the
  curl command on the clipboard (`pbpaste`). Pick a request against
  localhost or a harmless public URL for one `Ctrl+Enter` send; never
  send anything in a collection marked REAL AWS.
- Notes: categories and counts match `kl notes ls -n 0`; `Enter` shows
  the raw note; text search and related search return what the CLI
  returns for the same query.
- Code index: the menu lists the verbs of `kl kg --help` in order;
  `kg search` hits for a known symbol (for example a Pluck
  or Kludge function name); first-call and later-call times logged;
  `Ctrl+Enter` opens Kludge at the line in a terminal.
- Cloud: each group shows the credentials error row (this machine has no
  AWS login for `local`); Login opens the held terminal and shows what
  `kl cloud check` prints; try the profile that has credentials, if any,
  read-only. HTTP › Tokens lists the token requests with expiry and
  source and fetches one that does not need a browser.
- Profile switch: picking `dev` changes the breadcrumb and the HTTP and
  Cloud results to what `--profile dev` gives on the CLI. DB shows the tables of `kludge db list`.
- Each group's `Help` row shows the same text as `kl <group> --help`.
- The panel never stalls: no frame waits on a CLI (log timings).
- Clipboard path and all other sources unchanged.

## 3.8.0: fixes after a day at work with 3.7.0

The user, after testing 3.7.0 at work: "the token tab should show all
the tokens that can be generated. it shows all the token calls. the
cloud login does its thing right but runs a list all buckets coomand
which is not part of our role so will never work. we just need to get
the token and move on. lastly it opens a terminal and never closes it.
so i have unwated ply sessions. can those just be part of the pluck
window and not a new terminal? when token are used and genereted or
viewed from pluck i should be able to copy paste them. hidden mode but
with reveal. same treatment for http calls and other pluck things. dont
use existing ply terminal. use your own renedered. lastly when it says
open kludge it should ask for in what ply session and only open if one
is open otherwise not". Later: "listallbuckets will not work since our
role does not have it and it should not ever use it. kludge uses a list
of existing buckets and dynamo tables".

### Facts (2026-10-30, Kludge 5.17.0 installed; the new verbs are planned for 5.18.0)

- New verbs (another session adds them to Kludge; Pluck only calls them):
  - `kludge cloud login [profile] [--json]`: resolves and stores the
    credentials, no AWS calls. JSON `{profile, source, expires_at}`,
    `source` one of `stored` / `login` / `static` (static: no expiry).
    `--vault` (opt-in, Pluck does not pass it) adds `vault: {ok,
    lease_secs}`. No TTY needed; a login command that prompts fails or
    times out at 60 s with exit 1 and one redacted stderr line.
  - `kludge http presets [--profile p] [--json]`: `[{prefix, name,
    grant, host, expires_at}]`, `expires_at` 0 when no token is cached.
    Never fetches.
  - `kludge http token --preset <PREFIX> [--profile p] [--json]`:
    `{token, source, expires_at}`. An unknown prefix is exit 1 with the
    prefixes listed on stderr.
- On 5.17.0 (fixtures `kludge-old-*.txt`, captured): `http presets`
  exits 1 with `http: unknown subcommand \`presets\``, `cloud login`
  exits 1 with `cloud: unknown or malformed subcommand`, `http token
  --preset` exits 2 with `http token: unknown flag \`--preset\``, each
  ANSI-coloured, after the usage text.
- `ply --help` (2026-10-30): `ls`, `attach`, `delete`, `send [-n] <name>
  <text>` ("type text into a session's focused pane"), `rename`,
  checkpoints, keymaps. `ply ls` prints one session per line, `*` before
  the attached ones (a window shows them). Nothing tells what a pane is
  running.
- Kludge fixed its side of the ListBuckets / ListTables leak: `cloud s3
  ls` / `cloud ddb ls` list the profile's configured buckets and tables.

### Decisions

1. **Tokens are presets.** HTTP › Tokens lists `http presets --json`
   (with `--profile`): `Fetch all`, then one row per preset, the name,
   hint `expires in 54m · <grant> · <host>` or `no token cached ·
   <grant> · <host>`. The per-request `http show` scan goes. `Enter`
   fetches (`http token --preset X --json`) in the background and opens
   the token view (decision 3); `Ctrl+c` fetches and copies; `Fetch
   all` fetches each in turn and reports `N fetched, M failed`.
   `Ctrl+t` on a request (its own token) stays.

2. **Login in the panel.** Cloud › Login runs `cloud login [profile]
   --json` captured, in the run view (decision 4), 90 s limit. On
   success the view says `logged in: <profile> · stored|login · expires
   in …` (`static keys` for static), plus `vault: ok · lease N s` when
   the answer has a vault part; then the Cloud levels reload. Never
   `cloud check` (it probes ListBuckets). Audit: Pluck's S3 and DynamoDB
   rows come only from `cloud s3 ls` / `cloud ddb ls` (and `s3 ls
   <bucket>`, `ddb scan <table>` under them); Pluck issues no listing of
   its own.

3. **Hidden with reveal.** A detail body can hold secret spans
   (`Body::Rich`): drawn as `••••••••` plus the last 4 characters (all
   dots under 12 characters). `Ctrl+e reveal` toggles them for the view
   (free in the panel; checked against `app.rs`). `Ctrl+c` copies the
   real value through `paste::copy_text(_, false)`, so the watcher skips
   it and history never records it. Revealed resets when the view
   closes or the panel hides; the source drops what it held for the view
   on close (`Source::close_detail`). Applied to:
   - the token view: token (secret), source, expiry; `Ctrl+c` copies
     the token;
   - HTTP `show`: Kludge masks it; `Ctrl+e` runs `http show --reveal`
     and shows that; `Ctrl+c` copies the revealed request (fetched if
     needed);
   - HTTP send output: the values of `Authorization`, `Proxy-
     Authorization`, `Cookie`, `Set-Cookie` and any header whose name
     has `token`, `secret` or `key`; also JSON string fields whose name
     has `token`, `secret` or `password` (a token endpoint's body);
   - the clipboard's secrets (`Row::Secret`): `Ctrl+o view` opens a
     detail with the value fetched from the keychain on a thread,
     masked; `Ctrl+e`, `Ctrl+c` as above. `Enter` still pastes.
   Valkey values stay as they are; Vault never shows values. Tokens and
   secrets never reach the log.

4. **Pluck's own run view, no terminals for Kludge.** HTTP send
   (`Ctrl+Enter`), token fetch, Login, Logout and kg index (all, a
   root) run captured (stdin null, no TTY) through
   `command::stream`, a streaming sibling of `run_with` on the same
   pipe-draining design, and land in a run view in the rows band: a
   spinner and the elapsed time while running, `exit N · 1.2 s` at the
   end, stdout and stderr lines interleaved in arrival order (stderr
   dim), ANSI stripped, a `\r`-rewritten line shown as its last state,
   capped at 1 MiB with `… truncated`. Limits: index 10 min, login 90 s,
   send 30 s, the rest as before. `Esc` goes back; the run goes on, its
   row's tag says `running 3 s` / `exit 0 · 1.2 s`, the footer reports
   the end, and `Ctrl+o last run` on the row (or `Enter` on Login,
   Logout, Index when a run exists) shows it again. `Ctrl+k stop` kills
   a running one. One run per row at a time: `Ctrl+Enter` while it runs
   opens it. Runs are keyed by what the row stands for (the request
   path, the preset), so a reloaded level finds them. The `/dev/null`
   token terminal goes.

5. **Open Kludge picks a Ply session.** `Open Kludge` (top level) and
   `Ctrl+Enter` on a code hit open a level listing `ply ls` (Pluck's
   own `pluck-*` sessions left out). Row: the session, hint `types
   "kludge …" into its focused pane` plus `window open` for attached
   ones. `Enter`: `ply send <s> '<kludge> <file:line>'` (shell-quoted),
   then Plyterm comes forward (`open -a Plyterm.app`; an unattached
   session gets a window with `open -na Plyterm.app --args attach <s>`,
   which attaches, never creates). No `ply`, or no session: one dim row
   `no Ply session open: start one in Plyterm first`, and nothing
   opens. Never creates a session. Tested only against a throwaway
   session, never `claude-dev` or `editor`.

6. **Leftover Ply sessions.** Containers' exec, logs and machine ssh
   keep `terminal::open`. Its script already deletes the session when
   the command ends; what was left behind were sessions whose window was
   closed while the command (or the hold) still waited. `terminal::
   reap` deletes every `pluck-*` session `ply ls` shows without a window
   (`terminal::session_name` names only Pluck's own `pluck-` sessions;
   any other name is never touched). It runs at daemon start, before
   each Plyterm open, and when the Containers source opens, on a thread.

7. **Feature detection.** A non-zero exit whose ANSI-stripped stderr
   has `unknown subcommand`, `unknown or malformed subcommand` or
   `unknown flag` means an older Kludge: the Tokens level shows one dim
   row `needs a newer Kludge (update Kludge)`, Login's run view says
   the same, a preset fetch too; nothing else runs. An unknown preset
   prefix (exit 1, prefixes on stderr) is an ordinary error.

### Files

- `src/sources/mod.rs`: `Body::Rich`, `Span`, `RunState`, `mask`;
  `Source::close_detail`, `reveal`, `copy_detail`.
- `src/sources/kludge/{mod,parse,tests}.rs`: presets, token view, runs,
  login, Ply sessions; parsers and fixtures in `src/sources/testdata/`.
- `src/command.rs`: `stream`.
- `src/terminal.rs`: `reap`, `parse_ply_sessions`, `send_to_session`.
- `src/sources/clipboard.rs`: the secret view.
- `src/app.rs`: the rich body and run view drawing, `Ctrl+e`, `Ctrl+k`,
  `Ctrl+o`, close hooks, Ply picker descent.
- Docs: README, USER_GUIDE, DEVELOPER, CHANGELOG 3.8.0, Cargo.toml.

### Tests

- Parsers from fixtures: presets, token, login (stored, login, static,
  vault), the three old-Kludge errors, secret header and JSON spans,
  `mask`, `ply ls` with attached marks.
- Fake runner: Tokens lists presets (and the old-Kludge row), Enter
  fetches into the token view masked, `Ctrl+c` path copies through the
  no-history copy, Login uses `cloud login --json` and never `cloud
  check`, a run streams, ends with its exit and time, is killed by its
  cancel flag, keeps going after the view closes; the sessions level
  with none and with some (fake `ply`).
- `command::stream`: interleaving, the cap, cancel, timeout.
- `terminal::reap`: only unattached `pluck-*` sessions are deleted (fake
  `ply`).
- `app::tests`: reveal toggles and resets on close; no glyph in hints.

### Measurement

- Live with Kludge 5.17.0: Tokens and Login show the newer-Kludge row;
  a send to a localhost ping request streams into the run view with
  `exit N · time`; kg index of one root runs in the run view; the Ply
  picker against a throwaway session (created, sent to, `ply delete`d).
- With 5.18.0, when it lands: presets list, a fetch, Login.

## 3.9.0: Kludge busy work from the panel

The user, 2026-11-02: "can i use kludge import into collections maybe
edit env those kind of things. some of the busy work that i am just do
with this instead of opening a kludge sesison". They chose: import a
curl command from the clipboard, import a file and run a collection,
and edit a profile's env.

### Facts (2026-11-02, Kludge 5.18.0 installed)

- `kludge http import <path> [--link]` and `kludge http import --curl
  <cmd|->` exist; `http import --help` and `http run --help` are usage
  errors (`unknown flag`), so the shapes come from `kludge http --help`
  and runs against a scratch store. Kludge's own tests isolate a store
  with `KLUDGE_DB_PATH`, `XDG_RUNTIME_DIR` and `HOME` (the CLI then finds
  no server socket and writes the scratch file); every import and run
  below was measured that way, never against `~/.kludge`.
  - `import --curl -` reads the command from stdin; it says on stderr
    `imported curl (curl): 1 request(s), 0 folder(s)` and `request \`GET
    /ping\` added to the curl collection`, exit 0. Not curl: exit 1,
    `the command starts with \`curl\``. A `$ ` prompt and `\` line
    continuations are accepted.
  - `import <path>`: `imported <name> (Postman v2.1|OpenAPI 3|HAR
    1.2|Bruno): N request(s), M folder(s)[, linked]` on stderr, exit 0;
    an unknown file is exit 1 (`not a Postman v2.1 collection, an OpenAPI
    3 document, an Insomnia v4 export, a HAR file or a curl command`); a
    name taken gets ` (2)`.
  - `http run <collection[/folder]> [--env <profile>]`: one stdout line
    per step (`PASS  GET     ping   200   0 ms`, `FAIL …`), then `run
    <path>: 1 passed, 1 failed | 5 ms`; exit 1 when a step failed; an
    unknown collection is exit 1 naming the ones there are.
- The profile verbs (`profile show/set/unset`) are planned for Kludge
  5.19.0 (another session adds them; shapes from the coordinator):
  - `profile show <name> [--http|--env|--all] [--reveal] [--json]`:
    `[{part, key, value, secret}]`, http first; secret values are
    `********` unless `--reveal`; an unknown profile is exit 1.
  - `profile set <name> <KEY> [--http|--env] [--secret|--plain]
    [--json]`: the value on stdin (a terminal stdin is exit 2; never
    prompts). Without a part flag it uses the part of a unique existing
    key, so Pluck always passes the part. JSON `{profile, part, key,
    secret, created}`, never the value.
  - `profile unset <name> <KEY>... [--http|--env] [--json]`: all or
    nothing; JSON `{profile, removed: [{part, key}]}`.
  - 5.18.0 answers all three with `profile: unknown or malformed
    subcommand` (exit 1; fixture `kludge-old-profile.txt`), which
    `parse::needs_newer` already knows.
  - 5.19.0 as installed (same day, measured on a scratch store): rows
    are `{key, masked, part, secret, value}`; `masked` says `value` is
    `********` (a secret, or a plain key whose name looks secret), and
    it, not `secret`, says whether a value is real. With anything
    masked, stderr says `profile <name>: secret values masked (--reveal
    shows them)` (exit 0). An unknown profile: exit 1, `profile show: no
    profile \`x\``. `unset` of a missing key: exit 1, nothing removed.
    An unknown verb: exit 2 now, the same words. Re-importing a linked
    Bruno folder says `refreshed <name>: +0 ~0 -0`.

### Decisions

1. **HTTP gets two rows, after Tokens and before the collections**
   (their place stays put when an import adds a collection): `Import
   curl` and `Import file…`. Help stays last.
2. **Import curl.** The row's hint is the newest clipboard text that is
   a curl command (`parse::curl_command`: `curl ` after trimming,
   a `$ ` prompt allowed), shown only as its method and URL (headers can
   hold tokens), or `no curl command on the clipboard`. Enter runs
   `http import --curl -` with the command on stdin (never argv) in the
   run view. Secrets (`Row::Secret`) are not clipboard items and are
   never offered. In the Clipboard, `Ctrl+i import into Kludge` on a text
   item that looks like curl does the same for that item; the footer
   names the key only on such a row and only when Kludge is found
   (`Ctrl+i` is free in the panel; the global hotkeys are all
   Ctrl+Shift+…).
3. **Import file…** is a query level: type a path (`~` expanded); a row
   `Import <path>` for it, then candidates from `~/Downloads` and
   `~/Desktop`, modified in the last 30 days: `*.json` (Postman,
   Insomnia), `*.yaml`/`*.yml` (OpenAPI), `*.har`, and folders with a
   `bruno.json`. Scanned on a thread when the level is entered, depth 2,
   hidden entries skipped, at most 5000 entries looked at and 200 kept,
   newest first, filtered by the typed text. Enter runs `http import
   <path>`; on a Bruno folder Ctrl+Enter runs it with `--link` (the hint
   says so). The first scan may make macOS ask whether Pluck may read
   Downloads and Desktop.
4. **After an import** the HTTP level loads again. `visit` now loads
   every lazy level along the path, so a level being reloaded under
   the one shown comes back by itself.
5. **Run a collection or folder.** Ctrl+Enter on a collection or folder
   row runs `http run <collection[/folder]>` (plus `--env <profile>`
   when a profile is chosen in Pluck; `http run` takes `--env`) in the
   run view, 10 min limit; the footer reports its last line (`run …: 1
   passed, 1 failed`). Ctrl+k stops it, Ctrl+o shows it again, the
   group's tag shows the run while there is one. `Item::Folder` gains
   its path.
6. **REAL AWS needs two presses.** A run or a send whose collection name
   has `REAL AWS` (any case) starts only on a second Ctrl+Enter within
   3 s; the first says `costs money: Ctrl+Enter again within 3 s to
   run`. 3.8.0 had no such guard on sends; it is in `start_run`, so every
   way to start one (row, detail view, root search hit) goes through it.
7. **Profile env.** The Profile level lists, after the profiles, one
   group per profile, `<name> env`: `profile show <name> --all --json`,
   as two groups, `HTTP` and `Env`, each key a row `KEY  value`, secret
   values drawn with `sources::mask`. Values live in a map beside the
   tree, never in the arena's nodes.
   - `Ctrl+e` (in the `<name> env` level or under it) fetches `--reveal`
     values into the map; again, or leaving that subtree, or hiding the
     panel, masks them and drops the real ones.
   - `Ctrl+c` on a key copies the real value (fetched with `--reveal`
     when not shown) through the copy that history skips.
   - `Enter` on a key fetches its real value (`--reveal`) and puts it in
     the search field as an edit field (password-style for a secret
     until `Ctrl+e`); `Ctrl+s` toggles secret; `Enter` saves with
     `profile set <name> <KEY> --http|--env --secret|--plain --json`, the
     value on stdin; `Esc` cancels; the field is cleared either way.
   - `Ctrl+n` in `HTTP` or `Env` (or on one of them in `<name> env`)
     adds a key: the field takes the name (`[A-Za-z_][A-Za-z0-9_]*`),
     then the value as above.
   - `Ctrl+Backspace` on a key deletes it on a second press within 3 s
     (`profile unset <name> <KEY> --http|--env --json`).
   - The part flag is always passed, from the group the row is in.
   - An older Kludge: the level shows one dim `needs a newer Kludge
     (update Kludge)` row and nothing else.
8. **stdin.** `command::run_with` and `command::stream` gain an input
   (`run_input`, `stream_input`), written on a thread and closed; the
   `Runner` trait passes it. Values and curl commands never reach argv
   or the log.

### Files

- `src/command.rs`: `run_input`, `stream_input`.
- `src/sources/kludge/mod.rs`: rows, runs, guard, env level, edits.
- `src/sources/kludge/files.rs` (new): the import candidates scan.
- `src/sources/kludge/parse.rs`: `curl_command`, `curl_target`,
  `env_entries`, `set_answer`, `unset_answer`, `run_summary`,
  `valid_key`, fixtures in `src/sources/testdata/`.
- `src/sources/mod.rs`: `Source::on_hide`.
- `src/app.rs`: `Ctrl+i` in the Clipboard, Ctrl+Enter / Ctrl+o on
  group rows, the env keys, the value and key modes.
- Docs: README, USER_GUIDE, DEVELOPER, CHANGELOG 3.9.0, Cargo.toml.

### Tests

- Parsers on fixtures: curl detection, import and run output, the
  old-Kludge profile answer, `profile show` / `set` / `unset` shapes
  (fake values).
- Fake runner: Import curl sends the text on stdin and reloads HTTP; the
  file level lists a scratch Downloads (fixtures in a temp dir), filters,
  imports, links a Bruno folder; Ctrl+Enter on a folder runs `http run`
  with `--env` when a profile is chosen; REAL AWS needs two presses
  for runs and sends; env level masks, reveals, copies without history,
  edits over stdin with the part flag, adds, deletes on a second press;
  an older Kludge shows only the newer-Kludge row.
- `command`: stdin reaches the child.
- `app::tests`: Ctrl+i only on curl rows; the env value mode clears the
  field on Esc and hide; no glyph in any new hint or footer.

### Measurement

- Live with Kludge 5.18.0 against a scratch store (`KLUDGE_DB_PATH`,
  `XDG_RUNTIME_DIR`, `HOME` in a scratch dir): import a curl command and
  each file kind, run a collection against a throwaway server on
  127.0.0.1:8080. Never `~/.kludge`, never a REAL AWS collection.
- Profile env: 5.18.0 shows the newer-Kludge row; the 5.19.0 shapes only
  by fixtures until it is installed.

## 3.10.0: a DB table's data

"the database view does not actually show data in secrets it shows
cluster information which is nierther here not there". Kludge › DB had
one row per table; `Enter` showed the `db list` line again (rows, size).
The user wants to see what is in a table.

### Facts (2026-11-03, Kludge 6.0.1 installed; the new verbs are planned for 6.2.0)

- Installed: `kludge` 6.0.1 (the brief said 5.19.0; `kludge --version`
  says 6.0.1). Its `db --help` lists `list`, `delete`, `drop`, `compact`,
  `clear-history`, `clear-index`, `vacuum`, `restore-lance`; no `rows`
  or `get`.
- 6.0.1's answer to them, on a scratch store: `db rows <t> -n 200
  --json` and `db get <t> <k> --json` are exit 1 with `db: unknown flag
  --json`; `db get … --reveal` says `db: unknown flag --reveal`; `db
  frob` says `db: unknown or malformed subcommand`. `needs_newer`
  already matches all three. (Fixtures `kludge-old-db-rows.txt`,
  `kludge-old-db-get.txt`.)
- `db list` prints the tables, `total (N tables)`, then `fts_*: N row(s)
  …` index lines and the file's size; `db_tables` stops at `total`.
- The verbs as announced by the Kludge session (shapes may change):
  - `db rows <table> [--prefix <key>] [-n 200] [--after <key>]
    [--json]`: JSON `{table, rows: [{key, bytes, preview, masked}],
    next}`; `next` is a key or null; `--after` is strictly after it.
    The preview is one line, cut to 120 characters with `...`, and
    always masked; rows have no `--reveal`.
  - `db get <table> <key> [--reveal] [--json]`: JSON `{table, key,
    value, masked, bytes}`; `value` is a string, pretty JSON when the
    row parses, else text, `(binary, N bytes)` when not UTF-8; masked
    unless `--reveal`.
  - Masking: every string value in `cloud/creds`, `cloud/valkey` and
    `http/oauth_tokens` becomes `********` (keys kept); `env/profiles`
    follows `profile show`; elsewhere any JSON string under a
    secret-looking key. `masked` is true when anything was replaced.
  - Exit 1: an unknown table or key, or an `fts_*` name. Exit 2: usage.
    Both verbs read the store directly, without the server. Vector
    tables give the payload without the embedding.

- 6.2.0 as installed (2026-11-04, measured on a scratch store with a
  fake profile, a fake curl and one send): the shapes above, keys
  sorted (`{next, rows: [{bytes, key, masked, preview}], table}`,
  `{bytes, key, masked, table, value}`); `next` is the last key shown,
  for `--after`. The preview is the masked value on one line
  (whitespace collapsed, control characters `?`, 120 characters with
  `...`). A key that is not UTF-8 is `hex:<hex>` (`http/history`'s are
  8-byte microsecond times) and `--prefix`, `--after` and `get` take
  that form back; a prefix matches whole bytes (`hex:0` finds nothing,
  `hex:00` finds them). A masked `get` says `db get: secret values
  masked (--reveal shows them)` on stderr, exit 0. Masking also covers
  `{key, value[, secret]}` objects (profile vars, HTTP headers and
  params, Authorization / Cookie / Set-Cookie), arrays under
  secret-looking keys and every `env/profiles` cookie value. Exit 1:
  `` no table `x` (kludge db list names them) ``, `` no row `k` in `t`
  ``, `<name> is a full-text index, not a table`; exit 2: `-n 0`, and an
  unknown `db` verb (`db: unknown or malformed subcommand`, which
  `needs_newer` matches). 6.1.0 removed `migrate-lance`, `db
  restore-lance` and `migrate-sled`; Pluck never named them (Help rows
  are Kludge's own `--help`).

### Decisions

1. **A table is a level of its rows.** `Item::DbTable { name }` is a
   `Kids::Query` node with its own state (`DbRows`): the first page
   (`db rows <table> -n 200 --json`) at once, a typed key prefix
   (`--prefix`) after 300 ms, the call it replaces killed. A row is its
   key, hinted `size · preview`, `••••••••` when `masked`. The table's
   `db list` line goes into its crumb (`… › DB › env/profiles · 5 rows
   4.2 KiB  (config)`), not a dim first row, which the selection would
   start on.
2. **Pages.** While `next` is set, a last `more…` row; `Enter` on it
   (`Op::More`) loads the next 200 with `--after <next>`, in its place.
3. **A row's value.** `Enter` runs `db get <table> <key> --json` into a
   detail view. Not masked: the text. Masked: a secret span (drawn with
   `sources::mask`) and a grey `masked by Kludge`; `Ctrl+e` fetches it
   with `--reveal` (as `http show`), a second `Ctrl+e`, leaving the view
   or hiding the panel drops it. Over 1 MiB the view is cut (`…
   truncated`); the answer is read with a 16 MiB cap so its JSON parses.
4. **Copies.** `Ctrl+c` on a row copies its key. `Ctrl+c` in a value
   copies the real value through the copy history skips: the one shown
   when not masked or revealed, else fetched with `--reveal`. `masked`
   decides, never a guess; a masked answer is never copied.
5. **Read-only.** Nothing calls `db delete`, `drop`, `compact` or the
   other writing verbs.
6. **Older Kludge.** `needs_newer` turns 6.0.1's usage error into the
   one dim `needs a newer Kludge (update Kludge)` row of the table's
   level; a value view says the same.
7. Typing at the DB level finds tables by name (still levels); `fts_*`
   are never tables, wherever their line is.
8. **Binary keys** are passed through as Kludge gives them (`hex:…`).
   A typed `hex:` prefix ending in half a byte is sent without its last
   digit and the rows are filtered by the whole text. An 8-byte key
   that reads as a time between 2000 and 2100 gets its UTC time first
   in the hint; the label stays the key.

### Files

- `src/sources/kludge/mod.rs`: `DbTable`/`DbRow`/`DbMore`, `DbRows`,
  `drive_db`, `db_page`, `more_rows`, `table_rows`, `get_value`,
  `value_body`, `copy_value`, `Runner::run_cap`, `Op::More`.
- `src/sources/kludge/parse.rs`: `db_tables` (levels, `fts_*` skipped),
  `db_page`, `db_value`, `db_rows_args`, `db_get_args`; fixtures
  `kludge-db-rows.json`, `kludge-db-rows-after.json`,
  `kludge-db-get.json`, `kludge-db-get-reveal.json` (announced shapes,
  fake values), `kludge-old-db-rows.txt`, `kludge-old-db-get.txt`
  (6.0.1).
- `src/app.rs`: `Op::More`.
- Docs: README, USER_GUIDE, DEVELOPER, CHANGELOG 3.10.0, Cargo.toml.

### Tests

- Parsers: the page and value shapes, a masked preview hidden, a value
  given as JSON, the arguments, `fts_*` skipped, 6.0.1's answers are
  `needs_newer`.
- Fake runner: tables are levels and found by name; the first page,
  `more…` and `--after`; a prefix after the debounce; a newer prefix
  kills the older listing; a profile change drops every listing; a
  masked value hidden, revealed with `--reveal`, dropped on close, never
  the copied value; a plain value copied as shown; a big value cut in
  the view and whole for copying; a missing key's message; the older
  Kludge's single row; only `db list` and `db rows` run.

### Measurement

- Live, scratch store (`KLUDGE_DB_PATH`, `XDG_RUNTIME_DIR`, `HOME` in a
  scratch dir) with a fake profile and a fake curl imported, Kludge
  6.0.1: `db list` 20 ms, each table's level the newer-Kludge row (`db
  rows` exit 1 in 18 ms).
- Live, the same with 6.2.0 (2026-11-04), `PLUCK_ISOLATED=1` so nothing
  reaches the system clipboard: `db list` 17–18 ms, `db rows` 11–20
  ms, `db get` 11–17 ms. The masked `pluck-scratch` row hidden and
  holding none of its fake secrets; revealed, equal to `db get
  --reveal`'s value and holding them; `Ctrl+c` revealed and masked
  (fetched) both `copied the value`. `http/history`'s two `hex:` keys
  with their UTC time, revealed; a 13-digit hex prefix found 1 row. The
  3.9.0 scratch live tests (imports, a collection run, profile env)
  pass on 6.2.0 too.

## 3.11.0: an Import curl form, and the collection that did not show

The user, after trying Import curl at work (2026-11-04): "tested the
import today at work. it imported but the whole experience is a little
goofy and tough to interpret. i was super confused and pasted the curl
and edited in kludge." What they had to change in Kludge afterwards:
"name of the colletion, name of the request. i did not get what was
being asked so i just pasted the request and pressed enter. it created a
collection called curl which did not even show in pluck i had to open kl
to seeit".

### Facts (2026-11-04, Kludge 6.3.1 installed; the new flags are announced for 6.4.0 or 6.5.0)

- Measured on a scratch store (`KLUDGE_DB_PATH`, `HOME`, `XDG_RUNTIME_DIR`
  in the scratch dir): `printf '%s' 'curl -X POST
  https://api.example.test/v1/orders …' | kludge http import --curl -`
  says `request `POST /v1/orders` added to the curl collection`, exit 0;
  `http ls --json` then lists `{"method": "POST", "path": "curl/POST
  /v1/orders", …}`. The name holds `/`; `path` is
  `collection/folder…/name` with nothing to tell the name's `/` from a
  folder's. A second import of the same command is `POST /v1/orders (2)`.
  A Postman request named `reset a/b` in folder `v1/admin` lists as
  `Fake Orders/v1/admin/reset a/b`. (Fixture `kludge-http-ls-6.3.json`.)
- **The bug.** `parse::http_tree` split `path` on every `/`: the request
  became `curl` › `POST ` › `v1` › `POST orders`, a folder named `POST `
  holding a folder `v1`. kludge-99 confirmed that `import` exiting 0
  means a later `http ls` sees the request, also with a server (it writes
  SQLite before it answers). With a scratch server
  (`XDG_RUNTIME_DIR` under `$TMPDIR` for a short socket path; the
  server's log says `kludge server: imported curl (curl)`) the import
  took 14 ms and `http ls` saw it at once. The reload after an import
  fired on the right node; it did skip a listing that was on its way
  when the import ended (only a `Ready` level was reset), whose answer
  could predate the import.
- 6.3.1's answers to the new flags (fixtures `kludge-old-import-*.txt`):
  `http import --help` is `unknown flag --help` (exit 1, which
  `needs_newer` knows); `--curl - --dry-run --json` and `--collection` are
  `http import --curl takes one argument: the command (or -)` (exit 1,
  which `needs_newer` does not know).
- Announced by kludge-99 (shapes, may change; fixtures with fake values):
  - `http ls --json` rows gain `collection`, `folder` (`a/b`, null at the
    top) and `name`.
  - `http import --curl <cmd|-> [--collection <name>] [--folder <a/b>]
    [--name <n>] [--replace] [--dry-run] [--json]`: `--collection`
    defaults to `curl`, made when missing; `--folder` nests on `/`; a
    taken name is exit 1 with one stderr line, nothing written;
    `--replace` overwrites in place.
  - `--dry-run --json` writes nothing and needs no server: `{method, url,
    name, headers: [{key, value, masked}], query: [...], body: {kind:
    json|form|text|none, preview (200 chars at most, secret JSON fields
    masked)}, auth: bearer|basic|null}`.
  - A real import's `--json`: `{collection, folder, name, path,
    created_collection}`, `path` as `http ls` prints it.
  - `http import --help` prints the usage. The server protocol goes 17 →
    18; a client and server that differ refuse to talk, and Kludge says
    so (shown as it is).
- With a server running, 6.3.1's CLI hands the command to the server in
  a temporary file (`$TMPDIR/kludge-curl-<pid>.curl`, named in the
  server's log); it was gone after the import.
- **6.4.0 as installed** (same day, protocol v18; measured on a scratch
  store with fake values, fixtures `kludge-import-*`,
  `kludge-http-ls-fields.json`): the shapes above, keys sorted.
  `--help` prints the usage on stdout, exit 0. The dry run's `url` has
  no query string (the query is in `query`); its stderr says `http
  import: dry run, nothing saved; secret values masked`. An import says
  `http import: added `POST /v1/items` in shop/orders/new (new
  collection)` (`replaced …` with `--replace`). Collection and folder
  names match ignoring case (`--collection Shop --folder Orders/New`
  went into `shop/orders/new`), each folder part and the slashes at the
  ends are trimmed. Refusals are one plain line naming the flag: exit 1
  `request `x` already exists in shop/orders/new (--replace overwrites
  it)`; exit 2, followed by the usage, `--collection `a/b`: a collection
  name has no /`, `--folder `a//b`: an empty folder name`, `--curl: the
  command starts with `curl``, `--collection: a name, not empty`,
  `--name: a name, not empty`. A default name taken gets ` (2)`. With a
  server the command goes over the socket; no temporary file.

### Decisions

1. **The tree is keyed on Kludge's fields.** When a row has
   `collection` and `name`, the groups are the collection and the
   folder's parts, and `path` is never split. Without them (6.3.1) the
   first segment is the collection and the name starts at the first
   later segment that starts with the request's method and a space, or
   is empty (a name `/v1/orders`); otherwise at the last segment, as
   before. A name like `reset a/b` still reads as folder `reset a` there;
   only the fields can tell. A request row shows its name alone when the
   name starts with its method (`POST /v1/orders`, not `POST POST
   /v1/orders`).
2. **A reload is never lost.** `reload_http` (after any import) resets a
   listed level, and marks one being listed `stale`: its answer is
   dropped and it lists again.
3. **The form.** `Import curl` (`Enter` or `Ctrl+Enter`), Clipboard
   `Ctrl+i` on a curl command (that item in it) and `pluck import-curl`
   (`Request::ImportCurl`, `Event::ImportCurl`) open a view of the panel,
   as the note editor is one: the same window (`AXFloatingWindow`,
   floating level), 14 rows high whatever `panel_rows` says, the focus
   moved before the fields are drawn with the keys typed before the move
   kept in the old field (3.5.0's fix). Top to bottom, each with a label:
   - **Curl command**, multi-line: the newest clipboard curl, else empty
     with `paste a curl command`.
   - **Preview**, read-only: `--dry-run --json` with the command on stdin,
     400 ms after typing stops, on a thread, the call it replaces
     killed: method and URL, headers, query, body kind and preview,
     auth; masked values drawn with `sources::mask`. Kludge's message in
     its place when it refuses the command.
   - **Collection**, required (an empty one is said under it and the
     focus goes there; nothing lands in `curl` by accident): suggestions
     from HTTP's collections (`http ls`, listed when the form opens),
     prefix matches first, at most 5; `new collection` when the name is
     not there. Its default is the last collection imported into from
     the form, config `kludge_import_collection`.
   - **Folder**, optional: the collection's folders (`a`, `a/b`) as
     suggestions; `new folder` likewise.
   - **Request name**: the dry run's name until the user types one (an
     emptied name follows the preview again).
4. **Keys**, in the footer for the field with focus: `Tab` / `Shift+Tab`
   go round the fields; `Up` `Down` highlight a suggestion and `Tab` (or
   `Enter`) puts it in the field and moves on; `Enter` is a newline in the
   command and the next field elsewhere (in the last it stays and the
   footer says `Ctrl+Enter imports`); `Ctrl+Enter` imports; `Esc` drops a
   highlighted suggestion, else cancels: back to the view it was opened
   from, or hidden when it opened on a hidden panel. Hiding the panel
   drops the form and the command in it.
5. **The import** runs `http import --curl - --collection <c> [--folder
   <f>] --name <n> --json` with the command on stdin, never argv or the
   log. Gone through: the form closes; Kludge › HTTP opens and lists
   again, and once the request is in the listing (found by the answer's
   `path`) the levels down to it open with it highlighted; the footer
   says `added <name> to <collection>`. Refused: the form stays, with
   Kludge's message under the field it is about: the flag 6.4.0 names
   first (`--collection`, `--folder`, `--name`, `--curl`), a taken name
   (`already exists in … (--replace overwrites it)`) under the name,
   anything else (a protocol mismatch, a timeout) under the form; a
   usage error's usage text is left out (`error_text` stops at
   `usage:`). A `/` in the collection and an empty folder part are said
   under their field before Kludge is asked, in Kludge's words. Names
   compare ignoring case, as Kludge matches them, for `new collection`,
   `new folder` and the suggestions.
   A taken name, when `--help` lists `--replace`, offers `Ctrl+Enter
   again replaces it` until the collection, folder or name changes.
   The run view is gone for curl imports; Import file… keeps it.
6. **An older Kludge.** What `http import` takes is asked once per run
   (`--help`: `--collection` → newer, `--replace` too; else older; an
   older answer to a dry run or an import also makes it older). Older,
   the form has the command alone, the preview is Pluck's own method
   and URL (`curl_target`), a line says `needs a newer Kludge to name
   the collection and request: Kludge names it and puts it in the curl
   collection`, and `Ctrl+Enter` runs `http import --curl -`. The new
   request is found from `request `…` added to the … collection`
   (`parse::added_request`), and the panel jumps to it as above.

### Files

- `src/sources/kludge/parse.rs`: `http_tree` on the fields,
  `path_parts`, `request_text`; `CurlPreview`, `Pair`, `BodyPreview`,
  `curl_preview`, `Imported`, `imported`, `added_request`, `old_import`,
  `import_flags`, `About`, `refusal_about`, `name_taken`.
- `src/sources/kludge/form.rs` (new): `ImportForm`, `Field`, `Support`,
  `Preview`, `filter`, `clean_folder`, `import_args`; the source's
  `open_form`, `drive_form`, `collections`, `folders`, `suggestions`,
  `is_new`, `submit_form`, `take_imported`, `close_form`, `form_done`.
- `src/sources/kludge/mod.rs`: `Op::ImportForm`, `Target::Form` /
  `Support`, the form's payloads (taken whatever the epoch),
  `reload_http`, `stale`, `jump_to`, `take_jump`, `http_index`; the curl
  run and `import_curl` gone.
- `src/app.rs`: `View::ImportCurl`, `FormUi`, `form_back`,
  `open_import_form`, `handle_form_keys`, `drive_form`, `form_imported`,
  `draw_form`, `preview_job`, `form_footer_text`, `FORM_ROWS`.
- `src/main.rs`, `src/ipc.rs`, `src/cli.rs`: `pluck import-curl`.
- `src/config.rs`: `kludge_import_collection`, `try_update`.
- Docs: README, USER_GUIDE, DEVELOPER, CHANGELOG 3.11.0, Cargo.toml.

### Tests

- Parsers: 6.3.1's listing with `/` in names (the regression: one row
  `POST /v1/orders` under `curl`, not `POST ` › `v1`), the announced
  fields shape, `request_text`.
- Fake runner (announced shapes, and 6.3.1's answers with `old_import`):
  the row opens the form, the clipboard curl and the dry run's preview
  and name, the command on stdin only, a non-curl command's message, a
  typed name kept; suggestions, `new collection` / `new folder`; a
  required collection, the import's arguments, HTTP listed again and
  the jump to the request; a taken name under the name and `--replace`
  on the second `Ctrl+Enter`, dropped by an edit; the older Kludge: the
  command alone, no dry run, `--curl -`, the jump from the `added`
  line; a reload asked for while HTTP lists lists it again.
- `app::tests`: the row and `pluck import-curl` open the form, Esc goes
  back (or hides), hiding drops it; Tab, Shift+Tab and Enter with keys
  typed in the same frame, Up/Down and Tab picking a suggestion, Enter
  in the last field; Clipboard `Ctrl+i`, `Ctrl+Enter`, the panel at the
  new request with the footer line and the collection remembered; the
  older Kludge's form; no key glyph in the form's footers.
- `config`, `cli`, `ipc`: the new field, command and request.

### Measurement

- Live (`kludge_live_scratch_import_form`), scratch store, Kludge 6.3.1,
  no server: `--help` 22 ms (older), import 16 ms, HTTP listed again 25
  ms, the jump lands on `curl` › `POST /v1/orders` (one row). With a
  scratch server (its own socket under `$TMPDIR`, stopped afterwards; the
  user's server untouched): `--help` 15 ms, import 14 ms through the
  server, `http ls` 12 ms, the same jump.
- A scratch daemon (`PLUCK_HOME`, `PLUCK_ISOLATED=1`) opened over its
  socket with `pluck import-curl`: `panel shown (import curl, 14 rows)`,
  `AXFloatingWindow`. With a fake `kludge` answering the announced
  shapes: the four fields, the preview with the masked header and query
  value drawn as dots, `required`, the dry run's name (dry run 30 ms).
  With 6.3.1: the command alone and the newer-Kludge line. Nothing was
  typed into the panel (no synthesized keys); the suggestion list and
  the jump are measured by the tests above, not by eye.
- Live with 6.4.0 (2026-11-04), scratch store, without a server and
  through a scratch 6.4.0 server: `--help` 11–12 ms (newer, `--replace`),
  the dry run 12–19 ms (method, url without the query, two headers and
  two query parameters with the secret ones masked, json body, bearer;
  no fake value in it), a named import into the new collection `Fake
  Shop`, folder `orders/new` (`created_collection` true), the same
  collection as `FAKE SHOP` / `Orders/New` reused (false), the taken name
  refused under the name with `--replace` offered, then replaced (same
  path; the server's log says `replaced`), a name `GET a/b` one row
  `POST GET a/b` under `Fake Shop`, `a/b` as a collection refused by the
  form; each import 17–19 ms, each jump 12–46 ms and on the new request.
  The 3.9.0 and 3.10.0 scratch live tests (imports, a collection run
  against a throwaway server on 127.0.0.1:8080, profile env, DB rows)
  pass on 6.4.0. The form in a scratch daemon against 6.4.0: the real
  dry run's preview, the query on its own lines, the secrets as dots.

## 3.12.1: Kludge 6.8.0's embeddings

kludge-99 announced for 6.7.0 and 6.8.0: the vector searches fall back
to their text hits when the embed fails (`vectors unavailable: <reason>;
text matches only` on stderr, exit 0); `kludge embeddings check
[--json]`; `server status` with an `embeddings:` line and one line per
vector table; a store written by another model re-embeds by itself in
the server; `db list` with `(dim, model)`. Unchanged: the read verbs'
`--json` rows, protocol v18. `kludge ask` is not out (6.10.0 has it: see 3.14.0).

### Facts (2026-11-04, Kludge 6.8.0 installed)

Measured on a scratch store (`KLUDGE_DB_PATH`, `HOME`, `XDG_RUNTIME_DIR`
in the scratch dir; fake notes from `notes import`, a fake code root of
301 Python files from `kg index`; `KLUDGE_CONFIG_PATH` naming the
embedder). The user's server was never touched: the scratch server had
its own socket under `$TMPDIR`.

- **Fallback.** `kg search` and `kg neighbourhood` with the embedder
  down (port 1) or the bundled model missing: exit 0, the same `--json`
  rows, stderr `kludge: vectors unavailable: <why>; text matches only`
  (a `kludge: ` prefix). `notes search --related` does not fall back:
  exit 1, `notes search --related: embed: error sending request …`,
  `… embeddings unavailable: bundled embedder init: missing …`, or ``…
  sqlite search: `notes/items` holds 768-dim embeddings, the query has
  2048`` (no server, or during the server's re-embed). With a dimension
  mismatch and no server, `kg search` fails too: exit 1, `kludge: search
  failed: vec search: sqlite search: …` and an eyre report. During the
  code index's re-embed `kg search` gives what it has, stderr `kludge:
  index: upgrading in the background (0 repos left) - results may be
  partial until it ends`.
- **`embeddings check`.** Text: `embedder: ollama nomic-embed-text
  (768-dim)`, `probe: ok, 768-dim, 42 ms`, one line per table (`notes/items
  3 rows  768-dim  nomic-embed-text  ok` or `MISMATCH - written by ollama
  nomic-embed-text at 768-dim, the active model makes 2048`), `verdict:
  ok | MISMATCH - … | FAILED - <probe error>`, `fix: …`. `--json`: one
  pretty-printed value, keys sorted: `embedder {backend, dim, model}`,
  `fix` (null when ok), `probe {dim, error, ms, ok}`, `tables [{backend,
  detail, dim, model, rows, table, verdict}]`, `verdict`. Exit 0 ok, 1
  mismatch or failed (same output), 2 usage (`unknown flag `--bogus``
  and the usage on stderr). A failed probe can list mismatched tables
  (bundled model missing, store written by ollama). The fixes: `start or
  restart the server (kludge server restart): it re-embeds them by
  itself - kludge server status shows the progress`, `kludge fetch-models
  (a running server picks the files up on its next search)`, `check
  [router.embeddings] (kludge config edit) and that its backend answers,
  then run this again`. 20–100 ms with a warm model, 0.9–2.6 s when
  ollama loads one. It runs in-process and does not ask the server: while
  the server re-embeds it still says MISMATCH and to restart.
- **`server status`** (no `--json`; the flag is ignored): `embeddings:
  ollama nomic-embed-text (dim unknown), remote` until the first embed,
  then `(768-dim)`; under it `    <table>  N rows  D-dim  <model>  ok |
  MISMATCH - queued | MISMATCH - re-embedding 77/404`; after `store:`,
  `  embeddings: re-embedding notes/items for nomic-embed-text: 77/404`,
  later `  embeddings: re-embedded for nomic-embed-text - the code index
  (1 repo queued), 404 notes (9s)` (shown for a while), and `  index:
  re-embedding (1/1) (fakeproj)`, then `index: re-embedded 1 repo (7s)`.
  Not running: `kludge server: not running`. During the code re-embed
  `coder/index/chunks` is listed `ok` with the rows done so far (75 of
  302), or not at all just after the restart.
- **`db list`**: `notes/items  403  1.3 MiB  (768-dim, nomic-embed-text)`;
  a new table `vec/meta`.
- Kludge's `server status` and `embeddings check` read the source in
  `~/source/rust/kludge` (read only): `reembed.rs` (`notice`,
  `table_state`, `waiting: <reason>`), `embeddings_cmd.rs`, `client.rs`
  (`status_lines`).

### Decisions

1. The fallback note is a dim row above the hits, `Enter: check
   embeddings` (3.11.1's `stderr_note` and `embed_trouble` already read
   it; the fixture is now real).
2. A vector search's thread runs `vector_why` after it: when the answer
   failed, was empty or fell back, or the last status showed a re-embed,
   `server status`; a re-embed of the search's table is a dim row
   `re-embedding <table> for <model>: N% (n/m)… results may be partial
   until it ends`. The code index's own re-embed is left to Kludge's
   note. Else, for an empty or failed answer, `embeddings check --json`
   (cached 60 s: it embeds a probe); a mismatched table is `embeddings
   check: <table> <detail>; <fix>` (the fix only for a mismatch).
3. Check embeddings runs `--json`, reads the whole of stdout as one
   value, and draws rows: `embedder  … , probe ok in N ms | probe FAILED:
   …`, `<verdict>  <table>  N rows  D-dim  <model>[: detail | (detail)]`,
   `verdict   …`, `server    <re-embed>` when the server shows one, and
   `fix       …` (`none needed: …` when the server is already
   re-embedding a mismatch). A parsed answer is a result whatever the
   exit code. `unknown flag` naming `--json`: asked again without it, the
   text shown as is. No `embeddings` verb: `needs a newer Kludge`.
4. The doctor: `$ kludge embeddings check --json` (or without `--json`)
   and `embeddings: <verdict> · <embedder> · mismatched: <tables>`;
   `$ kludge server status` and `server: running · embeddings <line> ·
   <re-embed>` or `not running`. Never the probe's error or the store
   path.
5. `cli::answer` collects `stream`'s pipes so an exit 1 keeps its
   stdout; Issei's `call_stdout` is built on it. `failure_text` is
   `reported`'s wording, shared.
6. `db_tables` keeps everything after the size as the hint.

### Files

- `src/sources/cli.rs`: `answer`, `failure_text`, `log_end`.
- `src/sources/kludge/parse.rs`: `EmbedCheck`, `Embedder`, `Probe`,
  `VecTable`, `embed_check`, `check_text_summary`, `ServerStatus`,
  `server_status`, `CODE_TABLE`, `NOTES_TABLE`, `db_tables`.
- `src/sources/kludge/mod.rs`: `Hits::why`, `Payload::Hits`'s second
  field, `QueryKind::table`, `reembedding`, `checked`, `CHECK_FRESH`,
  `vector_why`, `server_status`, `embed_check`, `hits_rows`; the check's
  `--json` argv.
- `src/sources/kludge/run.rs`: the check's JSON, retry and status line.
- `src/sources/kludge/doctor.rs`: `embeddings`, `server`, `not_run`.
- `src/sources/issei/mod.rs`: `call_stdout` on `cli::answer`.
- Fixtures (real 6.8.0 unless noted): `kludge-embeddings-check{,-mismatch,
  -failed}.{txt,json}`, `kludge-embeddings-check-assumed.json` (kludge-99's field rules),
  `kludge-old-embeddings-check-json.txt` (6.8.0's unknown-flag answer,
  `--json` put in), `kludge-vectors-unavailable{,-no-model}.txt`,
  `kludge-kg-search-dims.txt`, `kludge-kg-search-upgrading.txt`,
  `kludge-embed-dims.txt`, `kludge-embed-no-model.txt`,
  `kludge-server-status{,-queued,-reembedding,-reembedded,-not-running}.txt`,
  `kludge-6.8-db-list.txt`.
- Docs: README, USER_GUIDE, DEVELOPER (note 29, the live test),
  CHANGELOG 3.12.1, Cargo.toml.

### Tests

- Parsers: `db list` 6.8 (names, `(dim, model)`, `(config)`), the check
  JSON (ok, mismatch, failed, assumed, nulls and `empty`), its text
  summary, `server status` (idle, queued, re-embedding, re-embedded, not
  running, waiting), the fallback note.
- Fake runner (`CheckMode`, `status`): the 6.8.0 search answers (code
  fallback, related failures, the 6.6.0 failure kept as `down66`), the
  re-embed row and its going away, the check's finding and its cache,
  the check view in each mode with its footer, the doctor's lines.
- Live (`kludge_live_scratch_embeddings`, `#[ignore]`): below.

### Measurement

- Through a scratch server, all ok: check 0.4–1.6 s, searches 0.4–2.4 s
  (ollama), the doctor's `embeddings: ok · ollama nomic-embed-text
  (768-dim) · 2 vector tables` and `server: running · embeddings ollama
  nomic-embed-text (768-dim), remote`.
- No server, llama3.2:1b against a nomic store: both searches show
  Kludge's dimension error and the `embeddings check:` row with the
  restart fix; the view shows two MISMATCH rows; the doctor
  `MISMATCH · ollama llama3.2:1b (2048-dim) · mismatched:
  coder/index/chunks, notes/items`.
- No server, embedder down / bundled model missing: the code search's 2
  text hits under `vectors unavailable: …; text matches only`, the
  related search's error, the view's `probe FAILED`, `verdict FAILED: the
  probe embed failed` and Kludge's fix.
- The scratch server restarted on llama3.2:1b: the view's `server
  re-embedding notes/items for llama3.2:1b: 3% (14/404)…` and `fix none
  needed`; the related search's `re-embedding … 6% (26/404)…`; Ask
  Kludge…'s `Notes: re-embedding … 8% (33/404)…`; the code search's
  Kludge note `index: upgrading in the background …` over 19 hits.
- The DB live test (`kludge_live_scratch_db_rows`) reads 6.8.0's `db
  list` (11 tables).

## 3.14.0: `kludge ask` (Kludge 6.10.0), and Kludge 6.11.0

"ask questions about data, code, whatever it has in its vector db".
3.11.1 planned the Answer row on top of Ask Kludge…'s hits and detected
`ask` by `ask --help`. Its JSONL was then a guess from kludge-99's
announcement; 3.12.1 still said `ask` was not out. Kludge 6.10.0 has
it, so the row is now real. 6.11.0 landed during the work, and the
cheap, safe parts of it are adopted too.

### Facts (2026-11-04, Kludge 6.10.0, then 6.11.0, protocol v19)

Measured on a scratch store (`KLUDGE_DB_PATH`, `HOME`, `XDG_RUNTIME_DIR`
and `KLUDGE_CONFIG_PATH` all in `$TMPDIR/pk`):

- the data: fake notes from `notes import` (3, then 403); a fake code
  root (`fakeproj`, plus a 300-file `bulkproj`) from `kg index`; one
  `http send` to a throwaway `python3 -m http.server` on 127.0.0.1:18080
  for an HTTP history row;
- the agents: Kludge's in-process `echo` kind, or an `ollama` agent on
  the local `llama3.2:1b`. No hosted model was called;
- the server: a scratch one, on its own socket. The user's server was
  never touched.

- **`ask --help`** prints the usage (exit 0); 6.6.0 says `unknown
  argument "ask"`. Usage errors exit 2 with `ask: <why>` and the usage
  on stderr (`no question on stdin`, `unknown flag`).
- **`ask - --json`** reads the question on stdin and works with no TTY.
  It prints JSONL, `type` first: `text` chunks (about one a word,
  flushed), then `source {kind, ref, score}`, then `done {agent}`.
  - On a failure the last line is `error {message}`, with exit 1 and
    `ask: <message>` on stderr. For example: `no agent configured: set
    [search] ask_agent or add an [[agents]] entry` (reached with
    `agents = []`), ``no agent `x` in [[agents]]``, ``no profile `x` ``.
  - stderr notes: `vectors unavailable: <why>; text matches only`
    (bare); `ask: code and notes unavailable: <why>` and `ask: nothing
    in the store matched; answering without context` (then only
    `done`).
- **Refs.**
  - note: the title.
  - code: `fakeproj:main.py:1-5  fibonacci`, or
    `fakeproj:settings_fake.py:4-4` with no symbol. The root is named by
    its last path part.
  - http: `GET http://127.0.0.1:18080/ping  #1793849043217181`.
- **Scores.**
  - code: a cosine (0.15–0.71).
  - notes: a fused rank (0.016, 0.032).
  - http: 0.0.
- **Timing.** The echo agent took 6.3 s for 2.6 kB; llama3.2:1b gave its
  first text at 1.2 s and ended at 2.4 s (59 chunks, 0.4 s of
  streaming).
- **Notes and history.** `notes show` takes a title. `http history show
  <id>` prints the request and the response, with no masking of the
  response.
- **`config export config`** prints the stored document (`[search]
  ask_agent = ""`), not the `KLUDGE_CONFIG_PATH` file.
- **6.11.0: `server status --json`.**
  - `{"server":null}` and exit 1 with no server; exit 2 on an unknown
    flag.
  - Otherwise `server`, `embeddings` (`dim` null until the first
    embed), `tables[{…, verdict, progress}]`, `reembed {running, table,
    model, done, total, state}`, `index {state, detail, progress}`,
    `store {path}` and `sessions`.
  - The text lists a converting table as `re-embedding n/m`, with no
    `MISMATCH - `.
- **6.11.0: the check.** `embeddings check --json` while the server
  converts: `"verdict": "reembedding"`, `"server": true`, `"fix":
  null`, exit 0, and each table `reembedding` with `progress`.
- **6.11.0: searches.**
  - `notes search --related` falls back with `"vectors": false` rows
    (score 0) and the `kludge: vectors unavailable` line.
  - `kg search` rows carry `"vectors": false` only on a fallback; during
    a re-embed it gives partial rows with scores and
    `kludge: index: re-embedding (1/2 repos, 285/307 chunks) - results
    may be partial until it ends`.
- **6.11.0: `db list`.** `(2048-dim, llama3.2:1b, re-embedding 288/307)`,
  and a new table `vec/reembed`.

### Decisions

1. The `Ask: <question>` row is first in Ask Kludge…'s rows (and in the
   top's search). Its node is made per question as it is typed
   (`ask_nodes`), and only `Enter` runs it. The searches keep their
   debounce. With a Kludge that has no `ask`, it is the dim `Ask: needs
   a newer Kludge` line at the bottom.
2. `kludge ask - --json [--profile p]`, the question on stdin, 180 s.
   The events go into `RunOut::ask`. The view shows:
   - the stderr notes dim, without the failure's own line;
   - the answer;
   - `Kludge could not answer: <ask_failure>`, or the sources dim (code
     with its score only).
3. Sources become rows when the run ends:
   - code is an `Item::Hit` (its root from `kg roots --json`, asked by
     the run's thread only when a source is code); under no known root
     it is `kg show` with a symbol, else an `Item::AskSource`;
   - a note is `Item::Note` by its title;
   - HTTP is `Item::History` (`http history show`, secrets hidden as in
     a send).
4. Keys:
   - in the view: `Ctrl+k` stops, `Esc` leaves it running, `Ctrl+c`
     copies the text (`copy_text(_, false)`, offered once there is
     text), `Ctrl+Enter` asks again;
   - on the row: `Enter` and `Ctrl+o` show the last answer of the
     question;
   - the empty level has `Last answer: …`.
5. The log has `kludge: ask exit N in M ms · sources code 3, note 2,
   http 1 · agent X` (or stopped, timed out, did not start), never
   stderr.
6. The doctor: `$ kludge ask --help`, then `ask: available (agent X)`,
   `(agent: the chat's default; [search] ask_agent is empty)` or `ask:
   needs a newer Kludge`. The agent comes from the `KLUDGE_CONFIG_PATH`
   file, else `config export config`; only that key is kept. It never
   runs a real ask.
7. 6.11.0:
   - `server status --json`, with the text from the same answer or a
     second call as the fallback, mapped onto the text's
     `ServerStatus`;
   - `reembedding` is healthy (`re-embedding by the server: …`, `fix
     none needed`);
   - `"vectors": false` rows are `text_only`, tagged `text`;
   - a code search's own `index:` note is the code table's re-embed
     line;
   - `stderr_note` skips `embeddings: loaded …`.

### Files

- `src/sources/kludge/parse.rs`: `AskEvent` (`Done { agent }`,
  `Error`), `AskSource`, `ask_source(src, roots)`, `code_ref`,
  `http_ref_id`, `ask_known`, `ask_failure`, `ask_agent`,
  `server_status_json`, `Progress`, `VecTable::progress`,
  `EmbedCheck::{server, reembedding}`, `Scored::text_only`,
  `stderr_note` / `model_loaded`.
- `src/sources/kludge/run.rs`: `AskOut`, the ask's log line, `kg roots`
  for code sources, the footer line.
- `src/sources/kludge/mod.rs`: `Item::History`, `Item::AskSource`,
  `ask_nodes`, `last_answer`, `answer_node`, `ask_rows`, `ask_spans`,
  `copy_answer`, `history_spans`, `read_server_status`,
  `Found::text_only`, the run's stdin.
- `src/sources/kludge/doctor.rs`: `ask`, `agent_words`; `server` on
  `read_server_status`.
- `src/sources/kludge/tests.rs`: the fake's `ask` on stdin, `roots`,
  `old_ask`, the 6.11 status and check modes, the live
  `kludge_live_scratch_ask`. `src/app.rs`: the panel test.
- Fixtures (real, scratch paths shortened to `/tmp/pluck-scratch`):
  - 6.10.0: `kludge-ask.jsonl` (its text chunks rewritten),
    `kludge-ask-{help,usage}.txt`, `kludge-ask-no-agent{.jsonl,
    -stderr.txt}`, `kludge-ask-nothing{.jsonl,-stderr.txt}`,
    `kludge-ask-fallback-stderr.txt`, `kludge-config-search.toml`,
    `kludge-6.10-kg-roots.json`;
  - 6.11.0: `kludge-6.11-server-status{,-reembedding,-off}.json`,
    `kludge-6.11-server-status-reembedding.txt`,
    `kludge-6.11-embeddings-check-reembedding.json`,
    `kludge-6.11-kg-search-{fallback,partial}.json`,
    `kludge-6.11-notes-related-fallback{.json,-stderr.txt}`,
    `kludge-6.11-db-list.txt` (its first line from the moment of the
    re-embed).

### Tests

- Parsers: the ask events, refs, `ask_known`, `ask_agent`,
  `ask_failure`; 6.11's status JSON (idle, re-embedding, off, queued
  and waiting from kludge-99's rules) against the text of the same
  moment; the `reembedding` check; the fallback rows; `db list`.
- Fake runner:
  - the Ask row only on `Enter`, the question on stdin and never in
    argv;
  - the view, the footer, the source rows and what `Enter` and
    `Ctrl+Enter` do on each, `Last answer`;
  - no agent, nothing matched, the fallback note, stop and `Esc`, an
    older Kludge;
  - the doctor's `ask` line;
  - 6.11's status JSON, check and `text` tags.
- The panel (`app.rs`): typed at Kludge's top, `Ask: fibonacci` first,
  `Enter` into the run view, `Esc` back to the source rows.
- Live: `kludge_live_scratch_ask`, `kludge_live_scratch_embeddings`.

### Measurement

- Live ask, scratch store, echo agent: `Ask:` first, `ask --help` 14
  ms, the answer in 6.3 s, sources note 6, code 8, http 1, and each
  source row opening as decided.
  - llama3.2:1b: the first text at 1.2 s, all of it in 2.4 s.
  - No agent: exit 1 in 13 ms and the line above.
  - Stopped: `stopped · 0.3 s`.
- A scratch, isolated daemon (`PLUCK_HOME`, `PLUCK_ISOLATED=1`), `pluck
  doctor kludge` over its socket: `ask: available (agent echo)`,
  `server status --json` read during a re-embed. With no override
  file, `(agent: the chat's default; …)`. Nothing was typed into a
  panel.
- 6.11.0 live: the check view and the doctor said `re-embedding` while
  a scratch server converted; the code search had one re-embed line;
  the related search's fallback rows were tagged `text`.

### For 3.14.x

- `kludge ask --repo <root>` from a code root's row, and `--k`; not
  asked for yet.
- Kludge asks (kludge-99), all three done in Kludge 6.12.0 and adopted
  in 3.14.3 (below):
  - DONE: `http history show` could mask a response's secret headers
    and JSON fields as `http show` does (Pluck hides them by itself).
  - DONE: `config export config` could honour `KLUDGE_CONFIG_PATH`, or
    an `ask --json` dry flag could name the agent it would use, so the
    doctor need not read TOML. (Both: `ask --dry-run --json`, and
    `config export` honours the path.)
  - DONE: A code `source` event could carry the root's path (`root`),
    so no `kg roots` call is needed.

## 3.14.3: Kludge 6.12.0 (the three 3.14.0 asks, done)

kludge-99 shipped all three asks of 3.14.0 in Kludge 6.12.0 (protocol
still 19). Pluck adopts them and drops its workarounds where 6.12.0
makes them unnecessary; 6.10.0 and 6.11.0 keep the 3.14.0 paths.

### Facts (2026-11-05, Kludge 6.12.0)

Measured on a scratch store (`KLUDGE_DB_PATH`, `HOME`, `XDG_RUNTIME_DIR`
and `KLUDGE_CONFIG_PATH` in `$TMPDIR/pk3`): two fake notes, a fake code
root (`fakeproj`) from `kg index`, ollama's nomic-embed-text. The
requests (`http import --curl`, one Postman file) carried fake secrets
(`Authorization: Bearer fake-token-123`, `Cookie: sid=fake-cookie-222`,
`"password":"fake-body-pass-333"`, `?api_key=fake-query-key-111`); the
sends went to a throwaway `python3` server on 127.0.0.1:18081/18082
that answered with a fake `access_token`, `password`, `Set-Cookie` and
`X-Api-Key`. The agents: `echo`, and an `ollama` agent `aalpaca` on the
local llama3.2:1b (dry runs only). Config variants for `ask_agent =
"echo"`, `""` (chat default), `"x"` (missing) and `agents = []`.

- **`http history show <id>`** masks: `Authorization: Bearer ********`,
  `Cookie: ********`, `set-cookie: ********`, `x-api-key: ********`,
  and in both bodies `"password":"********"`, `"access_token":
  "********"`, in place (the same lines as `--reveal`). stderr: `http
  history: secret values masked (--reveal shows them)`, exit 0. No line
  when nothing was masked. `--reveal` shows everything, no stderr line.
- **`--json`**: `show` has `"masked": true|false`; the list's rows have
  `masked`, and a query's `snippet` is masked (`"[access_token]":
  "********"`). The plain list prints the stderr line too.
- **No query in the history.** The URL is stored without its query
  string (`http://127.0.0.1:18082/login`, while the server got
  `/login?api_key=…&page=2`), from a curl import and from a Postman
  `url.raw` alike, so the query masking could not be seen.
- **`http show`**: `?api_key=********`, `Cookie: ********`, an empty
  `X-Session-Token: ` left as it is; the request body's
  `"password":"fake-body-pass-333"` is not masked (it is in `history
  show`).
- **`ask --dry-run --json`** (no question, stdin never read, 9–14 ms):
  `{"type":"plan","agent":{"kind":"echo","name":"echo","source":"[search]
  ask_agent"},"embedder":{"backend":"ollama","model":"nomic-embed-text"},"budget":2000,"k":{"code":8,"http":3,"notes":6}}`,
  exit 0; `source` `chat default` with `ask_agent = ""`, `--agent` with
  `--agent aalpaca`; `--budget 0` gives `"budget":0`. No agent:
  `{"type":"error","message":"no agent configured: set [search]
  ask_agent or add an [[agents]] entry"}` alone, exit 1, `ask: …` on
  stderr; a missing one: ``no agent `x` in [[agents]] ([search]
  ask_agent)``. The plain form is four lines (`agent     echo (kind
  echo, from [search] ask_agent)`, `embedder`, `budget    2000 tokens`,
  `k         code 8  notes 6  http 3`).
- **`config export config`** prints the `KLUDGE_CONFIG_PATH` file (byte
  for byte) and says `config: from $KLUDGE_CONFIG_PATH <path>` on
  stderr, plus ` (missing: the built-in default)` without the file.
- **`ask - --json`**: code sources are `{"type":"source","kind":"code",
  "ref":"fakeproj:main.py:1-5  fibonacci","root":"/…/code/fakeproj",
  "score":0.6524}`; notes and http have no `root`. Echo agent: 2.9 s.

### Decisions

1. History: the text form, as before. Kludge masked it when its stderr
   says so (`parse::history_masked`): each `********` is a secret span,
   `masked by Kludge` dim below (`DetailState::Masked`). `Ctrl+e` runs
   `http history show <id> --reveal` (as `http show` is revealed);
   leaving or hiding masks it again. `Ctrl+c` copies the revealed entry
   through `copy_text(_, false)`. Pluck's own `secret_span` masking only
   for a Kludge that answered no dry run (`masks_history` false).
2. 6.12.0 is known from the dry run answering (a plan or its error),
   never from a version string: the same probe the Ask row needs.
3. The Ask row's hint: `Enter: ask <agent> from your notes, code and
   HTTP history`, `no agent configured: set [search] ask_agent (kludge
   config edit)`, or Kludge's missing-agent message. The probe runs on
   a thread when a question is first typed, with the profile flag, at
   most once a minute (and again after a profile change); `ask --help`
   when it gives no plan. It never sends a question.
4. The doctor: `$ kludge ask --dry-run --json`, then `ask: available
   (agent echo, echo, from [search] ask_agent)` or `ask:
   <ask_failure>`; else the 3.14.0 `ask --help` and TOML reading.
5. Code sources: `AskSource::root` first, `kg roots` only for a code
   source without one.
6. `http show` masking empty values: nothing relied on it (Pluck never
   parses `http show`, and `secret_span` skips empty values).

### Files

- `src/sources/kludge/parse.rs`: `AskSource::root`, `AskPlan`
  (`words`), `ask_plan`, `history_masked`; tests.
- `src/sources/kludge/mod.rs`: `DetailState::Masked`,
  `Payload::History`, `Payload::AskVerb`'s plan, `history_view`,
  `ask_plan` / `masks_history` / `ask_asked` (an `Instant`),
  `ask_verb_known` (the dry run first), `ask_hint`, `can_reveal` /
  `reveal_args` / `copy_detail` for a history entry.
- `src/sources/kludge/run.rs`: `kg roots` only without `root`.
- `src/sources/kludge/doctor.rs`: `ask` on the dry run, `ask_help` the
  fallback.
- `src/sources/kludge/tests.rs`: the fake's `v612` (dry run, history
  masking, `root`), the 6.12 tests, the live test's hint and history
  lines.
- Fixtures (real, scratch paths shortened to `/tmp/pluck-scratch`):
  `kludge-6.12-history-show{.txt,-stderr.txt,-reveal.txt,.json,
  -reveal.json}`, `kludge-6.12-history{,-reveal}.json`,
  `kludge-6.12-http-show.txt`, `kludge-6.12-ask-dry-run{.jsonl,.txt,
  -chat-default.jsonl,-no-agent.jsonl,-no-agent-stderr.txt,
  -missing-agent.jsonl,-missing-agent-stderr.txt}`,
  `kludge-6.12-config-export{,-missing}-stderr.txt`,
  `kludge-6.12-ask.jsonl` (its text chunks rewritten).

### Tests

- Parsers: `root`, `ask_plan` (ok, chat default, no agent, missing,
  the plain form, 6.10.0's usage error, 6.6.0), `history_masked`, the
  fixtures' masks against `--reveal`, `http show`'s empty value.
- Fake runner: a 6.12 history entry (masks only Kludge's, `Ctrl+e`
  with `--reveal`, masked again on `Ctrl+e` and on close, the copy's
  argv); an older one still masked by Pluck; `history_view` with
  nothing masked; a code source by its root with no `kg roots`, and
  6.10's with it; the hint for each dry run and for 6.10, once a
  minute; the doctor's line for each, with no `ask --help`, no `config
  export` and no real ask.
- Live: `kludge_live_scratch_ask` against 6.12.0.

### Measurement

- Live, scratch store, echo agent, `PLUCK_ISOLATED=1`: the hint `Enter:
  ask echo from your notes, code and HTTP history` (dry run 9 ms), the
  answer in 2.9 s (note 2, code 5, http 1), no `kg roots` call. The
  HTTP source: 4 of Kludge's masks hidden, `Ctrl+e` fetched it revealed
  (no mask left), `Ctrl+c` said `copied the history entry (revealed)`
  (isolated: no clipboard write), closing dropped it. Each code source
  opened at `<scratch>/code/fakeproj/<file>:<line>`.
- No agent: the hint `no agent configured: set [search] ask_agent
  (kludge config edit)`; the doctor `ask: no agent configured: …`.
  Missing agent: ``no agent `x` in [[agents]] ([search] ask_agent)`` in
  both.
- The doctor: `$ kludge ask --dry-run --json`, `ask: available (agent
  echo, echo, from [search] ask_agent)`.
- Not measured live: 6.10.0 and 6.11.0 (none installed); their paths
  are the fakes' and the 3.14.0 fixtures'.

### Kludge asks (kludge-99)

- `http history` drops the request's query string, so its secret query
  masking never shows; keeping the query (masked) would make the entry
  the request that was sent.
- `http show` does not mask a secret JSON field of the request body
  (`"password"`), while `http history show` does.

## 3.16.0: where Kludge opens (Ply 2.7.0)

Plan `docs/plans/pluck-ply.md` (shared with Issei). With Ply 2.7.0,
Open Kludge and a code hit's `Ctrl+Enter` (a search's, an answer's code
source) no longer type into a session: the level lists the Ply sessions
with a pane in the hit's root (`Item::Hit` now carries its `root`), the
other live ones, those on disk and a new session named after the root
(or typed), and `Enter` opens `kludge [<file>:<line>]` in a new tab
there (`ply run … --tab -- kludge …`, no `--keep`). There is no
in-Pluck choice for an edit. The place picked last for the root is
highlighted (config `run_places`, `kludge:<root>`). An older Ply keeps
3.8.0's typed rows, with a line saying what 2.7.0 does.

## 3.18.0: HTTP moves to the main menu

Plan `docs/plans/pluck-http.md`. Kludge's HTTP level is now its own
launcher entry, **HTTP** (the same tree engine with `Menu::Http`, its
own profile `http_profile`). Kludge's top keeps HTTP's place for one
release as a dim `HTTP moved to the main menu` row whose `Enter` opens
HTTP; remove it in 3.19. The Import curl form (`form.rs`) and the file
scan (`files.rs`) moved to `src/sources/http/`. Kludge's Profile is the
one Cloud uses (`kludge_profile`); the root search lists Kludge's note
titles, and HTTP's requests under HTTP.
