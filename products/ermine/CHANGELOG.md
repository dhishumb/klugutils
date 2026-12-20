# Changelog

All notable changes to Ermine are documented here. Format adapted from
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); Ermine follows
[semantic versioning](https://semver.org/spec/v2.0.0.html). Every change ships as a version
bump: patch for fixes, minor for new commands, bindings, settings or SSO mechanisms, major for
config or protocol breaks. From 1.0.0 on, breaking changes land only in major releases, and
their `Upgrading` part here names each one.

## [Unreleased]

## [3.17.0] — 2026-12-19

### Added

- **The downloads bar can be put away: `xd`, Escape, or its ✕.** The bar under the tabs took a row of the page for every download for as long as it ran, and there was no way to put it away: a large download kept it up for minutes, and only finished rows left by themselves (4 s after a success, 12 after a failure; measured again for this release with no input, unfocused and on another tab, and they do). Now `xd` (`:download-bar-toggle`, with the `x` keys of the window's other bars), Escape in normal mode or the ✕ at the right end of the bar's first row hides it at once and the page gets the room back. The downloads go on in the background, and the statusbar shows how many run and how far they are together (`↓1 34%`), so a hidden download is never out of sight (under `pane-fullscreen` the statusbar stays up for it). The bar comes back by itself for what needs you: a new download (with its own row only) or a failure (its red row, for its 12 s); a hidden download that finishes says `Downloaded NAME` in the statusbar. `xd` on a hidden bar shows the running rows again, and says so when nothing runs. How long a finished row stays is now a setting, `downloads.bar.keep_finished` (milliseconds, `4000`; a failed or canceled row three times as long; `0` leaves at once). `tests/downloads_bar.py` drives a test Ermine against a local server and reads when the bar's room changed from the log, without asking Ermine anything meanwhile.

### Upgrading

- Normal mode's default `<Escape>` is now `clear-keychain ;; search ;; fullscreen --leave ;; download-bar-toggle --hide`: it does what it did, then hides the downloads bar. A binding of your own for `<Escape>` stays as it is; add `;; download-bar-toggle --hide` to it to get this. `xd` is a new default binding.

## [3.16.0] — 2026-12-19

### Changed

- **Nothing Ermine keeps in memory for convenience grows for as long as it runs.** Tabs stay open for days, and several lists only ever grew: closed tabs for `:undo` and the command history (`-1` meant no limit), finished downloads, scroll marks, macros, the "Continue once" waivers of the safety warnings, the last `:spawn --output`, every history URL ever visited, a client's unread RPC output, a long-running script's captured output. Each now has a fixed bound, and what Ermine keeps for convenience also follows the one-day rule: what was not used for a day is let go. What you typed or set yourself (command lines, scroll marks, macros) is never let go for age, only held to its bound. One sweep looks after all of them; it runs at most once an hour and only while something it looks after is held, does no Chromium work, and costs nothing while the browser sits idle. What it lets go of, and what stays:
  - `:undo` keeps closed tabs for a day after they were closed (`tabs.undo_stack_size`, `-1` now up to 1000 per window). The command history keeps its lines however old (`completion.cmd_history_max_items`, `-1` now up to 5000; past it the oldest go).
  - Finished downloads leave the list a day after they finished, and the list keeps at most 200 finished ones; the files stay where they are. A download location chosen for a download that never started is forgotten.
  - Scroll marks (at most 1000; past it the least recently used go) and macros (at most 100) stay however old. A "Continue once" waiver lasts a day (the warning comes again), at most 256 at once; the `ermine://spawn-output` page empties a day after it was last shown.
  - The history in memory holds at most the 20,000 most recently visited pages; once a day those last visited over a day ago go from memory, except the 2,000 most recent and pages visited 5 times or more. They stay in the history database: `:open` still completes them (asked from the database on the history thread and added below the others as they come), retention still knows their sites, and the look-alike warning still counts their visits. `ermine://history` lists what is in memory and says when older pages are on disk only.
  - The visit counts behind the look-alike warning are bounded at 50,000 sites; a site visited fewer than 5 times and not for a day is counted afresh from its next visit. A site you really visit (5 times or more) is never dropped, so the warning for pages imitating it does not weaken. A side effect: a page on a rarely visited site you have not opened for a day can again be checked as a look-alike of a site you visit often.
  - An RPC client that stops reading its socket is disconnected once 64 MiB of output waits for it (or a request line passes 16 MiB) instead of growing Ermine's memory; Pluck connects per call and `ermine-extras` is restarted on demand, so both come back by themselves. A `:spawn --output` or userscript keeps the last 4 MiB of its output, with a line saying the start was cut.
  - A tab whose close Chromium never confirms is dropped from the closing list after ten minutes, so its window can go; a page's "not responding" question is dropped when the page closes. The record of when each window appeared (for the fullscreen-cover check on Linux) goes after a day and holds at most 64. Keys whose release never came (the window lost the focus between press and release) are remembered at most 256 at once.

### Fixed

- **`:config-edit` opens your editor on Linux when `$EDITOR` is a terminal editor.** With `EDITOR=kl` (or `vim`, `nvim`, `hx`) and no gvim, nothing opened and nothing was said: Ermine knew a terminal to run a terminal editor in only on macOS (Ghostty), so it fell back to `xdg-open`, and when the default application for text files is itself a terminal one (`vim.desktop`), xdg-open starts it with no terminal and nothing appears. Now a terminal editor on Linux opens in a new tab of your running Ply session (the one whose window you were in last, else the one used last; Ermine never starts Ply for it), else in a new window of `st`, `xterm`, `alacritty` or `kitty`, the first one installed; the terminal Ermine was started from comes first (`$TERM_PROGRAM`, or Ply's `$PLY`). Each was run in a Debian 12 container with a script as the editor; foot, WezTerm and Ghostty on Linux could not be and are not used. Before falling back to `xdg-open`, Ermine checks that the file's default application opens a window of its own (not `Terminal=true`, unless `$TERMINAL` or `x-terminal-emulator` is there for xdg-open to use); when nothing works the statusbar says what was tried and how to set `editor.command`. An editor in a Ply tab reports its exit through a small file, so the final save is read when you close it and a failed exit is shown, as with any other editor; closing the tab while the editor runs is reported as a failed exit (status 129). `edit-text`, `edit-url` and `cmd-edit` take the same path. The Ply lookup (`ply ls --json`) and the xdg-open check run off the main thread, each stopped after 2 s, so a hung program cannot freeze the browser. `tests/smoke.sh` runs `:config-edit` in each terminal installed, `:edit-url` in one, and checks the statusbar message with no terminal; given a Ply build (`SMOKE_PLY_BIN`) it starts a Ply of its own and runs `:config-edit` in a tab of it, then closes that tab under the editor.

### Upgrading

- Three settings listed in `docs/INTERFACES.md` no longer mean "no limit" at `-1`: `tabs.undo_stack_size = -1` keeps up to 1000 closed tabs per window, `completion.cmd_history_max_items = -1` up to 5000 command lines, and `downloads.remove_finished = -1` keeps a finished download in the list for a day. A closed tab is also forgotten by `:undo` a day after it was closed, and the download list holds at most 200 finished downloads; command lines are kept however old. Nothing on disk changes: the history database, sessions, bookmarks and downloaded files stay. No action needed; there is no setting to turn the one-day rule off.
- An RPC client that does not read its replies and events is disconnected past 64 MiB waiting (a request line over 16 MiB likewise). A client that reads its socket is not affected.

## [3.15.2] — 2026-12-19

### Fixed

- **Paste works in the command line and in prompts on Linux.** `o` then Ctrl+V put nothing into `:open `, and neither did Shift+Insert, so a URL a terminal printed for you to open could not be pasted. On Linux the page keeps the keyboard, so the command line's keys come through it, and Ermine handed Ctrl+V on as a plain key, which the line ignores; nothing turned it into a paste (macOS was fine: there ⌘V reaches the line directly). Now, in the command line and every prompt, Ctrl+V and Ctrl+Shift+V paste the clipboard, Shift+Insert pastes the primary selection (the text you last selected, in a terminal say), Ctrl+C or Ctrl+Insert copy the selected part of the line and Ctrl+X or Shift+Delete cut it. A key a binding takes stays the binding's: `<Ctrl-C>` is still `completion-item-yank` in the command line, `<Shift-Delete>` `completion-item-del`, `<Ctrl-X>` `prompt-open-download` in a prompt. Line breaks in a paste go, as in Chrome's address bar: a pasted line never runs by itself (Return runs it), and a URL broken over two lines comes back whole. Spaces stay, since a prompt may be taking a password, and the log gets the paste's length, never its text. `tests/smoke.sh` pastes into `:open ` with each key through xdotool and xclip.
- **A page's request to this computer or the local network fails at once instead of waiting forever.** Chromium 156 asks before an https page's `fetch` may reach `localhost` or the local network (Local Network Access); Ermine had no answer for that question, and CEF's default leaves it unanswered, so the request stayed pending (measured: still pending after 20 s) and a page waiting on it never went on. Ermine now refuses it without a prompt, as it already did MIDI with sysex, so the page's own error handling runs. Navigations are not affected: following a link to `http://localhost:PORT`, or the redirect there that ends a command-line tool's sign-in (`claude /login`, `gh auth login --web`), was never asked about and still works; `tests/smoke.sh` now runs such a sign-in end to end (`tools/testserver/loopback.py`), with the URL handed over by a second `ermine URL` as `xdg-open` does.

## [3.15.1] — 2026-12-11

### Changed

- **`config.example.toml` lists every setting.** It held the same 32 settings as the starter `config.toml`, so the other 357 were only in `ermine://settings` and the docs. It is now the starter followed by every setting Ermine accepts, each a commented line at its default with a line about it, grouped by section, with the accepted-but-ignored ones under their own heading. The list is generated from the settings table each time the file is written, so a new setting cannot be left out. Ermine still rewrites the example only when it differs and never touches your `config.toml`.
- The starter config and the extras template give the real folder (`~/.klugutils/data/ermine`) in their headers.

### Upgrading

- `config.example.toml` is longer (about 820 lines) and uses multi-line lists and tables for long defaults. Nothing reads it; no action needed.

## [3.15.0] — 2026-12-11

### Changed

- **The key hint is one row in plain words, grouped, that you page through.** After a prefix key (`g`, `x`, `;`, `<Space>`, `⌘p`) Ermine showed a sheet of columns with each key's raw command line, cut at 40% of the window, so `xx` and `xt` both read `config-cycle ...`/`window-top-toggle` and you could not tell which hid what. Now one row above the statusbar names the prefix's group and each key in a few words: `x window/view:  b pane borders  o open bg tab  O edit URL bg tab  t tab bar  x title+tab bar   ? keys`. Further groups come first as `+name` (after `t`: `s +js for now`, `S +js`), and keys that do the same in four directions or eight tabs are folded (`h/j/k/l focus`, `1-8 go to tab`). Nothing is cut: when the keys do not fit the row ends in `... 1/3` and `Tab` turns the page (`Shift+Tab` where you bound `Tab` after that prefix; with neither free, `:keys` lists them). The row ends with the key that opens the full list from there: `? keys`, `F1 keys`, or `:keys` when both are bound. A free `?` opens `:keys` on the prefix's topic. Group names come from a table (`g go`, `x window/view`, `; hint`, `<Space> panes`, ...), and a prefix you add yourself is named after the topic most of its keys belong to.
- **`:keys` (`<Space>?`, `F1`) is grouped by topic and drills down.** The list is now in topics (tabs, panes, navigation, scroll, hints, open, bookmarks, search, yank, zoom, window/view, page, downloads, passwords, sessions, settings, modes, marks & macros, help, and one per mode: insert, caret, command line, prompt, passthrough), with a strip of the topics and their counts above it. It opens on the topic of the mode you asked from (caret mode on caret, the command line on command line; normal mode on the first topic); Left/Right or Tab and Shift+Tab switch topics, typing searches every topic and shows each hit's topic, Escape clears the search and a second Escape closes the list. Each row says the key's plain words before its description (`tab bar — config-cycle tabs.show ...`), so searching `tab bar` finds `xt`. Your bindings replace the default in its topic, a binding to a command with no topic is under `other`, and an unbound key is gone. `ermine://help` lists the keys under the same topics.
- **The cheat sheet says how to find a key instead of listing them.** Its hand-written key tables went out of date with every new binding; it now explains the key hint, `:keys` and `ermine keys`, and points at [KEYS.md](docs/reference/KEYS.md), which lists every default binding by topic (generated, with the same words) before the per-mode tables.

### Added

- **`ermine keys [--json|--tsv] [QUERY]`** prints every key in effect by topic, your bindings included, without starting the browser: it reads `config.toml` and `autoconfig.toml` and creates or writes nothing, so it runs beside a running Ermine, over SSH and with no display. `--json` is the help export the klugutils products share (`schema` 1; `keys`, `what`, `topic`, `section` per row), `--tsv` the same rows.

## [3.14.1] — 2026-12-11

### Fixed

- **`xx` takes the macOS title bar away, not only the tab bar.** On your Mac `xx` (`window-top-toggle`) did what `xt` does: the tab bar went and the title bar with the traffic lights stayed. 3.13.0 changed the title bar through winit's `set_decorations`, and that was proved only on Ermine's own flag. On a real window it went wrong three ways: winit changes nothing while it takes the window for fullscreen, and it still does after a `:fullscreen` (or a video's fullscreen) that never happened or that it missed the end of; leaving fullscreen puts the old style back while winit goes on reporting the new one, so Ermine never asked again; and when it did work it made the window borderless, which AppKit does by keeping the content rect, so the window lost the bar's 32 pt at the top (a strip of desktop where the bar was, put right only because Tatami tiles it again) and had no close or minimise button left for a window manager to press. Ermine now does it itself on macOS: the window stays a titled, standard window, the page goes under the title bar, the bar is made transparent with no title, and its view and buttons are hidden, so the bar is gone and takes no clicks; the frame does not move, so the page takes exactly the freed room. Each change is decided from the window's own state, not from a record of it, and checked again whenever the window is resized, so a bar AppKit puts back on leaving fullscreen goes again. Not while the window is in native fullscreen, where macOS owns the bar. `window.hide_decoration = true` works the same way for new windows and for open ones when it changes. Linux keeps winit's decorations. Measured on a real scratch window tiled by Tatami (2544x1424): before, after `:fullscreen` the page grew by 26 pt on `xx` (the tab bar) and the style mask kept its title bar; now it grows by 58 pt (bar and tab bar), the window's content view covers the whole frame, the frame stays 2544x1424, and the second `xx` puts the page back to the pixel. The hidden buttons still answer Accessibility (a press of the close button closed the window, of the minimise button minimised it), and the window is still an `AXStandardWindow`, which Tatami tiles. `tests/window_top.py` checks it on a real window. Which of the three your window ran into is not known: the reported symptom was reproduced through the first (a `:fullscreen` a background test window never enters), and the fix does not depend on which.

## [3.14.0] — 2026-12-10

### Fixed

- **A sign-in survives a killed or crashed Ermine.** Chromium writes cookie changes to its database 30 s after the first unwritten one, and Ermine never asked sooner, so a browser killed in the half minute after a sign-in (a stall ended by force, a crash, the machine going down) came back signed out, persistent cookies included: measured on 3.13.0, a SIGKILL 8 s after signing in left none of that sign-in's cookies on disk, 40 s after left all of them. The pump watch's 5 s timer now asks Chromium to write what it holds (`flush_store`; nothing pending is no work), so a kill loses at most the last few seconds. Days of uptime were never at risk: Chromium's own 30 s commit kept them, and still does.
- **Session cookies come back with your tabs, as in Chrome.** Cookies without an expiry were deleted at every quit and every start unless `auth.cookies.persist_session` named the site, so a session restored after a crash, a `:restart`, an upgrade or with `auto_save.session` came back with its pages signed out of every site that signs in with a session cookie. Ermine now does what Chrome does: session cookies are written to disk like the others, a start that restores the last run's tabs keeps them, and any other start deletes them; a quit keeps them when the next start will restore (`auto_save.session`, `:restart`, the upgrade's `_upgrade` session) and deletes them otherwise. `auth.cookies.persist_session` still keeps a site's session cookies across every start. Each start and quit logs one line about it (`cookies: session cookies at start restored=true decision=Keep`).
- **"Do I need to list Google somewhere to stay signed in?" is answered in the docs: no.** Google's sign-in (`SID`, `__Secure-1PSID` and the rest on `.google.com`, valid for over a year) is persistent cookies, which Ermine has always kept across restarts and closed tabs; `content.retention.forget_after`, the one setting that forgets sites, is off by default, and its keep list does nothing without it. The settings' descriptions, `config.example.toml`, the guide, SSO.md and a new TROUBLESHOOTING.md section ("I have to sign in again") now say so, with the Google keep list (`google.com`, `youtube.com`) for those who turn forgetting on, and what does sign you out: a Keychain item Chromium cannot read (it drops every cookie it cannot decrypt), private tabs, a sign-in inside another site's frame, the site's own policy.

### Upgrading

- Session cookies (no expiry) of sites `auth.cookies.persist_session` does not list now stay on disk across a quit when the next start restores your tabs (`auto_save.session`, `:restart`, an upgrade), and come back after a crash, as in Chrome; before, they were deleted at every quit and start.
- `:save cookies` writes the cookies to disk now; it no longer deletes session cookies.

## [3.13.0] — 2026-12-09

### Fixed

- **Chromium can no longer be left unpumped, and a browser that stands still says so.** After two days and twenty hours of idle tabs your Ermine stopped loading and drawing pages while its tab bar, its commands and RPC `tab.list` still answered; `ermine-cli eval` never returned, every process sat at 0% CPU, and no log had a line about it. Chromium runs in Ermine's main thread only when Ermine calls CEF's pump, and Ermine called it only when CEF asked (`on_schedule_message_pump_work`) plus a 30 Hz heartbeat for a second after each request; it also shortened every delay CEF gave to 33 ms and then dropped it with the heartbeat. One lost or deduplicated request was enough to stop Chromium for good, and nothing would have noticed. Whether that is what happened to yours is not known; what changed is that it can no longer stall the browser, and that a stall of any cause is found, logged and shown:
  - a delay CEF asks for is kept as asked, and Ermine pumps then even after the heartbeat stopped;
  - a **pump watch** on Ermine's own timer pumps when nothing pumped for a second while Ermine has work waiting on the engine (and every 30 s in any case; measured below), and **probes** the engine (a task through Chromium's IO thread back to its UI thread) when work Ermine sent (a DevTools call, a navigation) waits 2 s without progress, when one of its own pumps turned out to have work, every minute anyway, and at once when the Mac wakes from sleep, its screens wake or the session is unlocked. A probe that only ran in the watch's own pump means CEF had work and never asked: the pump was stranded, and the heartbeat is restarted (and kept up 10 s while work waits) so pages load at their usual speed. A probe that does not run within 3 s means Chromium's own threads are stuck: the statusbar says "The page engine has not answered for 3.0 s; trying to wake it", and after 20 s "The page engine is not responding. :restart reopens Ermine with your tabs";
  - every finding is one `ERROR` line in the log (kept a day, where other lines are kept an hour), starting `pump watch:`, with what waited and for how long, the last pump, the pump and request counters and the probes, and one more when the engine answers again. A thread of its own logs a main thread that has not come back to its event loop for 15 s (`main thread:`), inside Chromium's pump or out of it, on macOS and Linux (the startup watchdog is Linux-only and covers only the start);
  - a DevTools call nobody answers fails after 30 s (at most 500 wait), so `pending_js` stays bounded; RPC `js.eval` and `page.*` answer `-32603` with `data: {timeout: true}` after `timeout_ms` (new, default 15000) with a message that says whether the engine is not responding, and `ermine-cli eval`, `text`, `html` and `selection` give up after 20 s (`--timeout SECS`, new; the other subcommands after 60 s, `ask`, `events` and `call` never). A discard probe that gets no answer leaves the tab alone and asks again later;
  - `:restart` works during such a stall: the new process waits for the old one to end, and once its event loop is over the old one gives Chromium's shutdown 20 s and then exits (`quit: Chromium's shutdown has not ended after 20 s; exiting`), so a stuck engine cannot keep the profile locked. A start that finds Chromium's profile lock held by a process that no longer exists takes it at once instead of waiting 8 s.

  Proved with a fault the debug build can inject (`tests/stall.py`): with every pump request CEF makes dropped from 2 s after the start (`ERMINE_TEST_DROP_CEF_WORK`), a page opened then loaded and `eval` answered `42`, and the log had `pump watch: Chromium had work waiting 2.0 s and asked for no pump; the watch pumped it (stranded pump 1 this run; ...)`; the same fault with the watch only looking (`ERMINE_TEST_NO_RESCUE`) left the page unloaded, `eval` failed after 19 s with "no answer from the page in 19000 ms (the page engine is not responding; :restart reopens Ermine with its tabs)", the log said "the page engine has not answered for 3.0 s" and "is still not answering after 20.0 s", and `:restart` brought a new process up with the tabs in 1.5 s. A 16-minute soak with 8 idle tabs loaded a fresh page and answered `eval` in every round (`tests/soak.py`). The days-long idle that preceded yours was not reproduced. Idle cost, 10 tabs, against 3.12.0 in the same run: 0.17 against 0.15% CPU in the browser process, 0.27 against 0.25% for all processes, 2.6 against 2.0 pumps a second (a first version that pumped every second whatever waited cost 0.70%: `docs/PERFORMANCE.md`).
- **A page that stops answering is named, and you choose.** CEF's "renderer unresponsive" went unhandled. The statusbar now asks "Tab N is not responding (title). End it and reload the page? (no: wait)": `y` ends that page's process and the crash reload brings it back, `n` or `<Escape>` waits (Chromium asks again if it stays stuck); the question goes away by itself when the page answers again. Both are `ERROR` lines in the log, and so is a page that fails to load (`load failed in tab 2: ERR_CONNECTION_REFUSED (-102) for http://host/path?…`, never the query), which was logged nowhere.
- **The tabs come back after Ermine ends without quitting.** Killed, crashed, or the machine went down: the next start opened the start page (or `_autosave` from the quit before) and the tabs were gone. Ermine now keeps them while it runs, in an internal session (`_crash`) that it compares with the tabs every 5 s and writes only when their addresses, names, pins or panes changed (titles do not count), from its own tab list (nothing of Chromium's, so a stalled engine does not stop it). A clean quit deletes it, so nothing changes after a quit; a start that finds it opens those tabs first (after a `:session-load` argument such as `:restart`'s, before `_autosave`) and says "Ermine did not quit cleanly last time; its N tabs are back". Verified with SIGKILL: both tabs and their names came back; after the next `:quit` the start after it opened the start page only.

### Added

- **Switch to a tab by its name.** `tab-select name:LABEL` picks the tab named LABEL (`tab-rename`): the exact name, else the one name equal to it in any case, then the one starting with it, then the one containing it; names that fit equally well get an error that lists them. A plain `tab-select work` tries the names that way before titles and addresses, and `tab-focus` takes a name where it takes no index. **`gn`** (new) opens `:tab-select name:` with the named tabs listed first (`name:work`, then the tab number and its page title) and the others under them. `ermine-cli focus name:LABEL` and RPC `tab.focus` with `name` (active window first, then the others) do the same; an unknown name is `-32003`, an ambiguous one `-32602`. Pluck focuses rows by tab id and needs no change.
- **`window-top-toggle` (`xx`): the title bar and the tab bar out of the way together.** For a tiling window manager, which tiles the window as before (it stays a normal, resizable window; it does not go fullscreen). For this run only: the tab bar is hidden with a `:set -t tabs.show never`, and toggling back puts `tabs.show` back as it was, a `:set -t` value included. And **`window.hide_decoration` applies to open windows** when it changes; it applied to new windows only.

### Upgrading

- New default keys `gn` (switch by tab name) and `xx` (`window-top-toggle`); a binding of your own on either wins.
- `tab-select` and `tab-focus` now try tab names before titles and addresses: a plain `tab-select mail` goes to the tab you named `mail`, or the one named `Mailbox`, before a tab whose title contains "mail".
- `ermine-cli eval`, `text`, `html` and `selection` fail after 20 s (exit 1 with the browser's timeout error) where they waited for ever, and the other subcommands but `ask`, `events` and `call` fail after 60 s (exit 2); `--timeout 0` waits for ever. RPC `js.eval` and `page.*` fail after 15 s unless the request gives `timeout_ms`.
- `window.hide_decoration` is no longer listed as applying to new windows only.
- After an exit that was not a quit, the next start restores the tabs (see above), even with `auto_save.session = false`.

## [3.12.0] — 2026-12-06

### Fixed

- **Finished downloads leave the bar by themselves.** Every download left a row at the top of the window, green when done and red when canceled or failed, and the rows piled up above the page until `download-clear` (qutebrowser's `downloads.remove_finished` default of -1 keeps finished downloads in the list, and the bar showed the whole list). A done row now leaves the bar after 4 seconds, a canceled or failed one after 12, each on its own time from when it finished; `download-open` (and `prompt-open-download`'s automatic open) takes a done row out at once. Only the row goes: the download stays in the list, so `download-retry`, `download-open` and the other `download-*` commands still find it by its number (the bar keeps those numbers, so it may skip some), and `downloads.remove_finished` still decides when entries leave the list. When the last row goes the bar takes no space. Running downloads always show. A prompt dismissed at "Save file to:" now also counts as finished for `downloads.remove_finished`, which never removed it before.

### Changed

- **`:keys` (`<Space>?`, `F1`) is laid out as every klugutils product's help.** It listed the bindings as one flat "Bindings" list, mode by mode in key order, so the command line (`:`), `o` and `/` were somewhere among 300 keys and the pane and tab keys Ermine shares with Ply and Tatami had no wording in common with theirs. The list now comes in three parts, each a category of the menu: **Type** (one row each for `:` and its chords, `o`/`O`, `/` and `?` find, and the list's own filter), **Shared keys (leader: Space)** (this help, focus a pane left/down/up/right, resize, go to tab 1-9, next/previous tab, fullscreen, close, quit, worded as in the other products, one row per action or two when its keys are many), then **Ermine keys** by mode, with the keys bound in several modes (the ⌘ pane chords in normal, insert and passthrough) as a group of their own. Descriptions are short: the command line and what its flag does (`open -t: open in a new tab`), else its command's first sentence, where the old list gave the whole description and then the flag's. Every word typed after `:keys` must occur in a row (section, mode, keys or description; any case); a key as bound (`<Meta`) still finds itself. Each key is still its own row, and Enter still runs it; the third column now shows it as the help writes it (`cmd+shift+p`, `Space h`, arrows as `←/↓/↑/→`; `super` for Meta off macOS). The list is built from the bindings in effect each time it opens (`ermine_core::help`, on the shared `klug-help` crate), and `ermine://help` shows the same list as text under "Every key in effect".

## [3.11.2] — 2026-12-06

### Fixed

- **A day's match list says it has more.** "nfl games today" answered the six 1 PM games as if they were Sunday's games: Google's box shows the first ones and a scripted "See more", and the other games are not in the page. A table followed, before the next heading or table, by a "See more"/"Show all" link or button with no address is now marked `"more": true`, as the short standings copy is; nothing is clicked and nothing hidden is read ("it is not supposed to replace the browser", the user). Live through a scratch hidden instance: "nfl games today" (6 games) and "nba games today" (6 of the day's games) came back marked, with the results and with the summary; the weather forecast and a knowledge panel's opening hours, which have no such control, are not.
- **The AI Overview's own parts are never answer blocks.** On "nba games today" the summary carried the AI Mode reply's table of the games ("AI Mode reply for nba games today") and, on another run, its "Thinking a little longer" progress line as answers, because the overview's block, found from its heading, did not reach them. Parts marked `data-subtree` `aimc`, `mfc` or `mul`, `data-aim`, or `data-attrid` `SrpGenSumSummary` are now left out wherever they are. Checked on the two saved real pages, not in a second live search.

## [3.11.1] — 2026-12-06

### Fixed

- **One game's card reads as the game, not as one-word lines.** Through your own Ermine, "nfl games tomorrow" came back as text: `Week 13 of 18 / NFL · tomorrow, 8:15 PM / Cowboys / (5 - 7) / at / Seahawks / (6 - 5) / All times are in Eastern Time`. Later in the day Google shows the next game as a single card outside a table, which 3.11.0 read only through its fallback for short boxes. A card of two teams (the outermost elements with `data-df-team-mid`) is now facts: `Game: Cowboys (5 - 7) at Seahawks (6 - 5)`, `When: tomorrow, 8:15 PM`, titled `NFL`; several such cards are a table (When, Game). The time zone line is not part of it. Verified live through a scratch hidden instance at your window's size.
- **A short copy of a table no longer reads as the whole table.** "premier league table" answered a five-row standings table with the results: the box holds that short copy and, `inert` until "More standings" is pressed, the full table, which the page loads after the results are already answered. A table the page can show more of (a button with `aria-controls` holding it, outside an `inert` block) is now marked `"more": true`, and a table whose rows another table holds too is dropped whichever comes first, so once the full one is there (in `search.summary`'s answer, 20 rows) the short one goes. Live: the results came with 5 rows and `more`, the summary with 20 and no `more`.

### Added

- **`ERMINE_TEST_SERP_SIZE=WxH` (debug builds only)**: the hidden results page's size, to see the page a user's window size gets (yours is about 1900 wide; the scratch hidden instance's was 800). It made no difference to the weather box.

### Known

- **The weather in your own profile is not read.** Your signed-in Google shows "weather in seattle" a different weather card ("Now · Seattle, WA / 41° / Mostly cloudy / Feels like 39° / Google Weather"), which the AI Overview reader takes as the overview's text; a never-signed-in profile, at 800 or 1904 wide, gets the long-standing box this version reads. Its markup has not been seen, so there is no reader for it yet.

## [3.11.0] — 2026-12-06

### Added

- **`search.results` and `search.summary` read the answer Google gives above the results.** Asked "nfl games tomorrow", Pluck showed the ten links and the AI Overview, while Google's page answered with a table of the games: "i dont expect it to have full graphical views. just information is the point right" (the user). Both now answer `answers`: at most 4 blocks in page order, each `{kind, title, source?}` and a `table` (`rows`, `columns?`), a `list` (`items`), `facts` (`[label, value]` pairs) or `text`. Written against real pages a never-signed-in scratch profile was shown (6 December 2026, saved with the new debug-only `ERMINE_TEST_SERP_DUMP`), by structure, roles, table semantics, `aria-*`, `data-attrid` and the weather box's long-kept `wob_*` ids, never Google's class names: a sports schedule's match cards (a row per card: day, time, teams), a league's standings (`Rank Club MP W D L GF GA GD Pts Last 5`, the short labels the page shows, a rank without the name of its zone) and the side panel's selected stat tab (not the hidden ones), the weather (temperature in both units, conditions, precipitation, humidity, wind, as of; the days ahead as a table), a currency conversion and a clock (text), and a knowledge panel's description (with its Wikipedia link), its `Label: value` rows and its opening hours. What is out of sight is left out (hidden tab panels, `aria-hidden`, `display: none`), and so are buttons, dialogs, form fields and a box's own words ("Feedback", "Disclaimer", "Loading", "Something went wrong"). A block counts once the page is parsed past it, so the results are answered no later than before; `search.summary` answers the blocks again as the page's last reading found them, which may hold more (measured: "premier league table" answered a five-row copy of the standings with the results at 488 ms and all 20 rows with the summary). A shape the reader does not know is left out, and an error in it never changes the results. `version`'s `features` names `search-answers`; an older client ignores the key. Live, through a hidden scratch instance: the match table, the weather (facts and an 8-day table), the conversion, the standings and goals tables and the clock came back for their searches, and "population of france" had no block (the page showed none); "eiffel tower" came back only as its hours (titled "Description"), and the knowledge panel's description, facts and the "Hours" title were added after that run, against the page it saved, without a second live search; a featured snippet, a dictionary box and a list answer were never seen (the scratch profile got the AI Overview instead), so none is read.
- **`ERMINE_TEST_SERP_DUMP=<dir>` (debug builds only)**: each reading of the hidden results page also saves its DOM as `<dir>/serp-<id>.html`, to make fixtures from real pages without opening a window.

## [3.10.0] — 2026-12-06

### Added

- **`ermine --hidden`: Ermine started for a script without showing itself.** With Ermine closed, Pluck's text search started it, and its window came up and took the focus before the results showed in Pluck: "when ermine is closed search launches ermine and then searches. cant it be done in a headless way? it takes away from the wow factor" (the user). Started `--hidden`, Ermine starts Chromium and its RPC socket and serves RPC (`search.results` and `search.summary` included, their page in the window it does not show) with no window shown and no Dock icon (macOS: an accessory app, never activated; X11: its window never mapped), no tab, no session restored or saved, no startup scripts. The first request for its UI shows it: a second `ermine` or `ermine URL`, `ermine-cli open` or `pane-open`, `window.raise`, `tab.focus`, `pane.focus`, `prompt.ask`, a `:command` (but `:quit`, which ends it), and on macOS Ermine opened again from the Dock, Finder or `open -a`, or a link or file from another app. It then becomes a regular app, its window shows and takes the focus, and it does what a start does: your `_autosave` session comes back (or the start page), the startup scripts and ermine-extras start, and what was asked for opens after the session in a new tab, as in a running Ermine; from then on it is an ordinary Ermine. Never shown, it quits by itself 5 minutes after its last RPC request or search, as `:quit` does, helpers included (`ERMINE_HIDDEN_IDLE_SECS` shortens it for tests). A second `ermine --hidden` while one runs exits 0 and leaves it alone. `version` says `"hidden": true` while it is hidden and lists `hidden-start` in `features`. An Ermine before this one takes `--hidden` for no URL and starts as `ermine` does, so a client may pass it and read `version` to see which it got. Measured on macOS with a scratch profile: no window listed, `UIElement` in `lsappinfo`, the socket answering 0.7 s after the start and a Google results page answered 0.75 s later, the idle quit 30 s after the last search with a 30 s setting, in 41 ms, and no Ermine process left 15 s later. Linux is untested; being shown has not been tried on either.
- **RPC requests that need a page wait for Chromium instead of failing.** `search.results`, `instance.open`, `tab.open`, `pane.open`, `command.run` and `window.raise` asked before Chromium is up (a client that started Ermine and asks as soon as the socket answers) were refused with `-32001` "the browser is still starting"; they now wait and are answered once it is ready.

### Fixed

- **No empty `_autosave` before the first tabs open.** The periodic session autosave (`auto_save.interval`) did not wait for the first tabs (a start held up longer than the interval, or a hidden one, which opens none), and a quit counted the hidden results page of `search.results` as a tab; either would have replaced the session waiting to be restored with an empty one. Both now wait for the first tabs.
- **`install.sh` and a hidden Ermine.** An upgrade asks a running Ermine to save its windows and starts the new one on them; a hidden Ermine has none, so it is asked to quit and is not started again (its `:session-save` would have been refused, and the upgrade with it).

## [3.9.1] — 2026-12-05

### Fixed

- **`search.results` reads Google's real results page.** Its first real use answered `unrecognised` after 6.3 s on an ordinary results page with an AI Overview, and Pluck fell back to opening the page. The extractor had been written against hand-made fixtures, and Google's page differs from them where it matters: every result's link is Google's own `/goto?url=<opaque token>` redirect (the real address is nowhere in the page), which the extractor took for one of Google's pages and dropped, so it found no result at all; and the overview's text sits in a conversation panel with its sources in a side panel and most of the text hidden from screen readers (`aria-hidden`) until "Show more", so what it did read of it began with "AI Mode Conversation" and lost every list. It now keeps a redirect link as the result's `url` (the link a click on the page follows) and takes the `site` from the address the result shows (`rust-lang.org`) or its site name (`Reddit · r/rust`). The overview is read from its heading on, leaving out what Google's own Copy leaves out (`data-ignore-copy`), buttons, dialogs, feedback, the source chips and the disclaimer with what follows it, and including the collapsed part; its sources are the side panel's cards, titled as there. Results are counted while the page still parses once the parser is past them, the page is read every 100 ms until they are in (250 ms before), and a finished page with no result the extractor knows is answered `unrecognised` 1.5 s after it finished, not 3 s. The tests now run on a sanitised copy of the real page (`tools/testpages/serp/google-2026-12.html`: structure kept, account, scripts, tokens and prose taken out); the hand-written fixtures that described invented markup are gone.

## [3.9.0] — 2026-12-05

### Added

- **RPC `search.results` and `search.summary`: a search results page read as text, never shown.** Pluck's Browser search opened Google's page in a tab; the user wanted the top results as text with Google's AI summary, and Ermine is the browser that can load the page for it. `search.results {url}` loads the page in a view of its own placed outside the window (no tab, no pane, no history entry, no focus, muted; popups, downloads, dialogs and permission prompts refused), reads it with one small extractor (`js/serp.js`, written against the page's structure, not its class names) and answers the first 10 results (`title`, `url`, `site`, `snippet`) as soon as they are there, or what the page is instead (`consent`, `captcha`, `signin`, `unrecognised`, `timeout`). `search.summary {id}` answers the AI Overview's text and sources once it stops changing (or `none`). One hidden page at a time; it closes when the overview is final, on a newer search, a closed window or quit, and lives at most the results' timeout plus 14 s. The page uses the profile's cookies, so Google sees the search as yours. `version`'s `features` names `search-results`. The extractor has been tested only against hand-written fixtures (`tools/testpages/serp/`, run under Node by `cargo test -p ermine-core --test serp_js`), not yet against a live Google page.
- **Lynx's link keys, beside `f`.** `<Shift-Down>` and `<Shift-Up>` move a highlight to the next or previous link or control of the page (`:link-select next|prev`, a count steps further), `<Shift-Right>` follows it (`:link-follow`: a click as `f` gives it, or focus and insert mode for a text field) and `<Shift-Left>` goes back. The highlight steps through the elements `f` labels (the `all` hint group, without images and frames and without what sits inside a link), in page order through web components and frames of the same site, skipping hidden and disabled ones, and scrolls them into view. The first step starts on screen, not at the top of a scrolled page (passing over a fixed header), and it stops at either end. `<Escape>`, a navigation or the element leaving the page take the highlight away; it is drawn in Ermine's own layer, so the page's layout and elements are untouched. Shift+Down was unbound before (the page got it); the plain arrows still scroll, and ⌘⇧arrow is still the pane chord. While a text field has the focus Shift+arrows stay its selection keys, also in normal mode after a page focused the field by itself. A web app that uses Shift+arrows outside a text field (a spreadsheet's cell selection) now loses them to Ermine: unbind the four keys, or use passthrough mode there. Frames of other sites are not reached.

## [3.8.0] — 2026-12-05

- **Ermine's home directory is always `~/.klugutils/data/ermine`.** It was used only once it existed, with `~/.ermine` as the fallback, which left machines half in one folder and half in the other. The browser, `ermine-cli`, `ermine-extras` and the Python and Node SDKs no longer look at `~/.ermine` to find the folder or the socket (`ERMINE_DIR` and `ERMINE_RPC_SOCKET` still win); when `~/.ermine` was never moved, Ermine starts on the new, empty folder and says once, on the terminal and in its log, `ermine: your files are still in <the old folder>; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.`. The recovery recipient is read only from `~/.klugutils/recovery.pub`.
- **`install.sh --migrate` has ended.** It refuses at once, changing nothing, and says `ermine: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.` Every other mode refuses the same way, changing nothing, while `~/.ermine` is a real folder and `~/.klugutils/data/ermine` is missing (`ERMINE_DIR` unset): that folder was never moved, and this build would not read it. `tests/migrate-scratch.sh` checks the refusals in a scratch HOME in seconds, with no bundle.

## [3.7.2] — 2026-12-02

- **Linux: Ermine opened over a fullscreen window is tiled beside it, not hidden behind it with the keyboard.** Under dwm a new window gets the keyboard but stays stacked below a fullscreen one, so Ermine launched over a fullscreen Ply took every key while invisible and the desktop looked frozen. Ermine now asks the window manager to take the covering window out of fullscreen (once per launch or `ermine URL`); if nothing changes within a second it hands the keyboard back until it is visible.
- **Linux: a start that has not drawn a window within 40 s logs what is missing and exits 3** (`ERMINE_STARTUP_TIMEOUT` sets the bound, `0` turns it off). A quit before any tab opened no longer saves an empty session.
- **Every start is logged.** With stdout and stderr discarded (as when Pluck launches it) they go to `ermine.log`, which gets a first line at once and one per startup milestone. The Secret Service probe is bounded to 4 s.

## [3.7.1] — 2026-11-27

### Fixed

- **Linux: no display is one plain line, not a panic.** Started with no `DISPLAY` (an ssh session, a unit with no graphical session) or one nobody serves, Ermine opened its store, read the keyring and then panicked on its window (`event loop: ...`, exit 101, a backtrace in the log). With no `DISPLAY` it now stops before any of that with `ermine: no display to open a window on (DISPLAY is not set); Ermine needs an X display (DISPLAY=:0, or XWayland)` and exit 1, at the terminal it was started from; a display that refuses the connection gives the same line with the reason. klugutils' `scripts/rehearse-hostile-linux.sh` checks both.
- **Linux: a keyring daemon that never answers no longer freezes the start for 30 s.** The
  start's probe of the login keyring gives up after 3 s, but GLib words that timeout
  "Timeout was reached", which the probe did not read as "no answer": it took it for "no
  Secret Service", so Chromium was still pointed at the keyring and the store asked
  `secret-tool` for its key, which waited on the stopped daemon until the store gave up 30 s
  later, the window and `ermine-cli` unanswered all that time. Now that is "the Secret
  Service did not answer": the store stays closed with that line at once, as for a locked
  keyring. Seen with gnome-keyring-daemon stopped (SIGSTOP) in klugutils' hostile rehearsal;
  `secret_service::tests::probe_outcomes` holds GLib's message.

## [3.7.0] — 2026-11-25

### Fixed

- **Linux: Ermine no longer fights the window manager for the focus.** Under dwm, when
  another window held the focus (a keyring unlock dialog, any dialog) and Ermine moved
  the keyboard into its page, dwm gave the focus back to its window, Ermine read the
  FocusIn its own move had caused as "the window manager focused us" and moved the focus
  again, forever: the main thread spun, Chromium's X connection queued replies and events
  it never got to (heaptrack: libxcb allocations under `CefWindowX11::Focus`), and the
  browser grew 14-30 MB a second until the desktop ran out of memory (8.3 GB after 12
  minutes on megabox). A FocusIn now moves the focus into the page only while X still has
  the focus inside Ermine's window. `tests/keyring-locked.sh` reproduces it with any
  window holding the focus: 3.5.0 took 488 ticks of CPU and grew 319 MB in 10 s, this
  build 1 tick and 0 MB.
- **Linux: SIGTERM, SIGINT and SIGHUP quit Ermine.** They were Chromium's, whose quit is a
  task for a main thread that, in the focus fight above or while waiting for the store,
  never ran it: Ermine ignored SIGTERM until SIGKILL. Ermine now quits as `:quit` does
  (session saved) and ends the process 5 s later if that has not finished, or at once on a
  second signal.
- **Linux: a locked login keyring raises no dialog.** Ermine's store asked `secret-tool`
  for its key, Chromium asked for its cookie key, and a dismissed or unanswered dialog came
  back: a lookup whose dialog was dismissed reads as "no key", so Ermine asked again to
  store a new one, and every caller waited up to 2 minutes behind a dialog that grabs the
  whole keyboard and pointer; the window itself stayed frozen for 30 s at every start.
  Ermine now reads the default collection's `Locked` property over D-Bus first (a read
  never prompts). Locked, or no default keyring: the store stays closed, saved logins are
  off, Chromium runs with `--password-store=basic` on a throwaway profile in
  `$XDG_RUNTIME_DIR`, removed at quit (the real profile is not opened, so the cookies
  saved under the keyring's key stay for the next unlocked start; `basic` on the real
  profile would have dropped them all), and the statusbar says, once: "The login keyring is
  locked, so this run keeps no history, sessions, saved logins or cookies; to unlock it run
  `ermine store unlock` in a terminal (it asks for the keyring password), then restart
  Ermine." While the browser runs, no `secret-tool` call is made while the keyring is
  locked, and after one that failed or took a second or more nothing more is asked until
  a restart: at most one dialog per start. `ermine store unlock` still asks (in the
  terminal you started it from), and no longer asks a second time to store a new key after
  its first dialog was dismissed.

