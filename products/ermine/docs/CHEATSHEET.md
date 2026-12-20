# Ermine cheat sheet

How to find a key. Ermine lists its keys from the keymap in effect, your own bindings
included, so nothing here can go out of date: the lists below are where the keys are.

Keys are written as in `config.toml`: `<Ctrl-x>` is Ctrl+x, `<Meta-x>` is ⌘x, `gg` is
`g` then `g`. A ⌘ chord is the same chord with Ctrl+Alt on Linux (`<Ctrl-Alt-d>` for
`<Meta-d>`; Ctrl+Alt+1..9 are the window manager's, so tab N is `<Ctrl-Alt-t>` N there).

## Every key, by topic

`<Space>?` or `F1` opens `:keys`: every binding in effect, grouped by topic (tabs, panes,
navigation, scroll, hints, open, bookmarks, search, yank, zoom, window/view, page,
downloads, passwords, sessions, settings, modes, marks & macros, help, and one topic for
each mode's own keys: insert, caret, command line, prompt, passthrough). Your bindings
replace the default in its topic; a key bound to a command with no topic is under
`other`.

| Key in `:keys` | Does |
|---|---|
| `<Right>` `<Tab>` | next topic |
| `<Left>` `<Shift-Tab>` | previous topic |
| typing | search every topic; each hit shows its topic |
| `<Up>` `<Down>` | move in the list |
| `<Return>` | run the selected key |
| `<Escape>` | clear what you typed; a second `<Escape>` closes the list |

It opens on the topic of the mode you are in: from caret mode on caret, from the command
line on command line. The strip above the list shows the topics with their counts.

## Which keys come next

Type the start of a binding (`g`, `x`, `;`, `<Space>`, `<Meta-p>`) and wait half a
second: one row above the statusbar shows the keys that can follow, in plain words.

```
x window/view:  b pane borders  d downloads bar  o open bg tab  O edit URL bg tab  t tab bar  x title+tab bar     ? keys
```

- `+name` is a further group: `s +js for now` after `t`.
- `... 1/3` means more keys than fit: `Tab` turns the page (`Shift+Tab` where `Tab` is
  bound after that prefix). Nothing is left out; it is on another page.
- The last words name the key that opens `:keys` on that prefix's topic: `? keys` or
  `F1 keys`, or `:keys` when both are bound there.

`keyhint.delay` sets the wait, `keyhint.blacklist = ["*"]` turns the row off.

## From a terminal

`ermine keys` prints the same list without starting the browser (it reads `config.toml`
and `autoconfig.toml` and writes nothing, so it is safe beside a running Ermine):

```
ermine keys                 # every key by topic
ermine keys tab bar         # the rows with every word
ermine keys --json          # for scripts: {"schema": 1, "keys": [{keys, what, topic, section}]}
ermine keys --tsv
```

## Every default

[KEYS.md](reference/KEYS.md) lists every default binding twice: by topic with the same
plain words, and by mode with the command each key runs.

## Things you might be missing

The same list starts the [guide](GUIDE.md#things-you-might-be-missing).

- `:help` opens the help index; `:help :open` or `:help tabs.position` one topic.
- `v` starts [caret mode](GUIDE.md#caret-mode): select text with the keyboard, `y` copies it.
- `;p` opens a link in a [pane](GUIDE.md#tabs-and-panes) beside the page.
- `<Meta-p>b` breaks a pane out into its own tab, `<Meta-p>m` moves it to another tab,
  `<Meta-p>M 2` (`:tab-merge 2`) pulls tab 2's panes into this one.
- `:tab-select 2.3` (or `gt` and completion) focuses pane 3 of tab 2; `ermine://tabs`
  lists every tab and pane as links.
- `gM` files a bookmark in a folder (`Work/Jira`); `ermine://bookmarks` moves, renames
  and deletes them.
- `gI` focuses the text field of an open dialog, menu or dropdown, where `gi` finds none.
- `` `a `` saves the scroll position as mark `a`, `'a` jumps back; `A`–`Z` work across pages.
- `q` then a letter records a macro of the commands you run; `@` and the letter replays it.
- `.` repeats the last command.
- `:config-cycle tabs.position top bottom` cycles a setting; bind it to a key.
- `xt` hides and shows the tab bar, `xb` the borders between panes (`panes.borders`),
  `xx` the title bar and the tab bar together, `xd` the downloads bar (Escape hides it
  too; its downloads go on, counted in the statusbar).
- `:config-diff` shows every setting you changed.
- The `aliases` setting names commands: `:qa` (quit) and `:wq` (save the session and
  quit) are aliases.
- `:screenshot ~/shot.png` saves the visible page as an image.
- `:session-save work`, later `:session-load work`, keeps a set of tabs with their panes.
- `:spawn --userscript NAME` runs a qutebrowser userscript; `:spawn mpv {url}` any program.
- `:later 3000 reload` runs a command later.
- `ermine URL` in a terminal opens the URL in the Ermine that is already running.
- Scripts in Python, Node or Rust add commands and bindings over the RPC socket
  ([RPC.md](RPC.md)); `startup = [...]` in the config starts them with Ermine.
- `ermine-extras` adds `:jump` (one fuzzy picker over every tab, pane and bookmark),
  `:pr` (your open pull requests) and `:term` (a terminal in the page's GitHub clone)
  ([extras/README.md](../extras/README.md)).
- `auto_save.session = true` reopens your tabs after a crash or restart, as Chrome does.
- `ermine --check-config` checks your config without starting the browser.
- `:adblock-update` once, and ads are blocked from then on.
- JSON and Markdown files show [pretty-printed and rendered](GUIDE.md#json-and-markdown-files);
  the Raw checkbox at the top shows the text as served.
