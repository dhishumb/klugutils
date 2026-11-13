# Keybinding cheatsheet

One page with every binding kludge currently has. The in-app `?` overlay
shows the same data, and opens on **Here** - the keys of the pane,
popup or mode you are in (`Here: <state>`), selected - before
the categories. There is no hint bar.

> kludge runs inside zellij, so there are intentionally no `Ctrl-`
> built-ins at the kludge level — they would collide with zellij's
> keymap. vim's Ctrl keys have bare-key equivalents in the editors:
> `U` redoes (`Ctrl+R`), `PgUp` / `PgDn` page (`Ctrl+U` / `Ctrl+D`).
> The default `keymaps` document does ship seven Ctrl tab jumps as
> ordinary *user* bindings (see [Tab jumps](#tab-jumps) below); delete
> them under zellij.

There is no tab bar: the window's last row is the shell's **status
row** - `Space ? keys` on the left, `profile:<name>` and the tab in
front (`N name`, its digit) on the right. `[ui] tab_bar = true` brings
the old bar back across the top (and drops the status row).

## Finding a key: `kludge keys` (7.6)

From a shell, `kludge keys <what it does>` (`kl keys`) prints the
keybindings and commands that match, best first - one per line as
`key  what  (tab > section)`. It searches this page, the key reference
`?` shows, the other guides and the CLI's own commands, with no model:
an index of the lines, matched by their words and by meaning (the
bundled embedder), so "make the database file smaller" finds `kludge db
compact` and a key itself (`kludge keys gc`) comes first.

```sh
kludge keys split the window          # the Editor's split keys
kludge keys stage --tab g -n 3        # only the Git tab's, three rows
echo "fold everything" | kludge keys -   # the query on stdin
kludge keys push a tag --json         # [{key, what, tab, section, source, score}]
```

`--tab` takes a tab's name or letter (`editor` / `e`, `git` / `g`, ...),
`global` or `cli`. Nothing matching is exit 1. The first search after an
upgrade embeds the index once into the database (table `help/keys`, a
few seconds; `kludge server status` lists it with the other vector
tables); with no embedder it matches the words only and says so
(`kludge: vectors unavailable: <reason>; text matches only`).

The chat answers the same way: a help question to a local agent (`kind
= "local"`, `help = "search"` by default) gets the five best lines and a
`sources:` line from this search, with no model call - no model needs
to be installed for it.

## Global (any tab, no widget capturing input)

| Key            | Action                                              |
| -------------- | --------------------------------------------------- |
| `?`            | Searchable keybinding modal, opened on **Here** (the focused pane's keys) — `j`/`k` move, `h`/`l` switch category, `/` fuzzy-searches with highlights (`Enter` keeps the hits, `Esc` clears), `q` closes |
| `F1`           | The same modal, from **anywhere** — a bare `?` is typed as text inside an editor buffer / HTTP field / notes editor |
| `<leader> ?`   | The same modal — the shell and the editor both answer this chord |
| `q`            | Quit - asks first: `end this session? y / q to end it, Esc or any other key to stay` over the bottom row of the tab (`quit kludge? ...` with `--standalone`); with unsaved editor buffers it names them: `end this session? 2 unsaved buffers (main.rs, lib.rs) - y / q to end it, ...` (three names, then `+N more`). `y` or a second `q` confirms; any other key cancels and does nothing else. `[ui] confirm_quit = false` quits at once. Quitting saves nothing: under the server an unsaved file's text stays in its memory (the next open of the path, in any session, finds it, still unsaved) until the server stops; a scratch buffer's text, and everything with `--standalone`, is gone |
| `Tab` / `S-Tab`| Cycle tabs (default order: Editor · Git · HTTP · Cloud · Notes · Settings · Files; `[ui] tabs` reorders) |
| `1`–`9`        | Jump to tab N (N in the configured order; Cloud keeps `1`–`5`, Notes `1`–`2`, for their views; a focused text viewer takes every digit as a count - see below) |
| `<leader> 1`–`9` | Jump to tab N — also from an editor buffer in normal mode |
| `<leader> <leader> e` / `g` / `h` / `c` / `n` / `s` / `f` | Bring a tab forward by letter: Editor / Git / HTTP / Cloud / Notes / Settings / Files — every tab, an editor buffer included; the second leader press shows the letters on the which-key sheet |
| `<leader> <leader> q` | Quit, from every tab - an editor buffer included, where a bare `q` is vim's: the same confirm as `q`. In an edit session (`kludge <file>`, kludge as `$EDITOR`) it is `:qa`: refused while a buffer is unsaved (the editor's status line says how many), else every buffer closes and the session ends with 0 |
| `<leader> <leader> <leader>` | Session switcher: the server's sessions (id, tab in front, cwd, attached / detached, age); `Enter` moves this terminal to a detached one, `n` starts one here, `d` ends a detached one (`y`), `R` re-reads, `Esc` closes. Also F4 > "Switch session...", keymap `session.switch`. Not from inside an editor buffer yet (the editor's own leader keeps the tab group there) |
| `F3`           | Workspace search modal, from anywhere               |
| `F4`           | Cross-app command palette (App / Tab / Chat entries), from anywhere |
| `i`            | Focus chat input                                    |
| `<leader> i`   | Focus chat input — from every tab, an editor buffer included |
| `<leader> f` / `<leader> /` | Workspace search modal, Files / Text mode — every tab |
| `Esc`          | Leave chat / terminal focus                         |
| `<leader> c`   | Cycle chat pane: collapsed → normal → maximized, and focus its input when shown — `Esc` gives the keys back (alias: `\` where the tab is not typing; an editor buffer keeps `\`) |
| `<leader> s`   | Cycle inline pty terminal: hidden → normal → maximized, state preserved (alias: `` ` ``) |
| `<leader> p` | Profile picker: `@` = this terminal's app profile, `Enter` sets it, `Esc` cancels (also in an editor buffer; F4 > "Set app profile...", and in the HTTP tab "Set HTTP profile..." pins one for `{{KEY}}`) |
| `!`            | Suspend kludge to `$SHELL`: the shell says so on its first line; `exit` (or Ctrl-D) comes back - no kludge key, `Esc` included, reaches it |
| `~`            | Toggle the system / process popup                   |

`<leader>` is the global chord prefix — `[editor] leader`, space by
default — and its chords (`f` `/` `c` `s` `i` `p` `?` `1`–`9`, and
the leader again for the tab group) mean the same in **every tab**: on a list, in the Git review, over a
full-size Cloud detail or HTTP response, in the Settings history, and
inside an editor buffer (normal mode). Only a text field, a form or a
vim buffer in insert mode takes `Space` as text. A tab's bare key stays
its own: `f` fetches a token in HTTP Auth, `p` pulls in Git, while
`<leader> f` / `<leader> p` are search / the picker there too.

**No tab binds a bare `Space`** — it is the leader and nothing else.
Toggles and cycles are `t` (or `Enter` on a choice row), row marks and
`[x]` checkboxes `m`. Pause after `Space` and the which-key sheet lists
the chords; `Esc` cancels. A key after `Space` that is not a chord goes
to the tab, as if typed alone - never to the shell's own keys (`!` `q`
`~` `\` `` ` `` `Tab`), so a mistyped chord (`Space !` on the way to
`Space 1`) can't suspend kludge or ask to quit. The same from a sheet
pinned with `keys`.

Chat and the inline terminal both start hidden.

### Tab jumps

A tab is built the first time it is visited (by any route: a letter, a
digit, `Tab`, the palette, or another tab handing it work, like Files
opening a file in the Editor), so a session pays only for the tabs it
uses. Three ways to reach one:

