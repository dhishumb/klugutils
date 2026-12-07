# Finding keys and help

Every key kludge has is listed in [keys.md](keys.md), which is generated
from the same tables the in-app help shows, so the two always agree.
This page is about finding the key you want.

kludge ships no `Ctrl-` or `Alt-` built-in keys, so it never collides
with a terminal multiplexer or window manager that owns them. vim's Ctrl keys have bare-key equivalents in the editors: `U` redoes
(`Ctrl+R`), `PgUp` / `PgDn` page (`Ctrl+U` / `Ctrl+D`). The default
`keymaps` document does ship seven Ctrl tab jumps as ordinary *user*
bindings (see [Tab jumps](#tab-jumps) below); delete any your multiplexer
needs.

There is no tab bar: the window's last row is the shell's **status
row** - `Space ? keys` on the left, `profile:<name>` and the tab in
front (`N name`, its digit) on the right. `[ui] tab_bar = true` brings
a tab bar across the top instead (and drops the status row).

## The `?` modal

Press `?` (or `F1`, which works from anywhere, an editor buffer
included; or `<leader> ?`). The modal opens on **Here** - the keys of
the pane, popup or mode you are in, titled `Here: <state>` - then
**Type**: what you can type into (the `F4` palette, the chat input and
its `!` commands - `!help` lists them -, the workspace search, `/` in
this help). After it come the tab's most-used keys, the global keys and
every section of the tab. `j` / `k` move, `h` / `l` (or `Tab` / `S-Tab`) switch
category, `g` / `G` go to the first / last key, `PgUp` / `PgDn` move ten
rows, `/` fuzzy-searches every binding with the matches highlighted
(`Enter` keeps the hits, `Esc` clears). `Esc` with no search, `q` or `?`
closes. The full list is [keys.md](keys.md#key-help-). When an embedder is reachable, related
bindings the fuzzy match missed are appended as `~related`.

A focused text viewer takes a plain `?` as a backward search; `F1`
still opens the help there.

## The which-key sheet

`<leader>` is the global chord prefix - `[editor] leader`, space by
default. Press it and pause: the which-key sheet opens over the bottom
of the tab (after `[editor] which_key_delay_ms`, 300 ms) and lists every
key that means something from there. Walk deeper and it follows; `Esc`
cancels. The leader's chords (`f` `/` `c` `s` `i` `p` `?` `1`-`9`, and
the leader again for the tab group) mean the same in **every tab**: on a
list, in the Git review, over a full-size Cloud detail or HTTP response,
in the Settings history, and inside an editor buffer (normal mode). Only
a text field, a form or a vim buffer in insert mode takes `Space` as
text. A tab's bare key stays its own: `f` fetches a token in HTTP Auth,
`p` pulls in Git, while `<leader> f` / `<leader> p` are search / the
picker there too.

**No tab binds a bare `Space`** - it is the leader and nothing else.
Toggles and cycles are `t` (or `Enter` on a choice row), row marks and
`[x]` checkboxes `m`. A key after `Space` that is not a chord goes to the
tab, as if typed alone - never to the shell's own keys (`!` `q` `~` `\`
`` ` `` `Tab`), so a mistyped chord (`Space !` on the way to `Space 1`)
can't suspend kludge or ask to quit.

## Tab jumps

A tab is built the first time it is visited (by any route: a letter, a
digit, `Tab`, the palette, or another tab handing it work, like Files
opening a file in the Editor), so a session pays only for the tabs it
uses. Three ways to reach one:

- the tab group: `<leader> <leader>` then the tab's letter - `e` Editor,
  `g` Git, `h` HTTP, `c` Cloud, `n` Notes, `s` Settings, `f` Files; `q`
  quits from every tab, and a third `<leader>` opens the session switcher
  (also in the `F4` palette as "Switch session...");

- a digit: `1`-`9` (or `<leader> 1`-`9`) is tab N in the `[ui] tabs`
  order;

- the default Ctrl user bindings: `ctrl+e` Editor, `ctrl+g` Git,
  `ctrl+h` HTTP, `ctrl+l` Cloud, `ctrl+n` Notes, `ctrl+t` Settings,
  `ctrl+y` Files.

The `ctrl+` keys are **user bindings** in the default `keymaps`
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

## Finding a key: `kludge keys`

From a shell, `kludge keys <what it does>` (`kl keys`) prints the
keybindings and commands that match, best first - one per line as
`key  what  (tab > section)`. It searches the key reference
([keys.md](keys.md)), the guides and the CLI's own commands, with no
model: an index of the lines, matched by their words and by meaning
(the bundled embedder), so "make the database file smaller" finds
`kludge db compact` and a key itself (`kludge keys gc`) comes first.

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
to be installed for it. An agent set to `help = "full"` (a hosted one) is
sent the whole key reference instead. `!help` in the chat lists the chat
commands; the keys are in [keys.md](keys.md#chat-commands-).

## Every text viewer (read-only)

Every pane that shows text answers the same vim keys - a viewer as much
as an editor - so anything kludge shows can be selected and copied
without editing or saving: the Cloud detail (also after a `.` filter
and on a `?` value-search hit), the HTTP response body, the Git Preview
and review diff, the DB view's detail, the Notes detail, the Files
preview (`]`), a read-only editor buffer.

Move with `h j k l`, `w b e`, `W B E` (counts: `3j`, `2w`), `0` / `^` /
`$` (line start / first non-blank / end), `gg` / `G` / `{n}G` (top /
bottom / line `n`), `{` / `}` (blank lines), `%` (the matching bracket),
`PgUp` / `PgDn` (a page) and `zz` (the cursor line in the middle).
Search with `/` / `?`, then `n` / `N`. Copy with `v` / `V` then `y`
(characters / lines), `yy` (the line), `y` + a motion (`yw`, `y$`,
`yj`), or `Y` (the whole text); `"a` before a yank puts it in register
`a` where the pane yanks into the editor's registers. `Esc` drops the
selection (then does the pane's own `Esc`).

Nothing edits: `i a o d c x p u` do nothing to the text (a pane may use
one for a non-editing action of its own: HTTP `o` opens the body in the
Editor, Git `s` / `u` / `d` stage / discard), and the title or modeline
says `read-only` (`VISUAL read-only` / `V-LINE read-only` while
selecting). While a viewer has the keys, digits are counts and `?`
searches back (`F1` still opens help); leave it (`h` at column 0, `Esc`,
`[`) before a digit switches views or tabs.