## [3.6.0] — 2026-11-24

Ermine on Linux under a tiling window manager (megabox: Arch, X11, dwm), and no Keychain
dialogs during a `klug update` on the Mac.

### Changed

- **Linux: the pane and tab chords are Ctrl+Alt.** They were Alt, which dwm takes as its
  `MODKEY` (Alt+h/j/k/l, Alt+d, Alt+p, Alt+t, Alt+Return and Alt+1..9 never reached
  Ermine), as do most tiling window managers. Every `⌘` chord of the pane table is now
  `<Ctrl-Alt-...>` on Linux, in normal, insert and passthrough mode (`<Ctrl-Alt-d>` new
  pane, `<Ctrl-Alt-h>` focus left, `<Ctrl-Alt-p>` then a letter for panes, `<Ctrl-Alt-t>`
  then a letter for tabs, `<Ctrl-Alt-,>` the config); Super (`<Meta-...>`) still works in
  normal mode. Ctrl+Alt+1..9 are left to the window manager (dwm's toggleview), so tab N is
  `<Ctrl-Alt-t>` then N, or Super+N in normal mode. Ctrl+Alt was checked against dwm's
  config on megabox, Pluck's Linux hotkeys (Super+v, y, a, c, Space; Super+Shift+n, k,
  1..9) and Ply's (Super and Ctrl+Shift). macOS is unchanged (⌘ and Alt).
- **Linux: Chromium's cookie key is in the Secret Service on every desktop.** Ermine passes
  `--password-store=gnome-libsecret`. Chromium chooses the store by desktop, and on one that
  is not GNOME-like (dwm, i3, openbox) it used its fixed key (`peanuts`), which protects
  nothing. Cookies written under the fixed key still read and move to the new key as they
  change; the key is the Secret Service item "Chromium Safe Storage". A `--password-store`
  given to `ermine` wins, and test instances (`ERMINE_TEST_BACKGROUND`,
  `ERMINE_TEST_MOCK_KEYCHAIN`) take `basic`, so a test adds nothing to the session's Secret
  Service. `tests/smoke.sh` sets `ERMINE_TEST_MOCK_KEYCHAIN=1` for that reason.
- **macOS: `install.sh` calls klug's grant hook** after it signs the bundle
  (`"${KLUG_GRANT:-:}" <bundle>`): in a `klug update` that has your login password, klug adds
  the new build to Ermine's Keychain items (`db-key`, `cookies`, the `ErMn` logins), so
  `ermine store unlock` and the first start ask nothing. Outside klug the hook does nothing,
  and an install by hand asks as before (docs/SECURITY.md).

### Fixed

- **Linux: Ctrl+Alt+letter keys reach the key parser.** On X11 CEF reports Ctrl+Alt+key with
  no character (Chromium reads Ctrl+Alt as AltGr), and Ermine dropped such an event, so no
  `<Ctrl-Alt-...>` binding ever fired on Linux (qutebrowser's `<Ctrl-Alt-p>` print among
  them; seen with xdotool on megabox). A key without a character is now read from its key
  code (letters, digits and punctuation, the shifted symbol with Shift, on a US layout).

### Upgrading

- **Linux: the Alt pane chords are gone** (Ctrl+Alt above), and `<Ctrl-Alt-p>` starts the
  panes group instead of `:print`, which has no key on Linux now. To keep an old key, bind
  it in `config.toml` (`[bindings.normal]` `"<Alt-d>" = "pane-new"`). qutebrowser's own Alt
  keys (`<Alt-1>`..`<Alt-9>`, `<Alt-m>`) are unchanged.
- **Linux: the first start writes the item "Chromium Safe Storage" into your Secret Service.**
  Cookies written after that need it at every start: a start without a Secret Service
  running cannot read them, and Chromium drops them (you sign in again).

## [3.5.0] — 2026-11-21

Ermine's files move to `~/.klugutils/data/ermine`, next to the other klugutils products,
when you run `klug migrate` (or `scripts/install.sh --migrate`). Until then nothing moves:
a machine that has not migrated keeps `~/.ermine` and works as before.

### Added

- **`scripts/install.sh --migrate`.** It builds, stages and signs the new bundle and has
  it read the store key first; then it quits a running Ermine as an upgrade does (windows
  saved), renames `~/.ermine` to `~/.klugutils/data/ermine` (one rename, same disk),
  installs the bundle, checks from the new folder that the store opens with its key and
  holds the same visits and sessions and that the cookie key reads as before, and
  restarts Ermine on its windows. On any failure after the rename it quits the new
  Ermine, puts the previous bundle back, renames the folder back, restarts the old Ermine
  and exits 1; nothing is ever killed. It refuses, with nothing changed, when
  `ERMINE_DIR` is set, when both folders exist, when they are on different disks, when an
  Ermine still runs on the folder, or when the store's Keychain account is not the plain
  `db-key`. Run again, or with only the new folder there, it is `--upgrade`. If
  `config.toml`, `autoconfig.toml` or `extras.toml` name the old folder, it lists the
  lines and changes none.
- **The installer's klugutils knobs.** `SIGN_IDENTITY` names the signing identity; without
  it (and without `ERMINE_CODESIGN_CERT`, which still wins) the default is
  `klugutils-codesign` when this Mac has that identity, else `ermine-codesign` as before.
  `APP_DIR` is where `Ermine.app` goes (`ERMINE_APP_DIR`, the old name, still works):
  `/Applications` when writable, else `~/Applications`. `KLUG_SCRATCH=1` is a scratch-HOME
  install for tests: ad-hoc signing, no certificate made, never `/Applications` or Launch
  Services, and it refuses your real home.
- `tests/migrate-scratch.sh`: `--migrate` in scratch HOMEs on a debug bundle and the test
  key: a clean run and a second one, a failure injected after the rename and after the
  install, the refusals, and both again with an Ermine running.

### Changed

- **The home directory rule** (`ermine_rpc::ermine_dir`, one function for the browser,
  `ermine-cli`, `ermine-extras` and the Rust SDK; the Python and Node SDKs follow it):
  `$ERMINE_DIR` when set, else `~/.klugutils/data/ermine` once that folder exists
  (`$KLUG_HOME/data/ermine` with `KLUG_HOME` set), else `~/.ermine`. The RPC socket is
  named after the directory, so its path changes with the move; every client finds it by
  the same rule.
- **The Keychain account rule** is the one all klugutils products share
  (`shared/klug-paths`): `db-key` and `cookies` for your own directory, `~/.ermine` or
  `~/.klugutils/data/ermine` under the home the password database gives, and the hashed
  accounts for any other. The hash is unchanged.
- The recovery recipient is read from `~/.klugutils/recovery.pub` when it exists, before
  `~/.config/dhishumb/recovery.pub`; `DHISHUMB_RECOVERY_PUB` still wins.
- A first install with neither folder there starts in `~/.klugutils/data/ermine`.

### Upgrading

- **`ERMINE_DIR` now always means a scratch directory.** A directory named through
  `ERMINE_DIR` has the hashed Keychain account, also when it is `~/.ermine` itself. If
  your shell profile or a launcher of yours sets `ERMINE_DIR=~/.ermine`, remove that line:
  with it Ermine looks for `db-key-<hash>`, finds no key, and starts with its store
  closed (no history, no sessions; the statusbar says so, and nothing is overwritten).
  The installer exported `ERMINE_DIR` itself until 3.4.2 and no longer does.
- Scripts that compute the RPC socket path themselves must apply the new directory rule
  (docs/RPC.md); those that use an SDK, `ermine-cli` or `$ERMINE_RPC_SOCKET` need nothing.
- Paths into `~/.ermine` in your own config (a `startup` script, a userscript path) are
  not rewritten by `--migrate`; it prints the lines it found.

## [3.4.2] — 2026-11-20

Builds still ended with one notice that is not Ermine's: `proc-macro-error2` 2.0.1 "will
be rejected by a future version of Rust". No behaviour changes; nothing to do on upgrade.

### Changed

- `.cargo/config.toml` turns that notice off (`[future-incompat-report]`, `frequency =
  "never"`). The crate comes in through `age` 0.11, which seals the store key to the
  recovery key. `age` 0.12 no longer uses it, but requires `p256` and with it
  `crypto-bigint` 0.5.5, which has a known timing advisory (RUSTSEC-2026-0387) and no
  fixed version within reach: the move would trade a build notice for a failing audit in
  the crate that seals the key. So `age` stays on 0.11 and the notice is hidden until
  that is fixed; `cargo report future-incompatibilities` shows the report on request.
