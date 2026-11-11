# Pluck 3.22.0: a Browser entry, a grouped main menu, generic names

## Goal

"can i also get an entry for ermine browser, with submenu to create tab,
pane, maybe search something in google. if possibe searching something
on work confluence, maybe have shortcuts for tools, extensions we have
built. i also think it would be a good time to maybe organize the dmenu
a little since it is getting big. we should also maybe rename the items
to more generic terms rather than products that i have" (the user,
2026-11-10).

Add a **Browser** entry that drives Ermine (tabs, panes, Google and
Confluence search, bookmarks, Ermine's extensions). Regroup the main
menu so it fits the panel again, and name every entry by what it does,
not by the product behind it.

## Design

### 1. The main menu becomes 7 entries, 4 of them groups

Today the root lists 9 sources (Clipboard, Notes, Processes, Tatami,
Containers, Kludge, HTTP, Issei, Artifactory) and the panel shows 8 rows
by default (`panel_rows = 8`). The root already scrolls. Kludge's own top
level is a grab bag of 10 rows (Profile, the 3.18.0 "HTTP moved" row,
Notes, Code index, Cloud, DB, Help, Open Kludge, Ask, Check Kludge).
Splitting those into root entries would make it 14. So: a few direct
entries for what is used all the time, then groups.

```
Clipboard          copy history
Notes              quick notes
Browser            tabs, panes, search the web         (new)
Code             › search code, ask, knowledge notes, open the editor
Data & cloud     › cloud storage, databases, HTTP requests
Run              › projects, containers, artifacts
System           › windows, processes, settings
```

| Entry | Holds | Today |
|---|---|---|
| Clipboard | (as now) | Clipboard |
| Notes | Pluck's notes (as now) | Notes |
| Browser | new, section 4 | none |
| Code › Search code | kg Search, Symbol, Show, Why, Neighbourhood, Links, Hub, Deps, Roots, Index, Help | Kludge › Code index (kg) |
| Code › Ask | Ask (notes and code, by meaning and text) | Kludge › Ask Kludge… |
| Code › Knowledge notes | Kludge's notes | Kludge › Notes |
| Code › Open editor | in one of your terminal sessions | Kludge › Open Kludge |
| Data & cloud › Cloud | S3, DynamoDB, Valkey, Vault, then Account (Profile, Login, Logout), Help | Kludge › Cloud, Kludge › Profile |
| Data & cloud › Databases | DB | Kludge › DB |
| Data & cloud › HTTP | HTTP (as now) | HTTP |
| Run › Projects | Issei (as now) | Issei |
| Run › Containers | (as now) | Containers |
| Run › Artifacts | Artifactory's trash can (as now) | Artifactory |
| System › Windows | Tatami (as now) | Tatami |
| System › Processes | (as now) | Processes |
| System › Settings | opens Settings (`Ctrl+,`); Check tools (Kludge's check) | Ctrl+, only; Kludge › Check Kludge |

Reasons:
- **7 rows fit in 8,** with room for the pending `pluck menu` row. Nothing
  scrolls at the root.
- **The three things used all the time stay one keypress:** Clipboard,
  Notes, Browser. Everything else is two keypresses when browsing, and
  zero when typing (decision 3) or using a hotkey (decision 6).
- **Groups by job, not by product.** Kludge's pieces go where their job
  is (code, cloud, databases). One product feeding three groups is the
  point of the rename.
- **The "HTTP moved" row goes.** It was for one release (3.18.0) and
  3.21.0 is out.
- A group with one member present (e.g. Run with only Projects installed)
  still shows as a group. Its members appear and disappear as their
  tools are detected, as today. A group with none is hidden.

### 2. Groups and entries live in one table, not in the sources

A new `sources::root` module holds the menu's shape: `Group { label,
hint, members }` and `Entry { label, hint, aliases, target }`, where
`target` is a `SourceId` plus an optional start node (`Start::KgTop`,
`Start::Cloud`, `Start::Db`, `Start::KludgeNotes`, `Start::Ask`,
`Start::OpenEditor`, `Start::Check`). `Registry` and the `Source` trait
stay as they are. One new trait method, `fn enter_at(&mut self, start:
Start) -> bool` (default `false`), lets Kludge open at one of its nodes.

Reasons: names and grouping are presentation and change together, so
they live in one place. Sources keep their logic. The Kludge split is a
start node, not three new sources, so Kludge's caching, profile handling
and runs stay shared.

**Navigation.** `←` (empty search) and `Esc` go back one level:
member → its group → root. Entering Kludge at `Start::Cloud` and going
back lands on Data & cloud, never on Kludge's old top (it no longer
exists as a screen).

### 3. Root search still reaches everything, and old names still work

- Root search (decision 5 of the launcher plan) keeps spanning every
  source's section 0, unchanged. Typing `s3` or a project's name finds
  the row directly, whatever group it is in.
- Each entry has **aliases**: the product names (`kludge`, `issei`,
  `tatami`, `artifactory`, `ermine`, `ply`) and obvious synonyms
  (`aws` for Cloud, `db` and `sql` for Databases, `web` and `google` for
  Browser). A match on an alias shows the entry with the alias dim after
  it (`Cloud · kludge`). Muscle memory keeps working, and the product name
  is still findable.
- Typing at the root also offers Browser's search rows (decision 4c),
  after every other match.

### 4. Browser

Detected like Tatami (`$PATH`, `~/.local/bin`, `/opt/homebrew/bin`,
`/usr/local/bin`, `/Applications/Ermine.app/Contents/MacOS`): `ermine`
and `ermine-cli`. Detection is cached at startup, so the root opens
without a process.

**4a. Rows**

```
Search Google…            type, Enter: new tab · Shift+Enter: new pane
Search Confluence…        (only when set up; else "Set up Confluence search")
Open URL or search…       Ermine's own: a URL, or its default engine
New tab
New pane                  beside the page in the current tab
New window
Private window
Tabs                    › every tab and pane; Enter focuses it
Bookmarks               › Ermine's bookmarks, by folder; Enter opens in a new tab
Extensions              › Jump to a tab or bookmark (:jump), Pull requests (:prs),
                          Terminal for this repo (:term)
Help
```

**4b. How each row reaches Ermine.** Through `ermine-cli` with every
value as its own argument, no shell and no `:command` text built from
input:
- New tab with a URL: `ermine-cli open <url>`.
- New pane: `ermine-cli pane-open <url>`. Without a URL, Ermine's
  `url.default_page`.
- New window, private window: `ermine-cli :open -w` and `:open -p`
  (fixed strings).
- Tabs: `ermine-cli --json tabs`, then `panes`. Enter runs `focus id:N`
  or `pane-focus N`.
- Bookmarks: `ermine-cli --json bookmarks [FOLDER]`.
- Extensions: `ermine-cli :jump`, `:prs`, `:term` (fixed strings). Their
  rows show only when the running Ermine has `ermine-extras` (ask once
  per Browser entry, e.g. `ermine-cli call` for the command list, or try
  and show Ermine's answer).
- **Ermine not running:** `ermine-cli` fails to connect (socket missing).
  Then tab and search rows start it with `ermine <url>`, which opens the
  URL. Pane, window, Tabs, Bookmarks and Extensions say "Ermine isn't
  running · Enter starts it" and start it with no URL.
- **Ermine not installed:** Browser still shows. Search and Open URL use
  `open <url>` (the default browser). The Ermine-only rows are hidden,
  with a dim "Ermine adds tabs, panes, bookmarks and extensions here".
- After an action, the panel hides with no focus hand-back, and Ermine
  raises its window (`instance.open` and `focus` do). If the window does
  not come forward, run `ermine-cli :nop` then `window.raise` via
  `ermine-cli call window.raise`.

Reasons: `ermine-cli`'s verbs take the URL as an argument, so a query
can never become an Ermine command (`;;` chains commands on Ermine's
command line). The fixed-string `:commands` take no input. Bookmarks
are the shortcut list: the user's tools' web pages are kept where the
browser keeps them, with one list rather than a second copy in Pluck's
settings.

**4c. Search engines**
- Pluck builds the URL itself: the template with `{}` replaced by the
  query, percent-encoded (RFC 3986 unreserved characters kept; space as
  `%20`; `;` `&` `#` `+` `?` encoded). Ermine's own default engine is
  DuckDuckGo, so "Search Google" must not depend on it.
- Config: `browser_engines`, a list of `{ name, url }`, with default
  `[{ name = "Google", url = "https://www.google.com/search?q={}" }]`.
  A template must be `https://` and contain `{}` exactly once.
- **Confluence:** Settings › Browser has a "Confluence address" field
  (e.g. `https://wiki.work.example` or `https://work.atlassian.net`).
  Saving it adds or updates a `Confluence` engine:
  - a host ending in `atlassian.net`: `<base>/wiki/search?text={}`
  - otherwise (Server, Data Center): `<base>/dosearchsite.action?queryString={}`
  - The field's hint says which form was chosen, and the user can edit
    the template under it.
  - Pluck never calls Confluence. Ermine opens the page, and SSO is
    Ermine's (docs/SSO.md there).
  - The user's work Confluence is **self-hosted** (2026-11-10:
    "self hosted … i go to confluence.xyz.com and search"), so the
    Server/Data Center form is the one that must work first. The host is
    entered in Settings on the work Mac, never written into Pluck's
    defaults or tests (tests use `wiki.work.example`).
