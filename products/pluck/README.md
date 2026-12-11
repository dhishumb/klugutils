# Pluck

One key to reach everything on macOS and Linux (X11): clipboard history, notes and
secrets, Kludge, HTTP, Issei, Ply, Tatami, containers and Artifactory, in a
**centred, keyboard-driven panel** that pastes any recent copy back into
the app you were in, with an **`xclip`-style command line** for the same
history — text, images and files alike. Pure Rust on [egui](https://github.com/emilk/egui);
history encrypted at rest; secrets in the Keychain. (Formerly Hoarder;
see [Migrating from Hoarder](#migrating-from-hoarder).)

```bash
echo hi | pluck            # copy (like pbcopy / xclip)
pluck paste -n 2           # print the third-newest item
pluck copy --image shot.png
pluck copy *.pdf           # files, pasted back into Finder as files
pluck ls                   # index, kind, age, preview
```

Press **`Ctrl+Shift+v`** anywhere for the panel: type to filter, `Up`/`Down`, `Enter` pastes.
Press **`Ctrl+Shift+Space`** for the launcher (Clipboard, Notes, Passwords,
Browser, and the Code, Data & cloud, Run and System groups; `Space` there
shows a jump key for every entry, and the footer says `Space jump keys` until
you type), **`Ctrl+Shift+n`** to jot a note, and pipe lines into **`pluck
menu`** to pick one from a script, dmenu-style.

## How it works

`launchd` keeps one `pluck daemon` running (clipboard watcher, store,
hotkeys, the hidden panel); the `pluck` CLI and the Settings window are
short-lived clients that talk to it over a private Unix socket
(`~/.pluck/pluck.sock`). One binary, three roles, picked by subcommand.

## Features

- **Centred panel** — `Ctrl+Shift+v` (rebindable) or `pluck show` opens a search
  palette on the monitor your cursor is on, a third of the way down, on
  any Space. It is as tall as its matches (up to 8 rows by default),
  with `TEXT · MEDIA · PINNED · SECRETS` tabs (images and files have
  their own tab) and a one-line footer of keys.
- **A launcher, too** — `Ctrl+Shift+Space` opens the panel one level up, on the
  main menu (3.22.0: grouped, named by what each entry does): **Clipboard**,
  **Notes**, **Passwords** (3.35.0: Yoink's logins; 3.36.0: `Enter` opens
  one, its fields hidden, `Enter` copies a field as a self-clearing
  secret and `Ctrl+e` shows it in place), **Browser**, then **Code** (repos, search code, ask,
  knowledge notes, open the editor), **Data & cloud** (cloud storage, databases, HTTP),
  **Run** (projects, containers, artifacts) and **System** (windows,
  processes, settings). Typing there searches everything at once, the old
  product names included (`kludge`, `issei`, `tatami`); `Enter`/`Right`
  opens, `Left`/`Esc` comes back. `Ctrl+Shift+v` still goes straight to
  the clipboard. Reading views (JSON, code, a run, an answer) open in an
  expanded, floating viewer; `Ctrl+Shift+m` keeps a kind compact.
- **Browser** — a jump list over Ermine, through `ermine-cli`, and your
  pull requests through `gh` (3.28.0): the top lists every tab and pane
  labelled as Ermine's `:jump` labels them (`t3`, `t3.2`, `w2:t1`;
  `Enter` goes to it), then **Pull requests** (Mine, Waiting on my
  review, My repos: every open one in your local clones, Orgs),
  **Bookmarks** (by folder) and **New tab**. Typing lists the Jira rows
  and `Open: …`, every tab and pane it matches, five bookmarks, five pull
  requests and a `Search Google: …` row per engine (Confluence once its
  address is in Settings); each word must appear in order (`work board`
  finds `Work/Jira/Board`), a leading `pr` lists only pull requests
  (`pr retry`, `#812`). On every row that opens a page `Enter` is a new
  tab, `Shift+Enter` a pane, `Ctrl+Enter` private. Pull requests are
  cached for 5 minutes; `Ctrl+r` refreshes (3.32.0: a full list of 100
  with text typed ends in `Search GitHub for "<text>"`, which `Enter`
  runs). Two characters typed at the
  main menu add the Search rows and three tabs, bookmarks and pull
  requests at most. Without Ermine, searches and pull requests open in
  the default browser.
- **Repos** (Code › Repos, 3.29.0) — browse a GitHub repository and
  grab files without cloning, through `gh`: recent repositories, your
  clones, a link from the clipboard, `owner/repo` or a link typed, or
  words to search GitHub. Inside, folders first; typing finds any file
  in the repository (`rout mod`); `Enter` previews a file in the code
  view (3.31.1: the view follows the cursor; the mouse scrolls it
  freely; 3.32.0: a repository opens on its top folder and loads each
  folder as you open it, every path being fetched the first time you
  type, the footer saying `indexing paths…`), `Ctrl+c` copies its text, `Ctrl+p` its raw link, `Shift+Enter`
  opens it on GitHub. 3.40.0: `/word` searches inside the repository's
  files with GitHub's code search (no clone, nothing downloaded; after a
  pause, one `gh` at a time, 30 files at most, the default branch only):
  each file's matching line, its fragments in the preview pane, `Enter`
  opens it at that line, `Esc` gives the tree back. Unreleased: `/word`
  searches your clone first (`git grep` at the open ref, line numbers,
  offline); without one, where GitHub has not indexed the code (it says
  so, not "nothing found"), `Fetch this repository to search it (26 MB,
  once)` downloads the ref into Pluck's cache on `Enter` and searches
  that; on the list, `/word` searches inside the highlighted
  repository; the `Enter` that ends `/word` searches at once and
  leaves the files as a list (the next opens one). `Space` marks, `Ctrl+s` saves into your terminal's
  folder, `~/Downloads/<repo>` or the last place (`Left`/`Right`), never
  overwriting unless `Ctrl+Enter`. `Ctrl+g` on a pull request opens its
  branch there; a GitHub link typed in Browser offers `Browse … in
  Repos`.
- **Big lists** (3.32.0) — a list draws only the rows on screen, so 70,000
  keys cost what 20 do, and a search over more than 5,000 entries runs on
  a worker thread, the footer saying `searching 70,000…`.
- **Notes** — `Ctrl+Shift+n` (or `pluck note`) opens the panel as a
  small editor: a label, `Enter`, the body; `Esc` or `Ctrl+Enter` saves,
  and it autosaves a second after you stop typing. The **Notes** source
  lists them: `Enter` opens one, `Ctrl+Enter` pastes its body,
  `Ctrl+n` new, `Ctrl+Backspace` delete. Encrypted in
  `~/.pluck/notes.json`, never evicted or cleared with the history.
  The body edits like a small editor (3.19.0; `Ctrl+/` lists the keys):
  find and replace (`Ctrl+f`, `Ctrl+h`), duplicate, delete and move
  lines, `Tab`/`Shift+Tab` indent, `Enter` keeps the indent, bullets and
  boxes, Format JSON (`Ctrl+Shift+f`), monospace per note, soft wrap,
  copy the line with nothing selected, the caret's line and column in
  the footer, and `Ctrl+Shift+e` to open it in Kludge (or `$EDITOR`)
  with every save coming back.
- **Tatami windows** — with the [Tatami](https://github.com/dhishumb/tatami)
  tiler installed, the **Tatami** source lists every workspace by name on
  every monitor with its windows under it, like its `Alt+o` overview:
  `Enter` shows a workspace or focuses a window, `Ctrl+m` moves a window
  to a workspace picked by name (a name no workspace has makes it),
  `Ctrl+Backspace` closes. `Ctrl+n` makes a workspace, `Ctrl+r` renames
  the highlighted one and `Ctrl+Backspace` twice deletes an empty one.
  An optional hotkey (off by default) opens it directly.
- **Containers** — with Podman or Docker installed, the **Containers**
  source lists the running containers (newest first) and a running
  Podman machine. `Enter` opens a shell inside the container in a
  terminal window, like ssh (Plyterm, Ghostty, kitty or Terminal, the
  first one installed, or the one set in Settings); `Ctrl+l` follows its
  logs; `Ctrl+s` stops it; `Ctrl+a` shows stopped containers too (it
  sticks), and `Enter` on a stopped one starts it. `Enter` on the
  machine row is `podman machine ssh`. The list refreshes every 2 s off
  the UI thread. An optional hotkey (off by default) opens it directly.
- **Kludge** — with Kludge installed (`kludge`
  in `PATH` or `~/.local/bin`), the **Kludge** source puts its command
  line in menus and submenus. **Ask Kludge…** (and typing at Kludge's
  top, or **Ask Kludge** in the root's search) runs the code search, the
  related (vector) note search and the text note search side by side on
  what you type and lists the hits grouped Code, then Notes, each tagged
  with its kind and score (`Code · function 0.76`, `Notes · related 0.79
  · text`); `Enter` opens one. When a search finds nothing or fails, a
  dim row says why (Kludge's own words: `nothing matches …`, `nothing
  indexed yet`, an embedder that does not answer); the code search's
  text hits still show when the embedder is down (`vectors unavailable:
  …; text matches only` above them), and a store being re-embedded says
  how far it is (`re-embedding notes/items …: 19% (77/404)…`). An
  embedding search's row opens **Check embeddings** on `Enter`: the
  embedder, each vector table `ok` or `MISMATCH`, the verdict and
  Kludge's fix (from Kludge 6.11.0 a store the server is re-embedding
  reads `re-embedding … 37% (153/403)…`, not a mismatch, and hits a
  search fell back to show `text` in place of a score). The first row
  is **Ask: *your question***: `Enter` there asks Kludge's agent
  (`kludge ask`, Kludge 6.10.0 or newer; one model call per question,
  never per keystroke; from 6.12.0 its hint names the agent, or says up
  front that none is configured), the answer streams into the panel
  (`Ctrl+k` stops it, `Esc` leaves it running, `Ctrl+c` copies it), and
  its sources become rows to open: code at its file and line, a note,
  an HTTP history entry (its secrets hidden until `Ctrl+e`; from 6.12.0
  Kludge masks them itself). The question goes on stdin and is never
  logged.
  Then **Profile** (the profile Cloud
  uses, and each profile's keys to look at, reveal, edit, add and
  delete), **Notes** (text and related search, the category tree), **Code
  index (kg)** (search, symbol, show, why, neighbourhood, links, hub,
  deps, roots, index; 3.20.0: the hits in colour, and a hit's lines
  browsed like a small read-only editor: a line-number gutter, light
  syntax colours for Rust, Python, JS/TS, Go, Java/Kotlin/C#, shell,
  TOML, YAML and JSON, the hit's line lit, blocks folded by indent,
  `Ctrl+f` find, `Ctrl+y` copy the line, `Ctrl+p` copy
  `repo/path:line`, `Ctrl+Shift+e` open Kludge at the line, `Alt+Down`
  the next hit; 3.21.0: the hit under the cursor previewed below the
  list, or beside it on a wide panel, its code numbered and coloured,
  with no call per cursor move, and hit paths that read file first,
  `main.rs:20-28  repo › src/…/`), **Cloud** (Login, which only stores
  credentials, Logout, S3, DynamoDB, Valkey, Vault, read-only; 3.21.0:
  an S3 object, a Valkey value and a DynamoDB item that are JSON shown
  formatted, a JSON string inside them formatted below, masks kept;
  3.31.1: at an S3 bucket or prefix, `*` and `?` typed are a wildcard
  over that folder's names, `*.json`, `report-2026*`, case ignored,
  never across a `/`, the first one listing the whole folder with `cloud
  s3 ls --all`; 3.32.0: a folder shows one page, its last row `More keys
  may follow: Enter lists the whole folder`, and a wildcard starting
  with text, `report-2026*`, lists only the keys that start with it, the
  whole folder in any case when none start so as typed),
  **DB** (each table's rows, filtered by key prefix, and a row's value,
  pretty JSON when it is JSON, Kludge's masked secrets hidden until
  `Ctrl+e`; read-only), a
  **Help** row in each, and **Open Kludge** (with Ply 2.7.0, in a new
  tab of the Ply session you pick, or with Ply 3.3.0 in a new pane next
  to the project's Ply pane; a code hit's `Ctrl+Enter` opens it at
  the line the same way, the sessions in its root first). Login, Logout
  and indexing run inside the panel, no terminal: their output streams into a run view
  (`Ctrl+k` stops one, `Esc` leaves it running).
  Levels load in the
  background; `Ctrl+r` reloads one. It complements the command line, it
  does not replace it. (HTTP moved to its own entry in 3.18.0; for one
  release Kludge's old HTTP row says so and opens it.)
- **HTTP** — with Kludge installed, the launcher entry beside Kludge is
  Kludge's HTTP (the same `kludge` CLI; `http_hotkey` opens it, empty by
  default): **Profile** (its own, `http_profile`; a config from before
  3.18.0 starts with Kludge's), **Collections** (the collections tree;
  `Enter` shows the request as it would be sent, secrets masked;
  `Ctrl+Enter` sends it, or runs a whole collection or folder; `Ctrl+c`
  copies it as curl), **Token presets** (fetch them), **History** (the
  last 50 sends, `Enter` shows one), **Providers** (below), **Import
  curl** (a form: the curl command you last copied, a preview of what
  Kludge will store, the collection, folder and request name, then
  `Ctrl+Enter` imports it and the panel shows the new request), **Import
  file…** (a Postman, Insomnia, OpenAPI, HAR or Bruno export, offering
  the recent ones in Downloads and Desktop), **Import from a link…**
  (3.24.0, Kludge 7.7.0: an OpenAPI or Swagger link such as
  `http://localhost:8000/docs`; a 401 or 403 offers your token presets or
  Paste a token, hidden, sent on stdin and never saved; then `Enter` opens
  the collection) and **Help**.
  A send's view lists the status line, then each response header on its
  own line, then the body: JSON (by its content type, or because it
  parses) is pretty-printed with two-space indent, keys in the order
  they came, and coloured in muted tones (keys, strings, numbers,
  `true`/`false`/`null`, punctuation); a body over 2 MB, or one that is
  not JSON, shows as it came. Secret headers and secret-named JSON
  fields stay `••••••••` until `Ctrl+e`. `Ctrl+c` copies the body as
  received, `Ctrl+j` copies it pretty-printed; both are kept out of the
  clipboard history when anything was masked.
  **Edit and send** (`Enter` on a request since 3.30.0, or
  `Ctrl+Shift+Enter`; Kludge 7.3.0 or newer): a form with the method,
  URL, the request's headers (a row each; `Ctrl+n` adds one,
  `Ctrl+Backspace` removes one; the collection's own headers listed
  read-only) and the body (pretty when JSON). `Ctrl+Enter` sends it once
  with only what you changed (`kludge http send --edit -`, the changes
  on stdin; nothing changed: as saved); nothing is saved to Kludge.
  `Ctrl+d` shows the request as sent (`http show`: `{{KEY}}` resolved,
  secrets masked until `Ctrl+e`); `Esc` there is the form again, as you
  typed it. With an older Kludge, `Enter` shows the request as sent. A
  secret stays `********`: left as it is, Kludge keeps the
  saved one; a field that still holds a mask cannot be edited here
  ("this field holds a secret; edit it in Kludge"). Kludge's refusal
  shows under the form. With Kludge 7.7.0 its first row is **Auth**:
  `Left` and `Right` pick as saved, another token preset, or Paste a
  token (hidden; the token you copied last is already in it), for this
  send only; the `Authorization` header is then dim, "set by Auth".
  **Providers** (Kludge's "adapt" runprovider bodies, from Valkey; needs
  the Cloud addon): type to filter the names; `Enter` (3.31.0, Kludge
  7.3.0) opens the runprovider request in Edit and send with the
  provider's body, titled `provider-001 · body from the saved entry` (or
  `the schema`); `Ctrl+Enter` there sends it (`--provider <name> --edit
  -`, only what changed), and `Ctrl+s` saves the body, only the body, as
  the provider's entry (`http providers save <name> -`, Kludge 8.4.0;
  over a saved entry, a second `Ctrl+s` replaces it and `Esc` keeps it);
  sending never saves; `Ctrl+d` shows the body as Kludge fills it.
  `Ctrl+Enter` on the row sends the runprovider request with it
  (`--provider`) at once, into the same send view. The
  runprovider request is the one in your collections whose URL ends in
  `runprovider`; with more than one, the first row picks it, kept per
  profile. Anything in a collection named `REAL AWS` needs `Ctrl+Enter`
  twice within 3 s. In the Clipboard, `Ctrl+i` opens the Import curl
  form on a copied curl command; `pluck import-curl` opens it from a
  terminal.
