# Ermine user guide

A tour from the first start to daily use. Ermine is qutebrowser's keyboard model on
Chromium: if you know qutebrowser, read [Things you might be missing](#things-you-might-be-missing)
and [QUTEBROWSER.md](QUTEBROWSER.md). The [cheat sheet](CHEATSHEET.md) tells you how to find a key;
the references list every [command](reference/COMMANDS.md), [setting](reference/SETTINGS.md)
and [binding](reference/KEYS.md). In the browser, `:help` opens all of this.

## Coming from Chrome

What you did in Chrome, and the key for it here (normal mode; `<Escape>` gets you back to
it). The start page lists the everyday ones with your own bindings, and `F1` searches
every key by what it does: type `back`, `find`, `copy` or `folder`.

| In Chrome | In Ermine |
|---|---|
| Back, forward (⌘[ ⌘]) | `H`, `L`. ⌘[ and ⌘] switch to the previous and next tab here, like `K` and `J` |
| Reload (⌘R) | `r`; `R` without the cache |
| New tab (⌘T) | `O` asks for a URL or search and opens it in a new tab; `<Ctrl-t>` opens the start page |
| Close tab (⌘W) | `d` or ⌘x. ⌘w closes the pane, which is the whole tab unless you split it; `u` reopens |
| Address bar (⌘L) | `o` opens a URL or search here, `O` in a new tab, `go` edits the current URL |
| Find (⌘F) | ⌘F or `/`, type, `<Return>`; then `n` next, `N` previous |
| Copy text | `v` ([caret mode](#caret-mode)) or `;c` and a label, move to the start (`h` `j` `k` `l`, the arrows, `w` `b`), `v` or Shift+arrows, move to the end, `y`. Or select with the mouse and ⌘C |
| Copy the URL | `yy` |
| Bookmark (⌘D) | `M`; `gM` asks for a folder, `<Tab>` picks one, a new name creates it |
| Bookmark manager (⌘⌥B) | `Sq` opens `ermine://bookmarks`: **move** files a bookmark into a folder, **rename** renames or nests a folder, **new folder** makes an empty one |
| Saved passwords | sign in and answer `y`; later `<Ctrl-Shift-L>` fills the login form ([Passwords](#passwords)) |
| History (⌘Y) | `Sh` |
| Downloads (⌘⇧J) | the downloads bar under the tabs (`xd` or Escape hides it); `gd` downloads the page, `;d` a link, `:download-open` opens the last |
| Zoom (⌘+ ⌘- ⌘0) | `+`, `-`, `=` |
| Developer tools (⌘⌥I) | `wi` |
| Private tab (Chrome's private window, ⌘⇧N) | `<Ctrl-Shift-n>` |
| Click a link | `f` and the letters on its label; `F` opens it in a new tab |
| Every shortcut | `F1` (or `<Space>?`, ⌘?): type to filter, `<Return>` runs one |

Bookmark folders, step by step:

1. Bookmark a page into a folder: `gM`, type `Work/Jira` (it is created) or pick a folder
   with `<Tab>`, `<Return>`. `<Return>` alone keeps it at the top level.
2. File a page you already bookmarked: `gM` on it again, or **move** on `ermine://bookmarks`
   (or `:bookmark-move URL`), then the folder.
3. Make an empty folder first: **new folder** on `ermine://bookmarks`, or
   `:bookmark-folder-new Work/Jira`.
4. Rename or nest a folder: **rename** on `ermine://bookmarks`, edit the second name
   (`Work` to `Archive/Work`), `<Return>`. **delete** on a folder moves its bookmarks up a level.

## Things you might be missing

- `:help` opens the help index; `:help :open` or `:help tabs.position` one topic.
- `<Space>?` (or `F1`) opens `:keys`, every binding in effect by topic (tabs, panes,
  navigation, hints, window/view, ...), with a strip of the topics and their counts above
  the list. It opens on the topic of the mode you are in (caret, command line, insert;
  from normal mode the first one); Left/Right or Tab and Shift+Tab switch topics. Typing
  searches every topic at once and shows each hit's topic; Escape clears what you typed,
  a second Escape closes it. Enter runs the selected key.
- Wait after a prefix key (`g`, `x`, `;`, `<Space>`, `<Meta-p>`) and one row above the
  statusbar shows what can follow, in plain words: `x window/view:  b pane borders  d
  downloads bar  o open bg tab ...`. A `+` marks a further group (after `t`, `s +js for
  now`).
  When the keys do not fit, the row ends in `... 1/3` and `Tab` turns the page
  (`Shift+Tab` if you bound `Tab` there); the row's last words name the key that opens
  `:keys` from there (`? keys`, `F1 keys`, or `:keys` when both are taken).
- `ermine keys` in a terminal prints the same list, your bindings included, without
  starting the browser: `ermine keys tab bar` searches it, `--json` and `--tsv` are for
  scripts.
- `v` starts [caret mode](#caret-mode): select text with the keyboard, `y` copies it.
- `;p` opens a link in a [pane](#tabs-and-panes) beside the page.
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
- Built in, from the bundled `ermine-extras`: `:jump` or `<Space>o` (one fuzzy picker over
  every tab, pane and bookmark), `:pr` or `<Space>p` (your open pull requests, through
  the GitHub CLI `gh`) and `:term` or `<Space>T` (a terminal in the page's GitHub clone).
  `extras.enabled = false` turns them off ([extras/README.md](../extras/README.md)).
- `./scripts/install.sh --upgrade` while Ermine runs restarts it on the new version with
  the same windows, tabs and panes ([INSTALL.md](INSTALL.md#upgrading)).
- `auto_save.session = true` reopens your tabs at every start, as Chrome's "Continue where
  you left off" does (after a crash they come back without it).
- Sign-ins stay with nothing to configure: Google, GitHub and most sites sign you in with
  persistent cookies, which Ermine keeps across quits, restarts, crashes and closed tabs.
  Session cookies (no expiry) come back whenever your tabs do (after a crash, `:restart`,
  an upgrade, or with `auto_save.session`), as in Chrome ([Staying signed in](SSO.md#staying-signed-in)).
- `ermine --check-config` checks your config without starting the browser.
- `:adblock-update` once, and ads are blocked from then on.
- Ermine saves logins in the macOS Keychain or the Linux Secret Service when you answer
  `y` after signing in; `<Ctrl-Shift-L>` fills them, `ermine://passwords` lists them
  ([Passwords](#passwords)).
- Tabs of the same site share one renderer process (`qt.chromium.process_model`, since
  1.7.0): ten such tabs take 40% less memory. Two busy panes of one web app side by side
  run smoother with `"process-per-site-instance"` ([CONFIG.md](CONFIG.md#memory-and-speed)).
- JSON and Markdown files show [pretty-printed and rendered](#json-and-markdown-files);
  the Raw checkbox at the top shows the text as served.

## First start

Ermine opens `ermine://start`: a search box and tiles for your quickmarks, top-level
bookmarks and most visited sites. Type `o`, a URL or search words, and Return. Everything
lives in `~/.ermine/` (or `$ERMINE_DIR`); [CONFIG.md](CONFIG.md) explains the config file.

## Modes

The statusbar shows the mode. Keys mean different things in each.

| Mode | What keys do | Enter with | Leave with |
|---|---|---|---|
| normal | run bindings (`j`, `o`, `f`, ...) | `<Escape>` from any mode | |
| insert | type into the page | `i`, or clicking a text field | `<Escape>` |
| command | edit the command line | `:`, `o`, `/` and friends | `<Return>` runs, `<Escape>` cancels |
| hint | type a hint label | `f`, `F`, `;` + a letter | following a hint, `<Escape>` |
| caret | move a caret and select text | `v`, `V`, `;c` | `c`, `<Escape>` |
| passthrough | every key goes to the page | `<Ctrl-v>` | `<Shift-Escape>` |
| prompt, yesno | answer a question in the statusbar | a sign-in, download or dialog | `<Return>`, `y`/`n`, `<Escape>` cancels |

Insert mode follows the page: clicking a text field enters it
(`input.insert_mode.auto_enter`), a field the page focuses by itself does not, unless
`input.insert_mode.auto_load` is on. Leaving the field leaves insert mode
(`input.insert_mode.auto_leave`). This holds for a field in a frame of another site too
(a card form, a comment box, an embedded sign-in). Pane and tab chords (`<Meta-...>`) keep working in insert
mode, except the ones a text field needs (see [Copy and paste](#copy-and-paste)).

`<Escape>` in normal mode runs its binding (clear the keychain and the search highlights,
leave a video's or other page element's fullscreen; the window's own fullscreen stays)
and then reaches the page too, so a menu, dropdown or popover a click
opened closes, as in Chrome. In insert mode it leaves the mode and reaches the page too,
so the menu under a search field you are typing in closes on the one Escape; the page
then does what Chrome does with Escape (a search field may clear itself, an inline
editor may cancel). `<Ctrl-[>` leaves insert mode without the page seeing a key, and
`<Shift-Escape>` sends an Escape to the page without leaving insert mode. In the other
modes Escape only leaves the mode.

## The command line

`:` opens it. Commands are qutebrowser's (`:open`, `:tab-close`, `:set`, ...), with their
flags (`:open -t URL`). `<Tab>` and `<Shift-Tab>` walk the completion menu, which offers
commands, then the arguments each command takes: URLs from bookmarks, quickmarks and
history, settings and their values, tabs, sessions. `<Up>`/`<Down>` walk the command history.

- `;;` runs several commands: `:open -t example.org ;; tab-pin`.
- `{url}`, `{title}`, `{url:host}`, `{clipboard}` are replaced in arguments:
  `:open -t https://web.archive.org/web/{url}`.
- A count before a key repeats or targets it: `3J` goes three tabs right, `2d` closes tab 2.
- An unknown command says which one you might have meant.

## Opening, navigating and searching

| Command | Does |
|---|---|
| `:open URL` | open here; `-t` new tab, `-b` background tab, `-w` new window, `-p` private tab, `-P` new pane |
| `:open words` | search with the `DEFAULT` engine in `url.searchengines` |
| `:open gh ermine` | search with the engine named `gh`, if you defined one |
| `:back`, `:forward` | history of this page; `H`, `L`; with `-t` in a new tab (`th`, `tl`) |
| `:navigate next`, `prev` | the next, previous page (`]]`, `[[`): a `rel=next` link, else a link reading "Next", "More", "Older" (`hints.next_regexes`, `prev_regexes`) |
| `:navigate up` | up one URL level (`gu`); `increment`/`decrement` change the last number (in `url.incdec_segments`) |
| `/text`, `?text` | find forward, backward; `n`/`N` next, previous |
| `:zoom 125` | zoom; `+`/`-`/`=` |

Search engines are set in [CONFIG.md](CONFIG.md#search-engines). Whether bare words search
or are taken as a host follows `url.auto_search`.

### Finding on the page

`/` (or ⌘F, as in Chrome) opens the command line with a `/`: type the text and the page
highlights matches as you type (`search.incremental`). Return keeps them and the statusbar
says `match 2 of 7`, or `Text 'foo' not found on page!`. `n` and ⌘G go to the next match,
`N` and ⌘⇧G to the previous one; at the end the search wraps round and says
`Search hit BOTTOM, continuing at TOP` (`search.wrap_messages`). `?` searches backwards,
so its `n` goes up. `<Escape>` clears the highlights: in normal mode, and when it cancels
the `/` line before Return, as closing Chrome's find bar does. Lowercase text
matches either case; text with a capital matches case exactly (`search.ignore_case =
"smart"`). `:search TEXT`, and `ermine-cli ':/TEXT'` from a script, do the same. To copy a
match, press `v` then `y` (see [Caret mode](#caret-mode)).

## Hints

`f` labels every link and button; type a label to click it. Labels reach into web
components and above open dialogs and popovers, and into the page's frames, those of
other sites included (an embedded video's controls, a card form, a web part of a portal):
a frame scrolled away or hidden gets none, and one that does not answer within 0.1 s is
left out rather than holding the labels up. `:hint GROUP TARGET` picks what to label and
what to do with it:

- groups: `all`, `links`, `images`, `media`, `url`, `inputs`, plus your own in
  `hints.selectors`; `text` labels each block of text (unless `hints.selectors` defines
  a `text` group of its own);
- targets: `normal` (click), `current`, `tab`, `tab-fg`, `tab-bg`, `window`, `pane` (a new
  pane in this tab), `yank`, `yank-primary`, `fill` (put on the command line, e.g.
  `:hint links fill :open -t {hint-url}`), `hover`, `right-click`, `download`, `run`,
  `spawn` (`:hint links spawn mpv {hint-url}`), `userscript`, `delete`, `caret` (put the
  caret at the start of the element's text and enter caret mode: `;c` is
  `:hint text caret`).

`--rapid` keeps hint mode open after each follow (`;r`), `--first` takes the first match
(`gi`), `--mode number` numbers the labels and lets you type the link text to narrow them.
`hints.chars`, `hints.mode` and `hints.uppercase` change the labels.

`gI` (`:focus-input`) focuses the text field of the topmost open dialog, popover, menu or
dropdown and enters insert mode: the search box of a combobox that hints cannot reach.

### Link keys (lynx)

Beside hints, the arrow keys with Shift walk the page the way lynx does:

| Key | Does |
|---|---|
| `<Shift-Down>` | highlight the next link or control (`:link-select next`; `3<Shift-Down>`: three on) |
| `<Shift-Up>` | highlight the previous one (`:link-select prev`) |
| `<Shift-Right>` | follow the highlighted one (`:link-follow`) |
| `<Shift-Left>` | back in history (`:back`) |
| `<Escape>` | remove the highlight |

The highlight moves through the elements `f` labels (links, buttons, form fields, ARIA
links and buttons, elements with click handlers; not images and frames), in the order of
the page, through web components and frames of the same site; hidden and disabled ones
are skipped, and the page scrolls to keep it in view. The first `<Shift-Down>` starts at
the first one on screen (or below it), not at the top of the page, passing over a header
that stays fixed once you have scrolled; the first `<Shift-Up>` starts at the last one on
screen. At the last or first one it stays where it is. Following clicks the element as
`f` does, or focuses a text field and enters insert mode. The highlight goes when you
press `<Escape>`, when the page navigates, or when its element leaves the page. Frames of
other sites are not reached; use `f` there.

The plain arrow keys keep scrolling the page. Cmd/Ctrl+Shift+arrows are untouched (⌘⇧arrow
is still the pane chord). While a text field has the focus, Shift+arrows stay the field's
own selection keys, even in normal mode: after `<Escape>` out of a field, click outside it
or use `f` before stepping with the arrows. A web app that wants Shift+arrows for itself
outside a text field (a spreadsheet's cell selection, say) loses them to these keys. Give
them back for a moment with passthrough mode (`<Ctrl-v>`, `<Shift-Escape>` to leave), or
for good with `:unbind <Shift-Down>` (and the other three), or `"<Shift-Down>" = "null"`
under `[bindings.normal]` in `config.toml`. Bindings are global: there is no per-site
switch. The keys are bindings like any other, so `:bind` moves them.

### Frames

Keys act in the document the keyboard focus is in. `]f` (`:frame-focus`) moves it into
the next frame on screen, `[f` into the previous one, in the order of the page, frames of
other sites and frames inside frames included (tiny and hidden ones are skipped); past
the last one it comes back to the page, and `gF` (`:frame-focus main`) goes there at
once. The frame is outlined for a moment and the statusbar names its host
(`Frame 2/3: outlook.office.com`). Clicking into a frame, or following a hint into one,
focuses it the same way. Then `j`/`k`, `<Ctrl-d>`/`<Ctrl-u>`, `<Ctrl-f>`/`<Ctrl-b>`,
`gg`/`G` scroll that frame (one with nothing to scroll passes the scroll on to the page
around it), `gi` and `gI` take its first text field, and `:insert-text` and
`:yank selection` work there. With `<Tab>` bound to tab switching this is the way into
an embedded mail list, a Jira gadget or a docs site's demo.

## Tabs and panes

A tab is a container with one or more **panes**, each a page of its own, tiled the way
dwm tiles windows: a master column on the left, a stack on the right. "The page" always
means the focused pane of the current tab; `tab-*` commands act on whole tabs.

| Key (Linux: Ctrl+Alt for ⌘) | Command | Does |
|---|---|---|
| `<Meta-d>`, `<Meta-p>n` | `:pane-new [URL]` | new pane (bottom of the stack; `panes.new_position`) |
| `<Meta-w>`, `<Meta-p>x` | `:pane-close` | close the pane; the last pane closes the tab |
| `<Meta-h>` `<Meta-j>` `<Meta-k>` `<Meta-l>` | `:pane-focus left` ... | focus by direction (also ⌘⇧ and the arrows) |
| `<Meta-n>` | `:pane-focus next` | cycle |
| `<Meta-z>`, `<Meta-p>z` | `:pane-zoom` | show the pane alone (monocle) and back |
| `<Meta-p>f`, `<Space>f` | `:pane-fullscreen` | the pane alone on the whole screen, no bars; again (or `<Escape>`) to go back |
| `<Meta-p>t` | `:pane-layout toggle` | switch the tab between tile and monocle |
| `<Meta-Return>`, `<Meta-p>p` | `:pane-promote` | swap the pane with the master |
| `<Meta-Left>`, `<Meta-Right>` | `:pane-ratio -`, `+` | resize the master column |
| `<Meta-p>=`, `<Meta-p>-` | `:pane-masters +`, `-` | more, fewer panes in the master column (`+` keeps one pane for the stack) |
| `<Meta-p>0`, `<Space>0` | `:pane-reset` | the layout back to the default: one master, default split, tiled (`panes.*`) |
| `<Meta-p>b` | `:pane-break` | move the pane into a new tab |
| `<Meta-p>m` then a digit | `:pane-move [N\|new]` | move the pane to tab N |
| `<Meta-p>M` then a digit | `:tab-merge [N]` | pull every pane of tab N into this tab |
| `<Meta-r>`, `<Meta-p>c` | `:pane-rename` | name the pane |
| `;p` | `:hint links pane` | open a link in a new pane |

`<Space>` followed by `h` `j` `k` `l`, `m` (master), `t` (zoom), `<Return>` (promote),
`,` `.` (resize), `i` `d` (masters) does the same without ⌘. New tabs start with
`panes.layout`, `panes.ratio` and `panes.masters`.

On Linux the ⌘ of this table is Ctrl+Alt (`<Ctrl-Alt-d>`, `<Ctrl-Alt-p>n`), in normal and
insert mode alike; Super works too in normal mode. Until 3.5.0 it was Alt, which dwm
(`MODKEY`) and other tiling window managers keep for themselves. Ctrl+Alt+1..9 stay
with the window manager (dwm's toggleview): `<Ctrl-Alt-t>` then a digit, or Super+digit
in normal mode, goes to a tab. `<Ctrl-Alt-p>` starts the panes group there, so `:print`
has no key on Linux.

Tabs work as in qutebrowser: `J`/`K`, `d`, `u`, `gm`, `T`, and the `<Meta-t>` group
(`n` new, `x` close, `h`/`l` previous/next, `r` rename, `H`/`L` move, `1`–`9`). Panes count
inside their tab: `:tab-select 2.3` focuses the third pane of tab 2, and the `:tab-select`
completion (`gt`) lists each tab's panes under it. `ermine://tabs` shows the same list as
links.

A tab you named (`:tab-rename work`, `<Meta-t>r`) is found by its name: `gn` opens
`:tab-select name:` with the named tabs listed first, and `:tab-select name:wo` picks the
tab named exactly `wo`, else the one named so in any case, else the one name that starts
with or contains it (`work`); two names that fit equally well get an error that lists
them. A plain `:tab-select work` and `:tab-focus work` try the names the same way before
titles and addresses. From a script: `ermine-cli focus name:work`, or RPC `tab.focus`
with `name`.

`tabs.show` and `tabs.position` (`top` or `bottom`) place the tab bar; `xt` hides and
shows it, and `tabs.show = "switching"` hides it except for a moment after a tab switch.
`xx` (`:window-top-toggle`) hides the title bar and the tab bar together and brings both
back, for this run only (the tab bar comes back as `tabs.show` was): for a tiling window
manager, which tiles the window as before, since it stays a normal window rather than
going fullscreen. `window.hide_decoration = true` hides the title bar for good, and since
3.13 applies to open windows when you set it. On macOS the window keeps its close and
minimise buttons out of sight, so a window manager can still close or minimise it; in
native fullscreen macOS owns the title bar, and Ermine hides it again when the window
leaves fullscreen. `window.fullscreen = true` opens every
window fullscreen (`:fullscreen` toggles).
`xb` toggles `panes.borders`: with `false` a tab's panes sit edge to edge,
with no gaps and no focus border.

## Memory

Most of a browser's memory is the pages of background tabs nobody is looking at. Ermine
gives it back: a background tab unused for
`tabs.discard.after` minutes (30 by default) is **discarded**. Its page closes and its
renderer process exits, but the tab keeps its place, title and name; its title is dimmed
in the tab bar and `ermine://tabs` says "discarded". Selecting it loads the page again.
When the system runs short of memory (macOS memory pressure; on Linux less than 10% of
memory available), the least recently used background tab goes at once, then the next,
until the pressure eases.

A tab is never discarded while it is the current tab of a window, pinned, a private
tab, using the camera, microphone or screen, playing sound, holding form input you
have typed, downloading, or with DevTools open. `:tab-discard [N]` discards a tab now
(without N, the least recently used one the rules allow; with N even one they would
keep); `:tab-discard --all` discards every background tab the rules allow. To keep a
site's tabs loaded, set `tabs.discard.after` to `0` for it (`docs/CONFIG.md`); `0` as the
global value turns discarding off.

A discarded page comes back at its URL, scrolled to the top, without its back/forward
history (Chromium cannot hand a closed tab's navigation entries to a new one); your
history (`ermine://history`) keeps every page as before. Sessions open the same way: when
Ermine restores a session (at startup, `:restart`, an upgrade, `:session-load`) only each
window's current tab loads, and the others load when you first select them.

### What Ermine keeps for later, and for how long

Ermine is meant to stay open for days, so nothing it keeps in memory grows for as long
as it runs: each list has a fixed size, and what it keeps only for convenience is let go
when it was not used for a day (checked at most once an hour, only while something is
kept). What you typed or set yourself (command lines, marks, macros) stays however old:

- `:undo` brings back tabs closed within the last day (up to `tabs.undo_stack_size`,
  1000 at most). The command history (Up/Down in the command line) keeps up to
  `completion.cmd_history_max_items` lines (5000 at most), however old.
- A finished download leaves the download list a day after it finished (the file stays);
  the list keeps at most 200 finished ones.
- Scroll marks (1000 at most; past it the least recently used go) and macros (100 at
  most) stay until Ermine quits. A "Continue once" on a safety warning lasts a day, then
  the warning comes again.
- The history in memory holds the 2,000 pages you visited last, the ones you visit
  often, and everything from the last day, 20,000 at most. Older pages stay in the history
  database on disk: `:open` still completes them, they come in a moment after the rest.

Your history, bookmarks, sessions and downloaded files on disk are never touched by this.

### Why does Ermine show several processes?

Ermine is Chromium inside, and Chromium splits a browser into processes so that a crashed
or hostile page stays inside one of them. Activity Monitor (or `ps`) shows these for a
session of two tabs, the first split into two panes:

| Process | What it does |
|---|---|
| `ermine` | the browser itself: the window, keys and commands, the tab bar, `ermine://` pages, the RPC socket, history; Chromium's navigation, downloads and profile |
| `ermine Helper (GPU)` | draws the pages and the window with the graphics card |
| `ermine Helper` (network service) | every network request, in a process of its own |
| `ermine Helper` (storage service) | sites' local storage, IndexedDB and cache storage |
| `ermine Helper (Renderer)`, one per site | runs a page's HTML, CSS and JavaScript in the sandbox; a frame from another site (a video player, a sign-in box) gets one of its own |
| one more `ermine Helper (Renderer)` | an empty one Chromium keeps ready, so the next tab or site opens without waiting for a process to start |
| `ermine Helper` (audio service) | only while a page plays sound |
| `ermine-extras` | the bundled `:jump`, `:pr` and `:term`, from their first use until 10 minutes after the last |

An Ermine started hidden for Pluck's search (`ermine --hidden`, [below](#started-hidden))
has the same processes, without the renderers of tabs; it quits with all of them 5
minutes after the last search.

That makes nine processes for three pages of two sites, about 300 MiB in all. Each
Chromium process runs 11 to 20 threads, the browser process about 45: most are Chromium's
worker pools, which grow as work comes and then sleep without using the CPU, so the
count is mostly a high-water mark, not a cost. Ermine's own part of the browser process
is one thread while idle, for the RPC socket (and one watching `ermine-extras` while it
runs).

What you can turn down (each in `config.toml`; the first two are read at start, so
`:restart`):

- `qt.chromium.process_model`: `"process-per-site"` (the default) gives the pages of one
  site one renderer; `"process-per-site-instance"` gives every page its own, more
  processes and memory, but a crash or a busy page stays in its own tab
  ([CONFIG.md](CONFIG.md#memory-and-speed)).
- `qt.chromium.low_end_device_mode = "always"`: smaller renderers with less caching.
- `tabs.discard.after`: minutes before an unused background tab gives its renderer back
  (above).
- `extras.enabled = false`: no `:jump`, `:pr` and `:term`, and never an `ermine-extras`
  process (which otherwise runs only while you use them).

## Windows and private tabs

`:open -w URL` (`wo`, `<Ctrl-n>`) opens a window. `:close` closes a window, `:tab-give`
(`gD`) and `:tab-take` move tabs between windows.

`:open -p URL` (`<Ctrl-Shift-n>`) opens a private tab in the current window (with `-w`,
in a new one). The tab bar and the statusbar mark it `[private]`. A private tab keeps its
cookies, storage and cache in memory, apart from every other tab: a site you are signed
in to elsewhere does not know you there, and two private tabs do not share a login.
Closing the tab forgets all of it. Nothing it shows goes into the history, a saved
session or `:undo`; no password is offered or saved; it is never discarded, and it has a
fingerprinting key of its own.

What belongs to a private tab is private with it and shares its cookies: its panes
(`:open -P`, `:pane-open`), the pop-ups its pages open (a sign-in pop-up posts back to
its opener as usual), links opened from it in a new tab (a hint with `F`, a ⌘-click,
`:navigate -t`), `:tab-clone`, and the tabs you open while it is the current tab
(`:open -t`, `:help -t`, a bookmark with `-t`). A tab is what the tab it was opened from
is: for an ordinary tab, switch to an ordinary tab first. `:open -p` always opens another
private tab with nothing shared, and what comes from outside (a link from another app,
`ermine URL`, `ermine-cli open` without `--private`) opens ordinary. Panes do
not move between a private tab and another tab (`:pane-move`, `:tab-merge` refuse);
`:pane-break` gives a private tab.

Until 2.2 privacy belonged to windows (`:open -p` opened a private window).

### One window

Ermine has one window (`window.single`, on since 3.0). Whatever would open another opens
a tab instead: `:open -w` and the other `-w` flags, a second `ermine URL` with
`new_instance_open_target = window`, and `:tab-give` without a window id leaves the tab
where it is. A session saved with several windows comes back in the one window with
every tab: the active window's tabs first, then the other windows' in their saved order.
`:set window.single false` brings windows back: `-w` opens one again.

## Bookmarks and quickmarks

A quickmark is a short name for a URL (`m` saves one, `b` loads one). Bookmarks have
titles and folders.

| Key | Command | Does |
|---|---|---|
| `M` | `:bookmark-add` | bookmark the page at the top level |
| `gM` | `:bookmark-add --ask-folder` | ask for a folder, existing ones completed; on a page already bookmarked, move it |
| | `:bookmark-add -f Work/Jira` | bookmark into that folder, created if needed |
| `<Space>b` | `:bookmark-jump` | pick one by its label: type it and the bookmark opens (with Shift in a new tab) |
| | `:bookmark-key KEY` | give the page's bookmark its own label in the picker |
| `gb`, `gB` | `:bookmark-load` | open one; typing a folder name lists what is in it |
| `Sq` | `:bookmark-list` | `ermine://bookmarks`: folders, filter box, move, rename, delete and new folder links |
| | `:bookmark-move URL [Folder]` | move a bookmark; without a folder it asks |
| | `:bookmark-folder-new Folder` | create an empty folder |
| | `:bookmark-folder-rename`, `:bookmark-folder-del` | rename or delete a folder |
| | `:bookmark-import FORMAT [PATH]` | import `firefox-html` (any browser's HTML export), `chrome` or `qutebrowser` |

`<Space>b` opens the bookmark picker above the statusbar: the top level's folders, a
Quickmarks folder and the bookmarks, each with a short label before its title and host.
Typing a bookmark's label opens it at once, no Return; Shift with the label (or
`:bookmark-jump -t`) opens it in a new tab. Typing a folder's label shows that folder,
Backspace goes back up, Escape closes. With many bookmarks, type a word instead (or `/`
first): every bookmark below the current folder whose title or URL has it is listed,
numbered, and its number opens it (Return the selected one). Labels come from
`hints.chars` in list order, like hint labels, so they can change as you add bookmarks;
for one you open every day, set a label that stays: `:bookmark-key j` on its page (or
**key** on `ermine://bookmarks`, which shows every bookmark's keys before its title).
Keys are lowercase, unique in their folder, and no key there may begin another one
(`j` and `jr` clash); generated labels go around the ones you set.

Quickmarks are `~/.ermine/quickmarks` (qutebrowser's format), bookmarks
`~/.ermine/bookmarks.toml`. If you edit `bookmarks.toml` by hand and break it, Ermine
says so and never overwrites it; fix it and run `:bookmarks-reload`.

## Passwords

Sign in to a site and Ermine asks in the statusbar: "Save password for amy on
example.com? (y/n, N: never for this site)". `y` saves the login in the operating
system's secret store (the macOS Keychain; on Linux the Secret Service of GNOME Keyring
or KWallet), `n` not this time, `N` never on this site. A username saved with another
password asks to update it. Two-step sign-ins (the username on one page, the password on
the next) are saved as one login.

| Key | Command | Does |
|---|---|---|
| `<Ctrl-Shift-L>` | `:password-fill` | fill the login form with this site's saved login (asks which when there are several); works in a field too |
| | `:password-fill -u` | the username only |
| | `:password-save` | save the form you filled now, also where Ermine did not ask |
| | `:password-delete [ORIGIN] [USERNAME]` | delete a saved login; without arguments, asks which of this site's |
| | `:password-never [ORIGIN] [-r]` | never ask on a site (`-r`: ask again) |

`ermine://passwords` lists the saved logins by site and username, never the passwords,
with a **delete** link each, and the sites you said never to.

What to know:

- Nothing is filled until you press the key, and a login fills only the site it was saved
  for, to the scheme, host and port: a login for `https://example.com` is not offered on
  `https://login.example.com`. In a page that frames another site's login, the frame's
  own logins fill it.
- Nothing is offered in private tabs, nor on an `http://` page of another machine
  (the password went over the network unencrypted; `localhost` is fine).
  `passwords.save = false` turns the question off, everywhere or per site with
  `[[pattern]]`; `:password-save` still saves.
- macOS may ask "Ermine wants to use your confidential information stored in ... in your
  keychain" the first time a new Ermine build reads a login; "Always Allow" answers it
  for that build. On Linux, saving needs `secret-tool` (Arch `libsecret`, Debian and
  Ubuntu `libsecret-tools`) and a running Secret Service; `ermine://passwords` says
  when one is missing.
- Your logins stay in the system's store when you uninstall Ermine; Keychain Access or
  Seahorse shows them as "Ermine: HOST".
- Already using `pass`? The bundled example plugin `:pass` fills from it
  ([examples/README.md](../examples/README.md)).

[SECURITY.md](SECURITY.md#saved-passwords) says what is stored where and why a page
cannot get a login of another site.

## History

Every page you visit outside private tabs goes into the encrypted store,
`~/.ermine/store.db` (qutebrowser's schema, under a key in your keychain;
[SECURITY.md](SECURITY.md#data-at-rest)). A qutebrowser `history.sqlite` copied into
`~/.ermine/` is moved in at the next start. `:open` completion searches it; `Sh` (`:history`) shows it at
`ermine://history`; `:history-clear` empties it. `completion.web_history.exclude` keeps
URLs out of the completion.

Ermine can also forget sites on its own, if you ask it to (it is off by default, and then
nothing is forgotten): with `content.retention.forget_after = 30`, a site's
cookies, site storage and history go 30 minutes after its last tab closed, except for the
domains in `content.retention.keep` (the sites you want to stay signed in to, such as
`google.com` and `youtube.com`). Without `forget_after` the keep list does nothing. `ermine://retention`
shows what is kept, what is about to go and what went; `:retention-forget` forgets now.
See [Forgetting sites](CONFIG.md#forgetting-sites).

## Sessions

| Command | Does |
|---|---|
| `:session-save [NAME]` (`:w`) | save the windows, tabs and panes as NAME, in the encrypted store (a `sessions/NAME.toml` you write is taken in) |
| `:session-load NAME` | open a saved session; `-c` closes the current windows first |
| `:session-delete NAME` | delete one |
| `:quit --save` (`ZZ`, `:wq`) | save, then quit |

With `auto_save.session = true` Ermine saves `_autosave` every `auto_save.interval`
milliseconds and at quit, and restores it at the next start. `:restart` keeps the tabs
across a restart. Whatever `auto_save.session` says, an Ermine that ended without quitting
(killed, crashed, the machine went down) opens its tabs again at the next start (since
3.13): it keeps them in an internal session while it runs, which a clean quit deletes. A restored session loads each window's current tab only; the others
load when you select them (see [Memory](#memory)).

## Downloads

`;d` downloads a link, `gd` the page. Ermine asks where to save
(`downloads.location.prompt`), starting in `downloads.location.directory` (default
`~/Downloads`); in the prompt `<Ctrl-x>` opens the file when it is done. The downloads bar
under the tabs shows progress, one row per download.

- A finished row leaves the bar by itself after 4 seconds (a failed or canceled one after
  12), whether you type or not; `downloads.bar.keep_finished` sets the time. When the last
  row has gone the bar takes no room. The download stays listed for the commands below.
- `xd`, Escape in normal mode, or the ✕ at the bar's right end hides the bar at once, while
  downloads still run: they go on in the background, and the statusbar shows how many
  (`↓1 34%`). The bar comes back for a new download (its own row) or a failure (its red
  row); a hidden download that finishes says `Downloaded NAME`. `xd` on a hidden bar shows
  the running rows again.
- `ad` cancels, `cd` clears finished downloads, `:download-open` opens the last one,
  `:download-retry` retries a failed one.

## Editing in your editor

`:edit-text` (`<Ctrl-e>` in insert mode) opens the focused text field in an editor and
writes it back each time you save. `:edit-url` edits the URL, `:config-edit` (`<Meta-,>`,
Linux `<Ctrl-Alt-,>`) edits `config.toml` and reloads it.

The editor is `editor.command`. While it is still qutebrowser's default (gvim), Ermine
picks one:

1. `$VISUAL`, then `$EDITOR`. A GUI editor gets its wait flag (`code`, `cursor`,
   `zed` get `--wait`, `subl` and `mate` get `-w`). A terminal editor (`nvim`, `vim`,
   `hx`, `kl`) opens in a terminal: on macOS a new Ghostty window when Ghostty is
   installed; on Linux a new tab of your Ply session (the one whose window you were in
   last; Ermine never starts Ply for it), else a new window of `st`, `xterm`,
   `alacritty` or `kitty`, the first installed. The terminal Ermine was started from
   comes first.
2. `gvim`, if installed.
3. macOS TextEdit (`open -W -n -t`), Linux `xdg-open`. On Linux Ermine first checks that
   the file's default application opens a window of its own: one that runs in a terminal
   (`vim.desktop`) would open nothing.

When none of these works, the statusbar says what was tried. Started from the Dock,
Ermine reads `$VISUAL`, `$EDITOR` and `$PATH` from your login shell. To choose yourself,
set `editor.command`, for example `["kitty", "nvim", "{file}"]`; the command must not
return before you close the file. If the editor exits with an error, or cannot be
started, the statusbar says so.

## Copy and paste

On Linux, Chromium handles `<Ctrl-c>`, `<Ctrl-v>`, `<Ctrl-x>`. On macOS:

| Chord | In a text field (insert mode) | Elsewhere (normal mode) |
|---|---|---|
| `<Meta-c>` | copy | copy the selection |
| `<Meta-v>` | paste | paste |
| `<Meta-a>` | select all | select all |
| `<Meta-x>` | cut | closes the tab |
| `<Meta-z>` | undo | zooms the pane |
| `<Meta-Shift-z>` | redo | redo |

`yy`, `yt` and `ym` yank the URL, title or a Markdown link; `pp` opens the clipboard's URL.

In the command line and in prompts (`:open `, a download location, a login), on Linux:
`<Ctrl-v>` and `<Ctrl-Shift-v>` paste the clipboard, `<Shift-Insert>` the primary
selection (the text you last selected, in a terminal say); `<Ctrl-c>` or `<Ctrl-Insert>`
copy the selected part of the line and `<Ctrl-x>` or `<Shift-Delete>` cut it. A key a
binding takes stays the binding's: in the command line `<Ctrl-c>` is
`completion-item-yank` and `<Shift-Delete>` `completion-item-del`, in a prompt `<Ctrl-x>`
is `prompt-open-download`. A pasted line break never runs the line, and a URL broken
over two lines comes back whole; `<Return>` runs it. On macOS `<Meta-v>` pastes there,
as before.

Misspelt words in a text field are underlined in red, and a right click on one offers
corrections and "Add to dictionary". `spellcheck.languages` picks the languages
(`["en-US", "de-DE"]`); left empty, they are the regional ones of
`content.headers.accept_language` (`en-US`). On Linux Chromium downloads each language's
dictionary into the profile the first time (`cache/cef/Dictionaries`); macOS uses its own
spell checker, which finds the language itself.

## Caret mode

Caret mode copies text without the mouse. The quickest way is through a search:

1. `/word` Return finds the word.
2. `v` enters caret mode with that match selected.
3. `w`, `e` or `l` extend the selection if you want more.
4. `y` copies it ("4 chars yanked to clipboard") and returns to normal mode.

Without a search, `v` starts from text you selected with the mouse (selecting on from
it), from where you clicked, from the focused link or element, or else at the start of
the first line of text in view, skipping navigation bars, headers and sidebars. To put
the caret anywhere on the screen, press `;c` (or `f` in caret mode) and a label: every
block of text gets one, and the caret goes to the start of its text. `/word` Return in
caret mode puts the caret on the match and stays in caret mode.

Move the caret with `h` `j` `k` `l` or the arrow keys, `w` `b` `e`, `0` `$`, `gg` `G`
and `[` `]` `{` `}`; it scrolls into view, also inside a scrolling box. `v` (or `<Space>`)
starts selecting, Shift with an arrow starts and extends a selection as in a text field,
`V` selects lines, `o` swaps the ends, `<Ctrl-Space>` drops the selection.
`y` or `<Return>` copies it and leaves caret mode (`:yank selection --keep` stays), `c`
or `<Escape>` returns to normal mode, where `<Return>` follows a link inside the selection
and `<Ctrl-Return>` opens it in a new tab. While in caret mode the statusbar shows
`-- CARET MODE --` or `-- CARET MODE (selection) --` and the keys for that state.

Caret mode works in the document you are reading: click on text inside a frame (an
embedded article, a comment widget, a frame from another site) and `v` starts there,
the caret drawn in the frame; a search match inside a frame does the same. Moves and
selections stay inside that frame, which scrolls to keep the caret in view. Text inside
web components (open shadow roots) is reached like any other text, but a selection
cannot reach out of a component, or into one, while it grows: Chromium stops it at the
component's edge. `;c` labels text in frames of other sites too and starts caret mode
there.

Text selected with the mouse copies with ⌘C on macOS (Ctrl+C on Linux), as in Chrome.

## Userscripts and greasemonkey

`:spawn --userscript NAME [ARGS]` runs a program from `~/.ermine/userscripts/` (then
qutebrowser's userscript directories) with qutebrowser's `QUTE_*` environment and FIFO, so
qutebrowser's userscripts work unchanged; `ERMINE_VERSION` is set too. `:hint links
userscript NAME` runs one on a link. `:spawn CMD` runs any program; `-o` shows its output
at `ermine://spawn-output`, `-d` detaches it.

Greasemonkey scripts (`*.js` with a `==UserScript==` header) go in `~/.ermine/greasemonkey/`;
`:greasemonkey-reload` picks up changes. `content.user_stylesheets` adds CSS files to every
page. Both reach every frame, frames of other sites included; a script with `@noframes`
runs only in the page itself.

## Blocking ads

`:adblock-update` downloads the lists in `content.blocking.adblock.lists` (EasyList,
EasyPrivacy) and `content.blocking.hosts.lists`; run it once and again when you like.
Lists come over https only (a plain `http://` list is refused, since it could be swapped
on the way); a local file works too (`file:///path`, `/path` or `~/path`).
`content.blocking.method` picks `auto`, `adblock`, `hosts` or `both`;
`content.blocking.whitelist` exempts sites; `content.blocking.enabled = false` turns it off.

## Built-in pages

| Page | Shows |
|---|---|
| `ermine://start` | search box and shortcut tiles (the default home page) |
| `ermine://help` | help index: these docs, every command and setting (`:help`) |
| `ermine://help/cheatsheet` | the [cheat sheet](CHEATSHEET.md); also `guide`, `config`, `qutebrowser`, `troubleshooting`, `sso` |
| `ermine://bindings` | every key binding in effect |
| `ermine://settings` | every setting with its value (`config.example.toml` next to `config.toml` lists them all at their defaults, ready to copy) |
| `ermine://configdiff` | settings you changed (`:config-diff`) |
| `ermine://bookmarks` | quickmarks and bookmarks (`Sq`) |
| `ermine://tabs` | tabs and their panes, as links |
| `ermine://passwords` | saved logins by site and username, no passwords, with delete links ([Passwords](#passwords)) |
| `ermine://history` | browsing history (`Sh`) |
| `ermine://log` | the log (`:messages`); `ermine://plainlog` as text |
| `ermine://version` | versions, CEF build date, sandbox and site isolation, platform, home directory, profile, user agent (`:version`) |
| `ermine://spawn-output` | output of the last `:spawn -o` |
| `ermine://sso` | corporate sign-in diagnostics ([SSO.md](SSO.md)) |
| `ermine://retention` | the keep list, sites waiting to be forgotten and those forgotten ([Forgetting sites](CONFIG.md#forgetting-sites)) |
| `ermine://themes` | the colour themes, each with its colours; click one to use it ([Themes](CONFIG.md#themes)) |

`qute://` works as an alias for `ermine://`.

## PDF files

A PDF opens in the tab, in Chromium's own viewer (the one Chrome has: page thumbnails,
zoom, rotate, print and a download button in its toolbar); there is no pdf.js. `j`/`k`,
`<Ctrl-d>`/`<Ctrl-u>`, `gg` and `G` scroll it, and find (⌘F, `/`, `n`) searches its text.
Hints (`f`) do not reach inside the viewer: click its links and buttons with the mouse.
To keep the file, use the viewer's download button or `gd`. A PDF the server sends as an
attachment downloads instead; in the download prompt `<Ctrl-p>` shows it in a new tab
rather than saving it. `content.pdfjs` (qutebrowser's switch for pdf.js) has no effect.

## JSON and Markdown files

A JSON document (an API answer, a `.json` file) shows pretty-printed: indented and
coloured, every object and array collapsible (click its first line, or follow its hint
with `f`), URLs as links. Key order and numbers stay exactly as served. Documents over
1 MB open with only the outermost level expanded.

A Markdown document shows rendered: one served as `text/markdown`, or as plain text with
a path ending in `.md` or `.markdown`, which covers `raw.githubusercontent.com` and
READMEs opened with `file://`. Relative links work as they would on the server. Raw HTML
in the file is shown as text, and `javascript:` or `data:` links stay text.

The page keeps its address and its text: tick **Raw** at the top to see the text as
served, untick it to go back. Search, hints, caret mode and yanking work on either
(search skips a collapsed block until you expand it). Files over 5 MB (JSON) or 1 MB
(Markdown) stay raw.

Both are on by default. Turn them off with `content.viewer.json = false` or
`content.viewer.markdown = false`, everywhere or for some sites:

```toml
[[pattern]]
match = "*://api.example.com/*"
"content.viewer.json" = false
```

or for this session only, `:set -t -u *://api.example.com/* content.viewer.json false`.
A change applies to pages loaded after it (`r` reloads this one).

## Camera, microphone and screen sharing

When a site asks for the camera or microphone (a call in Teams, Meet or Zoom) or for your
screen, the statusbar asks: "Allow the website at https://teams.microsoft.com to access
your camera and microphone? [y/n]". `y`/`n` answer once; `Y`/`N` answer and remember it
for that site (`prompt-accept --save`, written to `autoconfig.toml`). The settings are
`content.media.audio_capture`, `content.media.video_capture`,
`content.media.audio_video_capture` and `content.desktop_capture`, each `ask` by default,
`true` or `false` globally or per site:

```toml
[[pattern]]
match = "https://teams.microsoft.com/*"
"content.media.audio_video_capture" = true
"content.desktop_capture" = true
```

Screen sharing shares the whole main screen; CEF has no window or tab picker. The first
time, macOS asks once whether Ermine may use the camera, the microphone and screen
recording; with the `ermine-codesign` identity (see [INSTALL.md](INSTALL.md)) that answer
survives upgrades. `content.notifications.enabled` answers notification requests the same
way.

## Default browser

macOS: choose Ermine in System Settings > Desktop & Dock > Default web browser. Links from
Slack, Outlook and other apps then open in the running Ermine (per
`new_instance_open_target`, a new tab by default), or as the first tab when it was not
running; HTML files opened from Finder open too. Linux:
`xdg-settings set default-web-browser ermine.desktop`.

## From a terminal

| Command | Does |
|---|---|
| `ermine` | start, detached from the terminal, logging to `~/.ermine/ermine.log` |
| `ermine -f` | stay in the foreground, log to the terminal |
| `ermine URL ...` | open URLs; while Ermine runs, they open in it (`new_instance_open_target`) |
| `ermine URL ':cmd' ':later 3000 cmd'` | run commands once the first tab exists |
| `ermine --check-config` | check `config.toml` and `autoconfig.toml` |
| `ermine --hidden` | start without a window, for scripts (below) |
| `ermine-cli :open -t URL` | drive the running Ermine; `ermine-cli tabs`, `eval JS` ([RPC.md](RPC.md)) |

`ERMINE_NEW_INSTANCE=1` starts a second, separate Ermine instead of handing over (use it
with a different `ERMINE_DIR`).

### Started hidden

Pluck's text search starts Ermine with `ermine --hidden` when it is not running, so a
search shows its results in Pluck without Ermine's window coming up. A hidden Ermine has
no window, no Dock icon and no tab, and never takes the focus; it answers scripts as
usual (`ermine-cli version` says `"hidden": true`). The first time something asks for
Ermine itself it shows: a page opened from Pluck, `ermine` or `ermine URL`, `ermine-cli
open`, a `:command`, clicking Ermine in the Dock or Finder, a link from another app. It
then starts as it would have: your last session comes back (or the start page), and the
page you asked for opens in a new tab after it. Unused, a hidden Ermine quits by itself
5 minutes after the last search; `ermine-cli :quit` ends it sooner. It never saves a
session, so it cannot replace the one waiting for your next start.