- Each engine is a `Search <name>…` row. At the root, a query of 2+
  characters adds `Search <name>: <query>` rows after all other matches,
  one per engine.
- **Keys:** Enter opens a new tab, Shift+Enter a new pane in the current
  tab. The footer spells them out. Keys are written as words everywhere
  (Ctrl+Shift+v, not glyphs).

Reasons: one template list covers Google, Confluence and anything later
(Jira, an internal docs site) without code. The Confluence helper exists
because the two products use different search paths and the user should
not have to know that.

**4d. Hotkey.** `browser_hotkey`, unset by default, like the other
per-entry hotkeys. Opens Browser with the search field focused on
`Search Google…`'s input.

### 5. Generic names inside entries too, product names where they help

- **Labels** become generic: "Open Kludge" → "Open editor", "Check
  Kludge" → "Check tools", "Open Issei" → "Open project runner", "Running
  in Ply" → "Running in a terminal". Breadcrumbs follow the entry names
  (`Search Code`, `Search Cloud`).
- **Hints keep the product** dim where it tells the user what runs
  (`kludge cloud logout`, `via Ermine`). So does every error and version
  message (`needs Kludge 7.4.0`, `Ply 3.3.0 or later runs this in a
  pane`): those name what to install, and a generic word would hide it.
- **Unchanged, for compatibility:**
  - config keys (`kludge_hotkey`, `issei_path`, `artifactory_*`)
  - `SourceId` and `log_name()`, so logs read as before
  - `pluck` CLI subcommands
  - Settings section names may change their titles, but not their keys.