- **Issei** — with Issei 1.4.0 or later installed (`issei` in `PATH` or
  `~/.local/bin`), a launcher entry is your Issei store:
  **Projects** (each project's apps; `Enter` shows an app's dir, sample,
  port per env and run / test / debug commands; `Ctrl+c` copies a
  project's root), **Env** (project › local, dev, qa, prod › app › its
  keys, masked until `Ctrl+e`; `Enter` edits a value in the search
  field, `Ctrl+n` adds a key, `Ctrl+Backspace` twice deletes one, `Ctrl+c`
  copies the real value; values go to Issei on stdin, never on a command
  line), **Run** (3.24.0: a row per saved profile and per project, the
  env on the row as its tag; `Left` and `Right` change it, `local → dev
  → qa → prod` (3.48.0, Issei 6.0.0: the project's own envs, `local →
  dit → xq1 → prod`), remembered per row; `Enter` runs it, `Ctrl+t` tests it,
  `Shift+Enter` debugs it (3.25.0, Issei 3.0.0, Kludge 8.0.0 and Ply 3.5.0: a
  tab in the Ply session `debug`, Issei on the right, Kludge on the left
  attached to each app's debugger; a chooser picks which apps, `Space`
  debug or run; 3.47.0: when Issei's editor is not Kludge, VS Code say,
  no Kludge opens and Pluck says where to attach from that editor,
  opening it at the project when Issei's *open editor on debug* is on;
  3.48.0: Issei's pane is kept when Issei ends, its reason on screen,
  Kludge 8.15.0 opens the app's entry file and is told when an app
  ended and why, a Debug again keeps the project's one Kludge pane and
  attaches it to the new run, and a program listed twice is debugged
  once; 3.49.0: in the Ply session `issei`, the tab `debug - <name>`;
  3.50.0: never split, Kludge or a terminal editor in a tab of its own,
  `kludge - <name>` / `editor - <name>`, each tab one full-size pane):
  3.49.0, Run works like Debug: with Ply, `Enter` runs it in the Ply
  session `issei` (made when missing), in its own tab `run - <name>`
  (`test - <name>` for `Ctrl+t`; a profile named like a project is
  `<name> (profile)`), no question first; a new tab when its last run
  ended, the ended pane closed once it is open, so no dead panes pile up
  and nothing is split (3.50.0), and
  `Enter` on a row whose tab runs it goes there instead of starting a
  second copy (the footer says so). The pane stays when the run ends,
  its last lines on screen. The row's tag says what its tab does
  (`local · run: running 3 m`); `Ctrl+k` on the row stops it through Ply
  (SIGHUP, so Issei puts the `.env` files back), `Ctrl+g` goes to it,
  `Ctrl+o` shows its details. There is no list of past runs. A launch
  from Pluck always passes `--force`: a pre-flight warning never stops
  it (Issei 6.1.0 stops only on an error, and no longer on the app's
  values: the app says what it misses). **Sync dependencies** (3.49.0,
  Issei 6.1.0) lists each app Issei names a command for (`uv sync`,
  `npm install`, `cargo fetch`, `go mod download` …, from the files in
  its folder): the hint and `Ctrl+o` show the exact command, `Enter`
  runs it in the session `issei`, tab `sync - <project>/<app>`, its pane
  kept so the output can be read (3.50.0: not for a project with a root
  Makefile). **Make targets** (3.50.0, Issei 7.1.0): a project with a
  `Makefile` in its root lists `make <target>` rows under it in All
  projects (the hint its `## description`); `Enter` runs `make <target>`
  in the root, in the session `issei`, tab `make - <project>: <target>`,
  its pane kept for the output; `Enter` again while it runs goes there,
  `Ctrl+k` stops it, `Ctrl+g` goes to its tab. Without Ply (or below 2.7.0) a run
  happens here in Pluck: a run view that
  keeps going when you leave it or hide the panel; the row says `running
  3 m · 3 up`, `stopped` or `failed`; `Ctrl+k` stops it with one SIGTERM,
  so Issei stops the apps and puts the `.env` files back; prod asks for a
  second `Enter` (`Esc` cancels); with Issei 2.1.0 the view names each app's venv (dim
  `venv ~/src/app/.venv (found in ~/src/app)`, `venv none` for a Python
  app without one) and an import error's reason whole, with the `issei
  app set … --venv <path>` that fixes it; **Restore after a crash** lists the runs a killed launch
  left open, alive or dead, then restores them on a second `Enter`),
  **Stories**
  (`Enter` shows one, `Ctrl+Enter` puts its repos on their feature
  branches, `Ctrl+c` copies its URL; with Issei 3.1.0 your open Jira
  issues that are not stored yet follow your stories, fetched on a
  thread each time you enter, hint `Jira · In Progress · not added`,
  and `Enter` adds one; with no Jira token a grey `Jira: …` row whose
  `Enter` opens Token › Settings), **Lint** (errors first),
  **Doctor**, **Token** (Issei 2.2.0: the work token's status, Refresh,
  Test, its secrets set on stdin only, Clear…, and the work Settings),
  **Help**, and **Open Issei** (Issei's TUI in a new tab of
  the Ply session you pick). With Issei 1.8.0, an app's **Env policy**
  (`replace`, `issei-wins`, `project-wins`, or inherit Issei's setting)
  is set under Projects, each launch's hint names the policy it will
  use, `Ctrl+p` picks a one-off one for the next launch, and the run
  view says what was kept. A run view keeps the panel's height and
  follows its output (`Home`, `End`). A launch gets a PATH with your tool directories
  (`~/.local/bin`, `~/.cargo/bin`, nvm's node, Homebrew), since the
  daemon's own is launchd's; `issei_path` in `config.json` sets it (or
  Issei 1.6.0's own `launch_path` setting).
  Quitting Pluck, or launchd stopping it, stops a running launch first;
  with Issei 1.6.1 the daemon restores at start what a launch whose
  issei died left behind (only those runs, by id).
  An older Issei's levels say `needs a newer Issei (1.4.0 or later)`.
- **Artifactory** — the last launcher entry lists what was deleted into
  Artifactory's trash can under your package prefixes (`artifactory_alias`,
  e.g. `xxx-xxxx-`; `-`, `_` and `.` count as the same, so an sdist and
  its wheel pair up), from the repository you name (`artifactory_repo`,
  e.g. `pypi-prereleases-local`: only `auto-trashcan/<repo>/` is read,
  which a login that is not an admin may need): one row per package with its count of deleted
  versions and the newest deletion, then its versions, newest deletion
  first, each with its files (`tar.gz · whl`, or which one is missing),
  when and by whom it was deleted and its repo. `Enter` shows each
  file's original path, size and deleted time; **`Ctrl+Enter` twice
  within 3 s restores that version only**, its `.tar.gz` and `.whl`
  together, each back where it was deleted from. Each file's outcome is
  reported (restored, already gone from the trash can, already at the
  target, not allowed), and the list is read again. **Update
  credentials** takes your user ID, then your password, API key or
  identity token, in the search field (the password as dots); they are
  kept encrypted in `~/.pluck/artifactory.json`, never logged and never
  on a command line (Pluck runs `/usr/bin/curl` with its config on
  stdin). **Test connection** checks the server, the login, the trash
  can and AQL, and names each URL it tried; when your instance refuses
  AQL, Pluck lists the trash can's files instead. Set three things in
  Settings › Artifactory, in this order: **Base URL** (`artifactory_url`,
  e.g. `artifactory.example.com`; `https://` is assumed, and a URL that
  does not end in `/artifactory` is tried as typed, then with
  `/artifactory`, where a JFrog Platform host keeps the API),
  **Repository** (`artifactory_repo`) and **Package prefixes**
  (`artifactory_alias`); the last two take a comma-separated list.
