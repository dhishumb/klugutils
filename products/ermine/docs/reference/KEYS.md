# Default key bindings

Generated from `crates/ermine-core/src/defaults.rs` by `crates/ermine-core/src/docs.rs`; do not edit by hand.
Regenerate with `ERMINE_BLESS_DOCS=1 cargo test -p ermine-core docs`.

Keys are written as in `config.toml` and `:bind`: a plain character is that key, `<Ctrl-x>`, `<Alt-x>`, `<Shift-x>` and `<Meta-x>` are chords (Meta is ⌘ on macOS), and named keys are `<Return>`, `<Escape>`, `<Tab>`, `<Space>`, `<Up>`, `<F1>` and so on. Several keys in a row are a sequence: `gg` is `g` then `g`, `<Meta-p>n` is ⌘p then `n`. A count typed first repeats or targets the command (`5j`, `2d`).

Commands marked **Ermine** are Ermine's own; everything else is qutebrowser's default. Your bindings in `config.toml` or from `:bind` take precedence (`docs/CONFIG.md`), and `<Space>?` or `F1` lists the bindings in effect.

## By topic

The same keys grouped as `:keys`, the key hint and `ermine keys` group them. In the browser, `:keys` opens on the topic of the mode you are in; Left/Right or Tab switch topics and typing searches all of them. `ermine keys [--json|--tsv] [QUERY]` prints the keys in effect, your bindings included, without starting the browser.