- `kludge_hotkey` opens the Code group (the old Kludge top is gone);
  `issei_hotkey` Projects, `artifactory_hotkey` Artifacts, the Tatami
  hotkey Windows. The docs say so.

### 7. A bigger viewer: the panel grows into a floating pane for reading

"cant we increase the size of the viewing area. sort of like a floating
pane. something that is still keeps the spirit and is easy on the eyes"
(the user, after 3.21.0's longer footers and the kg preview squeezed
below a 640 × 8-row list).

- **Two sizes, one window.** Lists stay the compact dmenu panel
  (`panel_width` × `panel_rows`, as now). Reading views open **expanded**:
  the JSON viewer, the code view, a run's output, Ask's answer, the kg
  preview, a clipboard item or note opened with Ctrl+o, and Edit and
  send. Expanded is the same window resized in place, centred on the
  screen the panel is on, at `viewer_width` × `viewer_height` of that
  screen's visible frame. The defaults are 0.72 × 0.78, clamped to at
  least the compact size and at most 1400 × 1000 pt.
  - Same theme, same keys, same search field.
  - Still the floating subrole and floating level, so Tatami never tiles
    it ([[tatami-tiler-everywhere]]).
  - Going back to a list shrinks it again.
- **Ctrl+Shift+f toggles** expanded and compact in any view, and the
  choice sticks per kind of view (`viewer_expand` in config, a map from
  view kind to bool). Someone who wants the JSON viewer compact keeps it
  compact. The builder checks Ctrl+Shift+f is not taken in any view, and
  uses Ctrl+Shift+m if it is.