| Key | Tab |
| --- | --- |
| `<leader> <leader> e` / `ctrl+e` | Editor |
| `<leader> <leader> g` / `ctrl+g` | Git |
| `<leader> <leader> h` / `ctrl+h` | HTTP |
| `<leader> <leader> c` / `ctrl+l` | Cloud |
| `<leader> <leader> n` / `ctrl+n` | Notes |
| `<leader> <leader> s` / `ctrl+t` | Settings |
| `<leader> <leader> f` / `ctrl+y` | Files |
| `1`–`9` / `<leader> 1`–`9` | Tab N in the `[ui] tabs` order |

The tab group's sheet also lists `q  quit`: `<leader> <leader> q` is the
shell's `q` from every tab (see Global above).

The `ctrl+` column is **user bindings** in the default `keymaps`
document (`"ctrl+g" = "tab.git"`, ...), active in a fresh store. Like
every Ctrl user binding they fire from every tab, an editor buffer or a
text field included, but not while the chat input or the inline
terminal has focus (those get every key first, so the shell's `Ctrl+L`
still clears). The letters dodge `c` (interrupt), `s` / `q` (flow
control), `d` / `u` / `r` (vim scroll / redo) and `i` / `m` / `j` (Tab /
Enter / newline); a terminal that sends `^H` for Backspace makes
Backspace `ctrl+h` - rebind HTTP there. Every tab is a keymap action,
`tab.<name>` (`tab.editor`, `tab.git`, `tab.http`, `tab.cloud`,
`tab.notes`, `tab.settings`, `tab.files`), so any key can be one. A
store that already has a `keymaps` document keeps it; paste the lines
from `kludge config export keymaps` (the built-in text, when none is
saved) to get them.

## Every text viewer (read-only)

Every pane that shows text answers the same vim keys - a viewer as much
as an editor - so anything kludge shows can be selected and copied
without editing or saving: the Cloud detail (also after a `.` filter
and on a `?` value-search hit), the HTTP response body, the Git Preview
and review diff, the DB view's detail, the Notes detail, the Files
preview (`]`), a read-only editor buffer.