- **Hidden until you reveal** — tokens, auth headers and cookies in a
  response, a request's secrets and your clipboard Secrets show as
  `••••••••abcd` until `Ctrl+e`; `Ctrl+c` copies the real value, and
  Pluck's history never records it.
- **Nested menus** — a source can have levels: `Enter` or `Right` opens
  a group, `Left` or `Esc` goes back up one level with the row you were
  on still highlighted, the search field shows where you are (`Search
  HTTP (local) › Collections › cfaas-local`), and typing searches everything
  loaded below the level.
- **`pluck menu`** — dmenu over the panel: `ls | pluck menu` shows the
  lines, prints the one you pick (exit 0) or nothing on `Esc` (exit 1).
  The lines are never stored or logged.
- **Paste where you were** — selecting an item pastes it into the app
  you came from (needs Accessibility on macOS; without it the item goes
  to the clipboard, focus goes back, and the footer says `Cmd+v to paste`).
- **Text, images and files** — screenshots and copied images are kept as
  encrypted PNGs with thumbnails; Finder files as their paths.
- **Command line** — `pluck copy` / `paste` / `ls` / `rm` / `pin` /
  `clear` / `show` / `status` / `settings` / `daemon …`, table below.
- **Pins, names, slots** — `Ctrl+p` pins an item (never evicted), `Ctrl+n` names
  it, `Ctrl+1`–`Ctrl+9` binds it to a slot pasted by `Ctrl+Shift+1`–`Ctrl+Shift+9` without
  opening the panel.