[tabs](#topic-tabs) · [panes](#topic-panes) · [navigation](#topic-navigation) · [scroll](#topic-scroll) · [hints](#topic-hints) · [open](#topic-open) · [bookmarks](#topic-bookmarks) · [search](#topic-search) · [yank](#topic-yank) · [zoom](#topic-zoom) · [window/view](#topic-windowview) · [page](#topic-page) · [downloads](#topic-downloads) · [passwords](#topic-passwords) · [sessions](#topic-sessions) · [settings](#topic-settings) · [modes](#topic-modes) · [marks & macros](#topic-marks--macros) · [help](#topic-help) · [insert](#topic-insert) · [caret](#topic-caret) · [command line](#topic-command-line) · [prompt](#topic-prompt) · [passthrough](#topic-passthrough)

### Topic: tabs

| Key | Mode | What | Command |
|---|---|---|---|
| `o` | normal | open URL | `cmd-set-text -s :open` |
| `O` | normal | open in tab | `cmd-set-text -s :open -t` |
| `xo` | normal | open bg tab | `cmd-set-text -s :open -b` |
| `ga` | normal | new tab | `open -t` |
| `<Ctrl-T>` | normal | new tab | `open -t` |
| `<Ctrl-Shift-N>` | normal | private tab | `open -p` |
| `d` | normal | close tab | `tab-close` |
| `<Ctrl-W>` | normal | close tab | `tab-close` |
| `D` | normal | close, other way | `tab-close -o` |
| `co` | normal | only this tab | `tab-only` |
| `T` | normal | tab number | `cmd-set-text -sr :tab-focus` |
| `gm` | normal | move tab | `tab-move` |
| `gK` | normal | move tab left | `tab-move -` |
| `gJ` | normal | move tab right | `tab-move +` |
| `J` | normal | next tab | `tab-next` |
| `<Ctrl-PgDown>` | normal | next tab | `tab-next` |
| `K` | normal | prev tab | `tab-prev` |
| `<Ctrl-PgUp>` | normal | prev tab | `tab-prev` |
| `gC` | normal | clone tab | `tab-clone` |
| `u` | normal | reopen tab | `undo` |
| `U` | normal | reopen window | `undo -w` |
| `<Ctrl-Shift-T>` | normal | reopen tab | `undo` |
| `gt` | normal | pick tab | `cmd-set-text -s :tab-select` |
| `gn` | normal | tab by name | `cmd-set-text :tab-select name:` |
| `<Ctrl-Tab>` | normal | last used tab | `tab-focus last` |
| `<Ctrl-^>` | normal | last used tab | `tab-focus last` |
| `<Alt-1>` | normal | tab 1 | `tab-focus 1` |
| `g0` | normal | tab 1 | `tab-focus 1` |
| `g^` | normal | tab 1 | `tab-focus 1` |
| `<Alt-2>` | normal | tab 2 | `tab-focus 2` |
| `<Alt-3>` | normal | tab 3 | `tab-focus 3` |
| `<Alt-4>` | normal | tab 4 | `tab-focus 4` |
| `<Alt-5>` | normal | tab 5 | `tab-focus 5` |
| `<Alt-6>` | normal | tab 6 | `tab-focus 6` |
| `<Alt-7>` | normal | tab 7 | `tab-focus 7` |
| `<Alt-8>` | normal | tab 8 | `tab-focus 8` |
| `<Alt-9>` | normal | last tab | `tab-focus -1` |
| `g$` | normal | last tab | `tab-focus -1` |
| `<Ctrl-p>` | normal | pin tab | `tab-pin` |
| `<Alt-m>` | normal | mute tab | `tab-mute` |
| `gD` | normal | give tab | `tab-give` |

### Topic: panes

| Key | Mode | What | Command |
|---|---|---|---|
| `<Space>t` | normal | zoom pane | `pane-zoom` |
| `<Space>f` | normal | pane fullscreen | `pane-fullscreen` |
| `<Space>0` | normal | reset panes | `pane-reset` |
| `<Space>h` | normal | focus left | `pane-focus left` |
| `<Space>l` | normal | focus right | `pane-focus right` |
| `<Space>j` | normal | focus down | `pane-focus down` |
| `<Space>k` | normal | focus up | `pane-focus up` |
| `<Space>m` | normal | focus master | `pane-focus master` |
| `<Space><Return>` | normal | promote | `pane-promote` |
| `<Space>,` | normal | master smaller | `pane-ratio -` |
| `<Space>.` | normal | master bigger | `pane-ratio +` |
| `<Space>i` | normal | more masters | `pane-masters +` |
| `<Space>d` | normal | fewer masters | `pane-masters -` |

### Topic: navigation

| Key | Mode | What | Command |
|---|---|---|---|
| `r` | normal | reload | `reload` |
| `<F5>` | normal | reload | `reload` |
| `R` | normal | hard reload | `reload -f` |
| `<Ctrl-F5>` | normal | hard reload | `reload -f` |
| `H` | normal | back | `back` |
| `<back>` | normal | back | `back` |
| `th` | normal | back in tab | `back -t` |
| `wh` | normal | back in window | `back -w` |
| `L` | normal | forward | `forward` |
| `<forward>` | normal | forward | `forward` |
| `tl` | normal | forward in tab | `forward -t` |
| `wl` | normal | forward in window | `forward -w` |
| `gI` | normal | menu's field | `focus-input` |
| `<Shift-Down>` | normal | next link | `link-select next` |
| `<Shift-Up>` | normal | prev link | `link-select prev` |
| `<Shift-Right>` | normal | follow selected | `link-follow` |
| `<Shift-Left>` | normal | back | `back` |
| `]f` | normal | next frame | `frame-focus next` |
| `[f` | normal | prev frame | `frame-focus prev` |
| `gF` | normal | main frame | `frame-focus main` |
| `[[` | normal | prev page | `navigate prev` |
| `]]` | normal | next page | `navigate next` |
| `{{` | normal | prev page, tab | `navigate prev -t` |
| `}}` | normal | next page, tab | `navigate next -t` |
| `gu` | normal | URL up | `navigate up` |
| `gU` | normal | URL up, tab | `navigate up -t` |
| `<Ctrl-A>` | normal | increment URL | `navigate increment` |
| `<Ctrl-X>` | normal | decrement URL | `navigate decrement` |
| `<Ctrl-h>` | normal | home page | `home` |
| `<Ctrl-s>` | normal | stop | `stop` |
| `Sh` | normal | history page | `history` |
| `<Return>` | normal | follow selection | `selection-follow` |
| `<Ctrl-Return>` | normal | selection in tab | `selection-follow -t` |

### Topic: scroll

| Key | Mode | What | Command |
|---|---|---|---|
| `h` | normal | scroll ← | `scroll left` |
| `j` | normal | scroll ↓ | `scroll down` |
| `k` | normal | scroll ↑ | `scroll up` |
| `l` | normal | scroll → | `scroll right` |
| `gg` | normal | top | `scroll-to-perc 0` |
| `G` | normal | bottom | `scroll-to-perc` |
| `<Ctrl-F>` | normal | page down | `scroll-page 0 1` |
| `<Ctrl-B>` | normal | page up | `scroll-page 0 -1` |
| `<Ctrl-D>` | normal | half page down | `scroll-page 0 0.5` |
| `<Ctrl-U>` | normal | half page up | `scroll-page 0 -0.5` |

### Topic: hints

| Key | Mode | What | Command |
|---|---|---|---|
| `f` | normal | follow link | `hint` |
| `F` | normal | link in tab | `hint all tab` |
| `wf` | normal | link in window | `hint all window` |
| `;b` | normal | link bg tab | `hint all tab-bg` |
| `;p` | normal | link in pane | `hint links pane` |
| `;f` | normal | link fg tab | `hint all tab-fg` |
| `;h` | normal | hover | `hint all hover` |
| `;i` | normal | image | `hint images` |
| `;I` | normal | image in tab | `hint images tab` |
| `;o` | normal | edit link | `hint links fill :open {hint-url}` |
| `;O` | normal | edit link, tab | `hint links fill :open -t -r {hint-url}` |
| `;y` | normal | yank link | `hint links yank` |
| `;Y` | normal | yank link (sel) | `hint links yank-primary` |
| `;r` | normal | many bg tabs | `hint --rapid links tab-bg` |
| `;R` | normal | many windows | `hint --rapid links window` |
| `;d` | normal | download link | `hint links download` |
| `;t` | normal | text field | `hint inputs` |
| `;c` | normal | caret at text | `hint text caret` |
| `gi` | normal | first field | `hint inputs --first` |
| `<Return>` | hint | follow | `hint-follow` |
| `<Ctrl-R>` | hint | many bg tabs | `hint --rapid links tab-bg` |
| `<Ctrl-F>` | hint | links only | `hint links` |
| `<Ctrl-B>` | hint | link bg tab | `hint all tab-bg` |
| `<Escape>` | hint | leave mode | `mode-leave` |

### Topic: open

| Key | Mode | What | Command |
|---|---|---|---|
| `go` | normal | edit URL | `cmd-set-text :open {url:pretty}` |
| `gO` | normal | edit URL in tab | `cmd-set-text :open -t -r {url:pretty}` |
| `xO` | normal | edit URL bg tab | `cmd-set-text :open -b -r {url:pretty}` |
| `wO` | normal | edit URL in window | `cmd-set-text :open -w {url:pretty}` |
| `pp` | normal | clipboard | `open -- {clipboard}` |
| `pP` | normal | selection | `open -- {primary}` |
| `Pp` | normal | clipboard in tab | `open -t -- {clipboard}` |
| `PP` | normal | selection in tab | `open -t -- {primary}` |
| `wp` | normal | clipboard in window | `open -w -- {clipboard}` |
| `wP` | normal | selection in window | `open -w -- {primary}` |

### Topic: bookmarks

| Key | Mode | What | Command |
|---|---|---|---|
| `m` | normal | save quickmark | `quickmark-save` |
| `b` | normal | quickmark | `cmd-set-text -s :quickmark-load` |
| `B` | normal | quickmark in tab | `cmd-set-text -s :quickmark-load -t` |
| `wb` | normal | quickmark in window | `cmd-set-text -s :quickmark-load -w` |
| `M` | normal | bookmark | `bookmark-add` |
| `gM` | normal | bookmark to folder | `bookmark-add --ask-folder` |
| `gb` | normal | bookmark | `cmd-set-text -s :bookmark-load` |
| `gB` | normal | bookmark in tab | `cmd-set-text -s :bookmark-load -t` |
| `wB` | normal | bookmark in window | `cmd-set-text -s :bookmark-load -w` |
| `<Space>b` | normal | bookmark picker | `bookmark-jump` |
| `Sb` | normal | bookmarks, jump | `bookmark-list --jump` |
| `Sq` | normal | bookmarks page | `bookmark-list` |

### Topic: search

| Key | Mode | What | Command |
|---|---|---|---|
| `/` | normal | find | `cmd-set-text /` |
| `?` | normal | find back | `cmd-set-text ?` |
| `n` | normal | next match | `search-next` |
| `N` | normal | prev match | `search-prev` |
| `/` | caret | find | `cmd-set-text /` |
| `?` | caret | find back | `cmd-set-text ?` |

### Topic: yank

| Key | Mode | What | Command |
|---|---|---|---|
| `yy` | normal | URL | `yank` |
| `yY` | normal | URL (sel) | `yank -s` |
| `yt` | normal | title | `yank title` |
| `yT` | normal | title (sel) | `yank title -s` |
| `yd` | normal | domain | `yank domain` |
| `yD` | normal | domain (sel) | `yank domain -s` |
| `yp` | normal | pretty URL | `yank pretty-url` |
| `yP` | normal | pretty URL (sel) | `yank pretty-url -s` |
| `ym` | normal | markdown link | `yank inline [{title}]({url:yank})` |
| `yM` | normal | markdown (sel) | `yank inline [{title}]({url:yank}) -s` |

### Topic: zoom

| Key | Mode | What | Command |
|---|---|---|---|
| `-` | normal | zoom out | `zoom-out` |
| `+` | normal | zoom in | `zoom-in` |
| `=` | normal | reset zoom | `zoom` |

### Topic: window/view

| Key | Mode | What | Command |
|---|---|---|---|
| `xt` | normal | tab bar | `config-cycle tabs.show always never` |
| `xb` | normal | pane borders | `config-cycle panes.borders` |
| `xx` | normal | title+tab bar | `window-top-toggle` |
| `wo` | normal | open in window | `cmd-set-text -s :open -w` |
| `<Ctrl-N>` | normal | new window | `open -w` |
| `<Ctrl-Shift-W>` | normal | close window | `close` |
| `<F11>` | normal | fullscreen | `fullscreen` |

### Topic: page

| Key | Mode | What | Command |
|---|---|---|---|
| `wi` | normal | devtools | `devtools` |
| `wIh` | normal | left | `devtools left` |
| `wIj` | normal | bottom | `devtools bottom` |
| `wIk` | normal | top | `devtools top` |
| `wIl` | normal | right | `devtools right` |
| `wIw` | normal | own window | `devtools window` |
| `wIf` | normal | focus devtools | `devtools-focus` |
| `gf` | normal | view source | `view-source` |
| `<Ctrl-Alt-p>` | normal | print | `print` |

### Topic: downloads

| Key | Mode | What | Command |
|---|---|---|---|
| `gd` | normal | download page | `download` |
| `ad` | normal | cancel download | `download-cancel` |
| `cd` | normal | clear downloads | `download-clear` |
| `xd` | normal | downloads bar | `download-bar-toggle` |

### Topic: passwords

| Key | Mode | What | Command |
|---|---|---|---|
| `<Ctrl-Shift-L>` | normal | fill login | `password-fill` |
| `<Ctrl-Shift-L>` | insert | fill login | `password-fill` |

### Topic: sessions

| Key | Mode | What | Command |
|---|---|---|---|
| `<Ctrl-Q>` | normal | quit | `quit` |
| `ZQ` | normal | quit | `quit` |
| `ZZ` | normal | save and quit | `quit --save` |

### Topic: settings

| Key | Mode | What | Command |
|---|---|---|---|
| `sf` | normal | save config | `save` |
| `ss` | normal | set option | `cmd-set-text -s :set` |
| `sl` | normal | set for now | `cmd-set-text -s :set -t` |
| `sk` | normal | bind key | `cmd-set-text -s :bind` |
| `Ss` | normal | settings page | `set` |
| `tsh` | normal | this host | `config-cycle -p -t -u *://{url:host}/* content.javascript.enabled` |
| `tSh` | normal | this host | `config-cycle -p -u *://{url:host}/* content.javascript.enabled` |
| `tsH` | normal | host+subdomains | `config-cycle -p -t -u *://*.{url:host}/* content.javascript.enabled` |
| `tSH` | normal | host+subdomains | `config-cycle -p -u *://*.{url:host}/* content.javascript.enabled` |
| `tsu` | normal | this URL | `config-cycle -p -t -u {url} content.javascript.enabled ;; reload` |
| `tSu` | normal | this URL | `config-cycle -p -u {url} content.javascript.enabled ;; reload` |
| `tih` | normal | this host | `config-cycle -p -t -u *://{url:host}/* content.images ;; reload` |
| `tIh` | normal | this host | `config-cycle -p -u *://{url:host}/* content.images ;; reload` |
| `tiH` | normal | host+subdomains | `config-cycle -p -t -u *://*.{url:host}/* content.images ;; reload` |
| `tIH` | normal | host+subdomains | `config-cycle -p -u *://*.{url:host}/* content.images ;; reload` |
| `tiu` | normal | this URL | `config-cycle -p -t -u {url} content.images ;; reload` |
| `tIu` | normal | this URL | `config-cycle -p -u {url} content.images ;; reload` |
| `tch` | normal | this host | `config-cycle -p -t -u *://{url:host}/* content.cookies.accept` |
| `tCh` | normal | this host | `config-cycle -p -u *://{url:host}/* content.cookies.accept` |
| `tcH` | normal | host+subdomains | `config-cycle -p -t -u *://*.{url:host}/* content.cookies.accept` |
| `tCH` | normal | host+subdomains | `config-cycle -p -u *://*.{url:host}/* content.cookies.accept` |
| `tcu` | normal | this URL | `config-cycle -p -t -u {url} content.cookies.accept` |
| `tCu` | normal | this URL | `config-cycle -p -u {url} content.cookies.accept` |

### Topic: modes

| Key | Mode | What | Command |
|---|---|---|---|
| `<Escape>` | normal | clear | `clear-keychain ;; search ;; fullscreen --leave ;; download-bar-toggle --hide` |
| `i` | normal | insert mode | `mode-enter insert` |
| `v` | normal | caret mode | `mode-enter caret` |
| `V` | normal | select lines | `mode-enter caret ;; selection-toggle --line` |
| `<Ctrl-Shift-Tab>` | normal | nothing | `nop` |
| `<Ctrl-V>` | normal | passthrough | `mode-enter passthrough` |
| `.` | normal | repeat | `cmd-repeat-last` |

### Topic: marks & macros

| Key | Mode | What | Command |
|---|---|---|---|
| `` ` `` | normal | set mark | `mode-enter set_mark` |
| `'` | normal | jump to mark | `mode-enter jump_mark` |
| `q` | normal | record macro | `macro-record` |
| `@` | normal | run macro | `macro-run` |
| `<Escape>` | register | leave mode | `mode-leave` |

### Topic: help

| Key | Mode | What | Command |
|---|---|---|---|
| `<Space>?` | normal | keys | `keys` |
| `<F1>` | normal | keys | `keys` |

### Topic: insert

| Key | Mode | What | Command |
|---|---|---|---|
| `<Ctrl-E>` | insert | edit in editor | `edit-text` |
| `<Shift-Ins>` | insert | paste selection | `insert-text -- {primary}` |
| `<Escape>` | insert | leave mode | `mode-leave` |
| `<Shift-Escape>` | insert | Esc to page | `fake-key <Escape>` |

### Topic: caret

| Key | Mode | What | Command |
|---|---|---|---|
| `v` | caret | select | `selection-toggle` |
| `V` | caret | select lines | `selection-toggle --line` |
| `<Space>` | caret | select | `selection-toggle` |
| `<Ctrl-Space>` | caret | drop selection | `selection-drop` |
| `c` | caret | normal mode | `mode-enter normal` |
| `j` | caret | line down | `move-to-next-line` |
| `k` | caret | line up | `move-to-prev-line` |
| `l` | caret | char right | `move-to-next-char` |
| `h` | caret | char left | `move-to-prev-char` |
| `e` | caret | word end | `move-to-end-of-word` |
| `w` | caret | next word | `move-to-next-word` |
| `b` | caret | prev word | `move-to-prev-word` |
| `o` | caret | other end | `selection-reverse` |
| `]` | caret | next block | `move-to-start-of-next-block` |
| `[` | caret | prev block | `move-to-start-of-prev-block` |
| `}` | caret | next block end | `move-to-end-of-next-block` |
| `{` | caret | prev block end | `move-to-end-of-prev-block` |
| `0` | caret | line start | `move-to-start-of-line` |
| `$` | caret | line end | `move-to-end-of-line` |
| `gg` | caret | top | `move-to-start-of-document` |
| `G` | caret | bottom | `move-to-end-of-document` |
| `Y` | caret | yank (sel) | `yank selection -s` |
| `y` | caret | yank | `yank selection` |
| `<Return>` | caret | yank | `yank selection` |
| `H` | caret | scroll ← | `scroll left` |
| `J` | caret | scroll ↓ | `scroll down` |
| `K` | caret | scroll ↑ | `scroll up` |
| `L` | caret | scroll → | `scroll right` |
| `<Escape>` | caret | leave mode | `mode-leave` |
| `<Left>` | caret | char left | `move-to-prev-char` |
| `<Down>` | caret | line down | `move-to-next-line` |
| `<Up>` | caret | line up | `move-to-prev-line` |
| `<Right>` | caret | char right | `move-to-next-char` |
| `<Shift-Left>` | caret | select left | `selection-toggle --on ;; move-to-prev-char` |
| `<Shift-Down>` | caret | select down | `selection-toggle --on ;; move-to-next-line` |
| `<Shift-Up>` | caret | select up | `selection-toggle --on ;; move-to-prev-line` |
| `<Shift-Right>` | caret | select right | `selection-toggle --on ;; move-to-next-char` |
| `f` | caret | caret at text | `hint text caret` |

### Topic: command line

| Key | Mode | What | Command |
|---|---|---|---|
| `:` | normal | command line | `cmd-set-text :` |
| `<Ctrl-P>` | command | history back | `command-history-prev` |
| `<Ctrl-N>` | command | history forward | `command-history-next` |
| `<Up>` | command | up | `completion-item-focus --history prev` |
| `<Down>` | command | down | `completion-item-focus --history next` |
| `<Shift-Tab>` | command | prev item | `completion-item-focus prev` |
| `<Tab>` | command | next item | `completion-item-focus next` |
| `<Ctrl-Tab>` | command | next group | `completion-item-focus next-category` |
| `<Ctrl-Shift-Tab>` | command | prev group | `completion-item-focus prev-category` |
| `<PgDown>` | command | page down | `completion-item-focus next-page` |
| `<PgUp>` | command | page up | `completion-item-focus prev-page` |
| `<Ctrl-D>` | command | delete item | `completion-item-del` |
| `<Shift-Delete>` | command | delete item | `completion-item-del` |
| `<Ctrl-C>` | command | copy item | `completion-item-yank` |
| `<Ctrl-Shift-C>` | command | copy item (sel) | `completion-item-yank --sel` |
| `<Return>` | command | run | `command-accept` |
| `<Ctrl-Return>` | command | run, stay | `command-accept --rapid` |
| `<Ctrl-B>` | command | char left | `rl-backward-char` |
| `<Ctrl-F>` | command | char right | `rl-forward-char` |
| `<Alt-B>` | command | word left | `rl-backward-word` |
| `<Alt-F>` | command | word right | `rl-forward-word` |
| `<Ctrl-A>` | command | line start | `rl-beginning-of-line` |
| `<Ctrl-E>` | command | line end | `rl-end-of-line` |
| `<Ctrl-U>` | command | delete to start | `rl-unix-line-discard` |
| `<Ctrl-K>` | command | delete to end | `rl-kill-line` |
| `<Alt-D>` | command | delete word | `rl-kill-word` |
| `<Ctrl-W>` | command | delete word back | `rl-rubout " "` |
| `<Ctrl-Shift-W>` | command | delete path part | `rl-filename-rubout` |
| `<Alt-Backspace>` | command | delete word back | `rl-backward-kill-word` |
| `<Ctrl-Y>` | command | paste deleted | `rl-yank` |
| `<Ctrl-?>` | command | delete char | `rl-delete-char` |
| `<Ctrl-H>` | command | backspace | `rl-backward-delete-char` |
| `<Escape>` | command | leave mode | `mode-leave` |

### Topic: prompt

| Key | Mode | What | Command |
|---|---|---|---|
| `<Return>` | prompt | accept | `prompt-accept` |
| `<Ctrl-X>` | prompt | open download | `prompt-open-download` |
| `<Ctrl-P>` | prompt | open in pdf.js | `prompt-open-download --pdfjs` |
| `<Shift-Tab>` | prompt | prev item | `prompt-item-focus prev` |
| `<Up>` | prompt | prev item | `prompt-item-focus prev` |
| `<Tab>` | prompt | next item | `prompt-item-focus next` |
| `<Down>` | prompt | next item | `prompt-item-focus next` |
| `<Alt-Y>` | prompt | copy | `prompt-yank` |
| `<Alt-Shift-Y>` | prompt | copy (sel) | `prompt-yank --sel` |
| `<Alt-E>` | prompt | file picker | `prompt-fileselect-external` |
| `<Ctrl-B>` | prompt | char left | `rl-backward-char` |
| `<Ctrl-F>` | prompt | char right | `rl-forward-char` |
| `<Alt-B>` | prompt | word left | `rl-backward-word` |
| `<Alt-F>` | prompt | word right | `rl-forward-word` |
| `<Ctrl-A>` | prompt | line start | `rl-beginning-of-line` |
| `<Ctrl-E>` | prompt | line end | `rl-end-of-line` |
| `<Ctrl-U>` | prompt | delete to start | `rl-unix-line-discard` |
| `<Ctrl-K>` | prompt | delete to end | `rl-kill-line` |
| `<Alt-D>` | prompt | delete word | `rl-kill-word` |
| `<Ctrl-W>` | prompt | delete word back | `rl-rubout " "` |
| `<Ctrl-Shift-W>` | prompt | delete path part | `rl-filename-rubout` |
| `<Alt-Backspace>` | prompt | delete word back | `rl-backward-kill-word` |
| `<Ctrl-?>` | prompt | delete char | `rl-delete-char` |
| `<Ctrl-H>` | prompt | backspace | `rl-backward-delete-char` |
| `<Ctrl-Y>` | prompt | paste deleted | `rl-yank` |
| `<Escape>` | prompt | leave mode | `mode-leave` |
| `<Return>` | yesno | accept | `prompt-accept` |
| `y` | yesno | yes | `prompt-accept yes` |
| `n` | yesno | no | `prompt-accept no` |
| `Y` | yesno | always yes | `prompt-accept --save yes` |
| `N` | yesno | always no | `prompt-accept --save no` |
| `<Alt-Y>` | yesno | copy | `prompt-yank` |
| `<Alt-Shift-Y>` | yesno | copy (sel) | `prompt-yank --sel` |
| `<Escape>` | yesno | leave mode | `mode-leave` |

### Topic: passthrough

| Key | Mode | What | Command |
|---|---|---|---|
| `<Shift-Escape>` | passthrough | leave mode | `mode-leave` |

## Modes

[normal](#normal) · [insert](#insert) · [hint](#hint) · [passthrough](#passthrough) · [command](#command) · [prompt](#prompt) · [yesno](#yesno) · [caret](#caret) · [register](#register) · [Aliases](#aliases) · [Pane and tab chords](#pane-and-tab-chords)

## normal

| Key | Command |
|---|---|
| `<Escape>` | `clear-keychain ;; search ;; fullscreen --leave ;; download-bar-toggle --hide` **Ermine** |
| `o` | `cmd-set-text -s :open` |
| `go` | `cmd-set-text :open {url:pretty}` |
| `O` | `cmd-set-text -s :open -t` |
| `gO` | `cmd-set-text :open -t -r {url:pretty}` |
| `xo` | `cmd-set-text -s :open -b` |
| `xO` | `cmd-set-text :open -b -r {url:pretty}` |
| `xt` | `config-cycle tabs.show always never` |
| `xb` | `config-cycle panes.borders` |
| `xx` | `window-top-toggle` **Ermine** |
| `wo` | `cmd-set-text -s :open -w` |
| `wO` | `cmd-set-text :open -w {url:pretty}` |
| `/` | `cmd-set-text /` |
| `?` | `cmd-set-text ?` |
| `:` | `cmd-set-text :` |
| `ga` | `open -t` |
| `<Ctrl-T>` | `open -t` |
| `<Ctrl-N>` | `open -w` |
| `<Ctrl-Shift-N>` | `open -p` |
| `d` | `tab-close` |
| `<Ctrl-W>` | `tab-close` |
| `<Ctrl-Shift-W>` | `close` |
| `D` | `tab-close -o` |
| `co` | `tab-only` |
| `T` | `cmd-set-text -sr :tab-focus` |
| `gm` | `tab-move` |
| `gK` | `tab-move -` |
| `gJ` | `tab-move +` |
| `J` | `tab-next` |
| `<Ctrl-PgDown>` | `tab-next` |
| `K` | `tab-prev` |
| `<Ctrl-PgUp>` | `tab-prev` |
| `gC` | `tab-clone` |
| `r` | `reload` |
| `<F5>` | `reload` |
| `R` | `reload -f` |
| `<Ctrl-F5>` | `reload -f` |
| `H` | `back` |
| `<back>` | `back` |
| `th` | `back -t` |
| `wh` | `back -w` |
| `L` | `forward` |
| `<forward>` | `forward` |
| `tl` | `forward -t` |
| `wl` | `forward -w` |
| `<F11>` | `fullscreen` |
| `f` | `hint` |
| `F` | `hint all tab` |
| `wf` | `hint all window` |
| `;b` | `hint all tab-bg` |
| `;p` | `hint links pane` |
| `;f` | `hint all tab-fg` |
| `;h` | `hint all hover` |
| `;i` | `hint images` |
| `;I` | `hint images tab` |
| `;o` | `hint links fill :open {hint-url}` |
| `;O` | `hint links fill :open -t -r {hint-url}` |
| `;y` | `hint links yank` |
| `;Y` | `hint links yank-primary` |
| `;r` | `hint --rapid links tab-bg` |
| `;R` | `hint --rapid links window` |
| `;d` | `hint links download` |
| `;t` | `hint inputs` |
| `;c` | `hint text caret` |
| `gi` | `hint inputs --first` |
| `gI` | `focus-input` **Ermine** |
| `<Shift-Down>` | `link-select next` **Ermine** |
| `<Shift-Up>` | `link-select prev` **Ermine** |
| `<Shift-Right>` | `link-follow` **Ermine** |
| `<Shift-Left>` | `back` |
| `]f` | `frame-focus next` **Ermine** |
| `[f` | `frame-focus prev` **Ermine** |
| `gF` | `frame-focus main` **Ermine** |
| `h` | `scroll left` |
| `j` | `scroll down` |
| `k` | `scroll up` |
| `l` | `scroll right` |
| `u` | `undo` |
| `U` | `undo -w` |
| `<Ctrl-Shift-T>` | `undo` |
| `gg` | `scroll-to-perc 0` |
| `G` | `scroll-to-perc` |
| `n` | `search-next` |
| `N` | `search-prev` |
| `i` | `mode-enter insert` |
| `v` | `mode-enter caret` |
| `V` | `mode-enter caret ;; selection-toggle --line` |
| `` ` `` | `mode-enter set_mark` |
| `'` | `mode-enter jump_mark` |
| `yy` | `yank` |
| `yY` | `yank -s` |
| `yt` | `yank title` |
| `yT` | `yank title -s` |
| `yd` | `yank domain` |
| `yD` | `yank domain -s` |
| `yp` | `yank pretty-url` |
| `yP` | `yank pretty-url -s` |
| `ym` | `yank inline [{title}]({url:yank})` |
| `yM` | `yank inline [{title}]({url:yank}) -s` |
| `pp` | `open -- {clipboard}` |
| `pP` | `open -- {primary}` |
| `Pp` | `open -t -- {clipboard}` |
| `PP` | `open -t -- {primary}` |
| `wp` | `open -w -- {clipboard}` |
| `wP` | `open -w -- {primary}` |
| `m` | `quickmark-save` |
| `b` | `cmd-set-text -s :quickmark-load` |
| `B` | `cmd-set-text -s :quickmark-load -t` |
| `wb` | `cmd-set-text -s :quickmark-load -w` |
| `M` | `bookmark-add` |
| `gM` | `bookmark-add --ask-folder` |
| `gb` | `cmd-set-text -s :bookmark-load` |
| `gB` | `cmd-set-text -s :bookmark-load -t` |
| `wB` | `cmd-set-text -s :bookmark-load -w` |
| `sf` | `save` |
| `ss` | `cmd-set-text -s :set` |
| `sl` | `cmd-set-text -s :set -t` |
| `sk` | `cmd-set-text -s :bind` |
| `-` | `zoom-out` |
| `+` | `zoom-in` |
| `=` | `zoom` |
| `[[` | `navigate prev` |
| `]]` | `navigate next` |
| `{{` | `navigate prev -t` |
| `}}` | `navigate next -t` |
| `gu` | `navigate up` |
| `gU` | `navigate up -t` |
| `<Ctrl-A>` | `navigate increment` |
| `<Ctrl-X>` | `navigate decrement` |
| `wi` | `devtools` |
| `wIh` | `devtools left` |
| `wIj` | `devtools bottom` |
| `wIk` | `devtools top` |
| `wIl` | `devtools right` |
| `wIw` | `devtools window` |
| `wIf` | `devtools-focus` |
| `gd` | `download` |
| `ad` | `download-cancel` |
| `cd` | `download-clear` |
| `xd` | `download-bar-toggle` **Ermine** |
| `gf` | `view-source` |
| `gt` | `cmd-set-text -s :tab-select` |
| `gn` | `cmd-set-text :tab-select name:` |
| `<Ctrl-Tab>` | `tab-focus last` |
| `<Ctrl-Shift-Tab>` | `nop` |
| `<Ctrl-^>` | `tab-focus last` |
| `<Ctrl-V>` | `mode-enter passthrough` |
| `<Ctrl-Q>` | `quit` |
| `<Space>?` | `keys` **Ermine** |
| `<F1>` | `keys` **Ermine** |
| `<Space>t` | `pane-zoom` **Ermine** |
| `<Space>f` | `pane-fullscreen` **Ermine** |
| `<Space>0` | `pane-reset` **Ermine** |
| `<Space>h` | `pane-focus left` **Ermine** |
| `<Space>l` | `pane-focus right` **Ermine** |
| `<Space>j` | `pane-focus down` **Ermine** |
| `<Space>k` | `pane-focus up` **Ermine** |
| `<Space>m` | `pane-focus master` **Ermine** |
| `<Space><Return>` | `pane-promote` **Ermine** |
| `<Space>,` | `pane-ratio -` **Ermine** |
| `<Space>.` | `pane-ratio +` **Ermine** |
| `<Space>i` | `pane-masters +` **Ermine** |
| `<Space>d` | `pane-masters -` **Ermine** |
| `<Space>b` | `bookmark-jump` **Ermine** |
| `<Ctrl-Shift-L>` | `password-fill` **Ermine** |
| `ZQ` | `quit` |
| `ZZ` | `quit --save` |
| `<Ctrl-F>` | `scroll-page 0 1` |
| `<Ctrl-B>` | `scroll-page 0 -1` |
| `<Ctrl-D>` | `scroll-page 0 0.5` |
| `<Ctrl-U>` | `scroll-page 0 -0.5` |
| `<Alt-1>` | `tab-focus 1` |
| `g0` | `tab-focus 1` |
| `g^` | `tab-focus 1` |
| `<Alt-2>` | `tab-focus 2` |
| `<Alt-3>` | `tab-focus 3` |
| `<Alt-4>` | `tab-focus 4` |
| `<Alt-5>` | `tab-focus 5` |
| `<Alt-6>` | `tab-focus 6` |
| `<Alt-7>` | `tab-focus 7` |
| `<Alt-8>` | `tab-focus 8` |
| `<Alt-9>` | `tab-focus -1` |
| `g$` | `tab-focus -1` |
| `<Ctrl-h>` | `home` |
| `<Ctrl-s>` | `stop` |
| `<Ctrl-Alt-p>` | `print` |
| `Ss` | `set` |
| `Sb` | `bookmark-list --jump` |
| `Sq` | `bookmark-list` |
| `Sh` | `history` |
| `<Return>` | `selection-follow` |
| `<Ctrl-Return>` | `selection-follow -t` |
| `.` | `cmd-repeat-last` |
| `<Ctrl-p>` | `tab-pin` |
| `<Alt-m>` | `tab-mute` |
| `gD` | `tab-give` |
| `q` | `macro-record` |
| `@` | `macro-run` |
| `tsh` | `config-cycle -p -t -u *://{url:host}/* content.javascript.enabled` |
| `tSh` | `config-cycle -p -u *://{url:host}/* content.javascript.enabled` |
| `tsH` | `config-cycle -p -t -u *://*.{url:host}/* content.javascript.enabled` |
| `tSH` | `config-cycle -p -u *://*.{url:host}/* content.javascript.enabled` |
| `tsu` | `config-cycle -p -t -u {url} content.javascript.enabled ;; reload` |
| `tSu` | `config-cycle -p -u {url} content.javascript.enabled ;; reload` |
| `tih` | `config-cycle -p -t -u *://{url:host}/* content.images ;; reload` |
| `tIh` | `config-cycle -p -u *://{url:host}/* content.images ;; reload` |
| `tiH` | `config-cycle -p -t -u *://*.{url:host}/* content.images ;; reload` |
| `tIH` | `config-cycle -p -u *://*.{url:host}/* content.images ;; reload` |
| `tiu` | `config-cycle -p -t -u {url} content.images ;; reload` |
| `tIu` | `config-cycle -p -u {url} content.images ;; reload` |
| `tch` | `config-cycle -p -t -u *://{url:host}/* content.cookies.accept` |
| `tCh` | `config-cycle -p -u *://{url:host}/* content.cookies.accept` |
| `tcH` | `config-cycle -p -t -u *://*.{url:host}/* content.cookies.accept` |
| `tCH` | `config-cycle -p -u *://*.{url:host}/* content.cookies.accept` |
| `tcu` | `config-cycle -p -t -u {url} content.cookies.accept` |
| `tCu` | `config-cycle -p -u {url} content.cookies.accept` |

## insert

| Key | Command |
|---|---|
| `<Ctrl-E>` | `edit-text` |
| `<Ctrl-Shift-L>` | `password-fill` **Ermine** |
| `<Shift-Ins>` | `insert-text -- {primary}` |
| `<Escape>` | `mode-leave` |
| `<Shift-Escape>` | `fake-key <Escape>` |

## hint

| Key | Command |
|---|---|
| `<Return>` | `hint-follow` |
| `<Ctrl-R>` | `hint --rapid links tab-bg` |
| `<Ctrl-F>` | `hint links` |
| `<Ctrl-B>` | `hint all tab-bg` |
| `<Escape>` | `mode-leave` |

## passthrough

| Key | Command |
|---|---|
| `<Shift-Escape>` | `mode-leave` |

## command

| Key | Command |
|---|---|
| `<Ctrl-P>` | `command-history-prev` |
| `<Ctrl-N>` | `command-history-next` |
| `<Up>` | `completion-item-focus --history prev` |
| `<Down>` | `completion-item-focus --history next` |
| `<Shift-Tab>` | `completion-item-focus prev` |
| `<Tab>` | `completion-item-focus next` |
| `<Ctrl-Tab>` | `completion-item-focus next-category` |
| `<Ctrl-Shift-Tab>` | `completion-item-focus prev-category` |
| `<PgDown>` | `completion-item-focus next-page` |
| `<PgUp>` | `completion-item-focus prev-page` |
| `<Ctrl-D>` | `completion-item-del` |
| `<Shift-Delete>` | `completion-item-del` |
| `<Ctrl-C>` | `completion-item-yank` |
| `<Ctrl-Shift-C>` | `completion-item-yank --sel` |
| `<Return>` | `command-accept` |
| `<Ctrl-Return>` | `command-accept --rapid` |
| `<Ctrl-B>` | `rl-backward-char` |
| `<Ctrl-F>` | `rl-forward-char` |
| `<Alt-B>` | `rl-backward-word` |
| `<Alt-F>` | `rl-forward-word` |
| `<Ctrl-A>` | `rl-beginning-of-line` |
| `<Ctrl-E>` | `rl-end-of-line` |
| `<Ctrl-U>` | `rl-unix-line-discard` |
| `<Ctrl-K>` | `rl-kill-line` |
| `<Alt-D>` | `rl-kill-word` |
| `<Ctrl-W>` | `rl-rubout " "` |
| `<Ctrl-Shift-W>` | `rl-filename-rubout` |
| `<Alt-Backspace>` | `rl-backward-kill-word` |
| `<Ctrl-Y>` | `rl-yank` |
| `<Ctrl-?>` | `rl-delete-char` |
| `<Ctrl-H>` | `rl-backward-delete-char` |
| `<Escape>` | `mode-leave` |

## prompt

| Key | Command |
|---|---|
| `<Return>` | `prompt-accept` |
| `<Ctrl-X>` | `prompt-open-download` |
| `<Ctrl-P>` | `prompt-open-download --pdfjs` |
| `<Shift-Tab>` | `prompt-item-focus prev` |
| `<Up>` | `prompt-item-focus prev` |
| `<Tab>` | `prompt-item-focus next` |
| `<Down>` | `prompt-item-focus next` |
| `<Alt-Y>` | `prompt-yank` |
| `<Alt-Shift-Y>` | `prompt-yank --sel` |
| `<Alt-E>` | `prompt-fileselect-external` |
| `<Ctrl-B>` | `rl-backward-char` |
| `<Ctrl-F>` | `rl-forward-char` |
| `<Alt-B>` | `rl-backward-word` |
| `<Alt-F>` | `rl-forward-word` |
| `<Ctrl-A>` | `rl-beginning-of-line` |
| `<Ctrl-E>` | `rl-end-of-line` |
| `<Ctrl-U>` | `rl-unix-line-discard` |
| `<Ctrl-K>` | `rl-kill-line` |
| `<Alt-D>` | `rl-kill-word` |
| `<Ctrl-W>` | `rl-rubout " "` |
| `<Ctrl-Shift-W>` | `rl-filename-rubout` |
| `<Alt-Backspace>` | `rl-backward-kill-word` |
| `<Ctrl-?>` | `rl-delete-char` |
| `<Ctrl-H>` | `rl-backward-delete-char` |
| `<Ctrl-Y>` | `rl-yank` |
| `<Escape>` | `mode-leave` |

## yesno

| Key | Command |
|---|---|
| `<Return>` | `prompt-accept` |
| `y` | `prompt-accept yes` |
| `n` | `prompt-accept no` |
| `Y` | `prompt-accept --save yes` |
| `N` | `prompt-accept --save no` |
| `<Alt-Y>` | `prompt-yank` |
| `<Alt-Shift-Y>` | `prompt-yank --sel` |
| `<Escape>` | `mode-leave` |

## caret

| Key | Command |
|---|---|
| `v` | `selection-toggle` |
| `V` | `selection-toggle --line` |
| `<Space>` | `selection-toggle` |
| `<Ctrl-Space>` | `selection-drop` |
| `c` | `mode-enter normal` |
| `j` | `move-to-next-line` |
| `k` | `move-to-prev-line` |
| `l` | `move-to-next-char` |
| `h` | `move-to-prev-char` |
| `e` | `move-to-end-of-word` |
| `w` | `move-to-next-word` |
| `b` | `move-to-prev-word` |
| `o` | `selection-reverse` |
| `]` | `move-to-start-of-next-block` |
| `[` | `move-to-start-of-prev-block` |
| `}` | `move-to-end-of-next-block` |
| `{` | `move-to-end-of-prev-block` |
| `0` | `move-to-start-of-line` |
| `$` | `move-to-end-of-line` |
| `gg` | `move-to-start-of-document` |
| `G` | `move-to-end-of-document` |
| `Y` | `yank selection -s` |
| `y` | `yank selection` |
| `<Return>` | `yank selection` |
| `H` | `scroll left` |
| `J` | `scroll down` |
| `K` | `scroll up` |
| `L` | `scroll right` |
| `<Escape>` | `mode-leave` |
| `<Left>` | `move-to-prev-char` |
| `<Down>` | `move-to-next-line` |
| `<Up>` | `move-to-prev-line` |
| `<Right>` | `move-to-next-char` |
| `<Shift-Left>` | `selection-toggle --on ;; move-to-prev-char` |
| `<Shift-Down>` | `selection-toggle --on ;; move-to-next-line` |
| `<Shift-Up>` | `selection-toggle --on ;; move-to-prev-line` |
| `<Shift-Right>` | `selection-toggle --on ;; move-to-next-char` |
| `f` | `hint text caret` |
| `/` | `cmd-set-text /` |
| `?` | `cmd-set-text ?` |

## register

| Key | Command |
|---|---|
| `<Escape>` | `mode-leave` |

## Aliases

Default command aliases (the `aliases` setting): typing the alias on the command line runs the command.

| Alias | Command |
|---|---|
| `:w` | `session-save` |
| `:q` | `close` |
| `:qa` | `quit` |
| `:wq` | `quit --save` |
| `:wqa` | `quit --save` |

## Pane and tab chords

Ermine's chords for panes and tabs (the same keys as the plyterm terminal), with the standalone ones at the end: help, the command line, settings and Chrome's find keys (⌘f opens the `/` search line, ⌘g and ⌘⇧g go to the next and previous match). On macOS each is bound in normal mode twice, with ⌘ (`<Meta-...>`) and with Alt (`<Alt-...>`), and in insert and passthrough mode with ⌘ only. On Linux the chord is Ctrl+Alt (`<Ctrl-Alt-...>`, Alt until 3.5.0, which dwm and other tiling window managers keep for themselves) in every mode, and normal mode also takes Super (`<Meta-...>`). The chords a text field needs stay with the page in insert mode (last column). Linux leaves Ctrl+Alt+1..9 to the window manager (dwm's toggleview): ⌘t then a digit (`<Ctrl-Alt-t>1`) goes to a tab there, and `<Ctrl-Alt-p>` is the panes group instead of `print`.

`<Meta-p>` and `<Meta-t>` start two-key groups: ⌘p then a letter for panes, ⌘t then a letter for tabs.

| macOS | Linux | Command | Insert mode |
|---|---|---|---|
| `<Meta-d>` | `<Ctrl-Alt-d>` | `pane-new` | yes |
| `<Meta-p>n` | `<Ctrl-Alt-p>n` | `pane-new` | yes |
| `<Meta-Shift-p>` | `<Ctrl-Alt-Shift-p>` | `pane-new` | yes |
| `<Meta-p>s` | `<Ctrl-Alt-p>s` | `pane-new` | yes |
| `<Meta-p>d` | `<Ctrl-Alt-p>d` | `pane-new` | yes |
| `<Meta-w>` | `<Ctrl-Alt-w>` | `pane-close` | yes |
| `<Meta-p>x` | `<Ctrl-Alt-p>x` | `pane-close` | yes |
| `<Meta-h>` | `<Ctrl-Alt-h>` | `pane-focus left` | yes |
| `<Meta-j>` | `<Ctrl-Alt-j>` | `pane-focus down` | yes |
| `<Meta-k>` | `<Ctrl-Alt-k>` | `pane-focus up` | yes |
| `<Meta-l>` | `<Ctrl-Alt-l>` | `pane-focus right` | yes |
| `<Meta-Shift-Left>` | `<Ctrl-Alt-Shift-Left>` | `pane-focus left` | no (text field) |
| `<Meta-Shift-Down>` | `<Ctrl-Alt-Shift-Down>` | `pane-focus down` | no (text field) |
| `<Meta-Shift-Up>` | `<Ctrl-Alt-Shift-Up>` | `pane-focus up` | no (text field) |
| `<Meta-Shift-Right>` | `<Ctrl-Alt-Shift-Right>` | `pane-focus right` | no (text field) |
| `<Meta-n>` | `<Ctrl-Alt-n>` | `pane-focus next` | yes |
| `<Meta-Left>` | `<Ctrl-Alt-Left>` | `pane-ratio -` | no (text field) |
| `<Meta-Right>` | `<Ctrl-Alt-Right>` | `pane-ratio +` | no (text field) |
| `<Meta-z>` | `<Ctrl-Alt-z>` | `pane-zoom` | no (text field) |
| `<Meta-p>z` | `<Ctrl-Alt-p>z` | `pane-zoom` | yes |
| `<Meta-p>f` | `<Ctrl-Alt-p>f` | `pane-fullscreen` | yes |
| `<Meta-p>0` | `<Ctrl-Alt-p>0` | `pane-reset` | yes |
| `<Meta-Return>` | `<Ctrl-Alt-Return>` | `pane-promote` | no (text field) |
| `<Meta-p>p` | `<Ctrl-Alt-p>p` | `pane-promote` | yes |
| `<Meta-p>=` | `<Ctrl-Alt-p>=` | `pane-masters +` | yes |
| `<Meta-p>-` | `<Ctrl-Alt-p>-` | `pane-masters -` | yes |
| `<Meta-p>b` | `<Ctrl-Alt-p>b` | `pane-break` | yes |
| `<Meta-p>m` | `<Ctrl-Alt-p>m` | `pane-move` | yes |
| `<Meta-p>M` | `<Ctrl-Alt-p>M` | `tab-merge` | yes |
| `<Meta-p>t` | `<Ctrl-Alt-p>t` | `pane-layout toggle` | yes |
| `<Meta-r>` | `<Ctrl-Alt-r>` | `pane-rename` | yes |
| `<Meta-p>c` | `<Ctrl-Alt-p>c` | `pane-rename` | yes |
| `<Meta-t>n` | `<Ctrl-Alt-t>n` | `open -t` | yes |
| `<Meta-t>x` | `<Ctrl-Alt-t>x` | `tab-close` | yes |
| `<Meta-x>` | `<Ctrl-Alt-x>` | `tab-close` | no (text field) |
| `<Meta-t>h` | `<Ctrl-Alt-t>h` | `tab-prev` | yes |
| `<Meta-t>l` | `<Ctrl-Alt-t>l` | `tab-next` | yes |
| `<Meta-[>` | `<Ctrl-Alt-[>` | `tab-prev` | yes |
| `<Meta-]>` | `<Ctrl-Alt-]>` | `tab-next` | yes |
| `<Meta-t>r` | `<Ctrl-Alt-t>r` | `tab-rename` | yes |
| `<Meta-t>H` | `<Ctrl-Alt-t>H` | `tab-move -` | yes |
| `<Meta-t>L` | `<Ctrl-Alt-t>L` | `tab-move +` | yes |
| `<Meta-t>1` | `<Ctrl-Alt-t>1` | `tab-focus 1` | yes |
| `<Meta-t>2` | `<Ctrl-Alt-t>2` | `tab-focus 2` | yes |
| `<Meta-t>3` | `<Ctrl-Alt-t>3` | `tab-focus 3` | yes |
| `<Meta-t>4` | `<Ctrl-Alt-t>4` | `tab-focus 4` | yes |
| `<Meta-t>5` | `<Ctrl-Alt-t>5` | `tab-focus 5` | yes |
| `<Meta-t>6` | `<Ctrl-Alt-t>6` | `tab-focus 6` | yes |
| `<Meta-t>7` | `<Ctrl-Alt-t>7` | `tab-focus 7` | yes |
| `<Meta-t>8` | `<Ctrl-Alt-t>8` | `tab-focus 8` | yes |
| `<Meta-t>9` | `<Ctrl-Alt-t>9` | `tab-focus -1` | yes |
| `<Meta-1>` | (the window manager's) | `tab-focus 1` | yes |
| `<Meta-2>` | (the window manager's) | `tab-focus 2` | yes |
| `<Meta-3>` | (the window manager's) | `tab-focus 3` | yes |
| `<Meta-4>` | (the window manager's) | `tab-focus 4` | yes |
| `<Meta-5>` | (the window manager's) | `tab-focus 5` | yes |
| `<Meta-6>` | (the window manager's) | `tab-focus 6` | yes |
| `<Meta-7>` | (the window manager's) | `tab-focus 7` | yes |
| `<Meta-8>` | (the window manager's) | `tab-focus 8` | yes |
| `<Meta-9>` | (the window manager's) | `tab-focus -1` | yes |
| `<Meta-?>` | `<Ctrl-Alt-?>` | `keys` | yes |
| `<Meta-/>` | `<Ctrl-Alt-/>` | `keys` | yes |
| `<Meta-:>` | `<Ctrl-Alt-:>` | `cmd-set-text :` | yes |
| `<Meta-,>` | `<Ctrl-Alt-,>` | `config-edit` | yes |
| `<Meta-f>` | `<Ctrl-Alt-f>` | `cmd-set-text /` | yes |
| `<Meta-g>` | `<Ctrl-Alt-g>` | `search-next` | yes |
| `<Meta-Shift-g>` | `<Ctrl-Alt-Shift-g>` | `search-prev` | yes |