| Key                          | Action                                     |
| ---------------------------- | ------------------------------------------ |
| `h j k l`, `w b e`, `W B E`  | Move the cursor (counts: `3j`, `2w`)       |
| `0` / `^` / `$`              | Line start / first non-blank / end         |
| `gg` / `G`, `{n}G`           | Top / bottom / line `n`                    |
| `{` / `}`, `%`               | Previous / next blank line, the matching bracket |
| `PgUp` / `PgDn`, `zz`        | A page up / down, the cursor line in the middle |
| `/` / `?`, `n` / `N`         | Search forward / back, next / previous hit |
| `v` / `V`, then `y`          | Select characters / lines, copy them       |
| `yy`, `y` + a motion, `Y`    | Copy the line, `yw` / `y$` / `yj` ..., the whole text |
| `"a` before a yank           | Into register `a` (where the pane yanks into the editor's registers) |
| `Esc`                        | Drop the selection (then the pane's own `Esc`) |

Nothing edits: `i a o d c x p u` do nothing to the text (a pane may use
one for a non-editing action of its own: HTTP `o` opens the body in the
Editor, Git `s` / `u` / `d` stage / discard), and the title or modeline
says `read-only` (`VISUAL read-only` / `V-LINE read-only` while
selecting). While a viewer has the keys, digits are counts and `?`
searches back (`F1` still opens help); leave it (`h` at column 0, `Esc`,
`[`) before a digit switches views or tabs.

## Files tab — browse

| Key                | Action                                          |
| ------------------ | ----------------------------------------------- |
| `j` / `↓`          | Cursor down                                     |
| `k` / `↑`          | Cursor up                                       |
| `h` / `←`          | Up to parent directory                          |
| `l` / `→` / `⏎`    | Enter directory · open file in internal editor  |
| `gg` / `Home`      | Top of listing                                  |
| `G` / `End`        | Bottom of listing                               |
| `g.`               | The root of the git repo this directory is in   |
| `gh`               | Home directory (`~` is the shell's popup)       |
| `-`                | Back to the previous directory                  |
| `f`                | Filter the listing live (`Enter` keeps, `Esc` clears) |
| `s` / `S`          | Cycle the sort name / modified / size / extension; reverse it (directories stay first) |
| `b{a-z}`           | Bookmark this directory (shared by every session) |
| `'` / `'{a-z}`     | List the bookmarks / jump to one                |
| `z`                | Count the size of the entry (or the marked ones) on a worker; `Esc` stops |
| `L`                | Follow the symlink under the cursor (an `@` after the name) |
| `.`                | Toggle hidden files                             |
| `R`                | Refresh listing                                 |
| `e`                | Open cursor file in `$EDITOR`                   |
| `o`                | Open in OS default app                          |
| `Y`                | Copy cursor path to system clipboard            |
| `/`                | Fuzzy text grep via `fzf` (files by name: `<leader> f` / `F3`) |
| `]`                | Focus the preview: a read-only vim viewer over the file (`[`, `Esc` or `h` at column 0 back) |
| `r` (focused preview) | A markdown file: raw / rendered (rendered is the default) |
| `O`                | A markdown file: open it in `[ui] markdown_viewer` (default `mdx`, in your terminal; missing or empty: the OS opener) |

## Files tab — multi-select & file ops

| Key       | Action                                              |
| --------- | --------------------------------------------------- |
| `m`       | Toggle mark on entry · advances cursor (was `Space`) |
| `M`       | Mark every entry here; again unmarks them           |
| `u`       | Clear all marks                                     |
| `y`       | Yank (copy) marked entries, or cursor entry        |
| `x`       | Cut marked entries, or cursor entry                 |
| `p`       | Paste clipboard into cwd                            |
| `a`       | Add new file (or dir if name ends with `/`)         |
| `r`       | Rename cursor entry; with marks, bulk rename in a vim buffer (`:wq` renames, `:q!` cancels; collisions and deleted lines refused) |
| `dd` / `D` | Trash the marked entries, or the cursor entry (one `y/n` confirm with the count; `[files] trash = false` deletes) |
| `X`       | Delete the marked entries, or the cursor entry, for good (type `yes`) |

## Files tab — internal editor

Activates when you open a text file with `l`/`→`/`Enter`. Captures input
so global shortcuts (`q`, `i`, `Tab`, `1`–`9`) get forwarded.

| Key                          | Action                                  |
| ---------------------------- | --------------------------------------- |
| vim motions                  | `h j k l w b e 0 $ gg G`, counts, operators, `.` — the [editor's vim table](#vim-motions) applies here too (folding is Editor-only) |
| `i` / `a` / `o`              | Insert mode                             |
| `Esc`                        | Insert/visual → normal mode             |
| `:w`                         | Write file                              |
| `:q` / `:q!`                 | Quit (refuses if dirty / force)         |
| `:wq` / `:x` / `ZZ`          | Write + quit                            |
| `ZQ`                         | Quit, discard changes                   |
| `:open`                      | Save (if dirty), hand off to `$EDITOR`  |

## HTTP tab — focus & global

| Key  | Action                                                      |
| ---- | ----------------------------------------------------------- |
| `]`  | Next area (sidebar → request (URL bar on top) → response) - the only way between them |
| `[`  | Previous area                                               |
| arrows, `h` `j` `k` `l` | Move inside the focused area, never out of it |
| `}` / `{` | Cycle the active request slot (multi-slot via swap-on-switch) |
| `x`  | Close the active slot (last slot resets to default)         |
| `s`  | Send request                                                |
| `S`  | Save current request to its collection                      |
| `A`  | New collection (prompt)                                     |
| `v`  | New profile (prompt), used in this terminal                 |
| `E`  | Focus the sidebar's Profiles view (`Enter` there sets the app profile, `s` an HTTP-only one; its Here row: `Enter app  s http-only  = follow  n new  l edit`) |
| `H` / `L` | (sidebar) Previous / next view: Collections / Profiles / Cookies |
| `I`  | Import curl from clipboard                                  |
| `Y`  | Yank the full URL to clipboard (`yy` chord works too)       |
| `yh` / `yp` / `yq` | Yank host / path / query of the current URL    |
| `yc` / `yC` | Copy the request as curl / as code (a picker: fetch, Python requests, HTTPie, Go net/http, Rust reqwest) |
| `'`  | Request history: `/` search, `f` collection, `Enter` loads request + response, `d` delete, `X` clear |

## HTTP tab — sidebar

| Key             | Action                                                |
| --------------- | ----------------------------------------------------- |
| `j` / `k` / `g` / `G` | Up · down · top · bottom (over flattened tree)  |
| `Enter` / `l` / `Right` / `o` | Collection: expand · Request: load     |
| `zR` / `zM` / `za` | Open every collection and folder / close them all / fold the row |
| `h` / `Left`    | Fold the open collection / folder, else the parent row |
| `a`             | New request in cursor's collection                    |
| `Enter` (collection / folder) | Run it: `y` once, `o` the options (iterations, CSV / JSON data file, delay, bail) |
| `I` / `X`       | Import (Bruno / Postman / OpenAPI / Insomnia / HAR / curl) / export (a picker: Bruno folder, Postman v2.1, OpenAPI 3) |
| `C`             | The HTTP profile's cookie jar (the Cookies view)      |

The tree starts collapsed - every collection and folder closed.
`[http] tree_start = "open"` starts it open, `"remember"` as you left
it (per collection).
| `r`             | Rename                                                |
| `dd`            | Delete (with confirm)                                 |

### Cookies view (`C`)

| Key             | Action                                                |
| --------------- | ----------------------------------------------------- |
| `j` / `k` / `g` / `G` | Move between the cookies                        |
| `v`             | Show / mask the values                                |
| `e` / `Enter`   | Edit the cookie (form: name, value, domain, path, expires, secure, http only) |
| `n`             | Add a cookie                                          |
| `d` / `D`       | Delete the cookie / every cookie of its domain        |
| `X`             | Clear the jar (`y` confirms)                          |
| `Esc`           | Back to Collections                                   |

### Run view (`Enter` on a collection / folder, `gr`)

| Key             | Action                                                |
| --------------- | ----------------------------------------------------- |
| `j` / `k`, `Enter` | Move / open the step's request                     |
| `H` / `L`       | Older / newer run                                     |
| `s`             | Save the report: JUnit XML (`.xml`) or JSON (`.json`) |
| `Esc` / `q`     | Cancel a running run / close                          |

### History overlay (`'`)

| Key             | Action                                                |
| --------------- | ----------------------------------------------------- |
| `/`             | Search method, URL, status, date, request, collection |
| `f`             | One collection's sends (again: the next, then all)    |
| `Enter` / `l`   | Load the request and its response                     |
| `d` / `X`       | Delete the entry / clear the history (`y`)            |
| `Esc` / `q`     | Clear the search, then close / close                  |

## HTTP tab — URL bar

| Key             | Action                                                |
| --------------- | ----------------------------------------------------- |
| `h` / `←`       | Focus method (the bar's left end)                     |
| `l` / `→`       | Focus URL field (the right end)                       |
| `j` / `↓`       | Down to the request pane                              |
| `m` / `Enter` (on the method) | Cycle method forward (was `Space` / `m`) |
| `M`             | Cycle method back                                     |
| `e` / `Enter`   | Edit URL                                              |

## HTTP tab — request pane

| Key | Action                                                              |
| --- | ------------------------------------------------------------------- |
| `H` / `L`, `h` / `l`, `←` / `→`, `S-Tab` / `Tab` | Previous / next request sub-tab (Params / Headers / Body / Auth / Settings / Scripts / Assert) |
| `k` / `↑` at the top | Up to the URL bar                             |

### KV sub-tabs (Params, Headers, a Form body)

| Key             | Action                                                 |
| --------------- | ------------------------------------------------------ |
| `j` / `k` / `g` / `G` | Move row cursor                                  |
| `m`             | Toggle the cursor row's enabled flag (was `Space`)     |
| `a`             | Add a new row (drops into editing the key)             |
| `dd`            | Delete the cursor row                                  |
| `←` / `→`       | Key / value column; past either one, the sub-tab       |
| `e` / `Enter`   | Edit the cell under the column cursor                  |
| `Tab`           | (while editing) swap key ↔ value                       |
| `Esc` / `Enter` | (while editing) commit and stop                        |

### Body sub-tab

| Key             | Action                                                 |
| --------------- | ------------------------------------------------------ |
| `t` / `T`       | Cycle body kind: None → Raw → JSON → Form → Multipart → GraphQL |
| `m`             | (Form / Multipart) toggle the row's enabled flag       |
| `e` / `Enter`   | Start editing (or `q` in GraphQL mode)                 |
| `v`             | (GraphQL mode) edit variables JSON                     |
| (editing) `Enter` | Insert newline                                       |
| (editing) `Esc`   | Stop editing                                         |

### Auth / Settings sub-tabs, the Headers token-preset row

| Key             | Action                                                 |
| --------------- | ------------------------------------------------------ |
| `t` / `T`       | (Auth) cycle the auth kind: None, Inherit, Bearer, Basic, API key, OAuth 2.0, Digest, NTLM, AWS SigV4 |
| `Enter` / `e`   | (Auth) on a choice row: API key Header / Query, OAuth grant, token preset, PKCE (was `Space`); on a text field: edit it |
| `f`             | (Auth OAuth) fetch a token (bare `f`; `<leader> f` is search) |
| `t` / `Enter`   | (Headers, the virtual `Authorization` row) token preset: off / next (was `Space`) |
| `t` / `Enter`   | (Settings, row 1) toggle Follow redirects (was `Space`) |

### Scripts sub-tab

| Key            | Action                                              |
| -------------- | --------------------------------------------------- |
| `j` / `k`      | Switch focus between pre and post                   |
| `e` / `Enter`  | Edit the focused script                             |
| `t`            | Toggle language for the focused script (js / python) |

## HTTP tab — response pane

| Key                        | Action                                  |
| -------------------------- | --------------------------------------- |
| `H` / `L`, `Tab` / `S-Tab` | Cycle sub-tab (Body / Headers / Cookies / Logs) |
| (Body)                     | A read-only vim viewer (above): motions, `v` / `V` + `y`, `yy`, `Y`, `/` `?` `n` `N`, `za` / `zM` / `zR`, `zh` / `zl` sideways |
| `yh` / `yc` / `yC`         | Copy the headers / the request as curl / as code |
| `+` / `D`                  | Save the response as an example (was `e`) / diff against a picker of this request's last 20 responses (history) and its examples |
| (diff) `D` / `<` `>` / `n` `N` / `q` | Swap the sides / previous, next source / hunk / back |

### WebSocket (when method = `WS`)

The response pane is replaced with a streaming transcript.

| Key             | Action                                                 |
| --------------- | ------------------------------------------------------ |
| `i`             | Enter the input bar (only while session is `open`)     |
| `Enter`         | Send the typed line as a Text frame                    |
| `Esc`           | Leave input mode                                        |
| `x`             | Close the socket + dismiss the WS pane                 |

## Editor tab (tab 1)

`<leader>` defaults to `Space` — set in `[editor] leader`.

### Buffers + ex commands

| Key                                  | Action                                  |
| ------------------------------------ | --------------------------------------- |
| vim motions                          | `h j k l w b e W B E ^ 0 $ gg G H M L` + counts — see [Vim motions](#vim-motions) |
| `i` / `a` / `o`                      | Insert mode                             |
| `Esc`                                | Insert/visual → normal                  |
| `:e <path>` / `:enew`                | Open / scratch buffer                   |
| `:w` / `:q` / `:wq` / `:x`           | Save / close / save+close active buffer |
| `:b <n>` / `:b <name>`               | Switch active pane to buffer N / partial path |
| `:bn` / `:bp` / `Tab` / `S-Tab`      | Cycle the active pane through the buffer list |
| `:bd[!]` / `:bdl` / `:bdr` / `:bdo`  | Close buffer / left / right / others    |
| `:close[!]`                          | Close active pane (buffer kept hidden)  |
| `Y` / `p` / `P`                      | Yank the line / put after / put before (the register is the system clipboard) |
| `:set nu` / `:set rnu` / `:set nonu` | Line numbers absolute / relative / off  |
| `:wsave <name>` / `:wload <name>`    | Save / load a named workspace           |
| `:grep [--root <dir>] <pattern>`     | Workspace search modal, Text mode, pre-filled — over `<dir>` when given (`~`, `..`, relative to the project root). See "Workspace search modal" |
| `:help` / `:h`                       | Pop the global `?` help overlay         |
| `:preview` / `<leader> m p`          | Rendered markdown of the buffer in a split at the right (follows edits; `<leader> l` focuses it, `:q` there closes it) |
| `:preview!` / `<leader> m o`         | Open the file in `[ui] markdown_viewer` (default `mdx`, in your terminal; missing or empty: the OS opener) |

### Folding

| Key              | Action                                                        |
| ---------------- | ------------------------------------------------------------- |
| `za`             | Toggle the innermost fold at the cursor                       |
| `zo` / `zc`      | Open / close it (`zc` outside any fold says so)               |
| `zR` / `zM`      | Open all / close all folds                                    |
| `zj` / `zk`      | Next / previous fold header (open or closed; after `zM`, one hop per fold) |
| `zJ` / `zK`      | Next / previous closed fold header                            |
| `zv`             | Open the fold(s) under the cursor                             |
| `]z` / `[z`      | Last line / header of the open fold around the cursor         |
| `zz` / `zt` / `zb` | Scroll the cursor line to centre / top / bottom             |

`z` then any other key (or `Esc`) cancels. A closed fold is one line to
`j` / `k` and counts; search, `:N`, go-to-definition, workspace-search
hits and debugger stops that land inside one open it, and so does any
edit touching it. Folds come from the LSP (`fold:lsp`), indentation
(`fold:indent`) or Markdown headings (`fold:md`) — the modeline shows
which. `[editor] fold_gutter` (default on) draws `+` / `-` left of the
line numbers.

### Vim motions

Every editable text box is a full vim buffer: the Editor, the Files
inline edit, the Git commit / PR editors, Notes, the HTTP body /
script / settings editors, the Settings raw modes and the DB row
editor all get the whole table below - auto-pairs and auto-indent
included. Bare keys only.

| Group        | Keys |
| ------------ | ---- |
| Counts       | `{n}` before a motion or operator: `5j` `3w` `2dd` `4x` `3>>`; `{n}G` / `{n}gg` go to line n; one `u` undoes the lot |
| Find in line | `f` `t` `F` `T` + char; `;` / `,` repeat / reverse; after an operator: `dt)` `cf,` |
| WORD / end   | `W` `B` `E`, `ge`, `^` |
| Screen       | `H` `M` `L`; `zz` `zt` `zb` |
| Operators    | `d` / `c` / `y` + motion (`dw` `de` `db` `d$` `d0` `dG` `dgg` `dj` `dk`); `dd` `cc` `yy`; `C` `s` `S` `Y` `D` |
| Text objects | `i` / `a` + `w` `W` `"` `'` `` ` `` `(` `)` `b` `{` `}` `B` `[` `]` `<` `>`, after `d` / `c` / `y` or in visual mode |
| Repeat       | `.` (inserted text included); `3.` overrides the count |
| Search word  | `*` / `#`, then `n` / `N` |
| Indent       | `>>` / `<<`, `3>>`, `>j`, visual `>` / `<` |
| Small edits  | `r{c}`, `~`, `P`, `J` / `gJ` |
| Redo         | `U` (`Ctrl+R` too, if it reaches kludge) |
| Comments     | `gcc` (`3gcc`), `gc{motion}` (`gc3j` `gcip` `gcG`), visual `gc`; a file with no known syntax says `no comment syntax for <file>` |
| Surround     | `ys{motion}{char}` (`ysiw)` `ysiw(` `ysiwt` + tag), `yss{char}`, `cs{old}{new}` (`cs"'` `cst<p>`), `ds{char}`, visual `S{char}` |
| More objects | `ip` / `ap` paragraph, `it` / `at` tag, `ia` / `aa` argument (`dip` `cit` `daa`) |
| Substitute   | `:s/pat/rep/[g][c][i]`, `:%s`, `:'<,'>s` (`:` from visual), `:N,Ms`; Rust regex, `&` / `\1` in rep; `c` asks `y/n/a/q/l` |
| Registers    | `"a` named, `"A` append, `"0` last yank, `"_` blackhole, `"+` / `"*` clipboard (the default); `:reg` |
| Macros       | `q{a-z}` ... `q` record, `@{a-z}` replay (`3@a`), `@@` again |
| Marks        | `m{a-z}` local, `m{A-Z}` global (Editor: file + position, kept in the workspace), `'x` line / `` `x `` exact, `''` back |
| Insert aids  | Auto-pairs `( [ { " ' `` ` ``` (by the box's syntax: JSON / JS / Python / Rust / TOML / YAML pair brackets and quotes, Rust skips `'`, Markdown pairs backticks only) and auto-indent on `Enter` / `o` / `O` - every box (the Editor follows `[editor] auto_pairs` / `auto_indent`) |
| Matching     | `%`: the matching bracket (from before one on the line: the first bracket, then its partner), or on a quote the string's other quote; `{n}%` goes to n percent of the file |
| Reindent     | `={motion}` / `==` / `3==` / `gg=G` / visual `=`: the buffer's indent rules (after `{ ( [`, `:` in Python / YAML, closers back out) |
| Reflow       | `gq{motion}` / `gqq` / `gqip` / visual `gq`: wrap to `[editor] textwidth` (80), keeping the indent and a comment leader (`//` `///` `#` `--` `;` `*` `>`); list items hang |
| Reselect, last insert | `gv` the last visual selection, `gi` insert where insert mode was left |
| Changelist   | `g;` / `g,` older / newer change (100 entries, `3g;`) |
| Increment    | Editor: `<leader> =` / `<leader> -` (vim's Ctrl-A / Ctrl-X), `5 <leader> =` adds 5: decimal, `-n`, `0x` hex (case kept), `0b` binary, leading zeros kept |
| Line ex      | `:g/pat/cmd`, `:g!` / `:v` (with `d`, `s/a/b/`, `norm keys`), `:norm[al] keys` over a range (`:%norm A;`), `:sort[!] [u] [n] [i]` - each one undo step |
| Snippets     | After a snippet completion (insert): `Tab` / `S-Tab` next / previous placeholder, typing replaces it, mirrors follow, `$0` or `Esc` ends |

### Splits + leader chords

| Key                       | Action                                  |
| ------------------------- | --------------------------------------- |
| `:sp` / `:vsp` / `:only`  | Horiz / vert split / collapse to one    |
| `<leader> h/j/k/l`        | Geometric pane focus                    |
| `<leader> n` / `<leader> b` / `<leader> Tab` / `<leader> S-Tab` | Next / previous pane (`<leader> p` is the profile picker, as in every tab) |
| `<leader> z`              | Toggle maximize active pane             |
| `Shift + ←/→/↑/↓`         | Resize the nearest matching divider     |
| `<leader> e`              | Toggle the explorer sidebar             |
| `<leader> w n` / `<leader> w p` | Cycle workspaces                  |
| `<leader> 1..9`           | Jump to top-level kludge tab N (state preserved) |
| `<leader> <leader> e/g/h/c/n/s/f` | Bring a kludge tab forward by letter (the global tab group; the sheet lists them) |
| `<leader> <leader> q`     | Quit: the shell's `q` confirm (naming unsaved buffers); in an edit session `:qa` |
| `<leader> v`              | Visual block (vim's Ctrl-V): `I` / `A` on every row, `d` `c` `y` the rectangle, `$` to each end |
| `<leader> [` / `<leader> ]` | Back / forward through the jump list (vim's Ctrl-O / Ctrl-I) |
| `<leader> ,`              | Buffer picker: the open buffers, last used first |
| `<leader> =` / `<leader> -` | Increment / decrement the number at or after the cursor; a count before the leader multiplies (`5 <leader> =`) |

### Git in the editor

Signs in the gutter compare the buffer - unsaved edits included - with
the index: `+` added, `~` changed, `_` lines deleted below.
`[editor] git_signs` (default on); a large file has none.

| Key              | Action                                                  |
| ---------------- | ------------------------------------------------------- |
| `]c` / `[c`      | Next / previous hunk, wrapping                          |
| `<leader> g s`   | Stage the hunk under the cursor                         |
| `<leader> g r`   | Reset the hunk to the index (asks `y` / `n`; one undo step; `:w` writes it) |
| `<leader> g p`   | Preview the hunk in a popup (a read-only viewer; `q` / `Esc` close) |
| `<leader> g b`   | Blame the line on the status line: `author  date  summary  sha` |
| `<leader> g l`   | Toggle the cursor line's blame as dim text after the line |

### Selection, agent, files

| Key                        | Action                                     |
| -------------------------- | ------------------------------------------ |
| `<leader> t a` (visual)    | Queue the selection as context for the next chat turn |
| `<leader> t t` (visual)    | Paste the selection into the inline terminal (opens it) |
| `<leader> t c`             | The agent writes doc comments for the function / type at the cursor (or the selection); a diff popup: `y` applies (one undo), `n` discards |
| `<leader> t f`             | The same for every undocumented public item in the file |
| `<leader> t d`             | A decision note in the Notes tab for the symbol under the cursor (the file when none), `[[repo:path#symbol]]` filled in |
| `<leader> t n`             | The notes linking the symbol / file under the cursor, in a picker; `Enter` opens one at its line |
| `<leader> t w`             | The chat's `!why` card for the symbol under the cursor (the file when none): linking notes, naming notes, `uses` edges, commits |
| `a` / `r` / `d` / `y` (file tree) | New file (trailing `/`: a directory) / rename (open buffers follow) / delete (asks; `trash` when on `PATH`; its buffers close) / copy the path |
| `:colorscheme <name>`      | Syntax colours for the session (`dracula`, `github-dark`, `github-light`, `solarized-dark`, `solarized-light`, `gruvbox-dark`, a bat theme, a `.tmTheme`) |
| `:set so=N` / `cuc` / `tt` / `bri` / `lsp` | Scrolloff / cursor column / trim on save / breakindent / a large file back to LSP + syntax (and `no...` forms) |

### Test + ship workflow

| Key            | Action                                              |
| -------------- | --------------------------------------------------- |
| `<leader> t s` | Hand the active buffer's path to chat as `!ship <path>`. Resolves a per-repo `ProjectProfile` (heuristic-first detection of test / format / pre-commit commands) and drives the existing coder loop. See [`coder.md`](coder.md). |
| `<leader> t p` | Open the Git tab's ship pipeline through a PR (the Git tab's `W`) |

### LSP

| Key                          | Action                                       |
| ---------------------------- | -------------------------------------------- |
| `K` (normal)                 | Hover popup at the cursor                    |
| `<leader> r d` (normal)      | Go to definition (opens / focuses target)    |
| `<leader> a` (normal)        | Code-actions popup                           |
| `Up` / `Down` (popup open)   | Navigate completion / code-actions popup     |
| `Tab` / `S-Tab` (insert, completion popup open) | Same as Down / Up         |
| `Enter` (popup open)         | Accept selected item                         |
| `Esc` (popup open)           | Dismiss popup                                |
| `(` and `,` (insert)         | Auto-trigger signature help                  |
| `<leader> r n`               | Rename the symbol (prompt prefilled; every file, unopened ones written) |
| `<leader> r r` / `gr`        | References picker (type filters, `Enter` jumps) |
| `<leader> r f`               | Format the buffer; `[editor] format_on_save = true \| ["rs"]` after `:w` |
| `<leader> r s` / `<leader> r w` | Document / workspace symbols picker      |
| `<leader> r l`               | Diagnostics of every open buffer             |
| `]d` / `[d`                  | Next / previous diagnostic, wrapping         |
| `<leader> r e` / `gl`        | Every diagnostic on the line, in full, in a popup (a read-only viewer: `y` copies) |
| `<leader> r v`               | Toggle the line's first diagnostic as dim text after it (`[editor] diagnostic_text`) |
| `<leader> r h`               | Toggle inlay hints, drawn dim after the line (`[editor] inlay_hints`) |
| `<leader> r m`               | This project's recent files (last 50, kept with the workspace) |


Completion auto-triggers on identifier characters / `.` / `:` in insert mode.

### Debugger: the `F5` picker

| Key                          | Action                                       |
| ---------------------------- | -------------------------------------------- |
| `F5` / `<leader> d c`        | The launch picker (the `debug` document, then `.vscode/launch.json`); continue when stopped |
| `j` / `k`, `g` / `G`         | Move in the picker                           |
| `Enter` / `F5` / `1`..`9`    | Debug the entry                              |
| `r`                          | Run the entry without the debugger: output in the debug panel; `S-F5` / `<leader> d s` stops it, `<leader> d r` runs it again |
| `?`                          | The `.vscode/launch.json` configurations left out, and why |
| `Esc`                        | Close the picker                             |

## Git tab (tab 2)

| Key                      | Action                                  |
| ------------------------ | --------------------------------------- |
| `r` / `R`                | Open repo dropdown / refresh            |
| `B` / `S` / `L` / `D`    | Focus Branches / Status / Log / Diff (in the Diff `B` is a motion: `h` at column 0 leaves; in Log `B` is bisect and `Z` the reflog) |
| (Diff)                   | A read-only vim viewer (above): motions, `v` / `V` + `y`, `yy`, `Y`, `/` `?` `n` `N` |
| `j` / `k` / `Enter`      | Move cursor / open                      |
| `s` / `u` / `d` (Status) | Stage / unstage / discard               |
| `s` / `u` (Diff)         | Hunk-level stage / unstage (via `git apply --cached [--reverse]`) |
| `]` / `[` (Diff)         | Next / previous hunk                    |
| `za` / `zM` / `zR` (Diff)| Toggle fold / fold all / unfold all     |
| `gb` (Diff)              | Blame popup for the file under cursor   |
| `+` / `U`                | Stage all / unstage all (Status, and the work-tree review from either column) |
| `s` / `u` (review list)  | Stage / unstage the whole file under the cursor (work-tree review) |
| `c`                      | Commit — inline kludge-editor on `.git/COMMIT_EDITMSG`; `:wq` runs `git commit -F`, `:q!` aborts |
| `a` / `A` (Status)       | Amend HEAD editing its message / keeping it (`--no-edit`); asks when HEAD is pushed |
| `y` / `o` (Status)       | Copy the path / open the file in the Editor |
| `T`                      | Stash popup (`n` push form · `a` apply · `p` pop · `d` drop · `r` rename · `R` refresh) |
| `a` / `p` / `d` / `n` / `r` (Stashes) | Apply / pop / drop (y/N) / push form / rename the cursor stash |
| `M` (Status)             | Conflict resolve popup on a `U/U` row (`o`/`t`/`b` per hunk · `u` undo · `w` write & stage) |
| `I` (Log)                | Interactive rebase planner (`p`/`s`/`f`/`d`/`e` actions · `x` exec line · `J`/`K` reorder · `Enter` execute) |
| `Y` / `N`                | Continue / abort the rebase or merge in progress (works anywhere) |
| `P` / `p`                | Push popup (plain · `--force-with-lease`, name typed · `-u origin <branch>`) / pull popup (ff-only · rebase · merge) |
| `Enter` (Branches)       | Check out; a remote branch (under the `remotes/` fold) as a tracking branch |
| `n` `d` `D` `R` (Branches) | New branch from the cursor / delete (-d, y/N) / force delete (-D, type the name) / rename |
| `m` `b` `f` `u` `y` (Branches) | Merge into HEAD (`--no-ff` toggle) / rebase onto / fetch --all --prune / set HEAD's upstream / copy name |
| `r` (Log)                | Reword the commit (HEAD: amend; older: scripted `rebase -i`) |
| `/` `f` `M` (Log)        | Search (`text`, `s/text` = -S, `a/name`) / file history (`--follow`) / merges on-off |
| `Home` / `G` (Log)       | Top / bottom (`G` loads the next 200 commits) |
| `y` / `Y` / `c` (Log)    | Copy short / full SHA / check out detached (y/N) |
| `C` / `V` (Log)          | Cherry-pick the commit / mark a range for `C` (oldest first; conflicts open the resolve popup) |
| `v` / `g` (Log)          | Revert (`--no-edit`, y/N) / reset to the commit (soft · mixed · hard, hard typed) |
| `t` / `T` (Log)          | Tag the commit (a message makes it annotated) / tag list (`d` delete · `p` push · `y` copy) |
| `Z` (Log)                | Reflog in the Log's place (`Enter` review · `g` reset to it - the undo · `Esc` back) |
| `B` (Log)                | Bisect: the commit is bad, prompt for good; then `g` / `b` / `s` good / bad / skip, `R` reset; the title says `bisect: testing <sha> (N steps left)` |
| `w` / `M` (Branches)     | Worktrees (`Enter` switch · `a` add · `d` remove) / submodules (`Enter` open · `u` update --init) |
| `c` / `m` (PRs pane)     | `gh pr checkout` / `gh pr merge` (merge · squash · rebase, the number typed) |
| `[git] commands` keys    | Your own plain keys: `sh -c` with `{sha}` / `{branch}` / `{file}`, output in a viewer popup; built-in collisions skipped |
| `d`, `V` then `d` (Diff) | Discard the hunk / the selected lines from the work tree (y/N; index untouched) |
| `o` (Diff)               | Open the file in the Editor at the cursor's line |
| `H`                      | Open the PR popup (requires `gh`)       |

PR popup keys (after `H`):

| Key                  | Action                                       |
| -------------------- | -------------------------------------------- |
| `j` / `k`            | Select PR                                    |
| `Enter` / `l`        | Detail (`gh pr view`)                        |
| `n` (list)           | Create a PR — inline kludge-editor template with `# Base:` / `# Head:` retarget lines |
| `R`                  | Re-run `gh pr list`                          |
| `a` (detail)         | Approve — inline kludge-editor for the body  |
| `c` (detail)         | Comment — inline kludge-editor for the body  |
| `t` (detail)         | Threads sub-view — fetch review comments via `gh api .../comments` |
| `j` / `k` (threads)  | Select thread                                |
| `r` / `Enter` (threads) | Reply to the selected thread — inline kludge-editor; posts via `gh api -X POST .../replies` |
| `D` (detail)         | Load PR's full diff into the main Diff pane  |
| `o` (detail)         | Open in browser (`gh pr view --web`)         |
| `h` / `Backspace`    | Back (detail → list, threads → detail)       |
| `q` / `Esc`          | Close                                        |

## DB view (inside the Notes tab, tab 5)

Browser over the embedded store (SQLite) + inline vector search, with
delete / drop / compact ([db.md](db.md)). `L` in the Notes tab shows
it, `H` goes back; a footer row lists the keys for the pane in front.

| Key                            | Action                                     |
| ------------------------------ | ------------------------------------------ |
| `j` / `k`                      | Move cursor in the focused column          |
| `h` / `l` (or `Tab` / `S-Tab`) | Move focus between Trees / Entries / Detail |
| `Enter`                        | Trees: open the table's entries; Entries: the detail; Detail: edit the row |
| (Detail)                       | A read-only vim viewer over the value (above); `h` at column 0 / `Esc` back |
| `?` (`F1` in a prompt)         | Help: every DB key                         |
| `g` / `G`                      | Top / bottom of the focused column         |
| `R`                            | Re-discover trees                          |
| `M`                            | Load more (next 100 keys, or 2× top-K in vector mode) |
| `/`                            | Inline filter on the focused tree's keys (Esc cancels) |
| `v`                            | Vector-search prompt (Esc cancels)         |
| `Enter` (vector hit)           | Open the chunk's file in the Editor tab    |
| `d` (Entries)                  | Delete the selected row (`y` confirms)     |
| `D`                            | Drop the focused table (type its name; config / profile tables refused) |
| `C`                            | Compact the focused table                  |

## Notes tab (tab 5)

| Key             | Action                                          |
| --------------- | ----------------------------------------------- |
| `1` / `2`, `]` / `[` | The Notes / DB view (`1 Notes \| 2 DB` across the tab's top; `3`..`9` still jump tabs) |
| `j` / `k`, `g` / `End` | Move list cursor; top / bottom (`G` is the graph) |
| `h` / `l` / `b` | Focus list / detail / the Links section (`b` from the list; `Tab` still cycles kludge tabs) |
| (detail)        | A read-only vim viewer over the body (above); `Enter` edits, `h` at column 0 / `Esc` back |
| `n` / `e`       | New (a template picker first when `[notes] templates` has notes) / edit (vim-modal popup) - from the list |
| `d`             | Move the note to the trash (no confirm: `T` restores) |
| `T`             | The trash: `r` / `Enter` restore, `x` purge (`y` confirms), `Esc` back; purged after `[notes] trash_days` |
| `R`             | Reload from store (and sync the vault)         |
| `/`             | Substring filter on title                      |
| `t`             | Tag-filter prompt (substring on tags)          |
| `C`             | Category-filter prompt (substring on category) |
| `s`             | Vector search prompt                           |
| `P`             | Toggle pin (`*` marker)                                |
| `f`             | Follow a link: from the list the first that resolves; in the detail the one under the cursor. `[[Title]]`, `[[Title#Heading]]`, `[[Title\|alias]]`, `[[path/file.rs]]`, `[[file.rs#symbol]]` (code opens the Editor at the line) |
| `gf` (detail)   | Follow the link under the cursor (as `f`)      |
| `G`             | The link graph: two levels around the note (`->` out, `<-` in, counts); `Enter` jumps, `/` filters, `Esc` back |
| (Links section) | Backlinks with their linking line, Related notes and code (8 each); `j` / `k`, `Enter` opens, `h` / `Esc` back |
| `L`             | Load the embedder so Related runs (only while it is resident) |
| `<leader> d`    | Today's note, `Daily/YYYY-MM-DD`, in the editor (from the `daily` template) |
| `I`             | Import a folder of `.md` / `.markdown` / `.txt` (category from the folder path; re-import updates) |
| `r`             | Detail: raw markdown / rendered (the default)  |
| `O`             | Open the note (a temp `.md`) in `[ui] markdown_viewer` (default `mdx`, in your terminal; missing or empty: the OS opener) |
| `E`             | Bulk-export to a target directory              |
| `i`             | Attach image (file-path prompt, ≤ 8MB; appends `![alt](kludge://image/<id>)` to body) - from the list |
| `a`             | Detach (from the list; was `da`) — `0`-`9` removes the Nth attachment + strips its body ref |
| `[[` (in editor) | Autocomplete note titles and workspace files: `Tab` / `Down` next, `S-Tab` / `Up` previous, `Enter` completes, `Esc` closes the list |
| `:wq` / `:q!` (in editor) | Save / discard                       |
| `:export <path>` (in editor) | Write current buffer as `<path>.md` |

Inside the inline editor the front-matter block is:

```markdown
---
title: My Note
category: work/projects/X
tags: [a, b]
pinned: true
---
```

## Cloud tab (tab 4)

The full list is in [cloud.md](cloud.md); `?` / `F1` opens on **Here:
<pane>** (in the Valkey view a bare `?` is the value search, so
use `F1`).

| Key | Action |
| --- | --- |
| `1` / `2` / `3` / `4` / `5` | Valkey / S3 / DynamoDB / Vault / Lambda view (from the lists; the detail takes digits as counts) |
| `]` / `[` | Next / previous pane |
| (detail) | A read-only vim viewer (above), also over a `.` filtered value and a `?` value-search hit |
| `Enter` (Valkey, left) | Connect to the connection under the cursor (`@` = this terminal's) - it lists the first namespace's keys, never every key; on a namespace (or `*  all keys`), list its keys |
| `n` / `e` / `d` (Valkey, left) | Add / edit / remove a Valkey connection (name, url, auth `url` or `aws`); `e` on the `profile` entry opens the profile in Settings |
| `e` (a "not configured" screen) | Open the profile in the Settings tab |
| `n` (Valkey "not configured") | Add a Valkey connection |
| `Enter` / `l` (Lambda, functions) | Open the function: Config, Environment, Tags, Versions, Aliases, Policy, Logs load at once |
| `j` / `k` (Lambda, sections) | Show the section in the detail; `Enter` goes into it |
| `v` / `V` (Lambda environment) | Reveal / mask the row / every value (masked again once you leave the section) |
| `yy` / `Y` (Lambda environment) | Copy the revealed row's real value / every value (refused while anything is masked) |
| `R` (Lambda) | Functions: list again; sections: read all again; detail: the shown section again (Logs: the last lines) |
| `/` `?` `n` `N` (Lambda logs) | Search the log lines |
| `s` (Lambda) | Export the function list / the section as shown (the environment masked unless revealed) |

## Settings tab (tab 6)

See [settings.md](settings.md); `?` opens on **Here:
<state>** (tree, config grid, profile, raw, history, a form).

## Chat (focused via `i`)

### Commands (typed into the input)

| Command                   | Action                                                |
| ------------------------- | ----------------------------------------------------- |
| `!help`                   | Show command list in transcript                       |
| `!agents`                 | List configured agents and session state              |
| `!route <name>` / `auto`  | Pin / unpin routing                                   |
| `!broadcast`              | Toggle one-shot fan-out for next prompt               |
| `!strategy <name>` / `auto` | first-good · vote · none · auto                     |
| `!attach <path>`          | Queue file attachment for next turn                   |
| `!detach`                 | Clear queued attachments                              |
| `!file <p>[:s[-e]]`       | Read file (optional range) into next-turn context     |
| `!grep <pattern>`         | Run rg/grep, queue output as attachment               |
| `!sh <cmd>`               | Run `sh -c <cmd>`, queue output                       |
| `!ctx`                    | Dump active tab's `ChatContext`                       |
| `!reload`                 | Re-read the config documents                          |
| `!reset` / `!reset all`   | Tear down current / every cached session              |
| `!apply [--yolo]`         | Execute most recent plan                              |
| `!cancel`                 | Send `session/cancel` to every live session           |
| `!save <name>`            | Save transcript to the store                          |
| `!load <name>`            | Append a saved transcript                             |
| `!transcripts`            | List saved transcripts                                |
| `!clear`                  | Clear the transcript view                             |
| `!index [path] [--reset]` | Walk + embed the repo, capture a directory map        |
| `!search <query>`         | Cosine top-k snippets                                 |
| `!tree`                   | Show the directory map captured by the last `!index`  |
| `!rules` / `!rules reload`| List / reload merged rules                            |
| `!lint <path>`            | Run native lints over one file in the worktree        |
| `!agent [--dry] <utt>`    | Full coder loop: decompose → confirm → per-step coder + !apply + test (with retry) + reviewer. `--dry` is snapshot only. |
| `!skip <n> [n...]`        | While a plan awaits confirm, mark steps as skipped. |
| `!unskip <n> [n... \| all]`| Reverse `!skip`. `all` clears every skip.          |
| `!runs` / `!run <id>`     | List persisted coder runs / dump one in full        |
| `!resume [id]`            | Resume an in-flight coder run after a restart (defaults to newest in-flight; accepts an id prefix) |
| `!plan-deps`              | Dump the active plan's parallelism-eligible step groups |
| `!ship <path…>` / `--modified` / `--staged` / `--since <ref>` / `--last <N>` | Test+format pass over one file, an explicit list, or a git-derived batch (working-tree / staged / branch / last-N-commits). Single-file form bound to `<leader> t s` in the Editor. |
| `!usage` / `!cost`        | Per-agent token totals (session)                     |

### Browsing the transcript

| Key             | Action                              |
| --------------- | ----------------------------------- |
| `↑` / `↓`       | Scroll one line                     |
| `PgUp` / `PgDn` | Scroll one viewport                 |
| `Home`          | Top of transcript                   |
| `End`           | Bottom · re-arm auto-follow         |
| `Enter`         | Submit prompt · re-arm auto-follow  |
| `Esc`           | Leave chat focus                    |

### Apply confirmation (after `!apply`)

| Key             | Action                                          |
| --------------- | ----------------------------------------------- |
| `y` / `Enter`   | Run the current step                            |
| `n`             | Skip                                            |
| `a`             | Switch the rest of the plan to yolo             |
| `q` / `Esc`     | Abort                                           |

## Inline terminal (`` ` ``)

| Key             | Action                                                |
| --------------- | ----------------------------------------------------- |
| `Esc`           | Leave terminal focus (terminal stays open)            |
| `` ` ``         | Close terminal (when focused, sent to inner shell)    |
| Anything else   | Forwarded to the pty as the matching xterm sequence  |

## Workspace search modal

`F3` / `<leader> f` (Files) and `<leader> /` (Text) open one modal that
searches the workspace five ways — **Files** (fuzzy path), **Text**
(grep: `rg` if installed, else in-process), **Vector** (plain nearest
neighbours: every indexed root's code chunks and every note, by
cosine, best first), **RAG** (the code graph's neighbourhood of the
query, packed to a token budget: what the chat's RAG would send) and
**Ask** (a one-shot answer over the same pack, sources cited); `Tab` /
`S-Tab` switch mode and keep the query.

| Key | Action |
| --- | --- |
| type / `Backspace` | Edit the query |
| `Tab` / `S-Tab` | Cycle Files / Text / Vector / RAG / Ask |
| `Up` / `Down`, `PgUp` / `PgDn` | Move the selection; `S-Up` / `S-Down` scroll the preview. In RAG the first one hands the rows the keys (below) |
| `Enter` | Open in the Editor at the line (Ask: send the question first). RAG / Ask: a chunk or the definitions at the line, a repo hub's manifest; a note stays (`notes open in the Notes tab`). Vector: a code row at the chunk's line, a note row in the Notes tab |
| `F6` | Search another folder: a path, `~/...`, or relative to the current root (`..` works); `Up` / `Down` recall this session's last 8 roots |
| `F7` | Filter form: types, include globs, exclude globs, path prefix — kept for the session |
| `i` | When RAG / Ask says `no index for <root> (press i to index it)`, or Vector `nothing indexed yet`: index it, with `indexing N/M files` in the footer, then re-run |
| `F2` | (Ask) send the finished answer to chat as context. (RAG) send the packed sections as context, labelled `RAG (<summary>)`. (Text) project replace: type the replacement (`$1` groups), `Enter` reviews the `old -> new` preview, `t` excludes / includes a hit, `Enter` applies in the Editor (open buffers one undo each, other files written; `N files, M replacements`), `Esc` steps back |
| `F1` | Help on this mode's keys: the `?` modal opens over the search on "Workspace search - <mode>" (`?` is query text here); `Esc` comes back to the search |
| `Esc` | Close (RAG rows: back to the query first) |

The footer's right side names the mode's main keys, `F1 help` always
third (Files: `F6 folder | F7 filter | F1 help | Tab mode | Enter open
| Esc close`; Text adds `F2 replace`; Ask: `Enter ask | F2 to chat | F1
help | F6 folder | Tab mode | Esc close`), and over an empty query
Files and Text show three dim lines: `type to search  (F1 help)`,
`narrow: in:src/  t:py  g:*.rs  !g:*_test.py`, `F6 another folder  F7
filter form`.

**Vector mode** is the vectors alone: the query is embedded once (as
you pause, 3+ characters) and compared by cosine with every chunk of
every indexed root - not just the modal's root - and every note, the
50 nearest chunks and 25 nearest notes merged, highest first. Rows
read `0.62  code  repo:path:start-end  kind symbol` and `0.58  note
<title>`; the preview is the file at the chunk's line or the note's
body. When it cannot answer it says why where the rows would be:
`embeddings unavailable: <reason>`, `vector search failed: <the
store's error>` (a table embedded at another dimension names both
dimensions), or `nothing indexed yet - i indexes this root, kludge notes
import adds notes`. `F7` filters narrow the code rows.

**RAG mode** shows what the chat would retrieve for the question - the
same `Index::neighbourhood` and packer the chat's RAG, `!agent` and
`kludge kg neighbourhood` use: one row per packed section, in pack
order (`[decision]` / `[note]` notes, `[def] definitions`, `[hub]
<repo>`, `[chunk] repo/path:start-end kind qualname`), each followed by
its first body lines; the footer is the pack's summary and `~T tokens
of B, L left out`. Every printable key is query text until `Down` /
`Up` hands the rows the keys; then:

| Key (RAG rows) | Action |
| --- | --- |
| `j` / `k` | Move by section |
| `=` / `-` | Raise / lower the token budget by 500 (floor 500) and re-pack; for this open only - `[search] rag_budget_tokens` (else `[chat] rag_budget_tokens`) is where it starts |
| `w` | On a chunk or the definitions: close and run `!why <repo>:<path>#<symbol>` in the chat (what the editor's `<leader> t w` runs) |
| `d` | Close and run `!design <query>` in the chat |
| `Esc` / `Backspace` | Back to the query |

Filter tokens in the query narrow every mode and show as chips in the
header: `t:py` / `t:rs` (file types — rg's names), `g:services/billing/**`
(include glob, repeatable), `!g:*_test.py` (exclude glob), `in:src/`
(path prefix). A token overrides the same field of the `F7` form for
that query. A glob with a `/` matches the path from the root, one
without matches the file name.

`[search] exclude = ["target/", "*.lock", "node_modules/"]` and a
per-repo `.kludge/search-ignore` (both gitignore syntax) keep paths out
of Files, Text and `!index`. When RAG or Ask comes back empty the
modal says why: no index for the root, the model loading, or
`embeddings unavailable: <reason>` (missing bundled model files name
`kludge fetch-models`). `:grep --root <dir> <pattern>` opens Text mode
over another folder from the editor.

### Ask from the shell

`kludge ask "<question>"` is Ask without the modal - for scripts and
other tools (Pluck calls it):

```
kludge ask "how does auth work"
kludge ask "why is the retry capped" --repo ~/src/api --agent claude
echo "what does the users endpoint return" | kludge ask - --json
```

It retrieves in its own process, from the store as it is: the code and
notes around the question (the same neighbourhood as RAG / Ask, over
every indexed root or `--repo`) and the best few rows of the HTTP
history. Files that look like they hold secrets (`*password*`,
`*secret*`, `*credential*`, `.env*`, `*.pem`, `*.key`) are left out, and
every value that looks secret - `password = ...`, `API_TOKEN=...`,
`Authorization: ...`, a bearer token, `?api_key=...`, an HTTP header or
body field named like a secret - is masked before anything is packed or
sent. When the embedder is down it answers from the text matches and
says `vectors unavailable: <reason>; text matches only`; when nothing in
the store matches it still asks, without context, and says so.

The answer streams to stdout, then a blank line and the sources:

```
sources:
  note  Decision: auth uses bearer tokens
  code  api:auth.py:4-7  check_token
  http  GET https://api.example/auth/me?api_key=********  #1730000000000000
```

| Flag | |
| --- | --- |
| `--agent <name>` | Who answers; default `[search] ask_agent`, else the chat's default agent |
| `--profile <p>` | Whose `[env]` part the agent gets (default `[profiles] active`) |
| `--repo <root>` | Only that root's code (notes and HTTP history still searched) |
| `--k <n>` | Hits per source (default: 8 code, 6 notes, 3 HTTP rows) |
| `--budget <tokens>` | What the context is packed to (default `[search] rag_budget_tokens`) |
| `--dry-run` | Print what an ask would use and stop - no retrieval, no agent call; the question may be left out |
| `--json` | JSON lines: `{"type":"text",...}` per chunk, `{"type":"source","kind":"note\|code\|http","ref":...,"score":...}` (a `code` source adds `"root"`, its root's absolute path, after `ref`), `{"type":"done","agent":...}`; `{"type":"error","message":...}` last on a failure |

Exit 0 on an answer, 1 when there is no agent, it fails or times out
(3 minutes), 2 for a usage error. It opens the store read-only and
writes nothing; no terminal is needed and it never prompts.

`kludge ask --dry-run` answers "which agent, which model?" without
reading the config yourself:

```
$ kludge ask --dry-run
agent     claude (kind acp, from [search] ask_agent)
embedder  bundled bge-small-en-v1.5
budget    1500 tokens
k         code 8  notes 6  http 3
```

The agent's source is `--agent`, `[search] ask_agent` or `chat default`.
With `--json` it is one line, `{"type":"plan","agent":{"name","kind",
"source"},"embedder":{"backend","model"},"budget":N,"k":{"code",
"notes","http"}}`; with no agent configured it exits 1 with the reason
(and the `error` event with `--json`).

