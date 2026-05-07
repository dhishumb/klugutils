# Inline terminal

A real shell pty embedded in the chat slot — handy when you want to
poke at the file system or run a quick command without leaving kludge.

## Toggle

| Key       | When                          | Action                                               |
| --------- | ----------------------------- | ---------------------------------------------------- |
| `` ` ``   | tab focused, no widget editing | Open the inline terminal · focus it                  |
| `` ` ``   | terminal open and unfocused    | Close the terminal                                   |
| `` ` ``   | terminal focused              | Forwarded to the inner shell (literal backtick char) |
| `Esc`     | terminal focused              | Leave the terminal (it stays open) → return to tab  |

When the terminal is open, the chat pane is hidden — they share the same
slot. Close the terminal to bring chat back.

## What it runs

`$SHELL` in the current working directory, with `TERM=xterm-256color`.
Default size is 80×14 but it auto-resizes when the host terminal area
changes.

When the inner shell exits (e.g. you `exit`), the pane closes
automatically.

## Key handling

While the terminal is focused, every keystroke is translated to xterm
sequences and written to the pty:

| Key                       | Bytes sent                                             |
| ------------------------- | ------------------------------------------------------ |
| Printable chars           | the char (utf-8)                                       |
| `Enter`                   | `\r`                                                   |
| `Tab` / `Shift-Tab`       | `\t` / `ESC[Z`                                         |
| `Backspace`               | `0x7f`                                                 |
| `↑/↓/→/←`                 | `ESC[A` / `B` / `C` / `D`                              |
| `Home/End/PgUp/PgDn`      | `ESC[H` / `F` / `5~` / `6~`                            |
| `F1`–`F12`                | xterm function-key sequences                           |
| `Ctrl-<letter>`           | `<letter & 0x1f>`                                      |
| `Alt-<key>`               | ESC prefix + key                                       |

So `Ctrl-C` in the inner shell interrupts the inner shell as expected;
`Ctrl-D` sends EOF; etc.

## Implementation notes

- Backed by `portable-pty` for the pty pair, `vt100::Parser` for screen
  state, and `tui-term::PseudoTerminal` for rendering.
- The reader runs on a dedicated OS thread; bytes flow through an mpsc
  channel to the main loop and are processed each tick.
- On drop kludge sends `kill()` to the child, so quitting the app
  cleans up the shell.
- zellij users: kludge runs inside zellij just fine, but the inline
  terminal is a real pty so deep nesting (zellij → kludge → inline
  shell → another zellij) is asking for trouble.

## When to use vs `!` (suspend) vs `!sh`

| Need                                        | Best tool                       |
| -------------------------------------------- | ------------------------------- |
| Long-running interactive shell               | inline terminal (`` ` ``)       |
| One-off interactive editing in the host shell | `!` to suspend kludge          |
| One-shot output you want to feed the chat agent | `!sh <cmd>` from chat        |