- **Easy on the eyes, when expanded:**
  - The monospace text is 13 pt, not 11.
  - Line height is 1.35.
  - 16 pt padding inside the frame.
  - The text column is capped at about 110 characters and centred, so
    lines don't run edge to edge on a wide screen. The gutter and fold
    markers sit outside the cap.
  - The kg preview goes beside the list once expanded (it is wider than
    the 960 threshold), so the list and the function are both visible.
  - No dimmed backdrop and no animation: an instant resize. A backdrop
    would be a second window, and focus loss closes the panel.
- **Footers.** Compact footers show the keys in priority order and drop
  what doesn't fit, ending with `Ctrl+Shift+f more room`. The full list
  stays in each view's Help. Expanded footers have room for all of them.
- **Masked secrets are unchanged.** A multi-line secret is one masked
  block until Ctrl+e in both sizes. The extra room is for reading, not
  for showing more of a secret.

Reasons: one window keeps the panel's placement, focus and hide rules,
and the Tatami subrole, for free (the note editor proved the pattern,
DEVELOPER.md decision 11). Expanding reading views by default answers
"increase the size of the viewing area" without a keypress, and the
per-kind toggle respects anyone who prefers it small. Fixed-fraction
sizing follows the screen, so a laptop and an external monitor both get
a sensible pane.

### 6. Upgrade

