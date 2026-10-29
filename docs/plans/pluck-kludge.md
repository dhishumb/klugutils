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
