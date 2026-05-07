# Keybinding cheatsheet

One page with every binding kludge currently has. The in-app `?` overlay
shows the same data, scoped to the current focused widget.

> kludge runs inside zellij, so there are intentionally no `Ctrl-`
> shortcuts at the kludge level — they would collide with zellij's
> keymap.

## Global (any tab, no widget capturing input)

| Key            | Action                                              |
| -------------- | --------------------------------------------------- |
| `?`            | Toggle help overlay                                 |
| `q`            | Quit                                                |
| `Tab` / `S-Tab`| Cycle tabs                                          |
| `1`–`9`        | Jump to tab N                                       |
| `i`            | Focus chat input                                    |
| `Esc`          | Leave chat / terminal focus                         |
| `\`            | Cycle chat pane: collapsed → normal → maximized     |
| `` ` ``        | Cycle inline pty terminal: hidden → normal → maximized (state preserved) |
| `!`            | Suspend kludge to `$SHELL`                          |

## Files tab — browse

| Key                | Action                                          |
| ------------------ | ----------------------------------------------- |
| `j` / `↓`          | Cursor down                                     |
| `k` / `↑`          | Cursor up                                       |
| `h` / `←`          | Up to parent directory                          |
| `l` / `→` / `⏎`    | Enter directory · open file in internal editor  |
| `g` / `Home`       | Top of listing                                  |
| `G` / `End`        | Bottom of listing                               |
| `.`                | Toggle hidden files                             |
| `R`                | Refresh listing                                 |
| `e`                | Open cursor file in `$EDITOR`                   |
| `o`                | Open in OS default app                          |
| `Y`                | Copy cursor path to system clipboard            |
| `f`                | Fuzzy file find via `fzf`                       |
| `/`                | Fuzzy text grep via `fzf`                       |

## Files tab — multi-select & file ops

| Key       | Action                                              |
| --------- | --------------------------------------------------- |
| `Space`   | Toggle mark on entry · advances cursor              |
| `u`       | Clear all marks                                     |
| `y`       | Yank (copy) marked entries, or cursor entry        |
| `x`       | Cut marked entries, or cursor entry                 |
| `p`       | Paste clipboard into cwd                            |
| `a`       | Add new file (or dir if name ends with `/`)         |
| `r`       | Rename cursor entry                                 |
| `dd`      | Delete cursor entry (with `y/n` confirm)            |

## Files tab — internal editor

Activates when you open a text file with `l`/`→`/`Enter`. Captures input
so global shortcuts (`q`, `i`, `Tab`, `1`–`9`) get forwarded.

| Key                          | Action                                  |
| ---------------------------- | --------------------------------------- |
| vim motions                  | `h j k l w b 0 $ gg G` etc.             |
| `i` / `a` / `o`              | Insert mode                             |
| `Esc`                        | Insert/visual → normal mode             |
| `:w`                         | Write file                              |
| `:q` / `:q!`                 | Quit (refuses if dirty / force)         |
| `:wq` / `:x` / `ZZ`          | Write + quit                            |
| `ZQ`                         | Quit, discard changes                   |
| `:open`                      | Save (if dirty), hand off to `$EDITOR`  |

## HTTP tab — focus & global

| Key | Action                                                      |
| --- | ----------------------------------------------------------- |
| `]` | Cycle focused pane forward (sidebar → URL → req → resp)     |
| `[` | Cycle focused pane backward                                 |
| `s` | Send request                                                |
| `S` | Save current request to its collection                      |
| `A` | New collection (prompt)                                     |
| `v` | New env (prompt)                                            |
| `E` | Cycle active env                                            |

## HTTP tab — sidebar

| Key             | Action                                                |
| --------------- | ----------------------------------------------------- |
| `j` / `k` / `g` / `G` | Up · down · top · bottom (over flattened tree)  |
| `Enter` / `l` / `o` | Collection: expand · Request: load               |
| `a`             | New request in cursor's collection                    |
| `r`             | Rename                                                |
| `dd`            | Delete (with confirm)                                 |

## HTTP tab — URL bar

| Key             | Action                                                |
| --------------- | ----------------------------------------------------- |
| `h` / `←`       | Focus method                                          |
| `l` / `→`       | Focus URL field                                       |
| `Space` / `m`   | Cycle method forward                                  |
| `M`             | Cycle method back                                     |
| `e` / `Enter`   | Edit URL                                              |

## HTTP tab — request pane

| Key | Action                                                              |
| --- | ------------------------------------------------------------------- |
| `H` / `L` | Cycle request sub-tab (Params / Headers / Body / Auth / Vars / Scripts) |

### KV sub-tabs (Params, Headers, Vars)

| Key             | Action                                                 |
| --------------- | ------------------------------------------------------ |
| `j` / `k` / `g` / `G` | Move row cursor                                  |
| `Space`         | Toggle the cursor row's enabled flag                   |
| `a`             | Add a new row (drops into editing the key)             |
| `dd`            | Delete the cursor row                                  |
| `e` / `Enter`   | Edit the cursor row (key field first)                  |
| `Tab`           | (while editing) swap key ↔ value                       |
| `Esc` / `Enter` | (while editing) commit and stop                        |

### Body sub-tab

| Key             | Action                                                 |
| --------------- | ------------------------------------------------------ |
| `e` / `Enter`   | Start editing                                          |
| (editing) `Enter` | Insert newline                                       |
| (editing) `Esc`   | Stop editing                                         |

### Scripts sub-tab

| Key            | Action                                              |
| -------------- | --------------------------------------------------- |
| `j` / `k`      | Switch focus between pre and post                   |
| `e` / `Enter`  | Edit the focused script                             |
| `t`            | Toggle language for the focused script (js / python) |

## HTTP tab — response pane

| Key                        | Action                                  |
| -------------------------- | --------------------------------------- |
| `h` / `l` / `H` / `L`      | Cycle sub-tab (Body / Headers / Cookies / Logs) |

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
| `!reload`                 | Re-read `~/.kludge/config.toml`                       |
| `!reset` / `!reset all`   | Tear down current / every cached session              |
| `!apply [--yolo]`         | Execute most recent plan                              |
| `!cancel`                 | Send `session/cancel` to every live session           |
| `!save <name>`            | Save transcript to sled                               |
| `!load <name>`            | Append a saved transcript                             |
| `!transcripts`            | List saved transcripts                                |
| `!clear`                  | Clear the transcript view                             |
| `!index [path] [--reset]` | Walk + embed the repo for !search / Coder layer       |
| `!search <query>`         | Cosine top-k snippets                                 |
| `!rules` / `!rules reload`| List / reload merged rules                            |
| `!lint <path>`            | Run native lints over one file in the worktree        |
| `!agent [--dry] <utt>`    | Full coder loop: decompose → confirm → per-step coder + !apply + test (with retry) + reviewer. `--dry` is snapshot only. |
| `!skip <n> [n...]`        | While a plan awaits confirm, mark steps as skipped. |
| `!unskip <n> [n... \| all]`| Reverse `!skip`. `all` clears every skip.          |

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