Nothing is stored differently, so no migration. Remembered places (e.g.
`ply-at:<session>`, a run's last place) are keyed by project, not by menu
position, and are untouched. The first time 3.22.0 opens the root, the
footer says once: "The menu is grouped now: type to find anything, or
Settings › Help for where things went." Shown once, kept in config as
`seen_menu_322 = true`.

## Files

- `src/sources/root.rs` (new): groups, entries, aliases, `Start`, the
  root and group rows, root search merging, back navigation targets.
- `src/sources/browser.rs` (new): detection, rows, `ermine-cli` calls,
  URL building and encoding, engines, the not-running and not-installed
  paths.
- `src/sources/mod.rs`: `Registry` gains `browser`; `SourceId::Browser`;
  `Source::enter_at`; `root_len_on_show` counts entries; root rows from
  `root.rs`.
- `src/sources/kludge/mod.rs`: `top()` split into start nodes,
  `enter_at`, the HTTP-moved row removed, labels renamed.
- `src/sources/issei/mod.rs`, `src/sources/artifactory/*`,
  `src/sources/tatami.rs`, `src/sources/containers.rs`,
  `src/sources/processes.rs`, `src/sources/http/mod.rs`: labels and
  breadcrumbs only.
- `src/app.rs`: group views, back navigation, root painting of groups
  (a `›` on group rows), the browser hotkey event, Shift+Enter routing,
  the once-only footer note.
- `src/config.rs`: `browser_engines`, `browser_hotkey`, `seen_menu_322`,
  `viewer_width`, `viewer_height`, `viewer_expand` (serde defaults so old
  configs load).
- `src/platform.rs`: resize and recentre the panel to the expanded frame
  on the panel's current screen, keeping the floating subrole and level.
- `src/app/jsonui.rs`, `src/app/preview.rs`, `src/app/editor.rs`: the
  expanded typography (font size, line height, padding, column cap), and
  the preview beside the list when expanded.
- `src/settings.rs`, `src/settings_app.rs`: Settings › Browser (engines
  list, Confluence address helper, hotkey).
- `src/main.rs`: `Event::ShowBrowser`, hotkey registration.
- `src/sources/testdata/`: `ermine-2.0-tabs.json`,
  `ermine-2.0-panes.json`, `ermine-2.0-bookmarks.json` (fake data, shapes
  from `ermine-cli --json` 2.0.1).
- `CHANGELOG.md`, `README.md`, `docs/USER_GUIDE.md` (a "Where things
  went" table: old place → new place), `docs/DEVELOPER.md` (the launcher
  section: decisions 1 and 5 updated), `Cargo.toml`/`Cargo.lock` 3.22.0.

## Tests that must pass

1. **Root shape:** with every tool detected, the root is exactly
   Clipboard, Notes, Browser, Code, Data & cloud, Run, System. With a
   pending `pluck menu`, its row is first and the count is 8. With
   nothing optional detected, it is Clipboard, Notes, Browser (Ermine
   absent: still shown), System.
2. **Groups:** each group lists its members in the table's order. A
   member whose tool is missing is absent. A group with no members is
   hidden.
3. **Kludge start nodes:** `enter_at(Start::Cloud)` shows S3, DynamoDB,
   Valkey, Vault, Account, Help. Likewise KgTop, Db, KludgeNotes, Ask,
   OpenEditor and Check each land where the table says. No "HTTP moved"
   row anywhere.
4. **Back:** from Kludge entered at Cloud, `←` with an empty search goes
   to Data & cloud, and then to the root. `Esc` does the same, and closes
   at the root.
5. **Aliases:** root query `kludge` lists Code, Cloud and Databases, each
   with dim `kludge`. `issei` → Projects, `tatami` → Windows, `ermine` →
   Browser, `aws` → Cloud.
6. **Root search unchanged:** the existing root-search tests pass. Rows
   from sources still come with their source's name.
7. **Engine rows at the root:** query `ab` adds `Search Google: ab` after
   every other row. Query `a` adds none. A configured Confluence adds a
   second row.
8. **URL building:** `rust lifetimes` → `…?q=rust%20lifetimes`;
   `a;;b&c#d+e?f` encodes every one of `; & # + ?`; unicode
   (`café 日本`) is UTF-8 percent-encoded; an empty query opens nothing.
9. **Confluence helper:** `https://work.atlassian.net/` →
   `https://work.atlassian.net/wiki/search?text={}`;
   `https://wiki.work.example` →
   `https://wiki.work.example/dosearchsite.action?queryString={}`;
   `http://…` and a template without `{}` (or with two) are refused with
   a message.
10. **Arguments, not shell:** a fake `ermine-cli` (the `Runner` test
    double the other sources use) receives `["open", "<url>"]` for Enter
    and `["pane-open", "<url>"]` for Shift+Enter, with the URL as one
    argument. No call ever has an argument starting with `:` that holds
    user input. The only `:` arguments are `:open -w`, `:open -p`,
    `:jump`, `:prs`, `:term`.
11. **Not running:** a fake `ermine-cli` failing to connect → a search
    runs `ermine <url>`, and New pane shows "Ermine isn't running · Enter
    starts it".
12. **Not installed:** with no `ermine`, search runs `open <url>`. The
    Tabs, Bookmarks, Extensions, pane and window rows are absent, and the
    dim note is shown.
13. **Tabs and bookmarks from fixtures:** rows read `title · host`, panes
    indented under their tab. Enter calls `focus id:N` or
    `pane-focus N`, and a bookmark opens a new tab.
14. **No process on root show:** opening the root runs no `ermine-cli`
    (count calls on the fake). Browser's Tabs and Bookmarks run one call
    each when entered, not per keystroke.
15. **Hotkeys:** `kludge_hotkey` opens Code, `browser_hotkey` opens
    Browser, and an unset `browser_hotkey` registers nothing.
16. **Config:** a 3.21.0 config without the new keys loads, with Google
    as the only engine; one with the new keys round-trips.
17. **Labels:** no row label (not hint, not error) contains Kludge,
    Issei, Tatami, Artifactory, Ermine or Ply. A test walks every built
    level of every source with fixtures and checks.
18. **Once-only note:** shown on the first root open, never after
    (`seen_menu_322`).
19. **Expanded frame:** for a 1512 × 945 visible frame, the default
    fractions give 1089 × 737, centred. For 3008 × 1692 it is clamped to
    1400 × 1000. For a frame smaller than compact, it stays compact. On a
    second screen with a non-zero origin, it is centred on that screen.
20. **Expanded by kind:** opening the JSON viewer, the code view, a run,
    Ask's answer, a Ctrl+o text view and Edit and send asks for expanded.
    Lists ask for compact. Back to a list asks for compact.
21. **Toggle sticks:** Ctrl+Shift+f in the JSON viewer flips it to
    compact and writes `viewer_expand.json = false`. The next JSON view
    opens compact, and the code view still opens expanded.
22. **Subrole kept:** the resize path never changes the window's
    subrole or level (assert the platform call is resize and move only).
23. **Footer priority:** at 640 wide a footer that doesn't fit keeps its
    first keys and ends with `Ctrl+Shift+f more room`. When expanded, it
    shows every key.
24. **Masks unchanged when expanded:** the 3.21.0 masking tests pass with
    the view expanded, and a multi-line hidden secret is one block.
25. Gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D
    warnings`, `cargo test` (run with `PLUCK_ISOLATED=1`, as 3.21.0 did,
    so tests never write the real clipboard), `./scripts/audit.sh`,
    `cargo check --target x86_64-pc-windows-gnu`.

## Measurement

Success is shown by:
- **Fits:** at `panel_rows = 8`, the root with every tool shows all
  entries without scrolling (test 1). Today it is 9 rows plus a pending
  menu.
- **Keypresses** (counted in a test that drives the panel's key handler):
  - a Google search from anywhere: menu hotkey, the query, `Enter`. That
    is 3 steps, the same as typing a URL bar.
  - Cloud › S3: today hotkey, Kludge, Cloud, S3 = 4. After: hotkey,
    Data & cloud, Cloud, S3 = 4, or hotkey plus typing `s3` = 2.
  - Clipboard, Notes, Browser: unchanged at 2.
- **Root opens as fast as before:** the time from the menu hotkey to the
  first frame, measured with the log's `panel shown` timestamps over 20
  opens, before (3.21.0) and after. It must not grow by more than 5 ms.
  The root runs no new process (test 14).
- **Room to read:** the lines of a fixture function and of a fixture JSON
  document visible without scrolling, compact vs expanded, at 1512 × 945.
  Expect about 8 vs about 35. Also the preview and the list visible
  together (expanded: side by side).
- **Resize cost:** from Enter on a kg hit to the first expanded frame
  drawn, over 20 opens. It must stay under one frame (16 ms) beyond
  today's open of the code view.
- **Browser latency:** from `Enter` on `Search Google: …` to Ermine's tab
  loading, from Ermine's log (`ermine-cli open` to `tab.open`). This is
  reported, not gated, since it is Ermine's and the network's.

Noise to hold constant:
- Ermine running and warm, since a cold start includes Chromium.
- No Kludge index or cloud call in flight (Kludge rows are lazy, but a
  running `kg index` loads the machine).
- The same `panel_rows` and width (640).
- Accessibility granted (the footer path differs without it).
- Measure in a scratch `PLUCK_HOME`, so the user's own clipboard and
  config are untouched.
- No plyd test daemons left running (`ps -axo pid,command | grep
  '[p]lyd'`).

## Builder brief

Pluck repo: `/Users/vgupta/source/rust/clippro/pluck` (Rust, egui).
Current release 3.21.0. Build **Pluck 3.22.0** from this plan
(`docs/plans/pluck-menu-browser.md`), every section of it: Design 1–7,
Files, Tests. Do NOT commit, tag, push or run `scripts/install.sh`. The
user must be at the Keychain prompt for installs, and I commit by path
myself. Bump `Cargo.toml`/`Cargo.lock` to 3.22.0 and add a CHANGELOG
entry in the existing style, quoting the user's words from the Goal.

Context you need:
- The launcher's architecture is in `docs/DEVELOPER.md` › "The launcher:
  sources, views, `pluck menu` (3.4.0)" and `docs/plans/pluck-launcher.md`.
  Root rows come from `Registry::sources()` (`src/sources/mod.rs`, around
  line 519), and `root_len_on_show` sizes the panel.
- Kludge's top level is `fn top(bin)` in `src/sources/kludge/mod.rs`
  (around line 1172): the kg group, the cloud group, Profile, the HTTP
  moved row, Notes, DB, Help, Open Kludge, Ask, Check Kludge. Split it
  into start nodes per Design 2. Keep Kludge's state shared.
- The expanded viewer (Design 7) resizes the one panel window. Placement
  and the floating subrole are in `src/platform.rs`. The note editor
  (`View::Note`, DEVELOPER.md decision 11) already takes a different
  height in the same window, so follow it. The panel must keep the
  `AXFloatingWindow` subrole and floating level, so the Tatami tiler
  skips it.
- Tatami's detection (`sources::tatami::detect`) is the pattern for
  finding Ermine. Use the existing `Runner`/fake runner test doubles for
  every external call.
- Ermine 2.0.1 is installed (`/Users/vgupta/.local/bin/ermine`; the
  bundle has `/Applications/Ermine.app/Contents/MacOS/ermine-cli`). Read
  `ermine-cli --help` for the verbs. Ermine's docs are in
  `/Users/vgupta/source/rust/qute/.claude/worktrees/release/docs/`
  (RPC.md, reference/COMMANDS.md, CONFIG.md "Search engines";
  `extras/README.md` for `:jump`, `:prs`, `:term`). These are read only:
  never edit that repo.
- You may run read-only `ermine-cli --json tabs`, `panes` and
  `bookmarks` against the user's running Ermine once, to learn the JSON
  shapes. Write fixtures with fake data only: no real titles, URLs or
  hosts from the user's browser in the repo. Never open, close or focus
  tabs in the user's Ermine. Never run `ermine` itself (it would open a
  window).

Rules:
- Keys written as words in all UI text and docs (Ctrl+Shift+v,
  Shift+Enter), never glyphs or `^`.
- Generic labels per Design 5. Product names only in hints, errors and
  version messages. Keep config keys, `SourceId::log_name`, and CLI
  names unchanged.
- Match the surrounding code: comment density, the module-doc style
  (quote the user's words, as 3.19.0–3.21.0 do), naming.
- No shell anywhere for Ermine: argv only. User input never goes into a
  `:command` string.
- Tests as listed in "Tests that must pass", all with fake data. Run the
  tests with `PLUCK_ISOLATED=1`. Run ignored tests by name only, never a
  broad `--ignored`. Never set `PLUCK_LIVE_REAL_TOOLS`.
- Scratch only: never touch the real Keychain `db-key` or the real
  stores. Any test that starts a daemon uses a scratch HOME plus isolated
  `XDG_RUNTIME_DIR` and `PLY_STATE_DIR`, and stops its plyd in a drop
  guard. At the end run `ps -axo pid,command | grep '[p]lyd'`: only the
  user's `plyd --adopt ~/.ply/run/handoff` may remain. Report any other
  by pid; don't kill it. Never run a bare `ply` (use `ply help`).
- Never edit the Kludge, Issei, Ply, Tatami or Ermine repos.
- Gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D
  warnings`, `cargo test`, `./scripts/audit.sh`, `cargo check --target
  x86_64-pc-windows-gnu`.
- When done, `rm -rf target` so nothing is left behind.

Report: the root and every group as they now read, the old → new label
list, the expanded sizes on this Mac's screens and the toggle key used, what you learned of `ermine-cli`'s JSON (field names only) and how
the extras are detected, the files touched (exact paths, for my commit
by path), the test count and gate results, the plyd check, and anything
you could not verify by eye.