- A new test opens a recovery seal made with `age` 0.11.5 (`crates/ermine-app/testdata/
  age-0.11`: a made-up identity and key, not anyone's), so the later move to a newer
  `age` has to keep opening what today's Ermine sealed.

## [3.4.1] — 2026-11-19

Cargo 1.100 checks the manifest by default and warned three times on every build. No
behaviour changes; nothing to do on upgrade.

### Changed

- The workspace manifest no longer carries what nothing used: `authors` and `repository`
  under `[workspace.package]` (no crate inherited them) and the `tokio` workspace
  dependency (no crate depended on it; `Cargo.lock` is unchanged apart from the version).
  Builds, clippy and tests are free of Ermine's own warnings on Rust 1.100.
- Still printed, and not Ermine's: the future-incompatibility notice for
  `proc-macro-error2` 2.0.1. It comes in through `age` 0.11 (`i18n-embed-fl`) and has no
  newer release; losing it needs a minor bump of the encryption library, which is not a
  hygiene change.

## [3.4.0] — 2026-11-18

Two panes side by side turned into a top and bottom pair after one stray key, and nothing
found the way back: `<Space>i` had made the second pane a master too, the statusbar said
"Master panes 2", and the help lists keys by command name, not by what just happened.

### Upgrading

- `:pane-masters +` (`<Space>i`, `⌘p =`) no longer makes the last stack pane a master: it
  stops while one pane is left for the stack and says so ("Still 1 master pane: one more
  needs 3 panes, this tab has 2"). `:pane-masters N` with a number still sets any count.
  A tab saved with every pane a master keeps that layout until `-` or the reset below.

### Added

- `:pane-reset` (`⌘p 0`, `<Space>0`; Linux `Alt-p 0`): the tab's layout back to what a new
  tab gets (`panes.layout`, `panes.ratio`, `panes.masters`: tiled, one master, share 0.55
  unless configured). One key out of any layout, without knowing what changed it.

### Changed

- Layout messages name the way back, with the keys as they are bound now:
  `:pane-masters` says "2 master panes. <Space>d for fewer. <Space>0 resets the layout"
  (and "every pane, stacked in one column" when that is the case), `:pane-zoom` and
  `:pane-layout` say "Pane 1 of 2 alone (monocle). <Space>t shows all panes" or "All panes
  (tile)". "Master panes 2" said neither what it looked like nor how to undo it.

## [3.3.0] — 2026-11-14

### Added

- `:pane-fullscreen` (`⌘p f`, `<Space>f`; Linux `Alt-p f`): the focused pane alone on the
  whole screen. Zoom (`⌘z`) showed one pane but kept the window, the tab bar and the
  statusbar; this takes the window fullscreen and hides both bars, in one key. The same
  key, or `<Escape>` in normal mode, puts back what was there: the tab's layout (tile or
  monocle), the window (it stays fullscreen if it already was, as with
  `window.fullscreen` or F11) and the bars.
  - The statusbar comes back for as long as it has something to show: the command line
    (`:`, `/`, `o`), a prompt, or a new message for 3 seconds. The keyhint sheet and
    completion work as usual.
  - A page's own fullscreen (a video) is left alone and now covers the whole screen.
    `<Escape>` ends the page's fullscreen first; the next one ends the pane's.
  - It belongs to its tab. Switching to another tab, opening a tab in the foreground or
    closing the tab ends it and restores everything; so does `⌘z` or `:pane-layout`
    (which keep the layout they chose). Closing the pane shows the tab's next pane
    fullscreen; a background tab changes nothing.
  - A session saved while it is on (quit, `:session-save`, an upgrade) records the tab
    as monocle: the layout from before is not kept across a restart.

### Fixed

- In monocle, a focus report from Chromium for one of the hidden panes made that pane
  the tab's focused one while another stayed on screen: commands then acted on a page
  nobody saw. Seen on X11 without a window manager, where views mapped and unmapped under
  the pointer report focus (`:pane-zoom` twice, then `:pane-fullscreen`). Such a report
  is now ignored and the keyboard returns to the pane in sight.

## [3.2.0] — 2026-11-13

### Upgrading

- The bundled extras' `:prs` is now `:pr`; the old name is gone. `<Space>p` runs `:pr`
  by itself. A binding of your own that names `prs` (the README's example was
  `"gP" = "prs --review"`) needs the new name. `ermine --check-config` does not know
  the extras' commands and will not point at it; the key itself answers "prs: no such
  command (did you mean :pr?)".

### Changed

- `:prs` is renamed `:pr`: you pick one pull request, and the shorter name is what gets
  typed. The flags (`-r`, `-a`, `--all-hosts`, `-t`) and `<Space>p` are unchanged, and
  `:pr` is the only name in the completion, `:keys`, the help and the documentation.
  There is no hidden `:prs` alias: a registered command is always listed, and an
  unlisted kind would have been a new piece of the RPC for one word.

## [3.1.0] — 2026-11-12

### Changed

- `scrolling.smooth` is on by default. Scrolling with the arrow keys felt choppy next to
  Chrome, and it was: with the setting off (qutebrowser's default, which Ermine had kept)
  each arrow press moved the page 40 px in a single frame, so a held key was a row of
  jumps. Measured on a 144 Hz display, five presses of `<Down>` gave 6 positions with the
  setting off and 80 with it on; the frame rate was never the problem (120 to 137 frames a
  second either way). The arrow keys, Space, Page Up/Down and the mouse wheel now glide
  as they do in Chrome. Ermine's own scroll commands (`j`, `k`, `<Ctrl-d>`, `gg`, `G`)
  still land at once. `"scrolling.smooth" = false` in config.toml brings the jumps back;
  it is read at start.

### Security

- SQLCipher 4.20.0 (SQLite 3.54.1) through rusqlite 0.42, for RUSTSEC-2026-0502
  (CVE-2026-119375 in SQLite, medium), which `scripts/audit.sh` reported on the day of
  this release. The encrypted store (history, sessions) keeps its format: a store written
  with SQLCipher 4.19 opened with 4.20 in eight of eight runs, a saved session read back,
  and opened again with 4.19 afterwards. The installer still checks that the store opens
  and rolls back if it does not.

## [3.0.0] — 2026-11-11

### Upgrading

- `window.single` is on by default: Ermine has one window. `:open -w` and every other
  `-w`/`--window` flag (`tab-clone`, `undo`, `back`, `forward`, `navigate`, `help`,
  `bookmark-load`, `quickmark-load`), `new_instance_open_target = window` and
  `private-window`, and RPC `tab.open` with `window: "new"` open a tab in the window you
  have; `:tab-give` without a window id leaves the tab where it is. That changes what a
  frozen interface does, which is why this is a major release. For the old behaviour put
  `"window.single" = false` in config.toml (or `:set window.single false`); nothing else
  changed for you then.
- A session saved with several windows (your autosave, if you had more than one open)
  loads into the one window: the saved active window's tabs first, then each other
  window's tabs in their saved order, the active window's current tab in front. No tab is
  dropped. The next save writes one window.
- A tab or window opened from a private tab is private: `:open -t`, `:open -b`,
  `:open -w`, `:help -t`, `bookmark-load -t`, `quickmark-load -t` and the tab a download
  is viewed in now share the private tab's context, as its hinted and ⌘-clicked links
  already did. In 2.2.0 a typed `:open -t` there opened an ordinary tab. For an ordinary
  tab, switch to an ordinary tab first. What starts outside a tab is ordinary as before:
  `ermine URL` and links from other apps, RPC `tab.open` and `ermine-cli open` without
  `private`, session loads and `:undo`.
- RPC is unchanged and the protocol version stays 1. A client that asked for
  `window: "new"` gets `null` as before and finds the tab in the existing window.

### Changed

- One window is the default (`window.single = true`). 2.2.0 added the setting off,
  because `-w` opening a window was promised; the owner of that promise wants one window,
  always, so the default moves and the major version with it.
- Private or ordinary is inherited from where a tab starts. 2.2.0 drew the line at "what
  the page opens is private, what you type is not", which meant a `:open -t` in the
  middle of private browsing quietly left it. Now the current tab decides for everything
  opened from it, and `:open -p` is the one way to a fresh private context.

## [2.2.0] — 2026-11-11

### Upgrading

- `:open -p` (`<Ctrl-Shift-n>`) opens a private **tab** in the current window, where it
  opened a private window. `:open -p -w` opens a new window with a private tab. The same
  goes for `edit-url -p`, and `new_instance_open_target = private-window` now means a new
  window whose tab is private. Nothing was renamed or removed.
- RPC: a tab's `private` is the tab's own (it was its window's). `tab.open` with `private`
  and no `window: "new"` opens a private tab; before 2.2 `private` was ignored there, so
  check `version`'s new `features` for `private-tabs` before relying on it.
  `window.list`'s `private` is true for a window whose tabs are all private, and
  `private_tabs` counts them. The protocol version stays 1: everything added is optional.
- Sessions: a private tab is never saved, as a private window never was. A window that
  has ordinary tabs too is saved without its private ones.
- `:undo` no longer brings back a tab that was private (in a private window it did):
  closing a private tab forgets it.
- `:session-save --with-private` is still accepted and still saves nothing private.
- With `window.single` (off by default), a session that was saved with several windows
  loads into one window: the saved active window's tabs first, then each other window's
  tabs in their saved order, the active window's current tab in front. No tab is dropped.
  The session file is not rewritten by loading it; the next save (`:session-save`, the
  autosave, `:restart`, an upgrade) writes one window, and turning `window.single` off
  again does not split it back.

### Added

- Private tabs. Privacy used to belong to a window, so one private page meant a second
  window to keep track of. A private tab (`:open -p`, `ermine-cli open [URL] --private`)
  lives in the window you are in, marked `[private]` in the tab bar and the statusbar. It
  has an in-memory Chromium context of its own: its cookies, storage and cache are apart
  from every other tab, two private tabs do not share a login, and closing the tab
  forgets all of it. Its panes, the pop-ups its pages open (a sign-in pop-up still posts
  back to its opener) and the tabs opened from its links (hints, ⌘-click, `navigate -t`,
  `tab-clone`) are private with it and share its cookies; a URL typed with `:open -t` is
  an ordinary tab. As for private windows before: no history, no session, no password
  offer or `:password-save`, never discarded, not counted as open for
  `content.retention.forget_after`, and a fingerprinting key of its own. Panes do not
  move between a private tab and another tab (`pane-move` and `tab-merge` say so);
  `tab-give` and `tab-take` keep a private tab private, with its logins. `tab-clone -p`
  (accepted but ignored until now) opens the copy as a private tab of its own.
- `window.single`: one Ermine window. With it on, whatever would open a second window
  opens a tab in the one you have: `:open -w` and every other `-w` flag,
  `new_instance_open_target = window`, RPC `tab.open` with `window: "new"`; `:tab-give`
  without a window id leaves the tab where it is. Sessions with several windows restore
  into the one window (see Upgrading). Off by default, because `-w` opening a window is
  what INTERFACES.md promises; `:set window.single true` turns it on for good.
- `ermine-cli open [URL] [-b] [--private]`: `--private` opens a private tab, with no URL
  at `url.default_page`. `ermine-cli --json tabs` already had `private` per tab; it is now
  the tab's own. RPC `version` (and `ermine-cli --json version`) gains
  `features: ["private-tabs", "single-window"]`, so a script can ask what the build does
  instead of comparing version numbers. The Python and Node SDKs' `open` take `private`
  without `window`.

### Changed

- `scripts/install.sh --upgrade` counts private tabs (`window.list`'s `private_tabs`)
  where it counted private windows: it warns that they will close, and no longer expects
  them back when it compares the tabs before and after the restart.
- A hint with `--add-history` in a private tab adds nothing to the history. In a private
  window it did.

## [2.1.1] — 2026-11-11

### Upgrading

- Nothing to do.

### Security

- Ermine ran Chromium 156.0.8078.80 (CEF 156.0.15), which lacks the security fixes the
  156 branch has had since. It now runs Chromium 156.0.8078.88 (CEF 156.0.26, `cef` crate
  156.4.0), which is current on that branch. CEF 156.0.28 (the same Chromium) is out,
  but no `cef` crate carries it yet. No Ermine code changed.

## [2.1.0] — 2026-11-09

### Upgrading

- `extras.enabled` (in INTERFACES.md) keeps its name, type and default; what changed is when
  its process runs. No `ermine-extras` process exists until the first `:jump`, `:prs` or
  `:term`, and it goes again after 10 minutes unused. Anything that looked for the process
  right after startup will not find it; the commands and keys are there either way.

### Changed

- `ermine-extras` (`:jump`, `:prs`, `:term`) no longer runs from startup for everyone: it
  was one more process (2.3 MB, a thread, a watcher thread in the browser) in every
  session, also for the many that never use it, and an extra entry next to Ermine in the
  process list. The bundle now carries its commands and default keys
  (`ermine-extras.json`, from `ermine-extras --manifest` at bundle time); Ermine
  registers them at startup without the process, the first `:jump`, `:prs` or `:term`
  starts it and runs once it has registered (a few tens of milliseconds later), and it
  exits after 10 minutes without an invocation. The commands, their completion and the
  `<Space>o`/`<Space>p`/`<Space>T` keys stay throughout, and the next use starts it again.
  `extras.enabled = false` still means none of it, and a `startup` entry running an
  `ermine-extras` of your own still replaces the bundled one (and keeps running as
  before).

- `ermine://bookmarks` (`Sq`) shows each bookmark's `:bookmark-jump` keys before its
  title, and it was easy to take them for keys the page itself answers to: typing them
  there did nothing. Only the middle of a paragraph said they follow `<Space>b`. That is
  now a line of its own above the list: press `<Space>b` (the key bound to
  `bookmark-jump`), then the keys, and the keys alone do nothing on the page.

### Fixed

- An `ermine Helper` could stay in the process list after its Ermine had gone. When a quit
  takes Chromium's teardown watchdog (`Teardown watchdog expired`, exit status 2), the
  browser ends at once and the network service, whose starved writes it was waiting for,
  is left running with launchd as its parent; a renderer of a hidden tab likewise took up
  to 9 s to notice a browser that had crashed or been killed. Every helper now watches its
  browser (macOS, a dispatch source on the parent's exit, registered before the sandbox):
  when the browser is gone it boosts itself as at a quit, so it finishes what it was
  writing, and it ends 10 s later at the latest.
- `install.sh --upgrade` waited for the old browser's helpers to go before it started the
  new Ermine, but looked only in `Contents/MacOS`, never at the helpers in
  `Contents/Frameworks`: a network service the watchdog had stranded still had the
  profile open while the new browser started on it. It now waits (12 s at most) for every
  process of the old bundle, and once the bundle is aside it stops the Chromium helpers
  still running from it whose browser is gone (parent launchd or init, or no process of
  the bundle): SIGTERM, then SIGKILL after 3 s, with one line saying how many. A browser
  process is never one of them, nor a helper whose browser runs (another `ERMINE_DIR`'s).
  On Linux, where the helpers are the browser's own executable with `--type=`, such a
  leftover helper made `install.sh` refuse ("Ermine is running") with no Ermine running;
  it now looks for a browser process only.
  `tests/install-sweep.sh` checks this with fake processes; the smoke test runs it.

## [2.0.2] — 2026-11-06

### Fixed

- `<Escape>` did nothing to a Jenkins menu you had opened with a hint: a job's or a
  build's dropdown, a breadcrumb's, the "Add build step" list. Ermine delivered the Escape
  to the page (on macOS and Linux, from normal mode, as a trusted key), but Jenkins builds
  these on tippy.js and gives them no Escape handling at all, in any browser: they close
  on a mousedown or click outside, or when the focus leaves the menu, so a mouse user
  closes them with a click and a keyboard user could not. An Escape that reaches the page
  (normal or insert mode) and that the page leaves unhandled (no listener cancels it:
  CEF's `on_key_event`) now presses outside the open popup when
  a control on the page says one is open (`aria-expanded="true"`, which tippy.js sets on
  an interactive tippy's trigger, as ARIA menu buttons do): synthetic pointer and mouse
  events on `<body>`, the focus left where it was. Jenkins's dialogs and command palette
  already closed on the Escape and are unchanged; an Escape with nothing open sends
  nothing. `tools/testpages/jenkins-dropdown.html` and `jenkins-dialog.html` run
  Jenkins's own code on the tippy.js and Popper it ships (vendored, MIT), and the smoke
  test opens each popup by a hint and presses a real Escape.

## [2.0.1] — 2026-11-05

### Fixed

- `]f ]f` pressed quickly could land on the first frame twice. A `frame-focus` reads where
  the focus is from every frame's document and then moves it, a few DevTools round trips
  that take longer while a frame's renderer is busy (a tab loading in the background in
  the same process); a second one sent meanwhile read the focus where it had been, so both
  went to the first frame, and a `gI`, `j` or `v` typed right after went to the document
  the focus had left. `frame-focus` commands now take turns, each after the one before it
  is done, and the calls that act where the focus is (`eval_focused`: scrolling,
  `focus-input`, `insert-text`, caret mode) wait for a move on its way. The smoke check
  `gI in the focused frame` failed 5 of 20 runs on Linux for this (its `]f ]f` landed in
  `#same`, and `gI` focused that frame's field there), and `]f ]f gI` sent back to back
  while a tab loaded in the background missed the second frame in 20 of 20; now none of
  either in 20.

## [2.0.0] — 2026-11-05

### Security

- Cookies were encrypted in name only. Ermine ran Chromium with `--use-mock-keychain` to
  spare development builds a Keychain prompt, and the mock key is a fixed one that every
  Chromium build knows, so anyone who could read `cache/cef/default/Cookies` could
  decrypt every session cookie in it. The key is now a random one in the login Keychain,
  in Ermine's own item (service `dev.dhishumb.ermine`, account `cookies`) rather than
  Chromium's shared "Chromium Safe Storage"; test instances (`ERMINE_TEST_BACKGROUND=1`,
  `ERMINE_TEST_MOCK_KEYCHAIN=1`) keep the mock key, so a test never touches the Keychain.
  On Linux nothing changes: the key comes from the Secret Service when one runs, else it
  is Chromium's fixed fallback, and the profile's modes are what protect it.
- Ermine's files could be read by every user of the machine below the home directory's
  0700: `cache/`, `sessions/`, the config files and the log were 0755 and 0644, which a
  copy, a backup or a looser parent directory would have exposed. Ermine now runs with the
  umask 077 and makes everything in its home directory 0600 (directories 0700) at every
  start; the first start of this version walks Chromium's profile once, on a thread of its
  own (0.6 s for 20,000 entries, then marked done). Programs Ermine starts for you get your
  own umask back. The file picker's temporary file moved from a shared `/tmp`, where its
  name was predictable and another user could have planted it, into `~/.ermine/runtime/`.
- The logs kept what they should not and kept it too long. A URL in a log line kept its
  query and fragment (sign-in codes, reset tokens, search terms), the debug log had every
  command line, completion and page title, a yank put the clipboard text into the log, a
  failed userscript its whole stderr, and Chromium wrote every page's console messages,
  with their URLs, into `cef.log`, which nothing ever trimmed. Now every URL loses its query,
  fragment and password on the way into the log, commands are logged by name, statusbar
  messages with clipboard text, usernames or a program's output are shown but not logged,
  console messages stay in DevTools, and both logs keep the last hour (errors and panics a
  day), trimmed at the start and every 5 minutes. `ermine.log` is plain text unless it is a
  terminal, appended to instead of rewritten at each start, and a panic is first written as
  a stamped `ERROR panic:` line, so it is kept a day like other errors.
- Chromium called Google within a second of every start, unasked: its component updater
  (21 components, from `update.googleapis.com`), its clock check
  (`clients2.google.com/time`) and Chrome's "AI Mode" eligibility check
  (`www.google.com/async/folae`). Those and Chromium's other background services (Safe
  Browsing, network prediction and DNS prefetch, translate, the optimization guide,
  domain reliability reports, casting's network discovery, autofill's server queries,
  spelling suggestions from Google) are switched off; a net log of a start and a minute
  idle behind a proxy that forwards nothing shows no host contacted but Ermine's own
  phishing lists and its Chromium update check (now off by default too, below). `docs/SECURITY.md` has the table of everything that
  leaves the computer, every program Ermine starts and what it gets, and the switches.
- A `default` entry in `~/.netrc` answered every site's sign-in request: any page could
  send a 401 and get its password, over plain http too. netrc now answers only a machine it
  names, and a server only over https or on this machine.
- `{url}` in `:spawn` and the hint target `spawn` put a URL's password into the program's
  arguments, which `ps` shows to every user. They now leave it out, as qutebrowser's `{url}`
  does; `{url:password}` still names it.
- `ERMINE_TEST_AUTH` (a test knob holding a password) is no longer passed to the programs
  Ermine starts.
- `install.sh` created the `ermine-codesign` identity with `-A` and `-T
  /usr/bin/security`, so any program could sign with it, and the Keychain trusts what it
  signs. It now imports the key for `codesign` only. An identity made by an earlier
  install keeps working; narrow its key's access to codesign in Keychain Access once.

### Added

- `chromium.components.enabled` (default `false`): let Chromium's component updater
  fetch its components again, for Widevine (DRM video) and the certificate revocation
  list.
- `scripts/audit.sh`, `cargo audit --deny warnings` as a release gate.
- `ermine store status|export|import|seal|recover|unlock`, the same verbs as the other
  dhishumb tools, for moving to a new Mac and for a lost keychain item. `export FILE`
  writes a copy under a passphrase you type (12 characters or more, asked twice, never on
  the command line); `import FILE` re-encrypts it under this Mac's key (refused while
  Ermine runs, and over a store with data unless `--replace`, which keeps the old one as
  `store.db.before-import-<UTC stamp>`). With a recovery key in
  `~/.config/dhishumb/recovery.pub`, every start seals the store key to it
  (`db-key.age`); `seal` does it now, `seal --check` reports it, and `recover` puts the
  key back into a new Mac's keychain from the recovery secret. `unlock` reads the key in
  the foreground (macOS asks once for every new build), and Chromium's cookie key with
  it, so one "Always Allow" each covers the browser's start; it tries a pending migration
  on an encrypted copy and says what it moves. Exit codes 0, 1, 2 and `--json`
  everywhere; `docs/INTERFACES.md` lists the lines.
- RPC `version` says whether the store opened: `store` `{state, error}`, `state` `open`,
  `closed` or `opening`.

### Changed

- The daily Chromium update check (`chromium.update_check.enabled`) is off by default: it
  asked Google's version history API about Ermine's Chromium every day without being asked
  to, and the security baseline wants every such request listed and opt-in. Ermine's own
  releases follow Chromium's security releases (`cargo xtask cef-check` before each one).
  The phishing and malware lists (`content.safety.lists`) stay on: they are what stops a
  phishing page, and they are checked on your computer, so no page you visit is sent
  anywhere.
- The start page's site icons are fetched only for https sites, without a referrer: for an
  http one the request told the network which sites were on the page each time it opened.
- On Linux a spell-check dictionary is downloaded only for a language `spellcheck.languages`
  names; the languages Ermine guesses from Accept-Language are used only when their
  dictionary is there already. The download now starts when a field is first used (Chromium
  no longer fetches it in the background at start), and pages open while it arrives are
  checked once they load again.
- Dependencies are current, and winit and egui-winit are built for X11 only, which drops
  the unmaintained `ttf-parser` (RUSTSEC-2026-0192) and 45 other crates. With the store's
  SQLCipher and `age`, `cargo audit` reports 0 vulnerabilities for 497 crates (466 and one
  warning before) and two unmaintained compile-time crates of `age`'s localisation
  macros, `basic-toml` and `proc-macro-error2`, which are not in the binary and which
  `.cargo/audit.toml` keeps with their reason (`docs/SECURITY.md`, "Dependencies").
- Your browsing history and sessions were plain files anyone with the disk could read:
  `history.sqlite`, a plain SQLite file (0644, in a 0700 directory), and
  `sessions/*.toml`; a work machine's scanners flag exactly that. They now live in one
  encrypted file, `~/.ermine/store.db` (SQLCipher 4, CommonCrypto on macOS; a random
  32-byte key in the login keychain, service `dev.dhishumb.ermine`, account `db-key`, or
  in the Secret Service on Linux; no key file). The first start moves the plain history
  and session files in (`sqlcipher_export`, an integrity check and the row counts, the copy
  opened with the key read back from the keychain) and only then deletes them with their
  `-wal`/`-shm`; a crash halfway leaves the plain file and the next start finishes; the
  log gives counts only. The never-save list for passwords (`passwords-never`) moves in
  too. Without a readable key the store stays closed for the run (history and sessions
  off, the statusbar says why and how to restore it); Ermine never falls back to plain
  text and never makes a new key over an existing store. Reading and writing cost little:
  loading 5000 visits takes 6 ms instead of 3 ms, on the history thread, and the store
  opens on a thread of its own while Chromium starts, so the first page is not later.
- Chromium kept a history of its own in the profile (`cache/cef/default/History`, plain
  SQLite with every URL and title, plus `Top Sites`, `Favicons` and the predictor's
  table), which Ermine never used. It is turned off (`history.saving_disabled`), and those
  files are deleted at every start, so what earlier versions let it record goes too.
- `install.sh` replaced the bundle first and found out later: it stopped a running Ermine,
  swapped the bundle and restarted it, so a new build that could not read the store key
  would have come back with no history and no sessions, and the old one was gone. It now
  stages and signs the new bundle next to the installed one and runs `ermine store
  unlock` with it in the foreground before anything else, which proves the new build
  reads the key (or makes it, on a first install), tries the migration of a 1.x history on
  an encrypted copy and prints what it will move. A build that cannot read the key
  replaces nothing and a running Ermine keeps running. After the swap the old bundle stays
  aside until the new Ermine answers over RPC that its store is open; if it does not, the
  installer quits it, puts the old bundle back and starts the old Ermine on the same
  windows.
- Before a migration moves plain files into the store and deletes them, Ermine keeps what
  it moves as `store.db.pre-<version>`, encrypted with the store's key and 0600 (the two
  newest stay): renamed over `store.db`, it is the store as that migration made it. No
  plain copy is ever kept.
- The browser never waits on a Keychain dialog. Its first read of the store key happens
  before Chromium starts, with dialogs off and for at most 3 seconds; a build the Keychain
  has not been told to trust opens with its store closed and says `run in a terminal:
  ermine store unlock`. Started from a terminal, Ermine reads the key there, where a
  dialog has someone in front of it, and hands it to the detached browser through a pipe;
  `:restart` hands its key to the new process the same way. On Linux the browser waits for
  the Secret Service at most 30 seconds before it goes on with the store closed.

### Upgrading

- History and sessions move into the encrypted `store.db` at the first start of 2.0:
  `history.sqlite`, `sessions/<name>.toml` and `passwords-never` are gone after it (they
  are kept, encrypted, in `store.db.pre-2.0.0`). A userscript or tool that read
  `history.sqlite` (or copied it to qutebrowser) finds nothing; there is no plain-text
  history any more. A session file you edit by hand or drop into `sessions/` is still
  taken in (and deleted) at the next start or session command, so write one there to load
  it; Ermine no longer writes them. An older Ermine started after 2.0 sees no history and
  no sessions (it does not read `store.db`), and its plain `history.sqlite` is merged in
  by the next 2.0 start.
- Upgrade with `install.sh --upgrade` as before. With 1.x running, it shows what will
  move (`dry run: history.sqlite (N visits, M pages), K sessions -> store.db`), saves the
  windows, and 2.0 opens on them with the history moved in; no Keychain dialog comes up,
  since 2.0 makes both its Keychain items. From 2.0 on every upgrade shows up to two
  dialogs while `install.sh` runs, "ermine wants to use your confidential information
  stored in dev.dhishumb.ermine": one for the store key (`db-key`) and one for the cookie
  key (`cookies`). Choose Always Allow (it asks for your login password) and Ermine's own
  start never asks. A build you start without the installer (from a source tree) opens
  with its store closed until you run its `ermine store unlock` in a terminal.
- On macOS the cookies of the profile become unreadable once: they were encrypted with the
  mock key, and the new key is a new one. Chromium drops them, so every site asks you to
  sign in again once (Entra ID sign-in through the system's SSO extension usually signs you
  in by itself). The first start adds the Keychain item `dev.dhishumb.ermine` / `cookies`.
- Moving to a new Mac: Migration Assistant brings the keychain and the store opens; a Mac
  set up afresh does not, so run `ermine store export FILE` before, or set up a recovery
  key. The Chromium profile (cookies, site sign-ins) does not move either way.
- `install.sh` makes the `ermine-codesign` identity for codesign only; one made by an
  earlier install keeps working, and you narrow its private key's access to codesign once
  in Keychain Access (the key's Access Control tab: remove every application but
  `codesign`).
- File modes in `~/.ermine` change to 0600/0700 at the first start, and stay so.
- `ermine.log` and `cache/cef/cef.log` keep the last hour (errors a day) instead of
  everything since the start; `ermine.log` is appended to, not rewritten at each start.
- Chromium's component updater is off (`chromium.components.enabled`): Widevine is not
  downloaded, so DRM video (Netflix, Spotify's web player) does not play until you set it
  to `true`; the CRLSet and the Certificate Transparency log list stay as built into
  Ermine's CEF.
- The Chromium update check is off: set `chromium.update_check.enabled = true` to have the
  statusbar and `ermine://version` say again when Chrome has a newer stable release.
- A netrc `default` entry no longer answers any host, and netrc no longer answers a server
  over plain http (other than this machine): those sign-ins ask in the statusbar.
- `{url}`, `{url:pretty}` and `{url:yank}` no longer contain the URL's password.
- On Linux, with `spellcheck.languages` empty and no dictionary downloaded yet, nothing is
  spell-checked until you name a language.

## [1.18.2] — 2026-11-05

### Fixed

- Processes Ermine started stayed behind as zombies (`<defunct>` in `ps`). A detached one,
  `:spawn -d` or the `open`/`xdg-open` behind `:download-open`, was never waited for, so
  each stayed until Ermine quit; a `:spawn` or userscript that left a background job
  holding its output (`cmd &`) stayed until that job ended, as Ermine reaped it only once
  its output closed; and on Linux a `secret-tool` that stopped reading the password it was
  handed stayed too. Detached processes are now reaped on a thread, a `:spawn`'s reader
  learns of the exit from the process itself (a pidfd on Linux, a kqueue on macOS) and
  reaps it at once while it goes on reading the output, and a failed `secret-tool` call
  reaps its process. A scripted run (`:spawn`, `:spawn -u`, two `:spawn -d`, a
  backgrounding `:spawn`, six tabs opened and four closed, quit) left 3 zombies, two of
  them for the whole session; now none, sampled every 50 ms. Chromium's own helpers were
  never among them.

## [1.18.1] — 2026-11-05

### Fixed

- On macOS, quitting while the machine was busy (a build running, say) took 10 s and
  ended with exit status 2 and "Teardown watchdog expired; recording dump and
  terminating." in the log, for `:quit`, `:restart` and the hot swap of
  `install.sh --upgrade` alike (about two of three upgrades in our checks). Chromium does
  its chores (opening its databases, writing preferences, cookies and the cache) on
  threads of the lowest priority, which macOS runs only on the efficiency cores and only
  with CPU to spare; at shutdown Chromium waits for those threads, and for the network
  service process, whose own such threads must finish its writes first. With every core
  busy they never ran, Chromium's teardown watchdog (new in Chromium 156) ended the browser
  after 10 s, and the network service, its writes still pending, outlived it by 15 s and
  more, while the new Ermine of an upgrade was already starting on the same profile.
  When Ermine quits it now raises every thread of the browser and of its helper processes
  to the priority of work you wait for, and lifts the App Nap stand-in Chromium puts on
  the renderers of hidden tabs, so Chromium's shutdown takes 40 to 50 ms with every core
  busy, as on an idle machine: 10 of 10 quits under load ended with status 0 and no
  helper left behind, where all 10 had hit the watchdog before.

## [1.18.0] — 2026-11-04

### Added

- A bookmark picker that opens a bookmark by its keys. Opening one by keyboard meant
  `Sb` for the list page, then `f` and a hint label, or typing a name into `gb`'s
  completion. `<Space>b` (`:bookmark-jump`) now lists the top level above the statusbar:
  folders first, then a Quickmarks folder and the bookmarks, each with a short label
  before its title and host. Typing a label opens that bookmark at once, with Shift in a
  new tab (or every pick, with `-t`; `-b` and `-w` as for `:bookmark-load`); a folder's
  label shows that folder and Backspace goes back up; Escape closes without going
  anywhere. Characters that are no label (or `/` first) filter every bookmark below by
  title and URL, numbered, and a number opens the match. Labels are made from
  `hints.chars` in list order, as hints are; `:bookmark-key KEY` (or **key** on
  `ermine://bookmarks`) gives a bookmark one of its own that stays when others are
  added. Keys are unique per folder and no key may begin another there, so a clash is
  refused with the bookmark it clashes with; a move into a folder where the key is
  taken is refused too, and deleting a folder drops the moved bookmarks' clashing keys.
  `ermine://bookmarks` shows every bookmark's keys before its title.
  `Sb` still opens the list, as in qutebrowser.

### Upgrading

- `bookmarks.toml` gains an optional `key` per `[[bookmark]]`, written only for
  bookmarks that have one, so a file without keys is unchanged. Earlier versions read a
  file with keys (they ignore keys they do not know) but drop the keys when they write
  it. RPC's `bookmark` object has a `key` (`null` without one).

## [1.17.0] — 2026-11-04

### Added

- Hints, `frame-focus` (`]f`/`[f`), scrolling, `gi`/`gI`, `:insert-text`, caret mode and
  `yank selection` reach frames of the page's site but another origin
  (`www.example.com` framing `app.example.com`). Such a frame runs in the page's renderer,
  so it has no DevTools session of its own, and the page's JavaScript cannot enter it:
  `frame-focus` skipped it, `j` scrolled the page around it, hints left its links out and
  `gI` never found its field. Ermine now calls into the frame's own document by its frame
  id, the way it calls into a cross-site frame through its session, and a cross-site
  frame nested in such a frame is reached too.

### Changed

- Ermine's page code runs in a JavaScript world of its own. Its helpers lived on the
  page's `window` (`__ermine_insert`, `__ermine_hints`, `__ermine_scroll`, `__ermine_pw`,
  a tag on every `<iframe>` after a hint), so any page could tell it runs in Ermine,
  undoing part of the fingerprinting protection, and could replace them: a page that
  defined `__ermine_hints` first had its own code answer Ermine's hints, and one that
  logged `__ermine:focus:click` switched Ermine into insert mode. Now hints, caret mode,
  scrolling, the frame map, the editor, the insert-mode, sign-in and password scripts and
  the user stylesheet run in an isolated world: the page shares their DOM but sees none
  of their globals, cannot call or replace them, and the DOM functions they use are the
  browser's whatever the page changed. Their reports carry a secret of the run that a
  page cannot read, so a page's look-alike console messages do nothing. Two scripts stay
  in the page's world because they change what the page's own calls do: the
  fingerprinting protection and the clipboard guard, which now also leave no global and
  whose wrapped functions read as the browser's own. RPC `js.eval` still runs in the
  page's world (scripts read the page's globals there). No `Runtime.enable` (pages detect
  it); the first call into a document costs one DevTools round trip more, later ones as
  many as before. A change of `content.safety.clipboard` now applies to pages loaded
  after it, as `content.fingerprinting` does.

## [1.16.0] — 2026-11-04

### Added

- Saved passwords. Ermine had no password manager: every sign-in was typed, or filled
  from `pass` through the example plugin. Now a submitted login (a form with a filled
  password field, a form-less sign-in whose button sends a request, the username and
  password pages of a two-step sign-in) is followed by "Save password for amy on
  example.com? (y/n, N: never for this site)" in the statusbar; `y` keeps it in the
  system's secret store, the macOS Keychain or the Linux Secret Service (GNOME Keyring,
  KWallet, through `secret-tool`), never in a file of Ermine's. `<Ctrl-Shift-L>`
  (`:password-fill`, in normal and insert mode; `-u` the username only) fills the login
  form, asking which login when a site has several, with the field's native setter and
  `input`/`change` events so React and Angular forms take the values. `:password-save`
  saves a form on demand, `:password-delete` and `ermine://passwords` (origins and
  usernames, never passwords, with delete links) remove logins, `:password-never` and
  `N` keep a site from asking. A login belongs to its origin (scheme, host, port), taken
  from the browser, not the page: it fills only a frame of exactly that origin, a frame
  of another site in a page gets its own logins and never the page's, and nothing is
  filled before you press the key, so an invisible form collects nothing. Nothing is
  offered in private windows or on `http://` pages of other machines. `passwords.save`
  (`true`) turns the question off, per site too. The page script sends the browser only
  "a login was submitted"; the values travel through DevTools and appear in no console
  message, log line or RPC event (docs/SECURITY.md, "Saved passwords"). No process or
  thread is added; a store call runs on a short-lived thread, since a keychain may wait
  for an unlock dialog.


- Keys typed into a page or a prompt reached the log: at `RUST_LOG=ermine=debug` the key
  parser wrote every character typed in insert mode ("giving up with 'p'"), the key
  latency line carried each key's code and the chrome's line each character of an HTTP
  sign-in prompt, and at trace level the page key line had the key itself, so a password
  typed into a field could be read back from `ermine.log` or `ermine://log`. In insert,
  passthrough and prompt mode the log now shows `<text>` for typed characters at every
  level; bindings (Ctrl, Alt or Meta chords) and named keys stay visible for debugging,
  and the latency lines keep their timing. A DevTools answer is no longer printed in the
  trace of browser events either.

## [1.15.0] — 2026-11-04

### Added

- Keyboard access to frames. With `<Tab>` bound to tab switching (as the config template
  suggests) there was no way to move the keyboard into a frame: `j`, `<Ctrl-d>` and `gg`
  scrolled the page around an embedded mail list or a Jira gadget, and hints did not
  reach into frames of other sites at all. `]f` (`:frame-focus`) now moves the focus
  into the next frame on screen, `[f` into the previous one, in the page's order, frames
  of other sites and frames inside frames included (tiny and hidden ones skipped); past
  the last it comes back to the page, and `gF` (`:frame-focus main`) goes there at once.
  The frame is outlined for 0.6 s and the statusbar names its host. Scrolling, `gi`,
  `gI`, `:insert-text` and `:yank selection` act in the frame the focus is in, however it
  got there (the command, a click, a followed hint); a frame with nothing to scroll
  passes the scroll on to the page around it. Each document with a renderer of its own
  describes the frames it can see and Ermine puts the descriptions together through the
  frames' DevTools sessions; a key in a frame of another site costs a second DevTools
  round trip, and a page without such frames scrolls exactly as before.
- Hints in frames of other sites: `f`, `F`, `;y`, `;o`, `gi`, `;c` and the other targets
  label and follow links, buttons and fields there too (an embedded video's controls, a
  card form, a portal's web parts), placed at the frame's offset in the page and clipped
  to the part of it on screen; a followed link is clicked where it is, which Chromium
  routes into the frame. The frames are asked in parallel with the page, and one that has
  not answered 0.1 s after the page did is left out, so a hung frame cannot hold the
  labels up; a page without frames of other sites is hinted as before (same call, same
  labels).

### Changed

- With the focus in a frame of the page's own site, `j`/`k`, `<Ctrl-d>`, `gg`/`G` and
  `scroll-to-perc` scroll that frame instead of the page, and `gI`, `gi` and
  `:insert-text` take its field first (they used the page's), as a browser does once
  you clicked into a frame.

### Fixed

- A `config.toml` of your own never showed the plugins. Since 1.13.0 the starter
  `config.toml` lists the bundled plugins and how to turn them on, but Ermine writes the
  starter only when there is no `config.toml`, so everyone who had one got the plugin
  lines only in `config.example.toml`, a file nobody opens. At the first start of this
  version a `config.toml` without the plugin section gets it, once: every line a comment,
  so nothing changes until you uncomment one, placed above your first `[table]` so an
  uncommented `startup = [...]` is still a top-level key, and nothing else in the file
  touched. A file that has a `startup` key or an `extras.enabled` line already is left
  alone, and so is one that does not parse (until it does). `config-offered` in the home
  directory records the offer, so the section does not come back once deleted.
  `config.example.toml` still has the whole template, and `extras.toml` is still written
  (every key commented out) when it is missing.
- `:config-edit` (and `edit-text`, `edit-url`) with a terminal editor in Ghostty asked
  "Allow Ghostty to execute ...?" over the editor, and Allow ended the editor's window.
  Ermine started Ghostty as `open -na Ghostty.app --args -e nvim FILE`; macOS hands an
  app every argument that names an existing file as a document to open, and Ghostty
  (since 1.2.0, a security fix) asks before it runs such a document and then runs it in a
  tab of its own, which failed on the config file. Ghostty 1.4.0 skips the paths after
  `-e` only when the path macOS reports matches the one passed. The editor now goes to
  Ghostty as one `--initial-command` line, so no argument is a path, and its window starts
  in the file's directory instead of the home directory, so an editor plugin that looks
  through its working directory does not make Ghostty ask for the Documents, Desktop or
  Downloads folders. `open -W` still returns when the editor exits.
- `<Escape>` did not close the dropdown of a search field you had clicked into (an
  intranet's "Quick links / top searches" panel, most site search boxes). The click put
  you in insert mode, and insert mode's Escape only left the mode: the page never saw the
  key, so the panel stayed open until a second Escape, which nothing on screen asked for
  (1.6.0 sent normal mode's Escape to the page and kept insert mode's, as qutebrowser
  does). Insert mode's Escape now leaves the mode and then reaches the page as the real
  key, the way normal mode's does, so one Escape closes the panel however the page checks
  for it (`key`, `keyCode`, `which`, keydown or keyup, on the field or the document,
  trusted events only). The mode is left before the page sees the key, so a page that
  keeps Escape to itself cannot hold you in insert mode. `<Ctrl-[>` leaves insert mode
  without the page seeing a key.

### Upgrading

- `<Escape>` in insert mode reaches the page after it leaves the mode, as it does in
  normal mode since 1.6.0 (see Fixed): what Chrome does on Escape now happens too, so a
  search field (`type=search`) may clear itself and an inline editor (a wiki's or an issue
  tracker's) may cancel its edit. To leave insert mode without the page seeing a key, use
  `<Ctrl-[>`, or bind another key to `mode-leave` in `[bindings.insert]`.

## [1.14.0] — 2026-11-04

### Added

- Fingerprinting protection, as Brave's. With third-party cookies blocked a site could
  still recognise Ermine across sites and visits by what its scripts read: the pixels of
  a canvas or WebGL drawing (they differ by GPU, driver and fonts), the samples of an
  audio render, the GPU's model in WebGL's renderer string, the number of cores, the
  memory and the exact browser and system versions; Cover Your Tracks called the
  fingerprint unique. `content.fingerprinting` (`standard` by default) now runs a script
  first in every document, frames of other sites included, that adds a little noise to
  canvas, WebGL and audio readback (on a copy: what is drawn and played stays), leaves the
  GPU's model out of the renderer, reports a value at or below the real one for cores and
  memory, and the client hints without minor version numbers. The noise is the same for
  one site in all its tabs and frames and different for every other site, and its key is
  new at every start and per private window, so a site sees a stable browser and two
  sites cannot match their notes; Cover Your Tracks now says "your browser has a
  randomized fingerprint". `strict` also gives WebGL a generic vendor and renderer, the
  window's size as the screen's, no `navigator.getBattery` and one media device per kind
  before a permission; `off` injects nothing. Per site through `[[pattern]]`, matched on
  the page in the tab; `ermine://security` shows each open page's level. No process or
  thread is added, memory and new-tab time are unchanged (`perf.py --ab`); the script
  costs about 0.2 ms per document, 0.6 ms where V8 compiles it afresh (the WebGL part is
  installed when a page first makes a WebGL context, since preparing Blink's WebGL
  interfaces in every document cost 1 ms). Workers, fonts and WebGPU are not covered
  (docs/SECURITY.md).

### Upgrading

- `content.fingerprinting` is on (`standard`) for every site: canvas, WebGL and audio
  data that pages read back carry a little noise, and pages see fewer cores, less memory
  and shorter version numbers than before. A site that checks exact pixel values can
  misbehave; `"content.fingerprinting" = "off"` in a `[[pattern]]` for it, or globally,
  restores the old behaviour.

## [1.13.1] — 2026-11-04

### Fixed

- Caret mode in frames and web components. `v` always started in the page's own text:
  with the focus in a frame (an embedded article, a comment widget) the caret went to the
  page around it, a search match inside a frame was lost, and text inside a web
  component could not be started in or have its caret drawn. Caret mode now starts in
  the document the focus is in, a frame of the same site (nested ones too) or of another
  site (its own renderer, reached through the frame's DevTools session, looked up in about
  2 ms), and draws the caret there; moves and selections stay in that document and
  `yank selection` copies from it. Text in open shadow roots starts, moves and draws like
  any other (Chromium reports a selection there as sitting next to the component, so the
  ends are read from the composed range). A selection still stops at a component's edge
  while it grows, which is Chromium's rule. Each key in caret mode now sends the page only
  its move instead of the whole caret script with the move appended, which V8 parsed anew
  on every key: a move reaches the screen in about 0.65 ms against 0.73 before
  (`perf.py --ab`, four rounds).
- Spell checking on Linux. Misspelt words were never underlined: Chromium checks with a
  Hunspell dictionary it downloads for each language named in its `spellcheck.dictionaries`
  preference, and with `spellcheck.languages` left empty (the default) nothing named one,
  since in Chrome its language settings fill that list and CEF has none. An empty
  `spellcheck.languages` now stands for the regional languages of
  `content.headers.accept_language` (`en-US` by default), else the locale's; the
  dictionary downloads on first start (`cache/cef/Dictionaries`), misspelt words are
  underlined and a right click offers corrections and "Add to dictionary". macOS was not
  affected: its system spell checker needs no dictionary.

## [1.13.0] — 2026-11-03

### Added

- The example plugins ship with Ermine and the starter `config.toml` names them. They
  lived only in a source checkout (`examples/`), so a user who installed a release had
  no `:tab-search`, `:pass` or `:reader` to turn on, and the config Ermine wrote did
  not mention them or `ermine-extras`. The bundle now carries `tab_search.py`
  (`:tab-search` on `,/`, `:tab-dedupe`), `pass_fill.py` (`:pass`), `reader.js`
  (`:reader` on `,r`, `:summarize`) with the Python and Node SDKs in `plugins/`
  (`Ermine.app/Contents/Resources/plugins` on macOS, `~/.local/lib/ermine/plugins` on
  Linux), and `ermine-example-tabs` (`:tab-sort`, `:tab-count`) next to `ermine`. The
  starter `config.toml` has a Plugins section: `extras.enabled` with what `:jump`,
  `:prs` and `:term` do, and a commented `startup` list with one line per plugin, its
  installed path, keys and what it needs (python3, node, `pass`, `ANTHROPIC_API_KEY`).
  They stay off until uncommented: on macOS a missing `python3` is a stub that pops up
  the Xcode tools installer.
- `~/.ermine/config.example.toml`: the starter `config.toml` as the running Ermine would
  write it, rewritten at every start when it differs. Ermine never changes a
  `config.toml` that is yours, so sections added since you got it (such as the plugins)
  never reached you; this file shows them, to copy from.
- A starter `~/.ermine/extras.toml` when there is none: every setting of the bundled
  `ermine-extras` (`github.host`, `repos.roots`, `repos.clone_root`,
  `terminal.command`) commented out at its default with what it does. Finding them
  meant reading `extras/README.md`.

### Fixed

- Insert mode in frames of other sites. Focusing a text field inside a frame from another
  site (a Stripe card form, Disqus comments, a sign-in embedded from elsewhere) did not
  enter insert mode, so the letters typed into it ran normal-mode bindings: `d` closed the
  tab. Under site isolation such a frame runs in a renderer of its own, and the page
  scripts Ermine installs through the tab's DevTools session (among them the one that
  reports focus) never reached it. Ermine now attaches to each such frame as it starts
  (DevTools auto-attach, the frame waiting until its scripts are in, 1 to 10 ms) and
  installs the same scripts there. Each document now reports focus only while it holds
  it, so the page's and the frame's reports, which come from two processes, cannot race:
  moving from a field of the page into a frame's field keeps insert mode, a click on the
  page outside the frame leaves it.
- `content.user_stylesheets` applied only to the pages open when it was set: the style
  was added before a new page had any element to hold it, so every page loaded later
  went without. It now goes in as soon as the page has one.
- Find in page across windows. There was one search for the whole browser, so a `/` in a
  second window took over the first window's: `n` back in the first window waited three
  seconds for an answer that never came ("search: no answer from the page") and then
  started over at the first match, `:search` without text could not clear the first
  window's highlights, and a `command.run` waiting for a search in a window that closed
  was answered only by the timeout. Each window now has its own search, as each has its
  own find bar in Chrome: `n`/`N` go on with the search of the window they are pressed
  in, and `:search` clears that window's highlights.
- A restored session with three windows or more brought the windows that were not active
  back in another order, a different one at each restore (`:session-load`, `:restart`,
  `install.sh`'s upgrade). The restore opened the last saved window first, and Ermine
  listed and saved its other windows in the order of an internal list that every focus
  change reshuffles. Windows are now listed (`window.list`, `tab.list`) and saved as the
  active one, then the others in the order they were opened, and a restore opens them in
  that order with the active one last: they come back as they were saved.
- An open `ermine://` page kept the old theme's colours after a theme change until it was
  reloaded: a click on `ermine://themes` recoloured the chrome and that page, but the start
  page, the settings and every other open Ermine page in any window stayed as they were.
  A page takes the theme's colours when it is drawn, and nothing told the open ones. When
  `colors.theme` changes what the pages look like, Ermine now replaces the theme style in
  every open `ermine://` page, in every window, private ones too; the pages are not
  reloaded, so their scroll position and what you typed in them stay put.
- Two pane or tab focus commands in quick succession (`:tab-select 1.1` then
  `:tab-select 1.3`, both in one command line or a binding, a script driving Ermine)
  could leave the focus on the first pane, or flip it there and back. Chromium reports
  that a view got the keyboard some time after Ermine gives it, and Ermine took the late
  report for the first pane as a click into it. A report for a pane Ermine focused less
  than half a second ago and has moved on from is now ignored, and the keyboard goes back
  to the focused pane. Seen on Linux: the smoke test's `:tab-select 1.3` check failed
  once in six runs on the GL path, and with both commands on one line the focus flipped
  back and forth every time.

### Changed

- The fake sign-in check, the clipboard guard, `content.user_stylesheets` and greasemonkey
  scripts reach frames of other sites too; 1.12.0's checks missed a fake Microsoft
  sign-in or a "paste this command" trap embedded from another site. A warning about
  such a frame names the frame's host, which Continue once and Always allow apply to,
  and the page under "In a frame of". Greasemonkey's `@noframes` keeps a script out of
  every frame as before, and no user script runs in Chromium's own frames (the PDF
  viewer). Hints still do not reach into frames of other sites.

### Upgrading

- Ermine now writes two files into its home directory: `config.example.toml` (at every
  start when it is out of date; never read) and `extras.toml` (once, when it is
  missing; all comments, so the defaults hold). `docs/INTERFACES.md` lists both. The
  bundle has a `plugins/` directory and an `ermine-example-tabs` executable.

## [1.12.0] — 2026-11-03

### Added

- Phishing and malware warnings. Ermine showed whatever a link led to: a phishing page on
  a known list, a domain one letter off your bank's, a copy of Microsoft's sign-in on
  someone else's server, a page whose "I am not a robot" button put a PowerShell command
  on the clipboard. Chrome and Brave warn through Google Safe Browsing, which sends
  Google what you visit; Ermine now checks four things itself, on your computer, and
  stops the page with a warning page (`ermine://warning`) that says what it found and
  offers Go back, Continue once and Always allow this site:
  - `content.safety.lists`: sites on malware-filter's phishing list and its list of
    URLhaus's online malware URLs, downloaded with `:adblock-update` and when they are a
    day old, held in 1.3 MiB (8 bytes an entry). Frames and files from a listed host are
    cancelled silently.
  - `content.safety.lookalike`: a domain whose letters pass for another's
    (`rnicrosoft.com`, `g00gle.com`, a Cyrillic `а` in `pаypal.com`), that mixes
    alphabets, or that is one letter from a name of six letters or more, compared with
    about 150 commonly impersonated domains, the sites you visited five times or more and
    `content.retention.keep`. A domain you visited before is never warned about.
  - `content.safety.signin`: a page dressed as Microsoft's sign-in (two of its form,
    files from its sign-in servers, its logo and its title, one of them the form or the
    files) on a host that is not Microsoft's, before you type. Microsoft's sign-in hosts,
    Okta, ADFS and the hosts in `content.safety.signin_hosts` (your organisation's own)
    are never warned about.
  - `content.safety.clipboard`: a page writes the clipboard only while you interact with
    it, and a command for the Run box or a terminal it copies is taken back with a
    warning, unless the page shows that command (a copy button next to `curl ... | sh`
    on rustup.rs or a README) and it carries no "I am not a robot" comment.
  `content.safety.allow` lists hosts no check stops ("Always allow" adds to it).
  `ermine://security` lists the run's warnings and the lists' state; RPC sends a
  `security.warning` event for each. docs/CONFIG.md, "Phishing and malware warnings",
  has the details.

### Upgrading

- Ermine downloads the phishing and malware lists (about 15 MB from
  malware-filter.gitlab.io) after the first page of a start loads when its copy is more
  than a day old, and `:adblock-update` downloads them too; `"content.safety.lists" =
  []` stops both. A page can no longer write the clipboard without a click or key just
  before (Chromium allowed it while the page had the focus); `content.safety.clipboard
  = false` restores that, also per site.

## [1.11.0] — 2026-11-03

### Added

- Colour themes. Ermine had one look, dark, with its colours written into the code, so
  a light desktop or a favourite palette could not change it. `colors.theme` picks one
  of eight: `ermine` (the look Ermine always had, and the default), `light`,
  `catppuccin-mocha`, `catppuccin-latte`, `gruvbox-dark`, `gruvbox-light`, `nord` and
  `tokyo-night`. A theme colours the tab bar, the status bar, the completion menu, the
  keyhint sheet, prompts, messages, the hint labels, pane borders and the `ermine://`
  pages; it applies at once, with no restart. `ermine://themes` shows every theme with a
  strip of its colours and switches with a click; `:set colors.theme <Tab>` completes
  the names. docs/CONFIG.md, "Themes", has the details.
### Changed

- qutebrowser's colour settings for the chrome take effect: `colors.tabs.*`,
  `colors.statusbar.*` (a bar colour per mode, the mode's label, the URL),
  `colors.completion.*`, `colors.prompts.*`, `colors.messages.*` (per level) and
  `colors.keyhint.*`. Ermine accepted them for qutebrowser configs but drew its own
  colours. A value you set wins over the theme, so a theme paints only what you left
  alone. Those Ermine has nothing to draw with (the tab load indicator, the progress bar,
  the completion scrollbar and match colours, hovered-link and error URL colours, the
  prompt border, tooltips, context menus) still have no effect and still warn.

### Fixed

- `ermine://` pages did not load in private windows (`ERR_UNKNOWN_URL_SCHEME`), so a new
  private window opened on a blank error instead of the start page, and `ermine://help`,
  `ermine://themes` and the rest failed there. A private window has its own Chromium
  request context, and Ermine registered its page handler only on the shared one; each
  private context now gets it too.

### Upgrading

- A config that sets `colors.tabs.*`, `colors.statusbar.*`, `colors.completion.*`,
  `colors.prompts.*`, `colors.messages.*` or `colors.keyhint.*` (a qutebrowser
  `config.py` carried over, `autoconfig.toml` from `:set`) now changes how Ermine looks;
  `ermine://themes` lists the colours you set. Remove them to get the theme's.
  `#aarrggbb` colours are read in Qt's order (alpha first) everywhere, also in
  `colors.webpage.bg` and `colors.downloads.*`, which took the first six digits.

## [1.10.0] — 2026-11-02

### Added

- Tracking parameters are taken out of links. Ads, social sites and mail campaigns add
  click ids to the links they hand out (`fbclid`, `gclid`, `msclkid`, `mc_eid`, ...), so
  the site you land on and the network that placed the link can tell where you came from.
  `content.tracking_params` lists the parameters Ermine removes from a page's or frame's
  URL before the request goes out, as Brave's query filter does; the default is Brave's
  list. The request is redirected to the clean URL with its other parameters, their order
  and encoding, and its fragment exactly as they were. `utm_*` tags stay unless you add
  `utm_*` (an entry ending in `*` is a prefix); a `[[pattern]]` list replaces the global
  one for a site, `[]` keeps everything there. Logged at debug level: `stripped fbclid
  from ...`.
- `content.https_upgrade` (on): a page asked for as `http://` is loaded over `https://`
  first and falls back to `http://` when that fails. Chromium's HTTPS-Upgrades did this
  already in CEF; the setting turns it off everywhere or, by `[[pattern]]`, for a host
  (Chromium's `HttpsUpgradesEnabled` and `HttpAllowlist` policy preferences).

### Changed

- A host that fell back from https to http is tried over https again after a restart.
  Chromium remembered it for 15 days, so a site that gained https kept loading over
  http; Ermine now empties that list at every start.
- Third-party cookies are blocked. `content.cookies.accept` defaulted to qutebrowser's
  `all`, so every site a page embeds (ad and analytics frames, scripts, pixels) kept its
  cookies there and could follow you from site to site. The default is now `no-3rdparty`,
  as in Brave and Safari: a page's own site keeps its cookies, the sites it embeds get
  none. Sign-ins that run in a frame of another site still work where you allow it:
  `[[pattern]]` with `"content.cookies.accept" = "all"` lets the pages of that site
  embed third-party cookies (a cookie exception on the top-level site, the one Chrome's
  "Allowed to use third-party cookies" list writes; CEF's own call can only key an
  exception on the embedded site, so Ermine writes Chromium's preference itself, once per
  config change). docs/CONFIG.md, "Third-party cookies", has the recipe for Microsoft
  Teams, Outlook and SharePoint.

### Fixed

- An `http://` page whose host has an https server with a bad certificate asked
  "Certificate error ... Load anyway?" instead of loading over http. Chromium tries such
  a page over https first and falls back on any error, but CEF hands the certificate error
  to Ermine first, and Ermine asked. A certificate error on a navigation Chromium upgraded
  now fails the https attempt, and the `http://` page loads; a server's own redirect to a
  bad certificate still asks.
- Private windows let third-party cookies through even with `content.cookies.accept =
  "no-3rdparty"`. Every page and frame loaded there wrote a per-origin "allow cookies"
  exception, and Chromium takes any exception as the user's choice for that origin,
  third-party blocking or not. Ermine no longer writes an exception that only repeats
  the default.

### Upgrading

- `content.https_upgrade` is new and on, which keeps the upgrade Chromium already did;
  `false` (globally or for a site) loads `http://` pages as asked.
- Navigations lose the tracking parameters in `content.tracking_params` (Brave's list of
  click ids). A site that reads one of them on purpose gets its own list by `[[pattern]]`
  (`"content.tracking_params" = []` keeps them all there).
- Third-party cookies are now blocked by default. A site whose sign-in runs in a frame of
  another site (Microsoft Teams, Outlook web, SharePoint) may ask you to sign in again or
  loop: allow third-party cookies on its pages with a `[[pattern]]`, as in
  docs/CONFIG.md, "Third-party cookies", or set `"content.cookies.accept" = "all"` to
  keep the old behaviour everywhere.

## [1.9.0] — 2026-11-02

### Added

- Ermine can forget the sites you do not want to keep. Until now every site's cookies,
  storage and history stayed until you cleared them by hand, all at once. With
  `content.retention.forget_after = 30`, a site's cookies, its site storage (local
  storage, IndexedDB, Cache Storage, service workers, what its frames stored under other
  sites), its history rows and its closed tabs in the undo list are forgotten 30 minutes
  after its last tab closed, unless
  `content.retention.keep` lists it (`github.com` keeps github.com and its subdomains).
  Cookies of sites that were never a page of their own (trackers in frames) go once they
  have not been read for as long. At startup, and when the setting is turned on, sites
  not kept whose last visit is older go at once. Brave forgets the sites you mark; this
  forgets every site but the ones you mark. Each wipe is timed for the next site due (no
  polling) and logged as `retention: forgot example.com (cookies 4, storage, history 12)`;
  `ermine://retention` lists the keep list, what is pending with the time left and what
  went, and `:retention-forget [DOMAIN]` forgets now. The default, `0`, forgets nothing.
  `docs/CONFIG.md` has a recipe for corporate sign-in (keep `microsoftonline.com`,
  `office.com` and the company's domains, or every wipe signs you out).

### Fixed

- The first page of a new tab or pane was not recorded in the history when its URL was
  already in Chromium's form (`ermine https://example.com/`, `:open -t` of a link copied
  from the address bar, `ermine-cli open`): the history took a visit only when CEF
  reported a URL different from the one the tab was opened with. The first URL CEF reports
  for a browser is now a visit too.

## [1.8.0] — 2026-11-02

### Added

- `window.fullscreen`: every window opens fullscreen, the first at startup as well as new,
  restored and private ones (on macOS the system's full-screen mode, in its own Space).
  With `tabs.show = "switching"` (or `never`, and `xt` to bring the tab bar back) Ermine is
  all page.
- A starter `config.toml`. Ermine used to write a one-line header and leave the rest to the
  docs; a first start now writes a file of commented-out examples (fullscreen, the tab bar,
  third-party cookies, the JIT, search engines, Tab/Shift-Tab for tabs, a per-site
  setting), grouped and explained, so a setting is one deleted `# ` away. Every line is a
  comment: nothing changes until one is uncommented. A `config.toml` that is only the old
  header (it holds nothing of yours) is replaced by it at the next start; any other file is
  left alone. `:config-edit` creates it too.

### Fixed

- Escape left fullscreen. Normal mode's Escape runs `fullscreen --leave`, which took the
  window out of fullscreen whatever had entered it; qutebrowser's `--leave` leaves only
  fullscreen a page asked for. It now does that (a video or slideshow element's fullscreen)
  and leaves the window's own fullscreen alone, which `window.fullscreen` needs.

### Upgrading

- `:fullscreen --leave` (and so Escape) no longer leaves window fullscreen entered with
  `:fullscreen` or the window's button; `:fullscreen` toggles it.

## [1.7.2] — 2026-11-02

### Security

- Ermine ran Chromium 156.0.8078.48 (CEF 156.0.14), which lacks the security fixes the
  156 branch has had since. It now runs Chromium 156.0.8078.80 (CEF 156.0.15, `cef` crate
  156.3.0), the newest CEF build, with those fixes; Chromium is where a hostile page
  attacks, so a stale one is Ermine's main real-world risk. No Ermine code changed.

## [1.7.1] — 2026-11-02

### Fixed

- Escape could close the browser. Since 1.6.0 a bare Escape in normal mode also reaches
  the page (so menus close), and a page that closes itself on Escape (`window.close()`)
  took its tab with it: Chromium lets a page close any tab with one history entry, and
  Ermine cannot refuse the close. With the last tab gone the window was left empty, which
  looked like Ermine had quit. Now a tab or pane a page closes is reopened at its URL, as
  qutebrowser does not let pages close tabs, unless `content.javascript.can_close_tabs`
  is set; a popup (a sign-in window posting back to its opener) still closes itself, and
  the focus goes back to its opener. A page that closes itself on load is reopened three
  times in 10 s, then the start page takes its place. A window is never left without tabs:
  `tabs.last_close` decides what replaces the last one.
- Caret movement was jerky. The view stayed put until the caret left it, then jumped to
  centre it (seven jumps of up to 735 px while `j` was held for 80 lines of Wikipedia),
  and animated those jumps on pages with `scroll-behavior: smooth`; the caret, fixed to
  the viewport, followed a page scroll a frame late. Now the view keeps three lines
  around the caret and scrolls by the least amount, as an editor does (the same 80 lines:
  34 scrolls, most of one line, 21 to 26 px), at once rather than animated; a jump far
  outside the view (`G`, a paragraph) is still centred. The caret is placed in page
  coordinates, so it moves with the text. A caret move takes 1 to 3 ms from the key to
  the next frame, as before.

### Upgrading

- A page can no longer close a tab it did not open as a popup: the tab is reopened. Set
  `"content.javascript.can_close_tabs" = true` for the old behaviour.

## [1.7.0] — 2026-10-30

### Changed

- Tabs of the same site share one renderer process by default
  (`qt.chromium.process_model = "process-per-site"`; it was `process-per-site-instance`,
  a renderer per tab, as in qutebrowser). Two tabs, the first split into two panes, now
  run in 8 processes and 126 threads instead of 9 and 139, in 282 MiB instead of 308; with
  a news page that embeds another site, 8 processes and 270 MiB instead of 10 and 325.
  Ten tabs of two sites took 366 MiB instead of 619. Sites stay apart (site isolation is
  on: a renderer only ever holds pages of one site). What it costs: a crash reloads that
  site's other tabs with it, and two busy pages of one site take turns on one renderer,
  so they can stutter briefly while both work.

### Upgrading

- `qt.chromium.process_model` defaults to `process-per-site`. For a renderer per tab as
  before (two busy panes of one web app side by side are smoother that way), set
  `"qt.chromium.process_model" = "process-per-site-instance"` and `:restart`.

## [1.6.0] — 2026-10-30

### Added

- Caret mode works without the mouse. The arrow keys did nothing useful in caret mode
  (they scrolled the page under the caret); they now move as `h` `j` `k` `l` do, and with
  Shift they start a selection and extend it, as in a text field (`selection-toggle --on`,
  new flag, starts one and never stops it). `;c` (`:hint text caret`) labels every block
  of text on the screen and puts the caret at the start of the one you pick, entering
  caret mode; `f` does the same from caret mode. `text` is a new built-in hint group
  (elements with text of their own) and `caret` a new hint target. `/` and `?` in caret
  mode search, and Return puts the caret on the match, selected, still in caret mode
  (they used to drop you into normal mode). The statusbar's caret mode help lists the
  arrows, `f` and `/`.

### Changed

- Fewer threads. Two tabs, the first split into two panes, ran 160 threads in 9 processes
  (177 after a minute idle); they now run 139 (154), in the same 9 processes, and the
  browser process went from 54 threads to 43. Chromium ran threads Ermine has no use
  for: a hang watcher in every process that reports to crash reporting and metrics CEF
  does not have (`EnableHangWatcher`; the GPU watchdog, which recovers a hung GPU, stays),
  a stack sampler in four processes for the same metrics (`--disable-stack-profiler`),
  and a libusb hot-plug listener in the browser that offers a WebUSB device's page while
  WebUSB itself is off (`WebUsbDeviceDetection`). Ermine's own threads in the browser
  process went from seven at idle (with `ermine-extras` running) to two: one thread now
  serves the RPC socket and all its connections instead of an accept thread plus a reader
  and a writer per connection, a process such as `ermine-extras` is watched by one thread
  instead of three, and the history database's thread exits after 20 s without a visit
  and starts again with the next. The sandbox, site isolation, the network service
  process and GPU acceleration are unchanged, and so is Chromium's spare renderer: without
  it a new tab took 125 to 240 ms instead of 20 to 37 ms. Against 1.5.1, interleaved
  (`tools/perf.py --ab`, three rounds): one tab 128 threads to 109, ten tabs 264 to 234;
  memory, startup, page loads, new tabs and keys the same.
  [Why does Ermine show several processes?](docs/GUIDE.md#why-does-ermine-show-several-processes)
  lists them and what can turn them down.
- The Chromium update alert at startup says what to do about it: nothing. It read
  "Chromium security update: 156.0.8078.80 is out, Ermine runs 156.0.8078.48" and left the
  question of how to update open; Chromium comes inside Ermine, so the update arrives with
  the next Ermine release, once a CEF build of that Chromium exists. The line now ends
  "Nothing to do: the next Ermine release brings it (ermine://version)".
- `<Escape>` in normal mode now also reaches the page. A menu, dropdown or popover that
  opened on a click stayed open whatever you pressed: the binding (`clear-keychain ;;
  search ;; fullscreen --leave`) took the key, and pages close those on an Escape keydown.
  The binding still runs first. Other modes keep their Escape: in insert mode it leaves
  the mode and the field never sees it, as in qutebrowser, so a menu that focused its own
  search field closes on the second Escape (or `<Shift-Escape>`).
- Caret mode starts where you are. It put the caret on the first text node in view, which
  on most sites is the navigation bar, and a selection made with the mouse was dropped on
  the first move. It now starts, in this order: from a mouse selection (selecting on from
  it), at the search match, where you clicked, at the focused link or element, else at the
  start of the first line of readable text in view, skipping navigation, headers, footers,
  sidebars and bars pinned to the top. The caret was a thin black bar, invisible on dark
  pages and under dialogs, and it did not follow text inside a scrolling box; it is now
  orange with a white and a black ring, drawn above dialogs, and scrolls into view inside
  scrolling boxes as well as the page.

### Fixed

- `<Escape>` left a search's box on the page in two cases. Cancelling the `/` line (or
  ⌘F) with Escape left the matches it had highlighted while you typed: the Escape only
  left the command line, and the next Escape found nothing to clear; cancelling now
  clears them, as closing Chrome's find bar does. A search continued in another tab or
  pane (`n` there) left the first page's active match highlighted for good, since the
  search now belonged to the other page; moving a search to another page now clears it
  on the old one. After `/word` Return `v`, Chromium focused a link that held the match,
  and the focus stayed after caret mode; caret mode now drops it.
- `V` (caret mode selecting by line) only entered caret mode and said "selection-toggle:
  This command is only allowed in caret mode, not normal": every command of a `;;` chain
  was checked against the mode the chain started in. Each is now checked in the mode it
  runs in, as qutebrowser does.

### Upgrading

- `<Escape>` in normal mode reaches the page after its binding runs (see Changed), whatever
  it is bound to: a page that handles Escape itself (closing its dialog, leaving an
  editor's mode) now sees it, as it does in Chrome. There is no setting to turn it off.

### Development

- `tools/testpages`: `menu.html` (click-to-open menus that close on an Escape keydown,
  one focusing its filter field) and `caret.html` (a sticky nav bar, a dark section, a
  scrolling box, a match inside a link).
- `tools/perf.py`'s session section counts processes and threads (all, and per process
  kind) with one tab, with two tabs of three panes and with ten tabs; `tools/memstat.sh`
  has a threads column and names `ermine-extras` and the audio service.


## [1.5.1] — 2026-10-30

### Changed

- Hints are snappy. On a page of 500 links, `f` took 22.5 ms to put the labels up and a
  hint key 18.3 ms to start the navigation; they now take 10.4 ms and 3.3 ms (release
  bundles, 1.5.0 and this change run in turn, four rounds of eight). The page sent the
  browser a 130 KB description of every element, which took longer to arrive than finding
  them; it now answers with the count (the texts in number mode, descriptions for word
  hints), keeps the elements, and a fired hint asks for its own element's description and
  click point in one call. The labels are drawn from a list of texts with one shared
  stylesheet instead of a long inline style each. Following a hint first showed every
  label again (a completed hint clears the keystring before `hint-follow` runs), removed
  them all and then had the page lay itself out again to find the click point; the labels
  now stay as they are until the click has been handled, and only labels that changed are
  sent to the page. What hints find, label and do is unchanged.

### Development

- `tools/perf.py --ab OTHER.app --rounds N` measures two bundles in turn, A B A B, and
  prints the median of the round medians of both with the change. Single runs of one
  bundle ranged from 9 to 24 ms for the hint row, so releases now compare interleaved
  against the previous bundle (`docs/RELEASING.md`, step 1b; `docs/PERFORMANCE.md`).

## [1.5.0] — 2026-10-29

### Added

- Background tabs give their memory back. Most of Ermine's
  memory was the renderer processes of tabs nobody was looking at: ten pages took 1.1 GB,
  and every one of them kept its renderer for as long as it stayed open. A background tab
  unused for `tabs.discard.after` minutes (new setting, default 30, `0` never) is now
  discarded: its page closes and its renderer exits, the tab keeps its place, title and
  name (dimmed in the tab bar, "discarded" in `ermine://tabs`), and selecting it loads the
  URL again. Under memory pressure (macOS's memory-pressure notification; on Linux less
  than 10% of memory available) the least recently used background tab goes at once,
  then the next, until it eases. Tabs that are current in a window, pinned, private,
  capturing the camera, microphone or screen, playing media, holding typed form input,
  downloading or with DevTools open are kept; `tabs.discard.after` takes URL patterns, so
  `0` keeps a site. `:tab-discard [N]` discards a tab now and `:tab-discard --all` every
  background tab the rules allow. Measured (macOS footprint, release build) with ten
  local test pages: 1103 MB loaded, 232 MB once the nine background tabs were discarded;
  with ten real sites 2065 MB, then 529 MB. A discarded tab comes back without its
  back/forward history, which Chromium cannot hand to a new page; `ermine://history`
  keeps everything.
- Sessions restore lazily: at startup, `:restart`, an upgrade and `:session-load`, only
  each window's current tab loads; the others load when first selected. A 20-tab session
  of test pages started with every page loading at once (2.4 GB, 21 renderers); it now
  starts with one (0.3 GB, 2 renderers), and its first page shows as soon as before.
- `qt.chromium.process_model = "process-per-site"` gives the tabs of one site a single
  renderer: ten tabs of two sites took 366 MiB instead of 619 MiB on macOS (3 renderers
  instead of 12). `qt.chromium.low_end_device_mode = "always"` runs Chromium's mode for
  small machines (586 MiB; both together 330 MiB). Ermine accepted both settings from
  qutebrowser configs but did nothing with them. They are Chromium switches, read before
  it starts, so they need a restart. Site isolation stays on: a renderer still holds one
  site, and a cross-site frame still gets its own process. `single-process` is refused
  with a warning, since CEF does not support it. [CONFIG.md](docs/CONFIG.md#memory-and-speed)
  has the numbers and the trade-offs.
- `tools/perf.py` measures Ermine's own numbers on local pages, the same way for every
  release: startup, new tab, a heavy page with blocking on and off, memory per process
  kind, idle CPU, busy background tabs, key-to-screen latency for the command line,
  completion, scrolling, hints, tab switches and the statusbar, and the process models.
  It prints a table and compares with an earlier run (`--json`, `--compare`).
  [PERFORMANCE.md](docs/PERFORMANCE.md) has the method, the targets and the numbers for
  1.4.0 and now. `tools/memstat.sh` now tells renderers and the GPU process apart on
  Linux, where they keep the zygote's command line.
- Ermine tells you when the Chromium it runs on is behind. Only `cargo xtask cef-check`
  knew, and only when someone ran it. Once a day, ten seconds after the first page has
  loaded, Ermine asks Google's version history API for the Chrome stable releases on your
  platform newer than its Chromium (an answer of under a kilobyte; the CEF build index is
  10 MB, so it is not fetched). When there are, the statusbar says so, at most once a day:
  `Chromium security update: 156.0.8078.80 is out, Ermine runs 156.0.8078.48`, or `Chromium
  157 is out`. `ermine://version` shows the latest stable release, when it was checked and
  whether Ermine is behind, and the `version` RPC result gains an optional
  `chromium_stable`. The answer is kept in `cache/chromium-check.json`, so restarts do not
  ask again; being offline shows nothing. `chromium.update_check.enabled = false` turns it
  off. The comparison is shared with `cargo xtask cef-check` (`ermine_core::chromium`).
- `[[` and `]]` go to the previous and next page, as in qutebrowser: a `rel=prev`/`rel=next`
  link (or Hugo's `nav-prev`/`nav-next` class) wins, otherwise the first link whose text
  matches `hints.prev_regexes` / `hints.next_regexes` ("Next ›", "‹ Older posts"). `{{` and
  `}}` open it in a new tab. Both keys were bound and answered "not implemented yet".
  `navigate up`, `strip`, `increment` and `decrement` now honour `-t`/`-b`/`-w` too, and
  `increment`/`decrement` change the last number in the parts `url.incdec_segments` names
  (path and query by default), skipping `%20`-style escapes and keeping zero padding.
- `tab-focus stack-prev` and `stack-next` walk back and forth through the tabs you visited,
  per window, like a browser's back and forward for tabs (qutebrowser's focus stack,
  `tabs.focus_stack_size`, closed tabs skipped). They answered "not implemented yet".
- `fileselect.handler = "external"`: a page's file input runs the command in
  `fileselect.single_file.command` or `fileselect.multiple_files.command` instead of the
  system panel, and takes the paths it writes to `{}` (or prints). On macOS,
  `["osascript", "-e", "POSIX path of (choose file)"]` is a working single-file picker. In a
  download location prompt, `<Alt-e>` (`prompt-fileselect-external`) picks the folder with
  `fileselect.folder.command`. Folder uploads keep the system panel: answered with a folder,
  Chromium's folder upload never finished and left the page's input dead.
- `⌘p M` (`<Alt-p>M` on Linux) runs `tab-merge`: every pane of another tab joins this one,
  the reverse of `⌘p m`. The command had no key.
- `completion-item-del` (`<Ctrl-d>` in the command line) deletes the focused history entry,
  quickmark or bookmark, or closes the focused tab. It only said there was nothing to delete.
- `devtools-focus` (`wIf`) brings the open DevTools window to the front; `:set` without an
  option opens `ermine://settings` (`Ss`), as in qutebrowser. Both keys did nothing useful.
- `back -t`/`-b`/`-w` and `forward -t`/`-b`/`-w` (`th`, `wh`, `tl`, `wl`) open the previous
  or next page of this tab's history in a new tab or window; they went back in the same tab.
- 38 qutebrowser settings Ermine accepted and ignored now act: `confirm_quit` (asks
  "Really quit?" for `always`, `multiple-tabs`, `downloads`), `content.autoplay`,
  `content.cookies.accept` (`never` per site, third-party blocking globally),
  `content.headers.accept_language`, `content.headers.do_not_track`,
  `content.hyperlink_auditing`, `content.prefers_reduced_motion`, `scrolling.smooth`,
  `content.webrtc_ip_handling_policy`, `content.cache.size`, `content.webgl`,
  `content.javascript.clipboard`, `content.javascript.can_close_tabs`, `content.mute`,
  `content.default_encoding`, `colors.webpage.bg`, the ten `fonts.web.family.*` and
  `fonts.web.size.*`, `url.yank_ignored_parameters` (`yy` drops `utm_*` and `ref`),
  `url.open_base_url`, `window.hide_decoration`, `completion.cmd_history_max_items` (Ermine
  read a misspelt name, so the command history never had a limit), plus the ones above.
  `:set` says when a change waits for a restart or a new tab.
- The settings Ermine still ignores (210, from `qt.*` to tab bar colours) say so: `:set` of
  one warns that it "is accepted for qutebrowser compatibility but has no effect in Ermine"
  with the reason, `ermine --check-config` lists the ones a config sets (`no effect`),
  `docs/reference/SETTINGS.md` marks each, and the `:set` completion starts their
  description with "(no effect in Ermine)". A setting silently ignored looked like a bug.
  The list is `ermine_core::support`; a test fails when the code reads a listed setting or
  stops reading an unlisted one.
- `spellcheck.languages` sets Chromium's spell-check dictionaries (`["en-US", "de-DE"]`);
  an empty list, the default, keeps Chromium's own choice. Ermine accepted the setting and
  ignored it. Spell checking itself was never off: misspelled words in a field are
  underlined while the window is active (the earlier "no underlines" came from testing an
  inactive window). On macOS the system spell checker picks the language itself, so the
  list shows no difference there; on Linux it decides which Hunspell dictionaries are used.
  The preference writes failed before because the `cef` crate passes an empty error string
  as a null pointer, which CEF refuses; they now pass one.
- `ermine://version` counts discarded panes; RPC `tab` and `pane` objects have a
  `discarded` field.

### Changed

- Ermine starts in half a second on macOS instead of three and a half (to the first page's
  load end, cold 3.5 s → 0.56 s, warm 3.5 s → 0.51 s). Chromium's profile setup asked
  macOS's passkey agent, synchronously on the main thread, whether the device is set up
  for passkeys, to pick the default of a Chrome preference Ermine has no use for; that
  took 2 to 3 seconds of every start. The feature that asks
  (`WebAuthnICloudKeychainUseDeviceConfiguredForPasskeys`) is off.
- The browser process idles: with 10 tabs open and nothing happening it took 2.5% of a
  core, now 0.7%. The chrome redrew itself 10 times a second whenever Chromium had work,
  because every timer wake-up asked for a frame; it now draws only when something it
  shows changed. Ten busy background tabs cost the browser process 0.6% instead of 2%,
  one busy visible tab 1.2% instead of 6%.
- Typing on the command line updates the completion in the same frame as the character
  (2.8 ms after the key, the list came 9 ms after it before), and refiltering costs 0.4 ms
  a key instead of 2.5 ms: the history, sessions and bindings it lists are read once per
  command line instead of copied and sorted at every key, and drawing the list no longer
  copies every row.
- Nothing waits for the display any more. A frame drawn within one refresh of the last
  one blocked the main thread until the screen took the previous frame, holding up CEF,
  keys and scripts with it: a burst of `ermine-cli eval` calls was answered one per
  16 ms, and the statusbar showed a new URL 13 ms late (now 2.4 ms). Such a frame is drawn
  as soon as the display is ready, with the main thread free in between.
- Chromium's own scrolling no longer animates: arrow keys, Space and the mouse wheel moved
  the page over 130 ms although `scrolling.smooth` is off, as in qutebrowser; a scroll
  now lands at once (0.6 ms after the key), like `j` and `k` always did.
  `scrolling.smooth = true` brings the animation back (after a restart).
- The blocked-hosts list takes a third of the memory: 1.8 MiB for StevenBlack's 77,000
  hosts instead of 5.1 MiB.
- The Arch package (`packaging/arch/PKGBUILD`, `ermine-bin`) is gone: it packaged the
  Linux release tarball, and releases publish the macOS tarball only. Linux installs from
  source with `scripts/install.sh`; `docs/INSTALL.md` lists the Arch packages to install
  first.
- Per-site JavaScript, images and cookies apply on the next load: `:set -u PATTERN
  content.javascript.enabled false` and `:reload` stop the site's scripts in the tab that is
  open, and `tsh`/`tsu`/`tih` take effect with their reload. They are Chromium content
  settings now, written before each navigation; before, a tab
  kept what it was created with until it was closed. `ermine://` pages follow
  `content.javascript.enabled` as before.
- Hyperlink auditing (`<a ping>`) is off (`content.hyperlink_auditing = false`, the default
  Ermine now applies).

### Fixed

- Linux: tabs in the background kept rendering at full speed. Chromium on X11 learns that
  a view is hidden when something covers it, not when it is unmapped, so a tab opened in
  the background (or switched away from, unless a newer tab happened to cover it) stayed
  "visible": ten busy background tabs took 83% of a core. The current tab's panes are now
  raised over the others before those are unmapped, and a tab opened in the background
  starts hidden: the same ten tabs take 0.2%. `document.visibilityState` says `hidden`
  in them, as on macOS.

### Upgrading

- `tph`, `tPh`, `tpH`, `tPH`, `tpu` and `tPu` are unbound: they toggled `content.plugins`,
  and Chromium has no plugins. A binding of yours on them still wins.
- `ermine --check-config` exits 1 when a config sets a setting without effect (finding kind
  `no effect`); remove the line or ignore the finding.
- `quit`, `close`, ⌘Q and the window's close button ask first when `confirm_quit` says so;
  the default (`never`) does not.
- RPC pane ids are no longer Chromium's browser ids but a counter of their own (from 1,
  unique across windows), because a discarded pane gets a new browser when it loads
  again and its id must not change. Scripts that took ids from `tab.list`, `pane.list`
  and the events, as `docs/RPC.md` says, need nothing; an id saved by a script across a
  restart never stayed valid and still does not. `js.eval` and `page.*` on a discarded
  pane answer `-32602` instead of a value: focus the pane first.
- The mouse wheel, arrow keys and Space scroll without animation, as qutebrowser does by
  default. Set `scrolling.smooth = true` and restart for the animated scrolling Chromium
  did before.

## [1.4.0] — 2026-10-29

### Added

- Chrome's find keys: ⌘F (`<Meta-f>`) opens the `/` search line, also from a text field,
  and ⌘G / ⌘⇧G (`<Meta-g>`, `<Meta-Shift-g>`) go to the next and previous match. On Linux
  they are `<Alt-f>`, `<Alt-g>`, `<Alt-Shift-g>`, as for the other ⌘ chords. Someone coming
  from Chrome tried ⌘F first and found nothing.
- Searching says what it found: `match 2 of 7` in the statusbar, qutebrowser's `Text 'foo'
  not found on page!` when nothing matches, and `Search hit BOTTOM, continuing at TOP` when
  `n` goes round the end (`search.wrap_messages`). The search highlights as you type after
  `/` (`search.incremental`), and `search.ignore_case = "smart"` (the default) matches case
  only when the text has a capital. Ermine read none of the three settings before. Over RPC
  `command.run` waits for the page's answer, so `ermine-cli ':/foo'` prints it.
- Copying with the keyboard is one key from a search: `/word` Return `v` starts caret mode
  with the match selected, `w`/`e`/`l` extend it and `y` copies it. Before, `v` put the
  caret at the top of the page and the match was lost. While in caret mode the statusbar
  says whether a selection is being made (`-- CARET MODE (selection) --`) and lists the keys
  for it (move, select, copy, leave), since nothing said what to press.
- The start page has a "Getting around" row: back, forward, open a URL, new tab, follow a
  link, find, copy text, bookmark, bookmark into a folder, the bookmarks page, every key and
  help, each with its key. Someone coming from Chrome had no way to learn that back is `H`
  or find is `/` short of reading the cheat sheet. The keys are read from the bindings in
  effect, so a rebinding shows; an unbound action shows its command.
- The guide starts with "Coming from Chrome": Chrome's shortcuts next to Ermine's (⌘[ and
  ⌘] switch tabs here, they do not go back), and bookmark folders step by step. `:help`
  links to it at the top.
- `:bookmark-folder-new FOLDER` creates an empty folder, and `ermine://bookmarks` has a
  **new folder** link. Folders only came into being with their first bookmark.
- PDFs scroll with the keys. Chromium's PDF viewer already showed PDFs in the tab, but
  `j`, `k`, `<Ctrl-d>`, `gg`, `G` and the other scroll commands did nothing there: the
  viewer scrolls inside its own frame, which page scripts cannot reach. On a PDF they now
  send a mouse wheel over the page instead. `<Ctrl-p>` in the download prompt
  (`:prompt-open-download --pdfjs`) shows the file in a new tab rather than saving it.
  `content.pdfjs` stays without effect: there is no pdf.js, the viewer is Chromium's.
- Upgrading no longer means quitting Ermine first. `install.sh` refused to replace a bundle
  that was running, so an upgrade with Ermine open did nothing until you quit and re-ran
  it. Now, in both modes, when the installed Ermine runs on your home directory the script
  asks it over RPC to save every window (session `_upgrade`) and quit, waits for it to
  exit, installs the new bundle and starts it detached from the terminal, which reopens the
  same windows with their tabs, panes, layouts and current tabs and deletes `_upgrade`. It
  then prints `restarted Ermine 1.3.0 → 1.4.0 with 2 windows, 9 tabs`. A browser cannot
  replace itself in place the way plyterm's daemon does, since Chromium starts its helpers
  from the bundle, so this is save, quit, replace, relaunch, restore in one step. Private
  windows are never saved and close (the script says so). If Ermine does not answer or does
  not exit within 15 s, nothing is killed or replaced and the script stops as before;
  `ERMINE_NO_RESTART=1` keeps that old behaviour.
- `:jump`, `:prs` and `:term` work out of the box. They come from `ermine-extras`, which
  had to be built with `cargo install` and added to `startup` by hand, so they did not
  exist for anyone who had not. `cargo xtask bundle` now puts `ermine-extras` in the
  bundle next to `ermine-cli`, and Ermine starts it once the first tab is open, like a
  `startup` entry. It binds `<Space>o` to `:jump`, `<Space>p` to `:prs` and `<Space>T` to
  `:term`, each only if nothing binds that key already, so the keys page (F1) lists them.
  `extras.enabled = false` turns it off; a `startup` entry that runs an `ermine-extras` of
  your own is used instead of the bundled one. `:prs` without the GitHub CLI, or without a
  login, now says how to install it (`brew install gh`), how to log in, and for GitHub
  Enterprise which setting names the host.
- Sessions remember where each window was. Every window's position and size is saved
  (`geometry`) and restored by `:session-load`, `:restart`, `auto_save.session` and the
  upgrade. A window whose place is no longer on any display keeps its size and lets the
  system place it. Sessions without it load as before.
- RPC `keys.bind` takes `if_unbound`: the key is bound only when nothing binds it in that
  mode yet, and the result's new `bound` field says whether it was. `ermine-extras` uses it
  for its default keys.

### Changed

- Bookmarking into folders is easier to find and to finish. `gM` on a page that is already
  bookmarked moves that bookmark into the folder you give, where it used to stop at
  "Bookmark already exists!". The **move** link on `ermine://bookmarks` asks for the folder
  in the statusbar, with the folders listed, instead of leaving a half-typed command line;
  `:bookmark-move URL` without a folder asks the same way. `M` says where the bookmark went
  and that `gM` files it into a folder.
- `F1` (`:keys`) finds bindings by what they do: each row shows the command's description
  and those of the flags it passes (`O`: "Open in a new tab."), and the filter searches
  them, so `back`, `find`, `copy`, `new tab` or `folder` list their keys. It searched the
  key and the command line only, so typing "find" found nothing, and typing a space
  emptied the list. The completion menu gives the description the room short keys, modes
  and folder names do not need. The descriptions of `:search`, `:hint`, `:mode-enter`,
  `:bookmark-add`, `:bookmark-move` and `:bookmark-list` now say find, follow, copy and
  folder.

### Fixed

- `/` and `?` searched nothing: Return ran `/foo` as a command named `/foo` and failed.
  qutebrowser's command line turns `/foo` into `search -- foo` and `?foo` into `search -r --
  foo`; Ermine now does too, wherever a command line runs (the command line, RPC
  `command.run`, macros, `:cmd-repeat-last`), and the history keeps the `/foo` as typed.
- `y` in caret mode left caret mode on and said `1 chars yanked` for one character. As in
  qutebrowser, `yank selection` now leaves caret mode (`--keep` stays) and says `1 char`.
  Leaving caret mode no longer drops the place on the page, so `n` after a copy goes on to
  the next match instead of starting again at the top.
- `mode-enter` from RPC or a `;;` chain set the mode up only at the next key, so
  `ermine-cli ':mode-enter caret'` followed by `':yank selection'` yanked before caret mode
  had its selection. It now takes effect at once, as `mode-leave` already did.
- The folder prompt of `gM` could look empty: its title held the page's whole URL, and on a
  long URL (most work sites) the title filled the statusbar and pushed the answer field out
  of sight, so typing showed nothing (the download prompt's "Save file to:" can have the same
  problem with a long file name). The title of a prompt with an answer field now takes at
  most 60% of the bar, the `gM` title names the page by its title, and the empty field
  says what to type ("no folders yet: type a name to create one (Work/Jira)").
- `:restart` came back with a start page and none of the tabs it had saved: it relaunched
  with `:session-load _restart`, which is refused without `--force` because `_restart` is
  an internal session. It now loads it with `--force` and deletes it afterwards, and a
  first `ermine ':session-load NAME'` argument opens that session in place of the start
  page (and of `_autosave`), so no extra tab appears.

### Upgrading

- The session file format gains an optional `geometry = {x, y, width, height}` table per
  window (`docs/INTERFACES.md`); older Ermines ignore it, older files load unchanged.
- New setting `extras.enabled` (default `true`), new RPC parameter `keys.bind`
  `if_unbound` and result field `bound`, and the internal session name `_upgrade`.
- Upgrading from 1.3.0 restores the windows and tabs but not their positions: 1.3.0 does
  not save them. Later upgrades do.

## [1.3.0] — 2026-10-29

### Added

- JSON and Markdown files are readable. Chromium showed an API answer as one unbroken line
  and a README as plain text. A document served as JSON (`application/json`, `text/json`,
  `*+json`) now shows pretty-printed: indented, coloured, every object and array
  collapsible, URLs as links, key order and numbers exactly as served. A Markdown document
  (`text/markdown`, or plain text whose path ends in `.md`, as raw.githubusercontent.com
  and `file://` READMEs are) shows rendered. Ermine renders both in Rust inside the page
  itself, in its own origin, so relative links work and nothing gains privileges; raw HTML
  and `javascript:` links stay text. The **Raw** checkbox at the top shows the text as
  served, even on pages whose CSP allows no script. `content.viewer.json` and
  `content.viewer.markdown` turn them off, per site with `[[pattern]]`. JSON over 5 MB and
  Markdown over 1 MB stay raw.

### Fixed

- One long burst of work could stop Ermine's pumping of Chromium for good: after a CEF
  step that ran over a second (a 20 MB DevTools message took 1.6 s), pages stopped loading
  and new tabs stayed blank until quit. CEF does not ask again for work it already has
  queued, and the shell's heartbeat ended one second after its last request. A long step
  now keeps the heartbeat going.

## [1.2.0] — 2026-10-29

The rest of the first security pass: the JavaScript JIT per site, and fuzzing of every
parser that reads text Ermine did not write.

### Added

- `content.javascript.jit` keeps a site's JavaScript away from V8's JIT compilers, the
  part of every browser that attackers exploit most. With `false`, Chromium starts that
  site's renderers with `--jitless` and its scripts run in V8's interpreter only, as in
  Edge's enhanced security mode. The default is `true`, so nothing changes unless you set
  it. It takes `[[pattern]]`, so the JIT can be off everywhere and on for Teams, Outlook or
  GitHub, and applies from the next page load without a restart, in private windows too.
  Without the JIT, WebAssembly is unavailable and compute-heavy scripts slow down (the test
  page's numeric loop ran 20 to 50 times slower), while page loads of GitHub, MDN and a news
  site barely changed. `docs/CONFIG.md` has both recipes.

### Fixed

- A binding written `<Shift-?>` (or `<Shift-:>`, any symbol Shift types) never fired: a
  Shift+/ keypress arrives as a plain `?`, and the binding printed as `?` in `:bind` while
  doing nothing. Such a binding now means the symbol, as `<Meta-Shift-?>` already did.
- Large bookmark files were slow: 50,000 bookmarks took about 2 s to load at every start
  and to import, quickmarks likewise, and 20,000 key bindings over a second at every
  `:set`. Each entry was checked against all the ones before it; they are now looked up in
  sets.
- A Netscape bookmark file with very deeply nested folders could exhaust memory on
  `:bookmark-import`, and a very deep folder in bookmarks.toml slowed every start. Folder
  paths now keep at most 32 levels; deeper folders merge into the deepest one kept.
- Help pages with very deep blockquotes or many unclosed brackets could overflow the
  stack or take seconds. Only bundled docs are rendered there, so no web page could cause
  it.

### Development

- `fuzz/` adds cargo-fuzz targets for key strings, command lines, config, URL patterns,
  bookmarks and importers, Markdown, RPC lines and sessions; each ran 10 minutes clean
  before this release (`docs/dev/TESTING.md`, "Fuzzing").

## [1.1.3] — 2026-10-29

The first security pass: Chromium's sandbox and site isolation verified, device APIs
without UI turned off, `ermine://` pages kept away from web pages, and an audit of
Ermine's own (Rust) layer. `docs/SECURITY.md` lists every item checked.

### Security

- One click on a web page asking for a Bluetooth device froze the whole browser on macOS,
  and a page asking for MIDI access with sysex waited forever. Ermine has no UI for any
  device chooser, so WebUSB, WebHID, Web Serial and Web Bluetooth are now turned off
  (sites see them as unsupported) and MIDI sysex is denied without a prompt.
- A web page could load `ermine://bookmarks` in a frame, where clicks on its delete and
  move links would run, and could send a tab to any `ermine://` page. Ermine's pages now
  open only from Ermine itself or from other Ermine pages, as Chrome treats `chrome://`.
- The `ermine://bookmarks` delete and move links checked only the first word of their
  command line. A bookmark whose URL or folder held `;;` (from an imported file, or
  bookmarked on a page whose URL ended in `;;quit`) ran a second command when its link was
  followed. Page actions now run exactly one allowed command, with no `{variables}`, under
  a per-run 128-bit token from the OS's random source, compared in constant time.
- `:hint links spawn ... {hint-url}` put the link into the command line before it was
  split, so a link to `https://x/;;quit` ran `:quit`. The URL is now encoded as for the
  `run` and `fill` targets.
- The Entra ID sign-in headers were set on the request, so they followed a redirect from
  the authority to the next host, and they were also sent over plain http. They now go
  only to the configured authorities over https, and are removed from any other
  navigation.
- The RPC socket now refuses connections from another user on both ends (`SO_PEERCRED` on
  Linux, `getpeereid` on macOS), and the browser will not serve from a socket directory
  someone else owns or that is a symlink. Without `$XDG_RUNTIME_DIR`, another user could
  create `/tmp/ermine-<uid>` first and receive the URLs and commands `ermine URL` and
  ermine-cli sent.
- Userscript page dumps (`QUTE_HTML`, `QUTE_TEXT`) and the `edit-text`/`edit-url` files
  were written to `/tmp` at predictable names, readable by other users on Linux. They now
  live in `~/.ermine/runtime` (0700), created 0600 and exclusively. `~/.ermine` itself is
  created 0700, and an existing one that others could read is tightened at startup.
- Greasemonkey scripts no longer run on `ermine://` pages (which hold the page-action
  token), and `@require` reads only from `greasemonkey/requires/`: no absolute, `~` or `..`
  paths.

### Added

- Ermine checks at startup that Chromium's sandbox really holds its renderers (Seatbelt
  on macOS, namespaces and seccomp-bpf on Linux) and that site isolation is on, logs one
  `sandbox: ..., site isolation: ...` line and shows both on `ermine://version`. Before,
  both were assumed; both are on today on macOS and Linux.
- `ermine://version` shows the CEF build date and its age, with a warning once it is more
  than 30 days old: a stale Chromium is the main real-world risk. For maintainers,
  `cargo xtask cef-check` compares the CEF Ermine builds with against the newest stable
  builds and Chrome's stable releases; every release now runs it first, and a newer CEF
  ships as its own patch release.

### Changed

- Block lists are fetched over https only; a plain `http://` list (or a redirect that ends
  outside https) is refused with a message. Local files still work.
- A download's suggested name is reduced to a plain file name inside the chosen directory
  (last path segment, no control characters, no leading or trailing dots or spaces), and
  the directories Ermine creates for downloads are 0700.
- Links to `javascript:`, `data:`, `vbscript:` and `file:` in the help pages' markdown,
  and `javascript:`/`data:` bookmarks and history entries on the built-in pages, render as
  text instead of links.

### Upgrading

- Sites that used WebUSB, WebHID, Web Serial, Web Bluetooth or MIDI sysex now see them as
  unsupported (none could pick a device in Ermine before).
- An `http://` block list in `content.blocking.adblock.lists` or
  `content.blocking.hosts.lists` needs an `https://` URL or a local copy.
- A greasemonkey `@require` with an absolute or `~` path needs its file copied into
  `~/.ermine/greasemonkey/requires/`.
- A bookmark whose URL contains `;;` can no longer be deleted from `ermine://bookmarks`;
  `:bookmark-del` still removes it.

## [1.1.2] — 2026-10-29

### Fixed

- The undo stack kept every closed tab and pane for the whole session:
  `tabs.undo_stack_size` (100 by default) was accepted but never applied. The oldest entries
  are now dropped beyond it; `-1` keeps all and `0` keeps none, as in qutebrowser.
- A DevTools call to a pane that closed before it answered never finished, so an RPC
  `js.eval` (or a userscript page dump) whose pane closed waited forever and kept its
  connection's thread alive. Such calls now fail at once with "the pane closed".

### Changed

- The chrome asks for two swapchain images instead of three. It redraws only on events, so
  the third image bought nothing and cost a full-window buffer (about 15 MB on a Retina
  display).

### Added

- `ermine://version` lists counters for the browser's long-lived state (tabs, panes, closing
  panes, pending DevTools calls, the undo stack, RPC connections and waiters, the log tail,
  the history copy, ...), for spotting leaks. `tools/memstat.sh PID` prints resident and
  physical-footprint memory for Ermine and each of its helper processes.

## [1.1.1] — 2026-10-29

### Fixed

- Sign-in popups work. A page's `window.open` used to be cancelled and its URL opened in a
  fresh tab, so the page got `null` back and the new tab had no `window.opener`: Microsoft
  365 (MSAL "loginPopup"), "Sign in with GitHub/Google" and payment popups that report back
  to the page that opened them and then close themselves hung. Chromium now creates the
  popup, which keeps its link to the opener, and Ermine shows it as a tab; when it closes
  itself, its tab goes and you are back on the page that opened it. Popups without a click
  are still blocked. The rule for them now reads the real setting,
  `content.javascript.can_open_tabs_automatically` (it read a name that does not exist),
  though Chromium's own blocker still stops those popups.

## [1.1.0] — 2026-10-29

For switching from Chrome: web calls get the camera, microphone and screen, Ermine can be
the default browser, the tab bar and pane borders hide with a key, and the documentation
covers what was only in the code.

### Added

- Camera, microphone and screen sharing for web calls (Teams, Meet, Zoom). Every request
  was denied before, because nothing answered CEF's permission callback.
  `content.media.audio_capture`, `content.media.video_capture`,
  `content.media.audio_video_capture` and `content.desktop_capture` now decide for the
  requesting site, with `[[pattern]]` overrides. `ask` (the default) asks "Allow the website
  at ORIGIN to access your camera and microphone?". Screen sharing shares the whole main
  screen; CEF has no picker. `content.notifications.enabled` decides
  `Notification.requestPermission` the same way.
- `prompt-accept --save` (`Y`/`N` in a yes/no prompt) keeps the answer to a permission
  prompt for that site in `autoconfig.toml`. The flag was accepted but did nothing before.
- macOS: Ermine can be the default web browser. The bundle declares http, https and HTML
  (PDF as an alternate), and links from other apps open in Ermine: as the first tab when it
  starts, per `new_instance_open_target` once it runs. HTML files opened from Finder open too.
- `panes.borders` (default `true`): `false` lays a tab's panes edge to edge, with no gaps and
  no focus border. The 3 px gaps were fixed until now. It applies at once, in every window.
- `xt` toggles the tab bar (`config-cycle tabs.show always never`) and `xb` the pane borders
  (`config-cycle panes.borders`), the `x` toggles qutebrowser users tend to bind themselves.
- RPC `prompt.ask` with `kind: "text"` takes optional `items` (strings or
  `{text, desc?, extra?}`), listed in the completion panel and filtered as the answer is
  typed, as `gM`'s folders are; the answer adds `index`, the item it names, or `null`. Both
  SDKs get `pick(title, items, default)`.
- `extras/`, the `ermine-extras` script (a separate program; nothing of it is in the browser):
  `:jump` (one fuzzy picker over every tab, pane and bookmark), `:prs` (your open pull
  requests through `gh`, opened in a pane beside the page; `github.host` for Enterprise) and
  `:term` (a terminal in the page's GitHub clone, offering clone and PR checkout). Install
  with `cargo install --path extras` and `startup = ["~/.cargo/bin/ermine-extras"]`.
- Documentation. There was none beyond the README, the SSO and RPC references and `:help`'s
  bare command list. `docs/` now has an install guide, a user guide that opens with the
  features people miss, a one-page cheat sheet, a configuration guide, notes for qutebrowser
  users and a troubleshooting page; command, setting and key references generated from the
  code (a test fails when they drift); and `docs/dev/` for developers (architecture, building,
  testing, contributing, a cookbook). The guides are built into the browser: `:help` lists
  them first, `ermine://help/cheatsheet` shows the keys by task, and the start page links it.

### Fixed

- The focused pane's border was painted grey where it met a neighbour: both panes stroke the
  shared gap and the later, unfocused one won. The focused pane is painted last.
- macOS: the camera and microphone dialogs named the executable ("ermine"); they now say what
  the access is for.

### Upgrading

Nothing breaks. The new `prompt.ask` parameter and result field are a compatible addition
within protocol 1. `xt` and `xb` were unbound; a binding of yours on either still wins.

## [1.0.0] — 2026-10-28

1.0.0: the interfaces in `docs/INTERFACES.md` are frozen under semver. It removes the names
deprecated on the way to the pane model and changes nothing else.

### Upgrading

Run `ermine --check-config` before upgrading (0.31 or later): it lists every name below
that your `config.toml`, `autoconfig.toml` or `[bindings.*]` still use, with what to write
instead, and exits 0 once nothing is left. After the upgrade the old names no longer do
anything. A config that still uses one loads: the old setting is skipped, the rest of the
file applies, and a startup warning says `<old> was removed in 1.0.0; use <new>`. `:set`
and RPC `config.get`/`config.set` refuse an old name with that sentence. A binding or
command line that names a `tile-*` command does not run; it shows the same sentence, and
a binding to one also warns at startup. `ermine --check-config` still lists them all
(labelled `removed`). Scripts that pass a pane id where a tab id is expected get error
`-32003` "no tab with id N" instead of the pane's tab.

### Removed

- Setting `auth.netrc`: use `auth.netrc.enabled`.
- Setting `content.cookies.persist_session`: use `auth.cookies.persist_session`.
- Setting `tabs.tile.ratio`: use `panes.ratio`.
- Setting `tabs.layout` (retired in 0.28, ignored since): `panes.layout` sets the layout of
  a new tab, `pane-zoom` shows one pane at a time.
- Setting `tabs.tile.panes` (retired in 0.28, ignored since): tabs are no longer tiled; a
  tab has its own panes (`pane-new`, ⌘d).
- Command `tile-focus`: use `pane-focus`.
- Command `tile-zoom`: use `pane-promote`.
- Command `tile-ratio`: use `pane-ratio`.
- Command `tile-toggle`: use `pane-layout toggle`.
- Command `tile-count` (did nothing since 0.28): remove the binding; panes are opened with
  `pane-new`.
- RPC: a pane id given where a tab id is expected (`id` of `tab.close`, `tab.focus`,
  `js.eval`, `page.*`; `tab` of `pane.*`) no longer names the pane's tab. Use the tab's
  `id` from `tab.list`, or `pane` to name a page.

### Changed

- `docs/INTERFACES.md` is frozen: from 1.0.0 on its interfaces change only in a major
  release. Its deprecations became a "Removed in 1.0.0" table, which the interface audit
  checks against the code.
- `install.sh` warns when `ERMINE_CODESIGN_CERT` names an identity that is not in the
  login keychain, instead of quietly installing unsigned; `ERMINE_SKIP_CODESIGN=1` is the
  one way to skip signing. The release tarball's `INSTALL.txt` and the README now say what
  the first signed install asks for (your login password, once, to trust
  `ermine-codesign`) and how to check the signature.

## [0.31.0] — 2026-10-28

The 1.0.0 release candidate: everything 1.0.0 will remove now warns, and one command finds
it in your config. 1.0.0 removes the deprecated names and changes nothing else.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.31.0 &&
./scripts/install.sh --upgrade` from source; on Arch, `packaging/arch/PKGBUILD`. Then run
`ermine --check-config` on every machine you use Ermine on, and work through
`docs/CHECKLIST-1.0.md`: it lists the checks before 1.0.0 that only you can make.

### Added

- **`ermine --check-config`** reads `config.toml` and `autoconfig.toml` without starting the
  browser and lists what Ermine would warn about at startup, and what stops working in
  1.0.0: TOML errors, deprecated and retired names with what to write instead, unknown
  settings, refused values, and bindings to unknown commands or to the deprecated `tile-*`
  commands. It exits 0 when it lists nothing. Your config on another machine is the one
  nobody has checked against 1.0.0's removals; this makes that a one-line check.
- **`docs/CHECKLIST-1.0.md`**: the checks before 1.0.0 that only you can make (Entra at
  work, a signed install, `--check-config` on the work Mac, a day on panes, the work sites,
  the bookmark import, a green CI run), each with steps and what passing looks like.
- The 1.0.0 section of this file is drafted below `[Unreleased]`: what 1.0.0 removes and
  what replaces each name.

### Changed

- A binding in `config.toml` to `tile-focus`, `tile-zoom`, `tile-ratio`, `tile-toggle` or
  `tile-count` now warns at startup, not only when its key is pressed, so the rename is
  noticed before 1.0.0 removes the command.
- The interface audit also checks `ermine`'s own command-line flags against
  `docs/INTERFACES.md` and `--help`.

## [0.30.0] — 2026-10-28

The which-key sheet, tab bar options, and `:close` that closes a window.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.30.0 &&
./scripts/install.sh --upgrade` from source; on Arch, `packaging/arch/PKGBUILD`. `:close`
now closes only the current window (it used to quit Ermine); use `:quit` or ⌘Q to quit.
`tabs.position = "left"` or `"right"` in config.toml is refused with a message.

### Added

- **Which-key sheet.** Pause after the first key of a chord (`⌘p`, `⌘t`, `<Space>`, `g`,
  `z`, `;`, ...) and a sheet above the statusbar lists every key that can follow, with its
  command, the way plyterm's does. It waits `keyhint.delay` (qutebrowser's 500 ms), so a
  chord typed at speed never shows it. It follows deeper keys and closes when the chord
  resolves, on Escape and on a mode change. `keyhint.blacklist` hides chords by glob, and
  `["*"]` turns the sheet off.
- **`tabs.show` and `tabs.position`.** The tab bar can be hidden (`never`), shown only with
  more than one tab (`multiple`), or shown for `tabs.show_switching_delay` ms after a tab
  switch (`switching`), and it can sit at the bottom above the statusbar. Changes apply at
  once. Vertical tab bars (`left`, `right`) are refused with a message instead of being
  silently ignored; the interface audit checks that the refusal is documented.

### Fixed

- **`:close` quit Ermine with all its windows.** qutebrowser's `close` closes the current
  window, and now Ermine's does too: its tabs and panes close, another window becomes
  active, and Ermine quits only when the last window closes. The title bar's close button
  takes the same path.
- A config change re-laid out only the focused window, so other windows kept a stale
  layout until they were focused. Every window is laid out again now.

## [0.29.0] — 2026-10-28

Panes over RPC, in ermine-cli, the SDKs, `ermine://tabs` and the tab completion: a script
can see, open, move and focus the panes of a tab, and a tab has an id of its own. Also an
audit that keeps the 1.0 interface promises honest.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.29.0 &&
./scripts/install.sh --upgrade` from source; on Arch, `packaging/arch/PKGBUILD`.

- **A tab's RPC `id` is now the tab's own id** (a counter from 1, unique across windows,
  kept for the tab's life). Up to 0.28 it was the focused pane's browser id, which changed
  whenever the focus moved to another pane. Ids from `tab.list`, `tab.current`, `tab.open`,
  events and `command.invoke` are all the new ones, so scripts that only pass back what
  they were given keep working. A pane id given where a tab id is expected still names its
  tab, with a warning in the log, until 1.0.0 removes it; an id that is both a tab's and a
  pane's means the tab, so a script that stored 0.28 ids should re-read them. Use `pane`
  for a page.
- `tab.url`, `tab.title` and `tab.loading` carry the tab id in `id` and the pane in `pane`.
- `ermine-cli tabs`/`current` print a pane count (`2p`) before the URL.

### Added

- **Panes over RPC.** The `tab` object gains `panes` (`{id, tab, url, title, loading,
  focused, name}`), `layout`, `name` and `pane_count`; its `url`/`title`/`loading` stay the
  focused pane's. `js.eval` and `page.*` take `pane`. New methods `pane.list`, `pane.open`,
  `pane.close`, `pane.focus`, `pane.move` (into a tab or `"new"`) and `pane.layout`, and
  events `pane.opened`, `pane.closed` and `pane.focused`. The protocol stays at 1: all of
  it is additive.
- `ermine-cli panes`, `pane-open`, `pane-close`, `pane-focus` and `pane-move`; the Python
  (`panes`, `pane_open`, ...) and Node (`panes`, `paneOpen`, ...) SDKs follow.
- `ermine://tabs` lists each tab's panes under it, and every row is a link that focuses
  that tab or pane (hints reach them). The `:tab-select` completion lists the panes
  indented under their tab as `2.3`, and `:tab-select 2.3` focuses the third pane of tab 2.
- Examples: `:tab-search` searches every pane, `:tab-dedupe` closes duplicate panes,
  `:reader -p` opens the reader view in a pane beside the page.
- **`tools/check-interfaces.py`** checks `docs/INTERFACES.md` and `docs/RPC.md` against the
  code in both directions: settings, commands and flags, RPC methods and events,
  `ermine-cli` subcommands, environment variables, deprecated names and `ermine://` pages,
  all derived from the sources. CI runs it and `docs/RELEASING.md` makes it a release
  gate, so a promise the code no longer keeps, or an interface nobody documented, stops the
  build instead of reaching 1.0.0. Its first run found `js.eval` outside the namespaces
  INTERFACES.md listed, and `js.*` is now promised.

### Changed

- `:tab-select TEXT` focuses the first pane whose title or URL matches, not only its tab.
- `tab.opened`/`tab.closed` are sent when the tab list changes rather than when Chromium
  reports the browser, and a tab emptied by `:pane-move` or `:tab-merge` now sends
  `tab.closed`, so a script that mirrors the tab list stays in step.
- The Python SDK's bytecode cache is no longer in the repository.

## [0.28.0] — 2026-10-28

Panes inside tabs, plyterm's model: a tab is a window that can hold several pages, a pane
can be broken out into its own tab and moved back, and turning tiling off zooms instead of
scattering panes into tabs. Also copy and paste in text fields on macOS.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.28.0 &&
./scripts/install.sh --upgrade` from source; on Arch, `packaging/arch/PKGBUILD`.

- **The ⌘ chords changed meaning** (Alt on Linux): `⌘d` opens a pane instead of toggling
  tiling, `⌘z` zooms the pane instead of swapping it with the master (that is `⌘⏎` now),
  `⌘w` closes a pane, `⌘x` a tab, and `⌘↑`/`⌘↓` are unbound.
- **`tabs.layout` and `tabs.tile.panes` are gone:** they tiled the first N *tabs*, which no
  longer exists. They are ignored with a warning; remove them from config.toml.
  `tabs.tile.ratio` is now `panes.ratio` (the old name works, with a warning, until 1.0.0).
- `tile-focus`, `tile-zoom`, `tile-ratio` and `tile-toggle` run `pane-focus`,
  `pane-promote`, `pane-ratio` and `pane-layout toggle` with a warning; `tile-count` only
  warns. All go in 1.0.0.
- Sessions from 0.27 and older load as single-pane tabs.

### Added

- **Panes.** A tab holds one or more pages laid out dwm style, a master column and a stack:
  `pane-new` (`⌘d`, `⌘p n`, `⌘⇧p`), `pane-close` (`⌘w`), `pane-focus` (`⌘hjkl`,
  `⌘⇧←↓↑→`, `⌘n`), `pane-zoom` (`⌘z`), `pane-layout tile|monocle|toggle` (`⌘p t`),
  `pane-promote` (`⌘⏎`), `pane-ratio` (`⌘←`/`⌘→`), `pane-masters` (`⌘p =`/`⌘p -`),
  `pane-rename` (`⌘r`), `open --pane`. Linux uses Alt for every ⌘ chord, as before. The
  user asked for "a tab is a window and it can have tiles"; 0.23 had copied plyterm's
  letters onto tiled tabs, which is not what they do in plyterm.
- **Moving panes between tabs.** `pane-break` (`⌘p b`) gives the focused pane its own tab,
  `pane-move N` (`⌘p m`, then the tab's number) moves it into tab N, and `tab-merge N`
  pulls every pane of tab N into this one. The pages are not reloaded.
- **Hint target `pane`** (`;p`, `:hint links pane`): follow a link into a new pane of the
  current tab. It opens the link's resolved address, also for links whose real target a
  script decides, since a pane cannot take the modified click a new tab gets.
- **The `⌘t` group:** `n` new tab, `x` close, `h`/`l` previous/next, `1`–`9`, `r`
  `tab-rename`, `H`/`L` move; also `⌘?`/`⌘/` for the bindings list and `⌘:` for the
  command line.
- **Settings for new tabs:** `panes.layout` (`tile`/`monocle`), `panes.ratio`,
  `panes.masters`, and `panes.new_position` (`stack`, plyterm's default, or `master`).
- The pane chords work in insert and passthrough mode too, except the ones a text field
  needs (`⌘x`, `⌘c`, `⌘v`, `⌘z`, `⌘a`, `⌘⏎`, `⌘` with arrows); without that they were dead
  whenever a field had focus, which on work sites is most of the time.
- The tab bar shows a tab's pane count (`3: GitHub ·2`), the statusbar `pane 2/3` while
  zoomed. Sessions, `_autosave`, `undo`, `tab-give` and `tab-take` keep panes.
- **Arch Linux package.** `packaging/arch/PKGBUILD` builds `ermine-bin` from the release
  tarball (download it first with `gh release download`; the repo is private) and checks
  it against the release's `.sha256`. It installs the bundle to `/opt/ermine`, links
  `ermine` and `ermine-cli` into `/usr/bin`, and adds the desktop entry, icon and license:
  the installer's layout in system paths, so `makepkg -si` installs and `pacman -R` removes.

### Fixed

- **⌘x, ⌘c, ⌘v, ⌘a, ⌘z and ⌘⇧z did nothing in text fields on macOS, and ⌘c did not copy
  a page selection.** Cocoa sends these through an Edit menu, which Ermine does not have,
  so the page never got them. An edit chord no binding takes now runs the matching edit
  command (cut, copy, paste, select all, undo, redo) in the focused pane. Linux was not
  affected: Ctrl+x/c/v work as before.
- **After a prompt was answered, the next key went nowhere** until something focused the
  page again: accepting left the keyboard with the chrome, which ignores keys in normal
  mode. A choice prompt also takes a typed number now, at once when it is unambiguous.

## [0.27.0] — 2026-10-28

Menus, hints and links: following links by keyboard works where the mouse did.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.27.0 &&
./scripts/install.sh --upgrade` from source. Nothing to change. If a link that used to show
"not found" after `f` still does, or a menu still swallows `f`, note the site: the fixes
below were reproduced on test pages that copy what component libraries do, not on your
sites.

### Added

- **`focus-input`, bound to `gI`**, focuses the text field of the topmost open dialog,
  popover, menu or dropdown (else the page's first) and enters insert mode. A dropdown that
  opens a search box in a portal had no keyboard way into it: `gi` takes the page's first
  field, usually the site search.

### Fixed

- **Following a link with `f` in a single-page app (Jira, Confluence, Teams, any
  `pushState` router) could crash the page's renderer,** and Ermine's crash recovery then
  reloaded the tab at the new URL, often a "not found" page. A mouse click was fine. Hints
  synthesized the click through CEF's mouse API, which crashes Chromium 156 when the click
  leads to a `pushState` plus a DOM change from the second page of a tab on; clicks now go
  through DevTools input events (`click-element` too).
- **`F`, `;b` and the other tab targets opened the link's `href` directly**, so links whose
  real target is set by a click handler (`href="#"`, `javascript:`, placeholder hrefs,
  hrefs rewritten on mousedown) opened the wrong page. They now Cmd-click (Ctrl on Linux)
  the element, as Chrome does, and the page decides. Cmd-click and middle click, also with
  the real mouse, opened in the same tab; they open a tab now.
- **With a menu or dialog open, `f` showed labels under `<dialog>` and popover menus** and
  labelled the page behind them (with the shortest labels). The labels now live in the
  browser's top layer; elements behind a modal dialog, under `inert`, or hidden by a menu's
  `aria-hidden` get none.
- **Hints now reach into web components** (open shadow roots, nested), label `div`s that
  only have a click handler and a pointer cursor, and re-check the element at click time
  (menus animate in): a covered element is clicked from script instead of hitting whatever
  covers it.
- `f` on a Select2-style dropdown (`role=combobox` on a non-text element) focused it instead
  of opening it.
- **`j`/`k`, `scroll-page` and `scroll-to-perc` did nothing on pages that lock the window**
  (`body { overflow: hidden }`, most web apps and every open MUI/Radix menu): they now
  scroll the focused element's scroll area, else the window, else the largest scrollable
  area.
- Insert mode now follows focus into and out of fields inside web components.
- `;o`/`fill` on a URL containing `;;` split the command line in two.

### Known limitations

- Links in cross-origin iframes get no hints (same-origin frames do).
- A link whose handler calls `window.open()` and sets the location afterwards opens a blank
  tab, by mouse too: Ermine turns popups into tabs, so the script gets no window object.

## [0.26.0] — 2026-10-28

Bookmark folders, and Chrome's bookmarks with them.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.26.0 &&
./scripts/install.sh --upgrade` from source. **`bookmarks/urls` is replaced by
`bookmarks.toml`.** Ermine migrates it on first start and no longer writes the old file, so
tools that read `bookmarks/urls` should read `bookmarks.toml` instead.

### Added

- **Bookmark folders.** Bookmarks were one flat list, because qutebrowser's `url title` lines
  have no room for anything else, and there was no way to organize them. Each bookmark now
  has a folder, a path like `Work/Jira`; the empty path is the top level.
  - `:bookmark-add -f Work/Jira` creates the folder if needed. `gM` asks for the folder,
    with the existing folders listed as you type.
  - `:bookmark-move URL FOLDER`, `:bookmark-folder-rename OLD NEW` (subfolders follow) and
    `:bookmark-folder-del F` (asks first; the contents move to the parent) organize them.
  - Completion shows `Folder › title`, so `:open jira` finds everything under `Work/Jira`.
- **`:bookmark-import chrome|firefox-html|qutebrowser [PATH]`** keeps the source's folders.
  It reads Chrome's own file when no path is given, and `firefox-html` takes the bookmark
  HTML that every browser exports (`chrome://bookmarks` → ⋮ → Export). Chrome's bookmarks
  bar lands at the top level, URLs already bookmarked are skipped, and the result says how
  many went into which folders. On macOS, reading Chrome's file may need Ermine to be
  allowed under Privacy & Security; the error says so.
- **`ermine://bookmarks` is organized by folder.** Folders are collapsible with counts, a
  filter box is reachable with `gi`, and each bookmark has move and delete links that run
  the same commands. The links only work from that page in the running Ermine.
- **RPC `bookmark.list` and `bookmark.add` (with `folder`)**, so scripts can organize too.
  They are in the Python and Node SDKs and in `ermine-cli bookmarks [FOLDER]`.

### Changed

- **Bookmarks live in `~/.ermine/bookmarks.toml`.** An existing `bookmarks/urls` is read
  once into the top level and left untouched. A `bookmarks.toml` that fails to parse is
  never overwritten; fix it and run `:bookmarks-reload`.
- **The start page shows only top-level bookmarks** (at most 24), so an import does not
  bury it; the folders are on `ermine://bookmarks`.

### Fixed

- **Choice prompts' list of choices was hidden behind the page** (and now the folder
  suggestions too): the web view did not make room for the panel in prompt mode.
- **`install.sh --upgrade` refused while any Ermine ran**, including a build running from a
  source tree, which does not use the installed files. It now refuses only when Ermine runs
  from the copy being replaced.

## [0.25.0] — 2026-10-28

Fixes from the first day with 0.22: `:config-edit` opens your editor (also on `⌘,`), `⌘?`
works, and the help says Ermine.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.25.0 &&
./scripts/install.sh --upgrade` from source. Nothing to change in the config. If you set
`editor.command` it is used as before; if you never did, Ermine now finds your editor
instead of trying `gvim`.

### Added

- **`⌘,` (Linux `Alt+,`) runs `:config-edit`**, the macOS preferences shortcut.
- **`cargo xtask keys --pid N KEYS...`** posts real key events to one process on macOS
  (`CGEventPostToPid`), with keys written the way bindings write them (`'<Meta-p>' x`,
  `'<Shift-Meta-Left>'`, `gg`). Key tests used System Events keystrokes, which go to
  whatever app is in front and on 2026-10-28 typed into the user's terminal; the harness
  sends to Ermine's process only. `--front` brings Ermine forward first and stops the
  moment another app takes the front.

### Fixed

- **`:config-edit`, `:edit-text`, `:edit-url` and `:cmd-edit` opened nothing.** The
  default `editor.command` is qutebrowser's `gvim -f {file} ...`, and a Mac without MacVim
  has no `gvim`; the failure was a log line nobody saw. While `editor.command` is still that
  default, Ermine now takes `$VISUAL`, then `$EDITOR`. Started from the Dock, Ermine has
  neither, so it asks the login shell for them (and its `$PATH`) once at startup.
  `code`, `cursor`, `zed` get `--wait`, `subl`/`mate` `-w`, `gvim`/`mvim` `-f`, so the
  editor stays attached until you close the file. A terminal editor (`nvim`, `vim`, `hx`,
  ...) opens in a new Ghostty window, which goes away when the editor exits. Without any of
  these, `gvim` itself, then TextEdit (`open -W -n -t`; `xdg-open` on Linux). When nothing
  can run, the statusbar says why and what to set, e.g. `config-edit: no editor found (gvim
  missing, $EDITOR unset); set editor.command, e.g. ["zed", "--wait", "{file}"]`, and a
  configured editor that is not installed says `zed not found` instead of an OS error. An
  editor launcher that returns at once (`xdg-open`, an `open` without `-W`) used to end the
  watch on the file before you typed anything; when the editor process exits cleanly within
  2 s, Ermine keeps applying saves until the file has gone 30 minutes without a change.
- **`⌘?` (Linux `Alt+?`) did nothing.** Typing it holds Shift, so the key arrived as
  Meta+Shift+`?`, and qutebrowser's rule drops Shift only when it is the sole modifier: the
  `<Meta-?>` binding never matched. The new key harness, which sets Shift the way a keyboard
  does, showed it (`giving up with '<Meta+Shift+?>'`). With another modifier held, Shift on
  a symbol is now dropped too, since the symbol already says it; a binding written
  `<Meta-Shift-?>` means the same as `<Meta-?>`. Letters keep Shift (`<Meta-Shift-a>` is
  not `<Meta-a>`), and so do digits (`<Meta-Shift-1>`).
- **Help texts said "qutebrowser" where they meant Ermine**: `:quit` was "Quit
  qutebrowser.", `--temp` flags kept values "until qutebrowser is closed", and 11 setting
  descriptions did the same. They say Ermine now; `backend` says Ermine ignores it, and
  the `content.cookies.accept`/`completion.timestamp_format` texts lose qutebrowser's
  command-line and Python advice. `tools/gen-settings.py` applies this on regeneration,
  and a core test fails if a command or setting description names qutebrowser outside a
  short allowlist. `:config-edit`, `:config-source` and `:config-clear` talked about
  `config.py` and `autoconfig.yml`; they say `config.toml` and `autoconfig.toml`.

## [0.24.0] — 2026-10-28

The interfaces are frozen for 1.0, and CI runs the real browser.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.24.0 &&
./scripts/install.sh --upgrade` from source. Two settings were renamed: `auth.netrc` is now
`auth.netrc.enabled` and `content.cookies.persist_session` is now
`auth.cookies.persist_session`. The old names still work, with a warning at startup (and on
`:set`), and are removed in 1.0.0: rename them in `config.toml` now (`[content.cookies]
persist_session = [...]` becomes `[auth.cookies] persist_session = [...]`). `autoconfig.toml`
takes the new names on the next `:set`. No command, binding or RPC method was renamed.

### Added

- **`docs/INTERFACES.md`: what Ermine keeps stable from 1.0.0.** The `~/.ermine` layout,
  the `config.toml` syntax (`[bindings.<mode>]`, `[[pattern]]`, `startup`), qutebrowser's
  354 settings plus Ermine's own (`tabs.layout`, `tabs.tile.*`, `auth.*`), the commands (qutebrowser's plus `tile-*` and `keys`),
  RPC protocol version 1 with every method and event in `docs/RPC.md`, the SDK and
  `ermine-cli` names, the command line and its environment variables. It also lists what
  is not promised (page scripts, the `__ermine:` console signals, the log format, how the
  chrome looks, the unimplemented commands) and how a breaking change is made: a major
  version, an `Upgrading` note, and a protocol version bump for RPC. Until now any release
  could rename anything; from 1.0.0 your config and scripts keep working across minors.
- **Headless Linux CI.** A second job builds the Linux bundle and runs `tests/smoke.sh`:
  the real browser under Xvfb, driven over RPC by `ermine-cli` (version and protocol, a
  second tab, JavaScript on an `ermine://` page, a setting, the tile commands, a default
  binding, the renamed settings under their old names, a clean `:quit`). It runs only after the core job passes and stays cheap: CEF
  is cached on its own by version (`CEF_PATH`), the Rust build by rust-cache, and every
  step is time-bounded. `tests/smoke.sh` runs locally too (`SMOKE_DISPLAY=:98` when `:99`
  is taken).

### Changed

- **`auth.netrc` is now `auth.netrc.enabled`.** Every other `auth.*` switch is a table
  with an `enabled` key (`auth.entra.enabled`); a bare `auth.netrc` boolean would have
  blocked `[auth.netrc]` options after 1.0.
- **`content.cookies.persist_session` is now `auth.cookies.persist_session`.** It is
  Ermine's setting, not qutebrowser's, and belongs with the other sign-in settings; under
  `content.*` it could also have collided with a future qutebrowser setting.
- Both old names are deprecated aliases until 1.0.0: `config.toml` and `autoconfig.toml`
  entries (dotted, nested or in `[[pattern]]`) apply to the new setting with a startup
  warning (`auth.netrc is now auth.netrc.enabled; update config.toml`), `:set` accepts
  them with the same warning (a warning, so a `command.run` still succeeds), and RPC
  `config.get`/`config.set`/`config.unset` resolve them silently.
- The Node SDK's `open()` takes `private: true` for a private window, like the RPC
  parameter; `priv` still works.
- The whole repository is formatted with `cargo fmt`, which the CI core job checks and had
  been failing on. No behaviour change. `tools/gen-settings.py` now pipes its
  output through rustfmt, so a regenerated `settings.rs` passes the check as is.

### Fixed

- The RPC `version` result and `ermine://version` showed Chromium as `156.0.0.0` (or just
  `156`); they now give the full version, `156.0.8078.48`. The user agent keeps Chrome's
  reduced `156.0.0.0`, as Chrome does.
- Linux without a Vulkan driver (Xvfb without Mesa's lavapipe, for one) panicked at startup with
  `adapter: NotFound`: the chrome's wgpu instance had no display handle, so its OpenGL
  path chose EGL's surfaceless platform, which cannot show a window. Ermine now passes the
  window's display handle, and OpenGL on X11 works (verified under Xvfb with Vulkan
  disabled); the handle-less instance remains as a fallback. macOS is unchanged (Metal).

## [0.23.0] — 2026-10-28

Pane keys the way plyterm has them.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.23.0 &&
./scripts/install.sh --upgrade` from source. New `⌘`/`Alt` chords for panes and tabs; the
`<Space>h`/`l` chords move focus instead of resizing.

### Changed

- **Pane keys follow plyterm.** `⌘h`/`⌘j`/`⌘k`/`⌘l` move focus left, down, up and right
  (the master is on the left, the stack on the right), `⌘n` cycles panes, `⌘z` swaps the
  current pane with the master, `⌘d` turns tiling on and off, `⌘←`/`⌘→` shrink and grow
  the master, `⌘↑`/`⌘↓` add and remove a pane, `⌘[`/`⌘]` and `⌘1`–`⌘8` switch tabs (`⌘9` is
  the last tab, as `<Alt-9>` is in qutebrowser), `⌘?` opens the bindings list, and the
  `⌘p` group has `=`/`-` (panes), `z` (zoom), `n` (toggle), `x` (close tab). On Linux the
  same chords use `Alt`. The `<Space>` chords stay, with two changes: `<Space>h`/`l` move
  focus left and right (they used to resize; `<Space>,`/`.` resize now), and
  `<Space>j`/`k` move down and up instead of cycling. `tile-focus` accepts `left`,
  `right`, `up`, `down` besides `next`, `prev`, `master`.

### Fixed

- Ermine started from a terminal inside another app (plyterm) inherited that app's
  `__CFBundleIdentifier`, which Launch Services puts in the environment of every app it
  starts and shells pass on; CoreFoundation reads it as a hint for the running app's
  identity, which can make the Dock attribute Ermine to the terminal app. Ermine now drops
  the variable at startup unless it is its own, and the detached relaunch never gets it.
- `ermine URL1 URL2 ...` opened only the first URL. Every URL now gets its own tab, in
  order, the last one current, as in qutebrowser. (A second `ermine URL1 URL2` handed to a
  running instance already opened them all.)

## [0.22.0] — 2026-10-28

Entra ID device sign-in on macOS. Milestone 4 phase B.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.22.0 &&
./scripts/install.sh --upgrade` from source. Nothing changes on a machine without the
Microsoft Enterprise SSO extension; on a managed Mac, check `ermine://sso` after the first
sign-in.

### Added

- **Entra ID device sign-in (macOS)**: a navigation to an Entra authority
  (`login.microsoftonline.com` and the sovereign clouds, `auth.entra.authorities`) asks the
  macOS Enterprise SSO extension for the device's sign-in cookies (Firefox's
  `get_sso_cookies` request) and attaches the returned headers to the request, so the
  sign-in counts as this managed device: no password prompt when the device already has a
  session, and Conditional Access policies that require a compliant device are satisfied.
  `auth.entra.enabled` (default true) turns it off. The navigation never waits more than
  5 s for the extension.
- **`ermine://sso`**: what the extension answered for every attempt (headers attached,
  no extension registered, an error with its code), whether an extension is registered for
  each authority, and the note for IT: Ermine's bundle id `com.dhishumb.ermine` must be on
  the extension's `AppAllowList`.
- The log says which process is running (`pid`) at start, on RPC requests and at quit.

### Known limitations

- Linux: web sign-in works; the device-bound headers need the Intune broker over D-Bus
  (planned). `ermine://sso` says so.
- The extension's answer could not be exercised here (no managed device); the diagnostics
  page exists so the first real attempt is explainable.

## [0.21.0] — 2026-10-27

The remaining commands, and a browser that recovers: macros, readline editing on the
command line, `fake-key`, `cmd-edit`, `click-element`, `save`, `restart`, periodic session
autosave, renderer crash recovery. Milestone 5 phase C.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.21.0 &&
./scripts/install.sh --upgrade` from source. `auto_save.session = true` now also writes the
session every `auto_save.interval` milliseconds (15 s) while tabs change, not only at quit.

### Added

- **Readline editing on the command line**: `rl-backward-char`, `rl-forward-char`,
  `rl-backward-word`, `rl-forward-word`, `rl-beginning-of-line`, `rl-end-of-line`,
  `rl-delete-char`, `rl-backward-delete-char`, `rl-kill-line`, `rl-unix-line-discard`,
  `rl-kill-word`, `rl-backward-kill-word`, `rl-unix-word-rubout`, `rl-rubout`,
  `rl-filename-rubout`, `rl-yank`, on qutebrowser's default `Ctrl`/`Alt` keys.
- **Macros**: `q` (`macro-record`) then a register key records every command line until the
  next `q`; `@` (`macro-run`) replays it, with a count. Registers can be given directly
  (`:macro-record a`, `:macro-run a`).
- **`fake-key`**: sends a key sequence to the page as DOM keyboard events (printable keys
  also type into the focused field); `--global` feeds it to Ermine's own bindings. The page
  events are synthetic (`isTrusted` is false), as CEF cannot inject real key events into
  a parented view on macOS.
- **`cmd-edit [--run]`**: edit the command line in `editor.command`, saves apply live.
- **`click-element id|css|position|focused [value] [--target] [--force-event]`**: a
  synthesized mouse click on the element (so links open with user activation), or a DOM
  `click()` with `--force-event`.
- **`save [config|session|cookies]`**, **`restart`** (saves the session, starts a new Ermine
  that loads it, quits), **`cmd-later`** with `XhYmZs` durations, **`cmd-repeat`**,
  **`cmd-run-with-count`**, **`command-history-prev/next`**, **`report`** (opens the
  issue tracker), **`config-clear [--save]`**.
- **Renderer crash recovery**: when a tab's renderer process dies (crash, kill, out of
  memory) the tab reloads and the statusbar says what happened.
- **Periodic session autosave** (`auto_save.interval`), so a crash or a forced quit loses
  at most a few seconds of tab changes.
- A quick relaunch (or `:restart`) waits up to 8 s for the previous instance to release
  Chromium's profile lock instead of failing to start.

### Changed

- Only the `debug-*` commands, `config-write-py`, `devtools-focus` and `process` remain
  unimplemented (hidden from completion).

## [0.20.0] — 2026-10-27

Tiled tabs, dwm style. Milestone 5 phase B.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.20.0 &&
./scripts/install.sh --upgrade` from source. Nothing changes until you press `<Space>t`.

### Added

- **Tiled tabs**: `tabs.layout = "tile"` (or `<Space>t`, `:tile-toggle`) shows the first
  `tabs.tile.panes` tabs of a window at once, dwm style: the first tab is the master pane
  on the left, the next ones stack on the right, the rest stay in the tab bar. The current
  tab is the focused pane, outlined in blue; a key pressed or a click made in another pane
  focuses it; `tab-focus`, `J`/`K` and the tab bar still work, and a tab beyond the panes
  is pulled into the last pane when it becomes current. Hints, scrolling, caret and every
  other command act on the focused pane.
- The chords behind the `<Space>` leader follow dwm: `<Space>j`/`<Space>k` focus the next
  and previous pane, `<Space>m` the master, `<Space><Return>` swaps the current tab with the
  master (`:tile-zoom`), `<Space>h`/`<Space>l` shrink and grow the master
  (`:tile-ratio -`/`+`, `tabs.tile.ratio`), `<Space>i`/`<Space>d` add and remove a pane
  (`:tile-count +`/`-`, `tabs.tile.panes`). Every command sets the corresponding setting
  for the session, so `:set tabs.tile.panes 4` works too.

## [0.19.0] — 2026-10-27

Daily-driver polish from the first day at work: background launch, an icon, dark mode, a
searchable bindings list, insert mode that no longer swallows your keys, a command list that
scrolls, and sign-ins that survive a restart for the sites you choose. Milestone 5 phase A.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.19.0 &&
./scripts/install.sh --upgrade` from source. Behaviour changes: `ermine` started from a
terminal now returns at once (use `-f` to stay attached); focusing a text field by keyboard
or page script no longer enters insert mode (clicking one still does); `Up`/`Down` on the
command line move through the completion while it is shown. To keep a sign-in across
restarts, list the sites: `content.cookies.persist_session = ["*://*.okta.com/*",
"*://jira.example.com/*"]`.

### Added

- **Searchable bindings list**: `:keys` (bound to `<Space>?` and `F1`, as in kludge) opens
  every binding in the completion menu, current mode first; type to filter by key,
  command or mode; `Enter` runs the selected binding's command.
- **Session cookies for chosen sites**: `content.cookies.persist_session` is a list of URL
  patterns whose session cookies survive a restart (the identity provider, the work
  sites); all other session cookies are deleted at quit and at startup, as Chrome does.
  qutebrowser keeps every session cookie; Ermine keeps only what you list.
- **Dark mode**: `colors.webpage.preferred_color_scheme` (`auto` follows the desktop
  appearance on macOS and GNOME, `dark`, `light`) is what pages see in
  `prefers-color-scheme`; `colors.webpage.darkmode.enabled` turns on Chromium's forced
  dark rendering. The `ermine://` pages follow it too.
- **An icon**: a white stoat on a dark tile (`assets/ermine.svg`), in the app bundle and in
  the Linux desktop entry.
- `:set-mark`/`:jump-mark` (`m` and `` ` `` keys): scroll marks, uppercase ones global
  across pages. `:screenshot FILE [--rect WxH+X+Y] [--force]` through DevTools.
  `:insert-text`, `:clear-messages`, `:config-list-add/remove`, `:config-dict-add/remove`.
- The start page shows the essential keys at the bottom and links to all bindings.

### Changed

- **Launching**: `ermine` from a terminal detaches into the background and logs to
  `~/.ermine/ermine.log`; `-f`/`--foreground` keeps it attached. Launching from the Dock or
  a script is unchanged.
- **Insert mode** follows qutebrowser's `input.insert_mode.*` properly: a click into a
  field enters it (`auto_enter`), a field focused by the page after load does only with
  `auto_load = true` (default false), losing focus leaves it with `auto_leave`. Before, the
  first key pressed while a page had auto-focused a field switched to insert mode and typed
  into the field, which on sites like Jira made every binding seem dead. Page scripts
  report the focus changes (`js/insert.js`); the keys themselves always reach the bindings.
- **Completion menu**: scrolls to keep the selection visible (and with the mouse wheel);
  `Up`/`Down` move through it while it is shown and through the command history otherwise.
- Commands qutebrowser has but Ermine does not implement yet are hidden from completion
  and say so in `:help`; `ermine://help` still lists them.
- DevTools results of methods other than `Runtime.evaluate` were discarded (a page script
  identifier, a screenshot); fixed.

## [0.18.0] — 2026-10-27

Kerberos allowlists, netrc logins, client certificate rules and proxies from the config.
Milestone 4 (corporate SSO) phase A.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.18.0 &&
./scripts/install.sh --upgrade` from source. New settings under `auth.*`; nothing changes
unless you set them. `docs/SSO.md` explains the corporate sign-in features.

### Added

- **Kerberos/NTLM allowlists**: `auth.kerberos.server_allowlist` and
  `auth.kerberos.delegate_allowlist` become Chromium's `--auth-server-allowlist` and
  `--auth-negotiate-delegate-allowlist` at startup (both need a restart; the config is
  read before Chromium initializes). `ERMINE_AUTH_SERVER_ALLOWLIST` still overrides.
- **netrc logins**: with `auth.netrc = true` (default), HTTP and proxy authentication
  challenges are answered from `content.netrc_file` (else `~/.netrc`) before the prompt
  appears. `machine`, `default`, `login`, `password` and `macdef` are understood.
- **Client certificate policy**: `auth.client_cert.rules` (URL pattern plus `subject` /
  `issuer` text) picks an identity without asking; `auth.client_cert.select` (`ask`, the
  default, `auto`, `never`) decides otherwise. A single matching identity was already used
  silently; several now show the chooser only when no rule applies.
- **Proxies**: qutebrowser's `content.proxy` is applied at startup: `system`, `none`, a
  proxy URL, or `pac+URL` for a PAC script.

### Known limitations

- Chromium's auth preferences are not settable through CEF in this build (verified:
  `auth.schemes` is refused, the delegate allowlist is unknown), so the allowlists are
  startup switches and there is no setting for the scheme list.
- A client certificate chosen for a server stays with the TLS session; changing the
  policy at runtime takes effect on new connections.

## [0.17.0] — 2026-10-27

Example scripts and a choice prompt. Milestone 3 phase I; milestone 3 (RPC and SDKs) is
complete.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.17.0 &&
./scripts/install.sh --upgrade` from source. Nothing to change.

### Added

- **Example scripts** under `examples/`, each a remote-command script to start from
  `startup = [...]`: `python/tab_search.py` (`:tab-search [text]` on `,/`,
  `:tab-dedupe`), `python/pass_fill.py` (`:pass [-u]`, the qute-pass idea over RPC: entries
  from `pass` matching the host, a choice prompt when several, fields filled by
  JavaScript), `node/reader.js` (`:reader` on `,r` shows the page's main text in a clean
  tab, `:summarize` asks Claude with `ANTHROPIC_API_KEY`), `rust/` (`:tab-sort`,
  `:tab-count`). Remote commands appear in `:help` like built-in ones.
- **Choice prompts over RPC**: `prompt.ask` with `kind: "choice"` and `items` shows the
  list in the completion panel and returns the index (SDKs: `e.choose(title, items)`).

## [0.16.0] — 2026-10-27

Scripts can add commands and bindings; Python and Node SDKs; startup scripts. Milestone 3
phase H.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.16.0 &&
./scripts/install.sh --upgrade` from source. `startup = [...]` in `config.toml`, reserved
since 0.3.0, now runs.

### Added

- **Remote commands** (`command.register`): a script declares a command with qutebrowser-
  style arguments (positional, optional, vararg, flags, options with values, choices, a
  count), the browser parses `:name args` against it and forwards the invocation
  (`command.invoke`), and the script's reply shows in the statusbar. The command completes
  like a built-in one and is listed in `:help`. `command.run` (and so `ermine-cli :name`)
  waits for the script's answer and returns it. Built-in names cannot be taken over; a
  script's commands vanish when it disconnects.
- **Bindings to scripts** (`keys.bind`/`keys.unbind`): session-only bindings in any mode,
  removed when the script goes away; never written to `autoconfig.toml`.
- **Startup scripts**: `startup = ["python3 ~/.ermine/config.py"]` runs each entry once
  the first tab exists, with `ERMINE_RPC_SOCKET` and `ERMINE_DIR` in the environment; any
  executable works. Stdout lines show as messages, stderr as errors, non-zero exits are
  reported.
- **Python SDK** (`sdks/python/ermine.py`, standard library only): `connect()`, `run`,
  `eval`, `tabs`, `open`, `get`/`set`, `message`, `ask`, `@e.command(...)`,
  `@e.on("tab.url")`, `e.bind(...)`, `e.wait()`. Handlers run on a worker thread, so they
  may call back into the browser.
- **Node SDK** (`sdks/node`, no dependencies, with TypeScript types): the same API with
  promises and an `EventEmitter` (`e.on("tab.url", ...)` subscribes on first use).

## [0.15.0] — 2026-10-27

RPC socket, `ermine-cli` and one instance per profile. Milestone 3 phase G.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.15.0 &&
./scripts/install.sh --upgrade` from source; the installer now also puts `ermine-cli` on
your PATH. Nothing to change in `config.toml`.

### Added

- **RPC server.** A running Ermine listens on a Unix socket (`$XDG_RUNTIME_DIR` or
  `$TMPDIR`, one socket per `ERMINE_DIR`, mode 0600) speaking JSON-RPC 2.0, one line per
  message. Methods: `command.run`, `config.get/set/unset`, `tab.list/current/open/close/
  focus`, `js.eval`, `page.text/html/selection`, `message.show`, `prompt.ask`,
  `events.subscribe`, `window.list/raise`, `version`, `quit`, `instance.open`. Events:
  tab opened/closed/focused/url/title/loading, mode entered/left, every command line,
  every statusbar message, quit. `command.run` returns the messages the command produced
  and fails with code -32000 when the command reported an error, so scripts and the CLI
  can tell. qutebrowser's IPC JSON is accepted on the same socket. `docs/RPC.md` is the
  reference.
- **`ermine-cli`**, bundled and installed next to `ermine`: `ermine-cli :open -t URL`,
  `tabs`, `open`, `close`, `focus`, `eval`, `text`/`html`/`selection`, `get`/`set`,
  `message`, `ask`, `events`, `call`, `version`, `socket`; `--json` for raw results.
  Exit status 1 when the browser reported an error, 2 for connection and usage errors.
- **`ermine-rpc` crate**: protocol types, the socket rule and a blocking client, the Rust
  SDK. The Python and Node SDKs, remote commands and startup scripts follow in phase H.
- **One instance per profile.** `ermine URL` while Ermine runs hands the URL (and any
  `:commands`) to the running instance over RPC and exits, honouring
  `new_instance_open_target` (`tab`, `tab-bg`, `tab-silent`, `tab-bg-silent`, `window`,
  `private-window`); a relative file path is resolved against the caller's directory.
  Before, the second process tripped over Chromium's profile lock and died with
  "cef::initialize failed". `ERMINE_NEW_INSTANCE=1` forces a separate instance.

### Changed

- The socket is bound before Chromium initializes, so it is reachable about two seconds
  before the first page; `command.run` and `tab.open` answer "the browser is still
  starting" (-32001) until the first tab exists.

## [0.14.0] — 2026-10-27

The home screen is a shortcuts page.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.14.0 &&
./scripts/install.sh --upgrade` from source. The defaults of `url.start_pages` and
`url.default_page` are now `ermine://start`; set them in `config.toml` to keep DuckDuckGo
(or anything else) as before.

### Changed

- **`ermine://start` is a shortcuts grid** instead of three tables: a search box for the
  `DEFAULT` search engine, then tiles for every quickmark, every bookmark and the twelve
  most visited sites (pages seen more than once). Each tile shows the site's favicon (or
  the first letter of its name), the name and the host. Tiles are ordinary links, so `f`
  hints them. A fresh profile explains how to add shortcuts (`m`, `M`).
- **The start page is the default home page.** `url.start_pages` and `url.default_page`
  default to `ermine://start`, so a launch without a URL and `open` without arguments show
  your shortcuts. qutebrowser's DuckDuckGo defaults remain one `config.toml` line away.
- History keeps a visit count per URL (loaded from the `History` table, so an imported
  qutebrowser history counts too); `ermine://start` sorts "Most visited" by it.

## [0.13.0] — 2026-10-26

Windows, private windows and caret mode. Milestone 2 phase F; milestone 2 (qutebrowser
parity) is complete.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.13.0 &&
./scripts/install.sh --upgrade` from source. Sessions gain an optional `[[windows]]` list;
old session files load unchanged.

### Added

- **Multiple windows**: `open -w`, `tab-clone -w`, `undo -w`, `bookmark-load -w`,
  `quickmark-load -w`, `help -w` and friends open a new window; `tab-give [win_id]` moves the
  current tab to another (or a new) window, `tab-take win_id/index` pulls one in,
  `window-only` closes the others, closing the last tab of a window closes that window
  (`tabs.last_close = close`) and `:quit` closes everything. Windows are numbered from 1 in
  creation order. Input goes to the window you type or click in; the command line, prompts
  and the downloads bar follow the active window. Sessions save and restore every window.
- **Private windows** (`open --private`, `tab-give --private`): their tabs share an
  in-memory Chromium request context (cookies, cache and storage vanish with the window),
  nothing they visit is written to history, and they are left out of sessions. The window
  title says "(private)" and the statusbar shows `[private]`.
- **Caret mode** (`v`, `V` for line selection, `Esc`/`c` to leave): `h`/`j`/`k`/`l`,
  `w`/`b`/`e`, `0`/`$`, `[`/`]`/`{`/`}`, `gg`/`G` move the caret (with counts), `v`/`Space`
  toggle selecting, `Ctrl-Space` drops the selection, `o` swaps its ends, `y`/`Y`/`Return`
  yank it, `:selection-follow [--tab]` opens the link under it. Built on the DOM Selection
  API with a drawn caret that scrolls into view. `yank selection` now works in every mode.

### Changed

- Moving a tab between windows reopens the page there (CEF views cannot change parent
  window), so its back/forward history does not travel with it.

### Known limitations

- One mode manager serves all windows: the input mode (insert, caret, hints) does not
  switch per window, though a hint session is abandoned when another window is activated.
- Line selection extends by visual line; `move-to-end-of-word` behaves like
  `move-to-next-word` (both stop at word ends in Chromium's model).

## [0.12.0] — 2026-10-26

Greasemonkey scripts, user stylesheets and request blocking. Milestone 2 phase E.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.12.0 &&
./scripts/install.sh --upgrade` from source. Blocking is on by default
(`content.blocking.enabled`) but has no lists until you run `:adblock-update` once; Ermine says
so at startup. Greasemonkey scripts go in `~/.ermine/greasemonkey/`
(`~/.local/share/qutebrowser/greasemonkey/` is read too).

### Added

- **Greasemonkey scripts**: `*.js` files with the `==UserScript==` header (`@name`,
  `@namespace`, `@include`/`@exclude` globs or `/regex/`, `@match`/`@exclude-match`,
  `@run-at document-start|end|idle`, `@noframes`, `@require` from a `requires/` directory).
  The GM API covers `GM_info`, `GM_getValue`/`GM_setValue`/`GM_deleteValue`/`GM_listValues`
  (stored in the page's localStorage), `GM_addStyle`, `GM_xmlhttpRequest`, `GM_openInTab`,
  `GM_log`, `unsafeWindow` and the promise-based `GM.*` forms. Scripts are installed per tab
  through DevTools (`Page.addScriptToEvaluateOnNewDocument`) and run in every matching
  document, frames included. `:greasemonkey-reload [--quiet]` re-reads the directory and
  re-installs in open tabs.
- **`content.user_stylesheets`**: one CSS file or a list, injected into every document.
- **Request blocking** with qutebrowser's settings: `content.blocking.enabled`,
  `content.blocking.method` (`hosts`, `adblock`, `both`; `auto` means both since Brave's
  engine is built in), `content.blocking.hosts.lists` and `block_subdomains`,
  `content.blocking.adblock.lists` (EasyList syntax through the `adblock` crate),
  `content.blocking.whitelist`. `:adblock-update` downloads the lists through Chromium's
  own network stack (so proxies and, later, SSO apply), builds the engine on a worker and
  caches the result in `~/.ermine/blocked-hosts` and `~/.ermine/adblock-cache.dat`; the
  caches load at startup. Decisions run on CEF's IO thread in `on_before_resource_load`;
  blocked requests are canceled. Subresources only get a request handler while blocking is
  enabled, so an unblocked profile keeps Chromium's fast path.

### Fixed

- Removed the milestone 0 spike header (`X-Ermine-Spike: 1`) that was still added to every
  navigation request.

### Known limitations

- Cosmetic (element-hiding) filters are not applied; only network rules. `content.blocking`
  settings are global, not per URL pattern. Greasemonkey scripts run in the page's world (no
  isolated world), as in qutebrowser's QtWebEngine backend.

## [0.11.0] — 2026-10-26

`ermine://` pages. Milestone 2 phase D.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.11.0 &&
./scripts/install.sh --upgrade` from source. Nothing to configure. `qute://` URLs work as an
alias, so qutebrowser configs and scripts that mention them keep working.

### Added

- **`ermine://` pages**, served by a CEF scheme handler from the shell's own state:
  `start` (quickmarks, bookmarks, recent history), `bookmarks` (with `#bookmarks` /
  `#quickmarks` anchors), `tabs`, `history` (`?limit=N`), `version` (Ermine, Chromium and
  CEF versions, paths, user agent), `log` (`?level=error|warn|info`, last 2000 lines kept in
  memory) and `plainlog`, `settings` (every setting with its value, changed ones
  highlighted), `bindings` (per mode, plus key mappings), `configdiff`, `help` (commands and
  settings; `help/:command` and `help/setting.name` for one topic), `back`, `spawn-output`.
- Commands that open them: `:help [topic]`, `:history`, `:version`, `:messages [level]`,
  each with `-t` / `-b`.
- `:bookmark-list` and `:spawn --output` now open `ermine://bookmarks` and
  `ermine://spawn-output` instead of `data:` URLs, so the statusbar shows a readable URL and
  the pages can be reloaded.

### Fixed

- Every CEF process registers the custom schemes: the macOS helper processes did not, and
  the network service then rejected every `ermine://` request with mojo deserialization
  errors (nothing loaded, the log filled at 800 lines per second).

### Known limitations

- The settings page is read-only (`:set` or `config.toml`); qutebrowser's inline editing is
  not ported. `ermine://pdfjs`, `gpu` and `process` do not exist.

## [0.10.0] — 2026-10-26

Downloads. Milestone 2 phase C.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.10.0 &&
./scripts/install.sh --upgrade` from source. Downloads go to `~/Downloads` unless
`downloads.location.directory` is set; `downloads.location.prompt` (default true) asks for
the destination each time.

### Added

- **Downloads** through CEF's download handler: links Chromium decides to download, the
  `download` attribute, `:download [--dest path] [url]` (`gd` downloads the current page)
  and the hint target `download` (`;d`).
- **Destination prompt** ("Save file to:") following `downloads.location.prompt`,
  `downloads.location.suggestion` (`path`, `filename`, `both`) and
  `downloads.location.remember`; the answer may be a file, a directory (trailing slash or an
  existing directory) or a relative path under the download directory; `~` expands.
  `prompt-open-download [cmdline]` saves to `~/.ermine/cache/downloads/` and opens the file
  when done. Dismissing the prompt cancels the download.
- **Downloads bar** at `downloads.position` (top by default) with qutebrowser's row format
  (`1: name [speed|eta|percent|done/total]`), the progress drawn as the row background
  using `colors.downloads.start/stop/system/error/bar.*`; finished rows disappear after
  `downloads.remove_finished` ms (-1 keeps them).
- **Commands** `download-cancel [--all] [count]`, `download-clear`, `download-delete
  [count]`, `download-open [--dir] [cmdline] [count]` (`{}` is the file; without a command
  line `downloads.open_dispatcher`, else the platform opener), `download-remove [--all]
  [count]`, `download-retry [count]` (re-fetches a failed or canceled download to the same
  destination). Counts are the 1-based row numbers; without one the last download is meant.
- `ad` (`download-cancel`) and `cd` (`download-clear`) default bindings now do something.

### Fixed

- `:download --dest` was generated as a boolean flag from qutebrowser's docs; it takes a
  path.

### Known limitations

- `download --mhtml` is not supported (CEF has no MHTML export). `prompt-fileselect-external`
  waits for file-chooser support. No overwrite confirmation yet: an existing file at the
  destination is replaced.

## [0.9.0] — 2026-10-26

External processes: `:spawn`, userscripts, the editor. Milestone 2 phase B.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.9.0 &&
./scripts/install.sh --upgrade` from source. Userscripts go in `~/.ermine/userscripts/`;
qutebrowser's `~/.local/share/qutebrowser/userscripts` and `/usr/share/qutebrowser/userscripts`
are searched too, so an existing collection works as is. `editor.command` defaults to
qutebrowser's `gvim -f {file} -c "normal {line}G{column0}l"`; set it to your editor.

### Added

- **`:spawn [-u|-d] [-v] [-o] [-m] cmdline`** runs an external command with `{url}`,
  `{url:host}`, `{title}`, `{clipboard}` and the other variables expanded in its arguments.
  `--verbose` reports start and exit, `--output-messages` shows each stdout line as a message
  and each stderr line as an error, `--output` opens the output in a new tab, `--detach`
  starts the command in its own session so it outlives Ermine. A non-zero exit is reported
  as an error with the status.
- **Userscripts** (`:spawn --userscript name [args]`, hint target `userscript`,
  `QUTE_MODE=hints` with the element's text, HTML and URL) with qutebrowser's protocol
  verbatim: the script gets `QUTE_FIFO` (a named pipe; every line written to it runs as a
  command), `QUTE_URL`, `QUTE_HTML` and `QUTE_TEXT` (page source and text in files),
  `QUTE_SELECTED_TEXT` when something is selected, `QUTE_COUNT`, `QUTE_COMMANDLINE_TEXT`,
  `QUTE_USER_AGENT`, `QUTE_CONFIG_DIR`, `QUTE_DATA_DIR`, `QUTE_DOWNLOAD_DIR` and
  `QUTE_VERSION`, plus `ERMINE_VERSION`. Pipes live under `~/.ermine/runtime/` (0700) and
  are removed when the script exits.
- **Hint target `spawn`** (`:hint links spawn mpv {hint-url}`), argument handling as in
  qutebrowser: the hint arguments are one string that `:spawn` splits again.
- **External editor:** `edit-text` sends the focused form field (inputs, textareas,
  contenteditable, inside same-origin frames too) to `editor.command`, writing every save
  back into the field while the editor runs and once more on exit; `edit-url [-t|-b|-w]
  [url]` opens the edited URL if it changed; `config-edit [--no-source]` edits
  `~/.ermine/config.toml` (created if missing) and re-sources it on every save. `{file}`,
  `{line}`, `{column}`, `{line0}`, `{column0}` are filled from the caret position;
  `editor.remove_file` controls whether the temporary file is deleted.

### Fixed

- The main thread never waits on a process or a file: process exits, FIFO lines and editor
  saves arrive as events from watcher threads, so a slow userscript cannot freeze input.

### Known limitations

- `:spawn --output` and the `bookmark-list` page are `data:` URLs until the `ermine://`
  pages land (phase D). `:process` and the hint target `download` wait for later phases.
- Only the `--userscript` lookup directories are searched; `$PATH` is not (as in qutebrowser).

## [0.8.0] — 2026-10-26

Bookmarks and quickmarks. Milestone 2 phase A.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.8.0 &&
./scripts/install.sh --upgrade` from source. Existing qutebrowser `quickmarks` and
`bookmarks/urls` files can be copied into `~/.ermine/` as they are.

### Added

- **Quickmarks** (`m` saves the current page under a name you are prompted for, `b` / `B` /
  `wb` put `:quickmark-load` on the command line with completion, `:quickmark-add url name`,
  `:quickmark-del [--all] [name]`, `:quickmark-load [-t|-b|-w] name`, `:quickmarks-reload`).
  Saving under an existing name asks before overwriting, as in qutebrowser.
- **Bookmarks** (`M` bookmarks the current page, `gb` / `gB` / `wB` put `:bookmark-load` on
  the command line, `:bookmark-add [--toggle] [url title]`, `:bookmark-del [--all] [url]`,
  `:bookmark-load [-t|-b|-w] [--delete] url`, `:bookmarks-reload`). Bookmarking an already
  bookmarked page is an error unless `--toggle`, which removes it instead.
- **`:bookmark-list` (`Sq`, `Sb` jumps to the bookmarks)** opens a page listing both. Until
  the `ermine://` pages exist (phase D) it is served as a `data:` URL, so the URL in the
  statusbar is long and the page is not recorded in history.
- **Completion:** `:open` and `:tab-clone` now list Quickmarks and Bookmarks categories
  between the URLs and History categories; `:quickmark-load` / `:quickmark-del` complete
  names, `:bookmark-load` / `:bookmark-del` complete bookmarked URLs. Typing filters on the
  name or title as well as the URL.
- Files live at `~/.ermine/quickmarks` (`name url` per line) and `~/.ermine/bookmarks/urls`
  (`url title` per line), qutebrowser's formats, written atomically off the main thread.

### Fixed

- `scripts/release.sh --upload` reported "no GitHub release" on the Linux box, where the
  tree is synced with tar and has no git remote for `gh` to infer the repository from; the
  script now names `dhishumb/ermine` explicitly. The 0.7.0 Linux tarball was uploaded by hand.

### Known limitations

- `--window` variants report that windows are not implemented yet (phase F).

## [0.7.0] — 2026-10-26

Hints. First item of milestone 2 (qutebrowser parity).

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.7.0 &&
./scripts/install.sh --upgrade` from source. Nothing to configure; `hints.*`, `colors.hints.*`
and `fonts.hints` work with their qutebrowser defaults.

### Added

- **Hints** (`f`, `F`, `;b`, `;f`, `;h`, `;i`, `;o`, `;O`, `;y`, `;Y`, `;r`, `;R`, `;t`, `gi`,
  `wf` and `:hint [--rapid] [--first] [--mode letter|number|word] [--add-history] [group]
  [target] [args...]`). Groups come from `hints.selectors` (`all`, `links`, `images`,
  `media`, `url`, `inputs`, or your own, per-URL patterns included). Targets: `normal`,
  `current`, `tab`, `tab-fg`, `tab-bg`, `window` (a tab for now), `hover`, `right-click`,
  `yank`, `yank-primary`, `run`, `fill` with `{hint-url}`, `delete`. `download`, `spawn` and
  `userscript` report that they are not implemented yet (downloads and `:spawn` come later in
  milestone 2).
- **Label logic ported from qutebrowser:** scattered or linear letter hints over
  `hints.chars` with `hints.min_chars`, number hints that are filtered by typing the
  element's text, word hints from `hints.dictionary` (element words first, dictionary words
  as fallback, letters as the final fallback), `hints.auto_follow` (`always`,
  `unique-match`, `full-match`, `never` + `Enter`), `hints.auto_follow_timeout`,
  `hints.hide_unmatched_rapid_hints`, `hints.uppercase`, `hints.leave_on_load`,
  `Backspace` to retype, `:hint-follow [--select] [keystring]`, rapid mode with clipboard
  appending for `yank`. Styling from `colors.hints.fg/bg/match.fg` (the Qt gradient default is
  translated to CSS), `hints.border`, `hints.padding`, `hints.radius`, `fonts.hints`.
- **Element discovery in the page** (`crates/ermine-app/src/js/hints.js`, a port of the
  relevant parts of qutebrowser's `webelem.js`): visibility test, same-origin frames with
  offset correction, editable detection; labels are drawn in the page as a pointer-events-free
  overlay, since the web view covers the chrome. Following focuses editable elements (and
  enters insert mode with `input.insert_mode.auto_enter`), otherwise sends a real mouse click
  at the element, so `target=_blank` links and `window.open` handlers get user activation.
- **Pages that ask for a new window now get a tab**: `target=_blank`, `window.open`,
  Ctrl/Cmd-click. Background when the page asked for one; blocked without a user gesture
  unless `content.javascript.can_open_windows_automatically` is set. Before this, CEF
  created a detached popup window.
- **JavaScript with results** inside the shell, through CEF's DevTools protocol
  (`Runtime.evaluate`, observer attached lazily per tab). Hints use it; `js.eval` in the
  milestone-3 RPC will too.

### Fixed

- A JavaScript-triggered click on a `target=_blank` link did nothing (popup-blocked without
  user activation); hints click with a synthesized mouse event instead.

## [0.6.0] — 2026-10-26

Prompts. This closes milestone 1 (core browsing); the environment-variable knobs for auth
and certificates are no longer needed.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.6.0 &&
./scripts/install.sh --upgrade` from source. Nothing to configure.

### Added

- **Prompts in the statusbar**, with qutebrowser's modes and bindings: yes/no questions
  (`y`/`n`, `Enter` for the default, `Esc` cancels), text input, username then password
  (masked), a choice list shown in the panel above the statusbar (`Tab`/`Shift-Tab` to move,
  `Enter` to pick), and alerts. Prompts queue; the next one shows when the current is answered.
  `:prompt-accept [value]`, `:prompt-item-focus`, `:prompt-yank`.
- **Who asks:** HTTP and proxy authentication (`get_auth_credentials`), client certificate
  selection when more than one identity matches, certificate errors per
  `content.tls.certificate_errors` (`ask`, `block`, `load-insecurely`), JavaScript `alert`,
  `confirm` and `prompt` (honouring `content.javascript.alert` / `.prompt`), `beforeunload`,
  and `:history-clear` without `--force`.

### Removed

- `ERMINE_TEST_AUTH`, `ERMINE_TEST_CLIENT_CERT` and `ERMINE_TEST_IGNORE_CERT_ERRORS` still
  work for scripted tests but are no longer the only way to answer a challenge.

## [0.5.0] — 2026-10-26

History and sessions, which closes milestone 1 except for prompts.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.5.0 &&
./scripts/install.sh --upgrade` from source. History starts empty in
`~/.ermine/history.sqlite`; it has qutebrowser's schema, so copying a qutebrowser
`history.sqlite` there works. Set `[auto_save] session = true` to get your tabs back on start.

### Added

- **Browsing history** in SQLite with qutebrowser's `History` / `CompletionHistory` tables.
  Every main-frame navigation is recorded with its title once known; all database work runs
  on a worker thread, the main thread keeps an in-memory copy for completion. `:open`
  completion gains a History category (most recent first, `completion.web_history.max_items`,
  `completion.web_history.exclude` patterns honoured). `:history-clear --force` empties it
  (the confirmation prompt comes with prompts).
- **Sessions** as TOML files in `~/.ermine/sessions/`: `:session-save [name]` (`-c` current,
  `-q`, `-f` for internal names), `:session-load name` (`-c` closes the existing tabs first,
  `-t` keeps the current session name, `-d` deletes after loading), `:session-delete name`,
  with session names in completion. With `auto_save.session = true` the open tabs are saved
  as `_autosave` on quit and restored on the next start (unless a URL is given on the command
  line). `session.default_name` names the default session.

### Fixed

- `scripts/release.sh --upload` never uploaded on macOS: bash 3.2 read the `…` after
  `$TAG` as part of the variable name and aborted on an unbound variable. The 0.3.0 and 0.4.0
  macOS tarballs were uploaded by hand; the script now brace-quotes its variables.

## [0.4.0] — 2026-10-26

Completion. The command line now has qutebrowser's completion menu above the statusbar.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.4.0 &&
./scripts/install.sh --upgrade` from source. Nothing to configure.

### Added

- **Completion menu** in command mode: commands (with aliases), settings with their current
  value, setting values (booleans, allowed values, current and default), tabs for
  `tab-select`/`tab-focus`, URLs for `open` (search engine keywords, start pages, open tabs),
  modes for `mode-enter`. Rows filter as you type (prefix matches first, then matches in any
  column). `<Tab>`/`<Shift-Tab>` walk the rows and put the row's text into the command line,
  wrapping back to what was typed, as in qutebrowser; `<Ctrl-Tab>` jumps categories,
  `<PgUp>`/`<PgDown>` page; clicking a row selects it. `<Up>`/`<Down>` walk the command
  history when nothing is selected. `completion.show` (`always`/`auto`/`never`),
  `completion.height`, `completion.shrink` and `completion.cmd_history_max` are honoured;
  the web view shrinks to make room for the menu.
- `:completion-item-yank` copies the selected row's text.

### Fixed

- `:bind --default` no longer leaves an empty `["bindings.commands".normal]` table behind in
  `autoconfig.toml`.

## [0.3.0] — 2026-10-26

Configuration. `~/.ermine/config.toml` with qutebrowser's setting names, `:set`, `:bind` and
friends, per-site overrides, and the settings that already exist in the shell honoured.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.3.0 &&
./scripts/install.sh --upgrade` from source. Nothing to configure: with no `config.toml`
everything behaves as before.

### Added

- **All 354 qutebrowser settings**, generated from its `configdata.yml` (names, types, allowed
  values, bounds, defaults) into `ermine-core`, with typed validation: `:set tabs.position
  sideways` is refused with the allowed values, `:set zoom.default abc%` likewise.
- **`~/.ermine/config.toml`.** Dotted keys (`"content.javascript.enabled" = false`) or nested
  tables (`[tabs.new_position] related = "last"`); dict settings as tables
  (`[url.searchengines] gh = "https://github.com/search?q={}"`); bindings as
  `[bindings.normal] ",t" = "tab-next"`; per-site overrides as `[[pattern]]` tables with a
  `match` (Chromium match patterns: `*://*.corp.example.com/*`); `startup = [...]` reserved
  for the scripting milestone. Unknown keys and bad values are reported in the statusbar at
  start, the rest of the file still applies.
- **Commands:** `:set [-t] [-u pattern] [-p] option [value]`, `:set option?`, `:set option!`,
  `:bind [-m mode] [-d] key [command]`, `:unbind [-m mode] key`, `:config-cycle`,
  `:config-unset`, `:config-source [file]`, `:config-diff`. Non-temporary changes go to
  `~/.ermine/autoconfig.toml`, which is loaded after `config.toml` on the next start, exactly
  like qutebrowser's `autoconfig.yml`; values from `config.toml` are never written back.
- **Settings now honoured:** `bindings.commands`, `bindings.key_mappings`, `aliases`,
  `input.partial_timeout`, `input.forward_unbound_keys`, `input.match_counts`,
  `input.insert_mode.auto_enter`, `input.insert_mode.leave_on_load`, `tabs.wrap`,
  `tabs.select_on_remove`, `tabs.new_position.related` / `.unrelated`, `tabs.last_close`,
  `tabs.mode_on_change`, `url.start_pages`, `url.default_page`, `url.searchengines` (with
  `engine term` on the command line), `url.auto_search`, `zoom.default`, `zoom.levels`,
  `completion.use_best_match`, and per site at tab creation `content.javascript.enabled`,
  `content.images`, `content.local_storage`.

### Changed

- `:open -t` places the tab per `tabs.new_position.unrelated` (last, as in qutebrowser); `-r`
  makes it related (next to the current tab). Clones and `undo` are related.


## [0.2.0] — 2026-10-26

Tabs. Each tab is its own Chromium browser in a native child view; switching shows one and
hides the rest, so it is instant and keeps page state. Also deterministic test driving from
the command line.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.2.0 &&
./scripts/install.sh --upgrade` from source. Quit Ermine first. Nothing else to do.

### Added

- **Tabs**, with qutebrowser's commands and bindings: `open -t`/`-b`/`-r`, `O`, `tab-next`/
  `tab-prev` (`J`/`K`, counts, wrapping), `tab-close` (`d`, `--prev`/`--next`/`--opposite`/
  `--force`, pinned tabs refuse unless forced, the last tab is kept), `undo` (`u`, with depth),
  `tab-focus` (`g0`/`g$`/`<Alt-N>`, `last` via `<Ctrl-Tab>`, negative indices), `tab-select`
  by index or title/URL substring, `tab-move` (`gm`/`gl`/`gr`, `+`/`-`/absolute), `tab-only`
  (`co`, `--prev`/`--next`/`--pinned close`), `tab-clone` (`gC`, `--bg`), `tab-pin`, `tab-mute`
  (`<Alt-m>`). The tab bar lists tabs with index, pinned/muted markers and a loading indicator,
  highlights the current one and selects on click; the statusbar shows `[n/N]`. Switching
  tabs drops back to normal mode (`tabs.mode_on_change = normal`). Window-level commands
  (`tab-give`, `tab-take`, `open -w`, `undo --window`) report that windows are not here yet.
- **Commands on the command line**, as in qutebrowser: `ermine [URL] ':open -t x' ':tab-prev'`
  runs each `:command` once the first tab exists. With the new `:later <ms> <command>` this
  drives a whole session from a script, which is how the tab work is tested on both platforms.
- Startup log lines (`RUST_LOG=ermine=info`): time to the first chrome frame and to each tab.

### Fixed

- **Cmd-Q is handled by the shell on macOS** before the mode manager sees it. Cocoa's menu key
  equivalent was unreliable with Chromium's view as first responder: the page sometimes
  consumed the event and nothing quit.
- **Closing a tab no longer tries to close the window.** For a parented view CEF answers
  `close_browser` by asking the top-level window to close, which is wrong for a tab. The macOS
  shell now takes over the close and removes Chromium's view itself; X11 lets CEF destroy its
  own child window. Closing tabs never touch a view that is on its way out.
- **Clean exit.** The shell is dropped before CEF shuts down; dropping it during thread-local
  destruction panicked inside winit's destructors after the quit fix in 0.1.0.

## [0.1.0] — 2026-10-26

First tagged build: the architecture spike plus the ported qutebrowser core, under the
project's name (the working title was "qute"). Usable for browsing with qutebrowser's
bindings in a single tab; not yet a daily driver.

### Upgrading

First install. From a release tarball: `ERMINE_BUNDLE=. ./scripts/install.sh`. From source:
`./scripts/install.sh` (builds the release bundle first). Configuration lives in `~/.ermine/`
(`ERMINE_DIR` relocates it); nothing is read from it yet.

### Added

- **Chromium in a native window.** CEF 156 renders pages in a child view inside a winit
  window; the tab bar, status bar and command line are drawn with egui on wgpu in the same
  window. CEF is pumped from the winit loop (external message pump), so an idle browser uses
  no CPU. macOS ships as `Ermine.app` with the five CEF helper apps; Linux as a flat bundle
  with `libcef.so` next to the binary (X11; Wayland through XWayland).
- **qutebrowser's modal input, ported with its tests** (`crates/ermine-core`): key syntax
  (`<Ctrl-x>`, Qt-compatible key codes), binding trie with counts, key mappings and the
  partial-match timeout, modes with qutebrowser's enter/leave rules, shell-style splitting,
  the command parser with aliases, `;;` chains and `{url}` variables, all 172 commands with
  their argument specs, and all 295 default bindings. 74 tests, most translated from
  qutebrowser's own suites.
- **Commands that work today:** `open` (with search and `-s`), `home`, `back`, `forward`,
  `reload`, `stop`, `scroll*`, `zoom*`, `yank`, `search` with `search-next`/`search-prev`,
  `jseval`, `mode-enter`/`mode-leave`, `cmd-set-text`, `command-accept`, `cmd-repeat-last`,
  `repeat`, `run-with-count`, `message-*`, `fullscreen`, `navigate`, `print`, `devtools`,
  `view-source`, `quit`. Everything else parses and reports "not implemented yet".
- **Request hooks for corporate SSO**, verified against a local test server: header
  injection on navigations, HTTP Basic/Negotiate challenges routed to the app, client
  certificate selection from the Keychain, certificate error override. Credentials come from
  environment variables until prompts exist (`ERMINE_TEST_AUTH`, `ERMINE_TEST_CLIENT_CERT`,
  `ERMINE_TEST_IGNORE_CERT_ERRORS`); `ERMINE_AUTH_SERVER_ALLOWLIST` sets Chromium's Kerberos
  allowlist.
- **CLI:** `ermine [URL]`, `--version`, `--help`; `RUST_LOG=ermine=debug` traces keys, modes
  and commands.
- **Install and release tooling** in the plyterm/kludge style: `scripts/install.sh`
  (`/Applications/Ermine.app` plus `~/.local/bin/ermine` on macOS, signed with a stable
  self-signed identity so privacy grants survive upgrades; `~/.local/lib/ermine` plus a
  symlink and a desktop entry on Linux), `scripts/release.sh` (per-platform tarball with
  SHA-256, `--upload` to the GitHub release), `docs/RELEASING.md`.

### Fixed

- **Quitting never finished.** Cmd-Q, the close button and `:quit` asked CEF to close the
  browser; CEF answered by asking the parent window to close, winit reported that as another
  close request, and nothing ever released the browser view, so the window stayed on screen
  with no way out short of `kill`. A close request that arrives while quitting now drops the
  window, which releases CEF's view and completes the shutdown; a 3 s deadline exits
  regardless if CEF never reports the browser closed.

### Known limitations

- One tab per window; `tab-*` commands and `undo` are not implemented.
- No `config.toml`, `:set`, `:bind`, completion, hints, history, sessions or downloads yet.
- Auth prompts are environment-driven; no UI for passwords or certificate choice.
- Linux needs X11 (CEF cannot parent into a Wayland surface yet).
