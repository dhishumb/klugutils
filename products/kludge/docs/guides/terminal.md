# Inline terminal

A real shell inside kludge, in the slot the chat uses: handy for a quick
command without leaving the tab you are in. The keys are in
[keys.md](keys.md#terminal-when-focused).

## Toggle / resize

You want a command prompt without leaving kludge. Press `<leader> s`
(or `` ` `` where the tab is not typing). The terminal opens at the
bottom and has every key, started on first use. Type your commands. Press
`Esc` to hide it and give the keys back to the tab. The shell keeps
running: its history, directory and scrollback are all there when you
open it again. The terminal fills the slot and resizes with the window.

## Come back to a hidden shell

You hid the terminal and want it again. Press `<leader> s` or `` ` ``
from the tab. The shell is exactly as you left it, output that arrived
meanwhile included. The shell only goes away when you `exit` it (the pane
closes) or quit kludge.

## What goes to the shell

While the terminal has the keys, everything except `Esc` is the shell's,
including `` ` ``, `Space`, `i` and the shell's own `Ctrl` keys. So
`Ctrl-C` interrupts the running program and `Ctrl-D` sends end of file.
kludge's leader chords, tab keys, `F1` and `F4` do not work until you
press `Esc`. `Alt` plus a key reaches it as `Esc` then the key. `Esc` itself cannot
be sent to the shell (no vi mode at the prompt). Pasted text goes to the
shell.

## Switch to chat and back

The terminal and the chat share the bottom slot. Press `Esc` to hide the
terminal, then `\` or `<leader> c` for the chat, or `<leader> i` to focus
its input from any tab. Showing the terminal over a maximized chat
drops the chat to normal size.

## Where it runs

The shell is your `$SHELL`, started in the directory the session started
in, with `TERM=xterm-256color` and the active profile's `[env]` part
applied. Each session has
its own terminal, and it survives detaching.

## Terminal, `!` or `!sh`

| Need | Use |
| --- | --- |
| A long-running interactive shell beside the tab | the inline terminal, `<leader> s` |
| A full-screen program, or the whole host terminal | `!` suspends kludge to `$SHELL`; exit the shell to return |
| One command whose output the chat agent should read | `!sh <cmd>` in the chat |

## What the shell receives

Each key press is turned into the xterm sequence a real terminal would
send.

| Pressed | Sent to the shell |
| --- | --- |
| A printable character | the character (UTF-8) |
| `Enter` | `\r` |
| `Tab` / `Shift-Tab` | `\t` / `ESC[Z` |
| `Backspace` | `0x7f` |
| Arrow keys | `ESC[A` `B` `C` `D` (up, down, right, left) |
| `Home` `End` `PgUp` `PgDn` | `ESC[H` `ESC[F` `ESC[5~` `ESC[6~` |
| `Delete` / `Insert` | `ESC[3~` / `ESC[2~` |
| `F1` to `F12` | the xterm function-key sequences |
| `Ctrl` plus a letter | the control character |
| `Alt` plus a key | `ESC` then the key |
