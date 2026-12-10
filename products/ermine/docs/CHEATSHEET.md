# Ermine cheat sheet

The keys and commands you use most, by task. Keys are written as in `config.toml`:
`<Ctrl-x>` is Ctrl+x, `<Meta-x>` is ⌘x, `gg` is `g` then `g`. A ⌘ chord is the same chord
with Ctrl+Alt on Linux (`<Ctrl-Alt-d>` for `<Meta-d>`; Ctrl+Alt+1..9 are the window
manager's, so tab N is `<Ctrl-Alt-t>` N there). Every binding is in
[KEYS.md](reference/KEYS.md); in the browser, `<Space>?` or `F1` lists them.

## Moving around

| Key | Does |
|---|---|
| `j` `k` `h` `l` | scroll down, up, left, right (`5j`: five times) |
| `gg` `G` | top, bottom of the page |
| `<Ctrl-d>` `<Ctrl-u>` | half a page down, up |
| `<Ctrl-f>` `<Ctrl-b>` | a page down, up |
| `H` `L` | back, forward (`th` `tl`: in a new tab) |
| `[[` `]]` | previous, next page: the page's prev/next link (`{{` `}}`: in a new tab) |
| `r` `R` | reload, reload without cache |
| `o` `O` | open a URL or search, in this tab or a new one |
| `go` `gO` | edit the current URL, then open it here or in a new tab |
| `/` `?` then `n` `N` | find on the page (type, Return), next and previous match |
| `<Meta-f>` `<Meta-g>` `<Meta-Shift-g>` | the same as in Chrome: find, next, previous match |
| `<Escape>` | clear the search highlights; the page gets it too, so an open menu closes |
| `gu` `gU` | up one level of the URL |
| `<Ctrl-a>` `<Ctrl-x>` | increment, decrement the last number in the URL |
| `+` `-` `=` | zoom in, out, reset |
| `` `a `` `'a` | set mark `a`, jump to it (`A`–`Z`: across pages) |
| `yy` `yt` `ym` | yank URL, title, Markdown link |
| `pp` `Pp` | open the clipboard's URL here, in a new tab |
| `<Ctrl-h>` | home page |
| `gf` | view source |
| `wi` | developer tools |

## Hints

| Key | Does |
|---|---|
| `f` | follow a link or click an element |
| `F` `;b` `;f` | open in a new tab, background tab, foreground tab |
| `;p` | open the link in a new pane of this tab |
| `wf` | open in a new window |
| `;y` `;o` | yank the link, put it on the command line |
| `;i` `;I` | hint images, open one in a new tab |
| `;d` | download the link |
| `;h` | hover over the element |
| `;r` `;R` | rapid: open many links in background tabs (or windows) until `<Escape>` |
| `;t` `gi` | hint text fields, focus the first one |
| `gI` | focus the text field of an open dialog, menu or dropdown |
| `;c` | put the caret at the start of a block of text ([caret mode](#selecting-text-caret-mode)) |
| `<Escape>` | leave hint mode |

## Link keys (lynx)

| Key | Does |
|---|---|
| `<Shift-Down>` `<Shift-Up>` | highlight the next, previous link or control (from the first or last one on screen) |
| `<Shift-Right>` | follow the highlighted one (a text field: focus it) |
| `<Shift-Left>` | back |
| `<Escape>` | remove the highlight |

A focused text field keeps Shift+arrows for selecting text; the plain arrows still scroll.

## Tabs and panes

| Key | Does |
|---|---|
| `J` `K` | next, previous tab |
| `<Meta-1>` … `<Meta-8>`, `<Meta-9>` | tab 1 to 8, the last tab |
| `g0` `g$` | first, last tab |
| `T` `gt` | pick a tab by number, by name, title or URL |
| `gn` | pick a tab by its name (`:tab-rename`); the list shows named tabs first |
| `<Ctrl-^>` | the tab you were on before |
| `:tab-focus stack-prev`, `stack-next` | back and forth through the tabs you visited |
| `d` `u` | close the tab, undo the close |
| `D` `co` | close the tab selecting the other neighbour, close all other tabs |
| `gm` `gJ` `gK` | move the tab (to the count's position), right, left |
| `gC` `<Ctrl-p>` `<Alt-m>` | clone, pin, mute the tab |
| `<Meta-t>` then `n` `x` `h` `l` `r` `H` `L` | tab group: new, close, previous, next, rename, move left, right |
| `<Meta-d>` | new pane in this tab |
| `<Meta-h>` `<Meta-j>` `<Meta-k>` `<Meta-l>`, `<Meta-n>` | focus the pane left, down, up, right; cycle |
| `<Meta-w>` | close the pane |
| `<Meta-z>` | zoom the pane to the whole tab and back |
| `<Meta-p>f`, `<Space>f` | the pane alone on the whole screen, without the bars; again or `<Escape>` to go back |
| `<Meta-Return>` | swap the pane with the master |
| `<Meta-Left>` `<Meta-Right>` | narrower, wider master column |
| `<Meta-p>` then `n` `x` `z` `p` `t` | pane group: new, close, zoom, promote, tile or monocle |
| `<Meta-p>` then `=` `-` | one more, one fewer master pane |
| `<Meta-p>0`, `<Space>0` | lost in a layout? put it back to the default |
| `<Meta-p>` then `b` `m` `M` `c` | break the pane out to a tab, move it to another tab, pull another tab's panes in, rename it |
| `<Space>` then `h` `j` `k` `l` `m` `t` | the same pane moves without ⌘: focus, master, zoom |
| `<Meta-p>M` then a digit, `:tab-merge 2` | pull tab 2's panes into this tab |
| `:tab-select 2.3` | focus pane 3 of tab 2 |
| `xt` `xb` | hide or show the tab bar, the pane borders |
| `xx` | hide or show the title bar and the tab bar together (this run only) |

## Selecting text (caret mode)

To copy a word: `/word` Return, `v` (the match is selected), `y`. To start anywhere else
on the screen: `;c` and a label. The statusbar lists the keys while caret mode is on.

| Key | Does |
|---|---|
| `v` `V` | enter caret mode (selecting the search match, if any), enter it selecting by line |
| `;c` | enter caret mode at the start of a hinted block of text |
| `h` `j` `k` `l`, the arrows | move by character and line |
| `<Shift-Left>` `<Shift-Right>` ... | start selecting (if not yet) and extend, as in a text field |
| `f` | jump to another block of text by its hint label |
| `/` `?` | search; Return puts the caret on the match, still in caret mode |
| `w` `b` `e` | next word, previous word, end of word |
| `0` `$` `gg` `G` | start, end of line; start, end of document |
| `[` `]` `{` `}` | previous, next block start; previous, next block end |
| `v` `<Space>` `V` | start or stop selecting, by line |
| `o` | swap the selection's ends |
| `<Ctrl-Space>` | drop the selection |
| `y` `<Return>` `Y` | copy the selection and leave caret mode (`Y`: primary selection) |
| `H` `J` `K` `L` | scroll the page |
| `c` `<Escape>` | back to normal mode |
| `<Return>` `<Ctrl-Return>` | in normal mode: follow the link under the selection, in a new tab |

## Bookmarks and quickmarks

| Key | Does |
|---|---|
| `m` `b` `B` | save a quickmark (you name it), load one, load one in a new tab |
| `M` | bookmark the page |
| `gM` | bookmark the page in a folder (completion lists the folders); on a bookmarked page, move it |
| `<Space>b` | pick a bookmark by its label (Shift: new tab); `:bookmark-key j` gives one its own |
| `gb` `gB` | load a bookmark, in a new tab |
| `Sq` `Sb` | list quickmarks and bookmarks (`ermine://bookmarks`) |
| `Sh` | history (`ermine://history`) |

Folders: `gM`, type `Work/Jira` (new names are created, `<Tab>` picks an existing one),
`<Return>`. To file bookmarks you already have, `gM` on the page again or **move** on
`ermine://bookmarks`. **new folder** there (`:bookmark-folder-new Work`) makes an empty
folder; **rename** renames or nests one (`Work` to `Archive/Work`).

## Command line

| Key | Does |
|---|---|
| `:` | open the command line |
| `<Tab>` `<Shift-Tab>` | next, previous completion |
| `<Up>` `<Down>` | walk the command history |
| `<Ctrl-Tab>` | next completion category |
| `<Ctrl-d>` | delete the completion item (a history entry, a bookmark) |
| `<Return>` `<Escape>` | run, leave |
| `<Ctrl-a>` `<Ctrl-e>` `<Ctrl-u>` `<Ctrl-k>` `<Ctrl-w>` | readline: start, end, delete to start, to end, word |
| `.` | in normal mode: repeat the last command |
| `:cmd1 ;; cmd2` | run two commands |

## Editing

| Key or command | Does |
|---|---|
| `i` `<Escape>` | insert mode, back to normal (the page gets the Escape too; `<Ctrl-[>` leaves unseen) |
| `<Ctrl-e>` | in insert mode: edit the focused field in your editor (`:edit-text`) |
| `:config-edit`, `<Meta-,>` | edit `config.toml`; it is reloaded when you save |
| `<Meta-c>` `<Meta-v>` `<Meta-x>` `<Meta-a>` `<Meta-z>` | macOS, in a text field: copy, paste, cut, select all, undo |
| `<Ctrl-v>` `<Shift-Escape>` | passthrough mode (every key goes to the page), leave it |

## Windows

| Key or command | Does |
|---|---|
| `<Ctrl-n>` `wo` | new window, open a URL in one |
| `<Ctrl-Shift-n>`, `:open -p` | private tab |
| `<Ctrl-Shift-w>`, `:close` | close the window |
| `gD`, `:tab-give` | move the tab to another window |
| `:tab-take`, `:window-only` | take a tab from another window, close the other windows |

## Downloads

| Key or command | Does |
|---|---|
| `;d` `gd` | download a link, the page |
| `ad` `cd` | cancel the last download, clear finished ones |
| `:download-open` | open the last download |
| `:download-retry`, `:download-delete` | retry a failed one, delete the file |

## Quitting

| Key or command | Does |
|---|---|
| `:qa`, `ZQ`, `<Ctrl-q>`, `<Meta-q>` | quit |
| `:wq`, `:wqa`, `ZZ` | save the session, then quit |
| `:q` | close the window |
| `:w` | save the session |
| `:restart` | restart, keeping the tabs |

## Which keys come next

Type the start of a binding (`g`, `;`, `<Meta-p>`) and wait half a second: a sheet lists
the keys that can follow and what they do. `keyhint.delay` sets the wait,
`keyhint.blacklist = ["*"]` turns it off. `<Space>?` (or `F1`, `<Meta-?>`) opens the
searchable list of every binding (what you can type, the shared keys, then each mode's);
Enter runs the selected one.

## Things you might be missing

The same list starts the [guide](GUIDE.md#things-you-might-be-missing).

- `:help` opens the help index; `:help :open` or `:help tabs.position` one topic.
- `<Space>?` (or `F1`) lists every binding, searchable; Enter runs one.
- Wait after a prefix key (`g`, `;`, `<Meta-p>`) and a sheet shows what can follow.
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
- `xt` hides and shows the tab bar, `xb` the borders between panes (`panes.borders`).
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