- **Secrets** — `Ctrl+s` moves a text item into the macOS Keychain; only its
  label stays on disk (encrypted). Password-manager copies are never
  recorded.
- **Control everywhere, written out** — `Ctrl+Shift+v`, `Ctrl+Shift+c`,
  `Ctrl+Shift+Space`, `Ctrl+Shift+p` and the slots work from any app;
  `Ctrl+p`, `Ctrl+s`, `Ctrl+n` inside the panel (Cmd works there too).
  Hints say `Ctrl+`, never the ⌃ glyph.
- **Supervised** — the LaunchAgent restarts the daemon within 5 s of any
  exit; files are written atomically, the log survives restarts, and
  `pluck status` shows how often it restarted.
- **Tiling window managers leave the panel alone** — it is an
  `AXFloatingWindow` above the tiles (see [Tilers](#tiling-window-managers)).

## Install

A private repo: clone it and build on your own machine. There are no
release downloads and no CI. **Requires Rust 1.85+** from
[rustup.rs](https://rustup.rs) and the Xcode command line tools.

```bash
git clone https://github.com/dhishumb/pluck.git
cd pluck
./scripts/install.sh
```

`install.sh` builds the release binary, assembles and signs
`/Applications/Pluck.app` (`~/Applications` when `/Applications` is not
writable; `APP_DIR` picks another), links `~/.local/bin/pluck` to the binary
inside it, retires a Hoarder install if there is one, installs and
starts the LaunchAgent (`pluck daemon install`), and checks that
`pluck status` says `running`. It signs with a local self-signed
certificate (`pluck-codesign`, created on the first run with one
password prompt), or with `klugutils-codesign` once klug has made that
one certificate for every product (`SIGN_IDENTITY` names another;
`PLUCK_CODESIGN_CERT` still wins), so the Accessibility grant and
Keychain access survive upgrades. Once it is installed, the build is deleted (`cargo clean`, and
the `dist/Pluck.app` copy): build it, install it, keep nothing else;
`KEEP_BUILD=1` keeps `target/` for the next build. `./scripts/install.sh
--help` lists the knobs (`PREFIX`, `SKIP_BUILD`, `KEEP_BUILD`,
`PLUCK_SKIP_CODESIGN`, `PLUCK_SKIP_MACAPP`, …).

```bash
pluck --version       # pluck 3.6.0
pluck status          # running, pid, items, Accessibility, agent, restarts
```

**First run:** macOS asks for **Accessibility** for Pluck (System
Settings → Privacy & Security → Accessibility) — the prompt appears when
the daemon starts or on the first paste. Until you allow it, a picked
item lands on the clipboard and you press `Cmd+v`.

Upgrade: `git pull && ./scripts/install.sh --upgrade` (restarts the
daemon on the new build). Pluck's folder is `~/.klugutils/data/pluck`
(`PLUCK_HOME` wins). Moving `~/.pluck` there (`--migrate`) ended with
klugutils tag `last-migrate`: while `~/.pluck` is still a real folder and
the new one is missing, every install mode refuses, changing nothing, and
says `pluck: moving files from the old folder ended with klugutils tag
last-migrate. Check out that tag, run ./klug update there, then come back
to main.` Uninstall: `./scripts/uninstall.sh` (keeps
the data folder); `--purge` also deletes the data, the old `~/.hoarder`,
`/Applications/Hoarder.app` and the Secret values in the Keychain (asks
first; `--yes` skips the question). `./scripts/make-dmg.sh` packs
`dist/Pluck-<version>.dmg` for a Mac that won't build from source (only
the .dmg is kept).

### Migrating from Hoarder

`install.sh` (either mode) removes a Hoarder install completely, in two
steps. Before the daemon starts it stops Hoarder, unloads its
LaunchAgents (`Hoarder`, `com.dhishumb.hoarder`), removes the 1.x login
item and every copy of `hoarder` (`~/.local/bin`, `/usr/local/bin`,
`~/.cargo/bin`). The first time the Pluck daemon starts it copies
`~/.hoarder` into `~/.pluck`: the key, history and pins, image blobs,
secret labels and settings (a 1.0-era `~/Library/Application
Support/Hoarder` is copied to `~/.hoarder` first). Then the installer
runs `pluck migrate`, which moves the Secret values from the `Hoarder`
to the `Pluck` keychain service (macOS may ask once per secret), and
deletes `Hoarder.app`, `~/.hoarder`, the Application Support folder,
the old keychain entries, the `hoarder-codesign` certificate, the old
Accessibility grant and macOS's caches for the old bundle id. The data
goes only when `~/.hoarder/MIGRATED-TO-PLUCK` says nothing was skipped,
the keychain entries only when no secret still points at them;
otherwise the installer says what it kept and a later `install.sh
--upgrade` finishes the job. `PLUCK_KEEP_HOARDER=1` stops Hoarder but
deletes nothing. Details in the
[changelog](CHANGELOG.md#migrating-from-hoarder).

## Command line

| Command | What it does |
| --- | --- |
| `pluck copy` | Store stdin as text and put it on the clipboard (`pbcopy`). `echo hi \| pluck` is the same. |
| `pluck copy --image [FILE.png]` | Store a PNG from stdin or the file. |
| `pluck copy FILE...` | Store files (as absolute paths); pasting into Finder copies them. |
| `pluck paste [-n N]` | Print item N (0 = newest): text as-is, images as PNG bytes, files one path per line. |
| `pluck paste --image > out.png` | The newest image. `--clipboard` puts the item on the clipboard instead. |
| `pluck ls [-n N]` | `index  kind  age  preview`, newest first. |
| `pluck rm N` · `pluck pin N` · `pluck clear` | Remove item N · pin/unpin it · remove every unpinned item. |
| `pluck show` | Open the panel. A bare `pluck` in a terminal does the same. |
| `pluck note` | Open the panel as the note editor on a new note. |
| `pluck import-curl` | Open the panel on the Import curl form (Kludge), with the newest curl command you copied in it. |
| `pluck doctor kludge` | Run Kludge's calls (`--version`, `kg roots`, `kg search`, `notes ls`, `http ls`) from the daemon and from the terminal: exit codes, times, stderr, sizes, whether Pluck reads each answer, and the environment; then one line each for `kludge embeddings check` (verdict, embedder, mismatched or re-embedding tables), `kludge server status --json` (running, embedder, re-embed) and `kludge ask --dry-run --json` (available, and the agent, its kind and where it was chosen; with Kludge 6.10.0 or 6.11.0 `kludge ask --help` and `[search] ask_agent`; never a real ask). Never a note's or code's text. Kludge › **Check Kludge** shows the same in the panel. |
| `… \| pluck menu [--prompt TEXT]` | Pick one of stdin's lines in the panel; prints it (exit 0), or nothing on `Esc` (exit 1); errors exit 2. From a terminal, opens the launcher. |
| `pluck status` | Running? pid, uptime, counts, hotkeys, whether macOS grants Accessibility, the LaunchAgent, restarts. |
| `pluck settings` | The Settings window (also: Spotlight → Pluck). |
| `pluck daemon install\|uninstall` | Write and load / unload and remove the LaunchAgent (launch at login, restart on crash). |
| `pluck daemon start\|stop\|restart\|status` | Control the daemon through launchd. `stop` unloads the agent so it stays stopped until the next login. |

Usage errors exit 2, other failures 1 (`pluck menu`: 1 is a cancel, 2
any failure). Secrets are not reachable from the
command line.

## Keys

**`Ctrl+Shift+h` tucks the panel away**, in every view, with everything
kept (a run keeps going); `Ctrl+Shift+h` again, from any app, brings it
back as it was. Each view's footer says so in its right corner
(`Ctrl+Shift+h tuck away`; in the header's corner when the view's keys
fill the footer), the Help (`Ctrl+/`) lists it second among the shared
keys, and Settings › Hotkeys shows it.

| Key | Where | Action |
| --- | --- | --- |
| `Ctrl+Shift+h` | panel, any view | Tuck it away with everything kept (a run keeps going); `Ctrl+Shift+h` again or `Ctrl+Shift+v` brings it back as it was |
| `Ctrl+Shift+v` | anywhere | Toggle the panel (Clipboard); open behind another app: bring it back; tucked away: back as it was |
| `Ctrl+Shift+Space` | anywhere | Open the launcher: Clipboard, Notes, Passwords, Browser, Code, Data & cloud, Run, System; again (or `Space` with nothing typed): jump keys, one letter per entry |
| `Ctrl+Shift+a` | anywhere | Open Browser directly (3.35.0 default) |
| `Ctrl+Shift+y` | anywhere | Open Passwords directly, when `yoink` is installed (3.35.0) |
| `Ctrl+Shift+p` | anywhere | Open Processes directly |
| `Ctrl+Shift+n` | anywhere | New note (the panel as a note editor) |
| `Ctrl+Shift+c` | anywhere | Copy in the current app (each press logs sent, not permitted or failed; never the text) |
| `Ctrl+Shift+1`–`Ctrl+Shift+9` | anywhere | Paste slot N without opening the panel |
| type / `Up` `Down` / `Enter` | panel | Filter / move / paste the item |
| `Tab` | panel | Text → Media → Pinned → Secrets |
| `Ctrl+p` · `Ctrl+n` · `Ctrl+s` | panel (Clipboard) | Pin · name · save as a Secret |
| `Ctrl+1`–`Ctrl+9` | panel | Bind the item to slot N |
| `Ctrl+Backspace` | panel | Delete the item |
| `Ctrl+,` | panel | Open Settings |
| `Ctrl+/` | panel | Help: every key above, as rows you filter by typing (`Esc` clears, then closes); the note editor keeps `Ctrl+/` for its editing keys. Also in Settings › Help |
| `Esc` | panel | Close (in a source opened from the launcher: back). Clicking elsewhere leaves the panel open (3.22.1) |
| `Ctrl+Shift+h` | anywhere, only while something is tucked | Bring it back as it was, even after another view opened meanwhile (3.25.3) |
| `Enter` / `Right` · `Left` | launcher | Open a source or a group · back one level |
| `Enter` · `Ctrl+Backspace` | Processes | SIGTERM · SIGKILL the process; the panel stays open |
| `Enter` / `Tab` · `Shift+Tab` | note editor | Label → body · body → label |
| `Ctrl+Enter` · `Esc` | note editor | Save and close (`Esc` from the Notes list: save and back) |
| `Enter` · `Ctrl+Enter` · `Ctrl+n` · `Ctrl+Backspace` | Notes | Open · paste the body · new · delete |
| `Enter` · `Ctrl+m` · `Ctrl+Backspace` | Tatami | Show the workspace or focus the window · move the window to a workspace by name (a new name makes it) · close the window |
| `Ctrl+n` · `Ctrl+r` · `Ctrl+Backspace` | Tatami | New workspace (named in the search field) · rename the workspace · delete it (twice; Tatami refuses one with windows) |
| `Enter` · `Ctrl+l` · `Ctrl+s` | Containers | Shell in the container (a stopped one: start it) · follow its logs · stop (a stopped one: start) |
| `Ctrl+a` | Containers | Show stopped containers too, or running only again (saved) |
| `Enter` | Containers, `podman machine` row | `podman machine ssh` into the VM |
| `Enter` · `Ctrl+Enter` · `Ctrl+c` · `Ctrl+t` · `Ctrl+Shift+e` | HTTP, a request | Open it ready to edit (Edit and send, 3.30.0, Kludge 7.3.0; older: the request as sent, `http show`; `Ctrl+Shift+Enter` does the same) · send at once, in the panel · copy as curl · copy its token · open it in Kludge (7.4.0: the request; before, the tab) |
| `Enter` · `Ctrl+Enter` | HTTP, a flow or **As saved** (Kludge 8.1.0) | Open it ready to edit, filled from the flow (3.30.0; `Shift+Enter` does the same) · send with it at once |
| `Ctrl+c` · `Ctrl+j` · `Ctrl+e` | HTTP, a send's view or a provider's body | Copy the body as received · copy it pretty-printed · show the masked values |
| `Up` `Down` · `Left` `Right` · `Enter` · `Ctrl+-` `Ctrl+=` · `Ctrl+f` · `Ctrl+y` · `Ctrl+p` · `Ctrl+Shift+e` | a JSON body (any view since 3.21.0; `Ctrl+o` shows a clipboard item or a note read-only) | Move the cursor line · fold or go up, unfold or go down · fold or unfold · fold all, unfold all · find · copy the value (masked) · copy its jq path · open it in Kludge (masked) |
| `Up` `Down` (`Shift`: select) · `Left` `Right` · `Ctrl+f` · `Ctrl+y` · `Ctrl+p` · `Ctrl+c` · `Ctrl+Shift+e` · `Alt+Down` `Alt+Up` | a code hit's lines (Kludge › Code index) | Move the cursor line · fold a block or go up, unfold or go in · find · copy the line (or the lines selected) · copy `repo/path:line` · copy all the code · open Kludge at the cursor's line · the next or previous hit |
| `Tab` `Shift+Tab` · `Left` `Right` · `Ctrl+n` · `Ctrl+Backspace` · `Ctrl+Enter` · `Ctrl+d` · `Esc` | Edit and send form | Next or previous field · on Auth, its choice (Kludge 7.7.0) · add a header · remove the header · send once (nothing saved; nothing changed: as saved) · the request as sent (3.30.0; `Esc` there is the form again, as typed) · back |
| `Enter` · `Ctrl+Enter` · `Ctrl+o` | HTTP › Providers, a provider | Open the runprovider request ready to edit, with its body (3.31.0, Kludge 7.3.0; older: its body, formatted) · send the runprovider request with it at once · its last send |
| `Ctrl+Enter` · `Ctrl+s` · `Ctrl+d` · `Esc` | Edit and send form, a provider's (3.31.0) | Send once (`--provider`; nothing changed: as Kludge fills it) · save the body as the provider's entry (Kludge 8.4.0; over a saved entry: `Ctrl+s` again replaces it, `Esc` keeps it) · the body as Kludge fills it · back |
| `Enter` · `Ctrl+c` | HTTP › Token presets, a preset | Fetch it and show it (hidden) · fetch and copy it |
| `Ctrl+Enter` · `Ctrl+o` | HTTP, a collection or folder | Run it (`http run`), in the panel · its last run |
| `Enter` · `Ctrl+Enter` | HTTP › Import file… | Import the file or folder · a Bruno folder, kept linked |
| `Enter` | HTTP › Import from a link… | Import the link; after a 401 or 403, with the preset picked or a pasted token (hidden, on stdin); on the result, open the collection |
| `Ctrl+i` | Clipboard, a curl command | The Import curl form, on it |
| `Tab` `Shift+Tab` · `Up` `Down` · `Enter` · `Ctrl+Enter` · `Esc` | Import curl form | Next or previous field · a suggestion (`Tab` picks it) · newline in the command, next field elsewhere · import · cancel |
| `Enter` · `Ctrl+c` · `Ctrl+e` · `Ctrl+n` · `Ctrl+Backspace` | Kludge, a profile's key | Edit its value · copy the value · reveal or hide the values · new key · delete (press twice) |
| `Enter` · `Ctrl+Enter` · `Ctrl+c` · `Ctrl+o` | Kludge, Ask Kludge… › Ask: *question* | Ask (`kludge ask`), the answer streaming in the panel, then the answer again · ask again · copy the answer · the answer |
| `Ctrl+k` · `Esc` · `Ctrl+c` | Kludge, an answer streaming in | Stop it · back, leaving it running · copy the answer so far |
| `Enter` · `Ctrl+Enter` | Kludge, an answer's source row | Its lines, the note or the HTTP history entry · (code) open Kludge at the file and line |
| `Enter` | Kludge, a search's dim `Enter: check embeddings` row | Run `kludge embeddings check` in the panel |
| `Enter` · `Ctrl+Enter` · `Ctrl+c` | Kludge, code search hit | Its source (`kg show`) · pick where to open Kludge at the line (a new Ply tab) · copy `path:line` |
| `Ctrl+o` | Kludge row · Clipboard secret | The row's last run · view the secret (hidden) |
| `Enter` · `Ctrl+c` | Issei, a project · an app | Open it · copy the project's root · (an app) its details |
| `Enter` · `Ctrl+c` · `Ctrl+e` · `Ctrl+n` · `Ctrl+Backspace` | Issei, Env › a key | Edit its value · copy the value · reveal or hide the project's values · new key · delete (press twice) |
| `Enter` · `Ctrl+t` · `Shift+Enter` · `Left` `Right` | Issei, Run › a project or a profile | Run it in the env on the row: its tab `run - <name>` in the Ply session `issei` (3.49.0; going to it when it runs there), or in the panel without Ply (prod: press twice, `Esc` cancels) · test it · debug it in its tab `debug - <name>` (Issei 3.0.0, Kludge 8.0.0, Ply 3.5.0) · the env, remembered |
| `Ctrl+k` · `Ctrl+g` | Issei, Run › a project or a profile | Stop what its tab runs (SIGHUP through Ply; Issei puts the `.env` back) · go to its tab (Ply 3.2.0) |
| `Enter` · `Ctrl+o` · `Ctrl+k` | Issei, Run › Sync dependencies › an app | Run Issei's command for it in its tab `sync - <project>/<app>` (3.49.0, Issei 6.1.0; going to it while it runs) · the exact command · stop it |
| `Enter` · `Ctrl+k` · `Ctrl+g` · `Ctrl+o` | Issei, All projects › a project › `make <target>` | Run `make <target>` in the project's root in its tab `make - <project>: <target>` (3.50.0, Issei 7.1.0; going to it while it runs) · stop it · go to its tab · the command |
| `Space` · `Enter` | Issei, the debug chooser | Debug or run the app · start the Debug tab |
| `Enter` · `Ctrl+u` · `Ctrl+o` | Passwords, a login | Open it (3.36.0) · copy the username · open the site, then copy the password |
| `Enter` · `Ctrl+e` | Passwords, a field of an open login | Copy it (a hidden one as a self-clearing secret; Site opens the site and copies the password) · show a hidden field in place or hide it again (hidden by itself after 30 s, on leaving, on the panel hiding) |
| `Ctrl+o` · `Ctrl+p` | Issei, Run › a project or a profile | Its tab's details (what it said, why it failed), else its last run here · a one-off env policy for the next launch |
| `Enter` · `Ctrl+Enter` · `Ctrl+c` | Issei, a story | `story show` · Branch in Kludge's Git tab (Issei 3.0.0; before, `story prep` in the panel) · copy its URL |
| `Enter` · `Ctrl+Enter` | Artifactory, a deleted version (or its detail) | Its files: original path, size, deleted time · restore that version only (press twice within 3 s) |
| `Enter` | Artifactory, Update credentials | Your user ID, then your password or API key, in the search field |
| `Up` `Down` `PageUp` `PageDown` `Home` `End` · `Ctrl+c` · `Left`/`Esc` | detail view | Scroll (`End` in a run view: follow its output) · copy the text (the real values) · back |
| `Ctrl+e` · `Ctrl+k` | detail view | Reveal or hide its secrets · stop a running run |
| `Ctrl+r` | Kludge, Issei, Artifactory | Load the level again |

Everything is on Control, also on Windows. Full reference:
[User Guide](docs/USER_GUIDE.md).

## Settings

Open **Pluck** from Spotlight or Finder, run `pluck settings`, or press
`Ctrl+,` in the panel: a normal window with a Dock icon while it is open.
General (launch at login, paste on select, trim line breaks), Capture
(history size, text and image caps, skip password-manager copies,
pause), Hotkeys, Containers (show stopped containers, the terminal a
shell opens in), Kludge (the profile), Artifactory (the base URL, the
repository and the package prefixes), Appearance (theme, colours, panel width and rows),
Daemon (status, Restart, Quit, Open log), About. Every change applies to
the running daemon at once.

## Tiling window managers

The panel reports the `AXFloatingWindow` subrole and sits at the
floating window level, so tatami, yabai and AeroSpace do not tile it and
it draws above the tiles. Nothing to configure. If you want a
belt-and-braces rule anyway, match the panel by its title only; the
Settings window (`Pluck Settings`) is a normal app window and should be
tiled.

```toml
# tatami config.toml
[[rules]]
app_id = "com.dhishumb.pluck"
title_regex = "^Pluck panel$"
ignore = true
```

## Files

Everything lives under `~/.pluck/` (`$PLUCK_HOME` overrides it, for
tests and scratch daemons):

| File | Contents | Encrypted |
| --- | --- | --- |
| `config.json` | Settings | no |
| `items.json` | Every item, newest first; pinned ones flagged | yes |
| `blobs/<id>.png` | Image items | yes |
| `secrets.json` | Secret labels (values are in the Keychain, service `Pluck`) | yes |
| `notes.json` | Notes (label, body, times); never touched by history operations | yes |
| `artifactory.json` | The Artifactory user ID and password (or API key), mode 0600 | yes |
| `db-key.age`, `db-key.age.recipient` | The data key sealed to your recovery key (only after `pluck recovery create`) | age |
| `before-import-<stamp>/` | What `pluck store import --replace` set aside | yes |
| `pluck.sock` | The CLI's socket, mode 0600 | — |
| `pluck.log` | The daemon's log: appended, timestamped, the last hour kept (errors a day) | — |
| `launchd.log` | launchd's own output for the job (normally empty; kept like `pluck.log`) | — |
| `pluck.lock`, `settings.lock` | Single-instance locks | — |

The LaunchAgent is `~/Library/LaunchAgents/com.dhishumb.pluck.plist`.
The data key (32 random bytes, XChaCha20-Poly1305) is in the login
keychain, service `dev.dhishumb.pluck`, account `db-key`; there is no
key file (3.17.0 moved the old `.key` there on its first start). The
data dir is 0700 and every file in it 0600. What leaves Pluck, and how
it is protected: `docs/security.md`.

### A new Mac, a lost Keychain

```bash
pluck recovery create            # once: prints a recovery key to keep offline;
                                 # the running daemon seals Pluck's key to it at once
pluck store export ~/pluck.export   # asks a passphrase twice (12+ characters)
# on the new Mac, after installing Pluck:
pluck daemon stop
pluck store import ~/pluck.export   # the passphrase; then: pluck daemon start
# the Keychain item lost, ~/.pluck still there:
pluck daemon stop && pluck store recover   # the recovery key, typed (hidden)
```

`pluck doctor` says where the key is, whether the files are owner-only,
the recovery seal and the daemon's counts, never any data (`--json` for
scripts; the installer's post-check reads it).

### After an upgrade: one Keychain prompt

Every rebuild is a new binary to the Keychain, so a new build reads the
store key only after one OK. `./scripts/install.sh --upgrade` asks for
it before it changes anything (`pluck store unlock` in the foreground:
choose *Always Allow*), backs the data up encrypted to
`~/.pluck/backup/pre-<version>/`, keeps the old app as
`Pluck.app.prev`, swaps, restarts and checks; a failed check puts the
old app back. The daemon itself never asks: a build not allowed yet says
"Pluck's data is locked: run `pluck store unlock` in a terminal".

## Linux

On X11 (3.38.0; built and tested under dwm), everything but Tatami:
the panel, history, notes, Secrets, the launcher and its sources.
`./scripts/install.sh` builds, puts `pluck` in `~/.local/bin` and starts
the systemd user unit `pluck.service`.

- **Needs:** a Secret Service (gnome-keyring, unlocked at login by PAM)
  for the store key; without one the store stays closed and says so.
  Building needs `pkg-config` and the D-Bus headers.
- **Keys:** on Super (Alt is dwm's; Ctrl+Shift+c and v are the
  terminals'): `Super+v` the clipboard, `Super+Space` the main menu,
  `Super+y` Passwords, `Super+a` Browser, `Super+c` copy,
  `Super+Shift+n` a note, `Super+Shift+k` Processes, `Super+Shift+1…9`
  the slots. A picked clip goes into a terminal (Ply, st, alacritty,
  kitty) with Ctrl+Shift+v, elsewhere with Ctrl+v.
- **dwm** floats the panel (an X11 dialog). A rule to be sure:
  `{ "pluck", NULL, "Pluck panel", 0, 1, -1 },`
- **Apps:** System › Apps lists the desktop entries; Terminal is Ply,
  Browser is Ermine.

## Windows

The crate compiles for Windows (`cargo check --target
x86_64-pc-windows-gnu`) and `pluck.exe daemon` runs the daemon: hotkeys,
the panel, capture, Settings via `Ctrl+,`. There is no installer, no launch
at login, and no command line yet — the CLI's transport is a Unix
socket, so the client commands answer "unsupported" on Windows; a
named-pipe transport is a follow-up.

## Documentation

- [User Guide](docs/USER_GUIDE.md) — every key, setting and flow
- [Developer Guide](docs/DEVELOPER.md) — architecture, modules, gotchas
- [Changelog](CHANGELOG.md)

## License

MIT — see Cargo.toml.
