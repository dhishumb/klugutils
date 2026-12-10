# Default key bindings

Generated from `crates/ermine-core/src/defaults.rs` by `crates/ermine-core/src/docs.rs`; do not edit by hand.
Regenerate with `ERMINE_BLESS_DOCS=1 cargo test -p ermine-core docs`.

Keys are written as in `config.toml` and `:bind`: a plain character is that key, `<Ctrl-x>`, `<Alt-x>`, `<Shift-x>` and `<Meta-x>` are chords (Meta is ⌘ on macOS), and named keys are `<Return>`, `<Escape>`, `<Tab>`, `<Space>`, `<Up>`, `<F1>` and so on. Several keys in a row are a sequence: `gg` is `g` then `g`, `<Meta-p>n` is ⌘p then `n`. A count typed first repeats or targets the command (`5j`, `2d`).

Commands marked **Ermine** are Ermine's own; everything else is qutebrowser's default. Your bindings in `config.toml` or from `:bind` take precedence (`docs/CONFIG.md`), and `<Space>?` or `F1` lists the bindings in effect.

## Modes

[normal](#normal) · [insert](#insert) · [hint](#hint) · [passthrough](#passthrough) · [command](#command) · [prompt](#prompt) · [yesno](#yesno) · [caret](#caret) · [register](#register) · [Aliases](#aliases) · [Pane and tab chords](#pane-and-tab-chords)

## normal

| Key | Command |
|---|---|
| `<Escape>` | `clear-keychain ;; search ;; fullscreen --leave` |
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
