# kludge-core — app shell, chat, runtime, sysmon, term

Binary crate. Wires up the terminal, constructs the app, runs the
event loop. Hosts the chat pane (sibling of the tabs, not a tab
itself), the tokio runtime, the system / process monitor, and the
inline pty terminal.

Keep `main.rs` thin — wire-up only. All real logic lives in
modules.

## Async runtime

Sits on a dedicated thread (`runtime.rs`). The TUI event loop
stays sync; LSP / DAP / Lance / ollama / pty / coder work runs
there. Communicate with sync code via `std::sync::mpsc` and
`tokio::sync::mpsc`.

The event loop polls with a timeout
(`event::poll(Duration::from_millis(100))`) so async results
(e.g. LSP diagnostics or DAP stopped events arriving on a worker
thread) get drained and rendered without requiring a keystroke.
~10 fps idle redraw.

## Chat — `@`-picker for ad-hoc context

While the chat input is empty, `@` opens a one-shot picker for
queueing context onto the next turn. The next keystroke is the
action:

| Chord  | Action                                            |
| ------ | ------------------------------------------------- |
| `@p`   | Attach a system / process snapshot (top 10 by CPU + load avg) |
| `@x`   | Clear all queued attachments                      |
| `@@`   | Toggle **sticky mode** — queued attachments survive across turns until `@x`/`!detach` |
| `@?`   | Show picker help in the transcript                |
| `Esc`  | Cancel picker                                     |

The status line above the input shows the queue count and a 📌
marker when sticky mode is on. Auto-attach of the active tab's
`chat_context` is unaffected (still controlled by
`[chat] attach_active_tab`).

## System / process popup (`~`)

A modal overlay available from any tab. CPU% and used-memory%
sparklines across the last 60 samples (1 s tick), the load
averages, total/used memory, and a search-filterable list of
processes sorted by CPU. Designed as a quick-glance tool, not a
full process explorer — no per-thread view, no environment, no
tree.

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `j` / `↓`      | Select next process                     |
| `k` / `↑`      | Select previous                         |
| `/`            | Enter filter mode; type to narrow by name/pid/cmd |
| `Esc` / `Enter`| Exit filter mode (filter persists)      |
| `K`            | Send SIGTERM to the selected process (`y/N` confirm) |
| `g`            | Swap which sparkline gets the highlight color |
| `~` / `Esc`    | Close popup                             |

The sampler runs on the existing tokio runtime via
`SysMonitor::spawn` — it refreshes once per second regardless of
whether the popup is open, so opening the popup is instant. Kill
uses `sysinfo`'s `Signal::Term`.
