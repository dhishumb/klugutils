# VT checklist — Phase 1 definition of done

Run each row inside plyterm after a rebuild + `plyd` bounce. A row is
green when the behaviour matches Ghostty. Tick the box in the commit
that makes it pass; re-run the whole table before tagging a release.

## Keyboard

| # | Where          | Do                                     | Expect                                            | ✓ |
|---|----------------|----------------------------------------|---------------------------------------------------|---|
| 1 | zsh prompt     | type `foo bar`, press Ctrl+Left        | cursor jumps one word left                         |   |
| 2 | zsh prompt     | Alt+Backspace                          | deletes the previous word                          |   |
| 3 | zsh prompt     | Ctrl+Backspace                         | deletes the previous word (BS bound in zsh)        |   |
| 4 | nvim (LazyVim) | open, wait 2 s                          | no cursor jump, no underlined / dim screen         |   |
| 5 | nvim           | insert mode, Shift+Enter               | inserts a newline (Kitty CSI u path)               |   |
| 6 | nvim           | Ctrl+i in normal mode                  | acts as `<C-i>` (jump forward), not Tab            |   |
| 7 | nvim           | Esc in insert mode                     | leaves insert mode immediately, no 1 s delay       |   |
| 8 | fish           | start, type                            | no garbage from `CSI > 1 u` probes                 |   |
| 9 | less           | arrows / PageUp / Home                 | navigate (DECCKM `ESC O` forms)                    |   |
| 10| any            | F13–F20 on an extended keyboard        | reach the app                                      |   |

## Mouse

| # | Where    | Do                                    | Expect                                           | ✓ |
|---|----------|---------------------------------------|--------------------------------------------------|---|
| 11| nvim     | click in a buffer                      | cursor moves there                               |   |
| 12| nvim     | drag                                   | visual selection                                 |   |
| 13| nvim     | Shift+drag                             | plyterm's own selection, copy on release            |   |
| 14| lazygit  | click a file / panel; scroll wheel     | focus and scroll follow                          |   |
| 15| htop     | click a column header                  | sorts by it                                      |   |
| 16| fzf --mouse | wheel + click                       | list scrolls, row selects                        |   |
| 17| tmux (inside plyterm, mouse on) | click a pane        | tmux pane focus changes                          |   |
| 18| non-focused pane in mouse mode | click        | pane focuses AND the app gets the click          |   |

## Screen

| # | Where    | Do                                        | Expect                                          | ✓ |
|---|----------|-------------------------------------------|-------------------------------------------------|---|
| 19| nvim     | `:set spell` on a misspelt word           | curly underline, red                            |   |
| 20| nvim     | LSP diagnostic                            | curly underline in the diagnostic colour        |   |
| 21| any      | `printf '\e[9mstrike\e[0m \e[8mhidden\e[0m\n'` | strikethrough visible; "hidden" invisible |   |
| 22| any      | `printf '\e[21mdouble\e[0m \e[4:4mdotted\e[0m\n'` | double and dotted underlines            |   |
| 23| any      | `echo 漢字abc` at column width-1          | wide char wraps to the next line whole          |   |
| 24| any      | `echo '❤️ 👨‍👩‍👧 ok'`                        | heart is 2 cells; family is one glyph           |   |
| 25| nvim     | `:term` then `yes \| head -c 5M`          | no tearing (DEC 2026)                           |   |
| 26| nvim     | switch away from and back to the window   | `FocusGained` / `FocusLost` autocmds fire       |   |
| 27| lazygit  | edit a file elsewhere, refocus            | status refreshes (focus event)                  |   |

## Sessions

| # | Do                                              | Expect                                         | ✓ |
|---|-------------------------------------------------|------------------------------------------------|---|
| 28| `cd ~/source/rust/term`, ⌘d                     | new pane's prompt is in the same directory     |   |
| 29| kill plyd, relaunch plyterm                        | every pane respawns in its previous directory  |   |
| 30| `echo $PATH` in a fresh pane                     | Homebrew path present (login shell)            |   |
| 31| install a new build, relaunch with old plyd up | window opens; log says plyd was restarted     |   |
| 32| `printf '\e[?2004$p'` then `\e[?2026$p`         | replies `2` (supported, reset) for both        |   |
